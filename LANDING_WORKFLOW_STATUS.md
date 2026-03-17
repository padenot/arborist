# Landing Workflow Status

## Working

- `arborist trees find D<rev>` can locate the Firefox tree containing a Phabricator revision and resume the matching `jj` change.
- `arborist phab submit START_REV END_REV` wraps `moz-phab submit`.
- For a series, `arborist phab submit START_REV END_REV` runs `moz-phab reorg START_REV END_REV` first.
- If `moz-phab reorg` is a no-op (`Reorganisation is not needed.`), Arborist stays quiet.
- If `moz-phab reorg` would change stack linkage, Arborist warns and prints the reorg output.
- `arborist auth lando import-firefox-cookies` can import Lando cookies from the local Firefox profile.
- `arborist auth lando import-cookie-header --cookie-header 'csrftoken=...; sessionid=...'` can import a pasted Firefox cookie header.
- `arborist auth lando status` can validate whether the local Lando session is authenticated.
- `arborist land status --revision D<rev>` can find the latest Lando landing job for a revision.
- `arborist land status --job <id>` can query a specific landing job.
- `arborist land START_REV END_REV` now performs the high-level workflow:
  - find tree from `START_REV`
  - resume the matching change
  - `jj git fetch`
  - `jj rebase --skip-emptied -r 'mutable() & mine()' -d autoland@origin`
  - stop on rebase conflicts
  - `moz-phab reorg` for series only
  - `moz-phab submit`
  - infer the Phabricator revision from `END_REV`
  - optionally queue landing with `--queue`

## Verified Manually

- Authenticated Lando submission worked for `D285769`, creating landing job `31343`.
- `arborist phab submit --tree firefox-4 swrvqypn swrvqypn` successfully updated `D287122`.
- Rebase of mutable commits onto `autoland@origin` worked with:
  - `jj git fetch`
  - `jj rebase --skip-emptied -r 'mutable() & mine()' -d autoland@origin`
- Conflict resolution in `tools/profiler/tests/gtest/GeckoProfiler.cpp` was validated with:
  - `./mach gtest "GeckoProfiler*"`
  - result: 31 tests, 0 failures

## Left To Do

- Exercise `arborist land START_REV END_REV` end to end on a real range and verify the UX is acceptable.
- Improve how Arborist reports the inferred Phabricator revision when the `END_REV` description does not contain a `D...` marker.
- Decide whether `arborist land` should warn when the working copy is dirty before resume/rebase, but keep the human in control.
- Improve output for rebase results:
  - clearly list rebased commits
  - clearly state when conflicts require manual intervention
- Improve output for `moz-phab submit`:
  - summarize which revisions were updated
  - capture and present the resulting `D...` URLs more cleanly
- Improve output for Lando queueing:
  - print the landing job URL directly
  - optionally add `land wait`
  - optionally add `land cancel`
- Decide whether `arborist phab submit` should continue to exist separately or whether `arborist land` should become the primary entrypoint.
- Remove or simplify CLI options that are still too low-level if they are not helping the human workflow.

## Notes

- The goal is to keep the human in control and let Arborist handle the repetitive glue.
- We explicitly do not want client-side authority checks for whether a landing is already queued; Lando should remain the source of truth.
