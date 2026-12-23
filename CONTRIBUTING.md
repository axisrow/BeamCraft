# Contributing to BeamCraft

Thanks for helping. Humans and AI agents follow the same rules.

1. Read [`AGENTS.md`](AGENTS.md). The asset and provenance rules are absolute: nothing from Tekla
   Structures or any Trimble product may enter this repository; engineering rules come from public
   standards or are our own.
2. Pick a task (see [Picking a task](#picking-a-task)) and read its issue for scope, dependencies
   and acceptance. Branch from the verified current `origin/master`, keep the change small and focused.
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
   head/base/tree report. The fork runs Linux and Windows quality checks in CI.
   Mac quality checks and the complete three-OS test suite run on integration pushes,
   nightly and dispatch. See [the gate guide](tools/test-gate/README.md).
4. Add a test for new behaviour. For a bug fix, confirm the test fails without the fix.
5. Open a PR with the template filled in. CI must be green.

## Picking a task

- **What to take.** Start with issues labelled `good first issue` or `help wanted`. Any other
  open issue is fine if it has no `in progress` label, no `decision` label and no unmerged
  dependency. The [task catalogue](https://github.com/Apibim-com/BeamCraft/issues/474) is an index
  of task IDs; the issue holds scope, dependencies and acceptance.
- **Claiming.** The only sign that an issue is taken is the `in progress` label; an empty assignee
  does not mean free or taken. To claim an issue, add the label (`gh issue edit N --add-label
  "in progress"`) and leave a comment. If the label is already there, pick another issue. Remove
  the label if you stop without a merged PR.
- **Owner decisions.** An issue labelled `decision`, or one that says "blocked on an owner
  decision", is not for implementation. Discuss it in a comment on the issue.
- **No UI work from contributors.** Native UI changes are accepted by the owner in the running
  application, which a contributor cannot reproduce. Contributors work on the engine, the kernel,
  the CLI, file formats, data and documentation. Interactive UI issues stay with the owner.
- **Proposing a new task.** Open an issue (the *Feature request* template) describing the
  workflow and the public standard behind it. Wait for the owner to agree in the issue before you
  start; the author of an agreed issue sets its milestone. Task IDs in the catalogue are
  assigned by the owner.
- **Order.** The owner decides the delivery order. An issue without a milestone is not scheduled
  yet, but it can still be taken.
- **Questions.** Ask in a comment on the issue (the `question` label is for standalone questions).

## Rules that surprise newcomers

- **AI agents** follow the same rules as people. Because a person reviews and owns the change,
  do not add a `Co-authored-by` trailer (`AGENTS.md` §7).
- **Provenance.** Knowing how other detailing programs behave is fine, for example to choose
  which common profiles to include first. Copying is not: no catalogues, tables, icons, text or
  screenshots from Tekla or any other commercial product ever enter the repository. Profile data
  is entered by hand from public standards or from manufacturer data whose licence allows it,
  and recorded in `ATTRIBUTION.md`. Prefer the familiar, widely used profiles over a whole
  table.
- **Fork and mirror maintenance** is not part of sending a change; see
  [`docs/development.md`](docs/development.md#fork-and-mirror-maintenance).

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
