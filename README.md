# arborist

CLI for managing Firefox source trees in agent-driven workflows.

Tracks which jj repositories under `~/src/trees` are in use, ties them to
Bugzilla bugs, and automates the submit/land pipeline.

## Install

```
cargo install --path .
```

## Setup

**Tokens** — create a `tokens` file in the repo root (gitignored):

```sh
export PHABRICATOR_TOKEN=cli-...
export BMO_API_KEY=...
```

Or set those env vars directly. `PHABRICATOR_TOKEN` is needed for `todo next`
and `phab` commands; `BMO_API_KEY` for authenticated Bugzilla queries.

**Lando auth** — needed for `land --queue`:

```sh
# Import cookies from a running Firefox profile:
arborist auth lando import-firefox-cookies

# Or paste a Cookie: header value from DevTools:
arborist auth lando import-cookie-header --cookie-header "..."
```

**Shell integration** — adds an `afind` shell function that `cd`s to the tree
containing a given bug or Phab revision:

```sh
arborist shell install        # appends to ~/.zshrc or ~/.bashrc
arborist shell init           # print the snippet only
```

## Trees

Trees are jj repositories discovered under `~/src/trees` (override with
`--trees-dir`). Only jj repos are eligible for reservation.

```sh
arborist trees list           # show all trees
arborist trees status         # show reservation state + dirty/clean
arborist trees reserve --tree mc --owner alice --purpose "bug 1234"
arborist trees release --tree mc
arborist trees find 1234567   # find bug or Phab ID across all trees
```

`afind 1234567` does the same as `trees find` and `cd`s into the result.

## Bug workflow

```sh
arborist bug start --bug 1234567   # reserve a free tree, fetch, rebase onto main, jj new
arborist bug resume --bug 1234567  # re-enter the recorded change
arborist bug status                # show all recorded sessions
```

`bug start` auto-releases the tree if the initial fetch/rebase fails.

## Landing

```sh
# Rebase, moz-phab submit, optionally queue via Lando:
arborist land <START_REV> <END_REV> [--tree mc] [--queue] [--interactive] [--force]

# Check a Lando job:
arborist land status --revision D12345
arborist land status --job 42
```

`land` looks up the tree containing `START_REV`, rebases all mutable/own
commits onto `autoland@origin` (override with `--destination`), runs
`moz-phab submit`, and optionally triggers a Lando landing.

## Todo

Aggregates your pending actions from Phabricator and Bugzilla in priority order
(needinfo → answer review comments → land):

```sh
arborist todo next [--limit 20] [--only all|land|review|needinfo]
arborist todo next --phab-user alice --bugzilla-email alice@example.com
```

## Phabricator / Bugzilla summaries

```sh
arborist phab review-summary --revision D12345
arborist bugzilla summary --bug 1234567
```

Both commands support `--source auto|api|mcp`. `auto` uses MCP if an
`ARBORIST_MCP_URL` env var or `.mcp.json` file is found in a tree, falling
back to the REST API.

## Global flags

| Flag | Default | Description |
|------|---------|-------------|
| `--json` | off | Machine-readable JSON output |
| `--db` | `~/.local/state/arborist/state.db` | SQLite state DB path |
| `--trees-dir` | `~/src/trees` | Tree discovery root |

## Probe

```sh
arborist probe phab-whoami
arborist probe bugzilla-whoami
arborist probe github-whoami
```
