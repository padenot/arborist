# Arborist TODO

## Done
- [x] Bootstrap single-crate Rust project.
- [x] Define MVP command surface for CLI-first automation.
- [x] Implement SQLite-backed reservation DB (`.arborist/state.db`) with unique active reservation invariant.
- [x] Implement `trees list/status/reserve/release`.
- [x] Add tree auto-discovery from `~/src/trees` (or `--trees-dir` override).
- [x] Add read-only API probe commands for Phabricator/Bugzilla/GitHub.
- [x] Validate on real local trees and live Phabricator/Bugzilla whoami endpoints.
- [x] Add `trees find-bug --bug <id>` using `jj log --ignore-working-copy`.
- [x] Add `bugzilla summary` with `source=auto|api|mcp`.
- [x] Add `phab review-summary` with `source=auto|api|mcp` and review comment extraction via Conduit.
- [x] Add `bug start`, `bug resume`, and `bug status` with SQLite session tracking.
- [x] Validate `bug start/resume/status` on real tree (`xoferif`) and clean up reservation.
- [x] Add `todo next` aggregation (Phab actionable revisions + Bugzilla needinfo queue).
- [x] Improve `todo next` output with comment summary + draft reply suggestions.

## In Progress
- [ ] Improve `trees status` for Jujutsu repos to avoid lock-sensitive checks.
- [ ] Add stable machine-readable error codes for agent orchestration.
- [ ] Add richer resume logic when requested tree is busy (auto-pick alternate free tree + guidance).
- [ ] Improve todo ranking heuristics (detect pending reviewer comments vs plain status buckets).

## Next
- [ ] Implement bug workflow commands (`bug start`, `bug resume`) using `jj`.
- [ ] Add stale-lock expiration and heartbeat.
- [ ] Add integration tests with temp DB + fixture trees.
- [ ] Add richer bug workflow orchestration (`bug start`, `bug resume`) reusing reservation + remote metadata commands.
