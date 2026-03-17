use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail, Context};
use rusqlite::{Connection, params};

use crate::model::{ActiveReservation, BugWorkRow};

pub fn state_dir_from_db_path(db_path: &Path) -> Result<PathBuf> {
    db_path
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("db path {} has no parent directory", db_path.display()))
}

pub fn open_db(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed creating db dir {}", parent.display()))?;
    }

    let conn =
        Connection::open(path).with_context(|| format!("failed opening db {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    init_schema(&conn)?;
    Ok(conn)
}

pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS reservations (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            tree TEXT NOT NULL,
            owner TEXT NOT NULL,
            purpose TEXT,
            reserved_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            released_at TEXT,
            release_note TEXT
        );

        CREATE UNIQUE INDEX IF NOT EXISTS idx_reservations_tree_active
        ON reservations(tree)
        WHERE released_at IS NULL;

        CREATE TABLE IF NOT EXISTS bug_work (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            bug_id TEXT NOT NULL,
            tree TEXT NOT NULL,
            change_id TEXT,
            status TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        "#,
    )?;
    Ok(())
}

pub fn active_reservations(conn: &Connection) -> Result<HashMap<String, ActiveReservation>> {
    let mut stmt = conn.prepare(
        r#"
        SELECT tree, owner, purpose, reserved_at
        FROM reservations
        WHERE released_at IS NULL
        "#,
    )?;

    let rows = stmt.query_map([], |row| {
        Ok(ActiveReservation {
            tree: row.get(0)?,
            owner: row.get(1)?,
            purpose: row.get(2)?,
            reserved_at: row.get(3)?,
        })
    })?;

    let mut map = HashMap::new();
    for row in rows {
        let reservation = row?;
        map.insert(reservation.tree.clone(), reservation);
    }

    Ok(map)
}

pub fn reserve_tree(
    conn: &mut Connection,
    tree: &str,
    owner: &str,
    purpose: Option<&str>,
) -> Result<()> {
    let tx = conn.transaction()?;
    let res = tx.execute(
        r#"
        INSERT INTO reservations (tree, owner, purpose)
        VALUES (?1, ?2, ?3)
        "#,
        params![tree, owner, purpose],
    );

    match res {
        Ok(_) => {
            tx.commit()?;
            Ok(())
        }
        Err(e) => {
            if e.to_string().contains("idx_reservations_tree_active")
                || e.to_string().to_lowercase().contains("unique")
            {
                bail!("tree '{tree}' is already reserved");
            }
            Err(e.into())
        }
    }
}

pub fn release_tree(
    conn: &mut Connection,
    tree: &str,
    owner: Option<&str>,
    note: Option<&str>,
) -> Result<()> {
    let tx = conn.transaction()?;
    let rows = if let Some(owner) = owner {
        tx.execute(
            r#"
            UPDATE reservations
            SET released_at = CURRENT_TIMESTAMP,
                release_note = ?3
            WHERE tree = ?1
              AND owner = ?2
              AND released_at IS NULL
            "#,
            params![tree, owner, note],
        )?
    } else {
        tx.execute(
            r#"
            UPDATE reservations
            SET released_at = CURRENT_TIMESTAMP,
                release_note = ?2
            WHERE tree = ?1
              AND released_at IS NULL
            "#,
            params![tree, note],
        )?
    };

    if rows == 0 {
        bail!("no active reservation found for tree '{tree}'");
    }

    tx.commit()?;
    Ok(())
}

pub fn create_bug_work(
    conn: &Connection,
    bug_id: &str,
    tree: &str,
    change_id: Option<&str>,
    status: &str,
) -> Result<i64> {
    conn.execute(
        r#"
        INSERT INTO bug_work (bug_id, tree, change_id, status)
        VALUES (?1, ?2, ?3, ?4)
        "#,
        params![bug_id, tree, change_id, status],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn list_bug_work(conn: &Connection, bug: Option<&str>) -> Result<Vec<BugWorkRow>> {
    let mut out = Vec::new();
    if let Some(bug_id) = bug {
        let mut stmt = conn.prepare(
            "SELECT id, bug_id, tree, change_id, status, created_at, updated_at FROM bug_work WHERE bug_id = ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([bug_id], map_bug_work_row)?;
        for row in rows {
            out.push(row?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, bug_id, tree, change_id, status, created_at, updated_at FROM bug_work ORDER BY id DESC LIMIT 200",
        )?;
        let rows = stmt.query_map([], map_bug_work_row)?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}

pub fn latest_bug_work(conn: &Connection, bug: &str) -> Result<Option<BugWorkRow>> {
    let rows = list_bug_work(conn, Some(bug))?;
    Ok(rows.into_iter().next())
}

fn map_bug_work_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BugWorkRow> {
    Ok(BugWorkRow {
        id: row.get(0)?,
        bug_id: row.get(1)?,
        tree: row.get(2)?,
        change_id: row.get(3)?,
        status: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}
