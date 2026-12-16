# Contributing to BeamCraft

Thanks for helping. Humans and AI agents follow the same rules.

1. Read [`AGENTS.md`](AGENTS.md). The asset and provenance rules are absolute: nothing from Tekla
   Structures or any Trimble product may enter this repository; engineering rules come from public
   standards or are our own.
2. Find the task in the [GitHub task catalogue](https://github.com/Apibim-com/BeamCraft/issues/474)
   and read its issue for scope, dependencies and acceptance. Use milestones for delivery grouping.
   New task scope needs the code owner's approval.
   Branch from the verified current `origin/master`, keep the change small and focused.
   Use `<type>/<short-description>` with lowercase hyphenated words: `feat/`, `bug/`, `docs/`,
   `chore/`, `refactor/` or `test/`, as defined in `AGENTS.md` section 6. Include the task ID when
   applicable (for example `feat/f07-fixtures`); do not use agent/provider prefixes.
3. Commit the source and run the recorded gate (install the pinned runner once with
   `cargo install cargo-nextest --version 0.9.149 --locked`):
   ```sh
   cargo run --locked -p beamcraft-test-gate -- check
   ```
   The gate selects independent UI or CLI work automatically where provable. For CLI
   implementations use `--ui-independent-reason "..."` only if justified. Shared code,
   contracts, build settings and dependencies require full verification. Explicitly publish
   the resulting report with `publish --report PATH --pr NUMBER`. CI requires a current
   head/base/tree report and runs the quality lanes on the two other operating systems;
   platform tests use the same scope on integration pushes and run in full nightly and
   on dispatch. See [the gate guide](tools/test-gate/README.md).
4. Add a test for new behaviour. For a bug fix, confirm the test fails without the fix.
5. Open a PR with the template filled in. CI must be green.
6. Keep the fork aligned with upstream: `bash tools/fork-sync.sh status` inspects the
   divergence, `bash tools/fork-sync.sh sync` merges `upstream/master`, gates it on the local
   recorded full gate and pushes `master`. A conflict on a fork-only path keeps the fork
   version (including fork deletions); other files merge normally. Any other conflict aborts
   the merge and exits 2 with the file list: it needs manual integration in a separate branch,
   because auto-keeping the fork side would silently drop upstream work. After a green sync it
   lists the fork-only commits upstream does not have yet, with the exact commands for their
   upstream PR. Never land a sync merge through a squash-merged PR: the squash drops the merge
   ancestry, and every later sync re-merges a phantom upstream delta against a stale base.
   Upstream commits that touch `.github/workflows/` can only be pushed by the
   optional `FORK_SYNC_TOKEN` secret (a PAT with repo and workflow scopes):
   granting the default token the `workflows` permission makes GitHub reject
   the whole workflow file as invalid, so without the secret such a sync stops
   at the push (exit 4) until one is set. A PAT push also carries the account
   identity, so every synced master tip gets a CI run. The script doubles as the
   reference example for the small, single-purpose shell tools that live in [`tools/`](tools/).
7. Mirror a merged fork PR to upstream: `bash tools/upstream-mirror.sh mirror <pr-number>`
   replays the PR's reviewed commits (the merge commit's second parent) on a fresh
   `upstream/master` and opens a mirror PR in `Apibim-com/BeamCraft` whose head is the replay
   branch. Commits already upstream drop out as empty cherry-picks; a PR touching only
   fork-only paths (the sync tooling, the fork icon pipeline) is skipped; any other conflict
   stops the run for manual resolution — the mirror never auto-merges. The same workflow runs
   automatically when a PR merges into fork `master` and on `workflow_dispatch` with a PR
   number. Direct pushes to fork `master` bypass the PR trigger: mirror those by hand.
8. Gate a branch before it becomes an upstream PR: `bash tools/upstream-pr-gate.sh <head-branch>`
   fails when the branch is based on a stale `upstream/master` (it prints how many upstream commits
   are missed) or when its diff deletes files that exist in `upstream/master` — rerun with
   `--allow-delete <path> ...` listing every path meant to be deleted. On success it prints a short
   diff summary. The script is read-only: it checks and never pushes, merges or rewrites anything.

Mirrors (forks) of this repository keep their own `master` aligned with this one. This
repository ships only [`tools/sync.schema.example`](tools/sync.schema.example) — the schema
of such a sync, given as an example. No runnable sync script is committed here: upstream has
no write access to any mirror, so sync automation cannot run from here. Keep your script
inside your mirror and hold it to the schema: merge upstream commits without rewriting them,
stop on a conflict for a human decision, and run the full recorded gate from step 3 before committing
the merge.

An AI agent that works through a hosted GitHub integration needs write access for that
integration. For example, OpenAI Codex cloud fails to create a branch or a pull request with
`403 Resource not accessible by integration` until the owner of the account that holds the fork or
the repository installs the ChatGPT Codex Connector GitHub App and grants it this repository.
Claude Code uses the contributor's own credentials and needs no extra app.

Contributions to BeamCraft's original source code and documentation are licensed under `MPL-2.0`,
as described in the README and `LICENSE`. Add `// SPDX-License-Identifier: MPL-2.0` to each new
Rust source file. Separately licensed third-party dependencies and assets must follow `AGENTS.md`
and preserve their original notices; do not relabel them as MPL-2.0.

Found a security problem? See [`SECURITY.md`](SECURITY.md) instead of opening a public issue.
