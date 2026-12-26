# Hosted Linux run for axisrow/BeamCraft

`.github/workflows/recorded-gate.yml` runs the same recorded gate on a GitHub-hosted
`ubuntu-latest` runner, for a branch whose owner cannot run it on the Mac. Nothing in the gate
changes: `check --scope full` with its fixed budgets, then `publish`, and only after the gate
passes. A pull request that changes the workflow gates its own head the same way; no other
pull request runs it.

```sh
gh workflow run recorded-gate.yml --repo axisrow/BeamCraft --ref master -f pr_number=NUMBER
# Only after the receipt is in the pull request description:
gh run list --repo axisrow/BeamCraft --workflow ci.yml --branch BRANCH --event pull_request
gh run rerun --repo axisrow/BeamCraft RUN_ID --failed
```

`BRANCH` is the gated pull request's own branch. The commands name the fork because `gh` does
not: in a checkout with more than one remote and no default set, it picks the repository itself,
and on 2026-12-26 the dispatch without `--repo` went to `Apibim-com/BeamCraft`, where the workflow
does not exist. The gated head must already contain the tip of `master`, because the gate refuses
a head that does not include its base; merge `master` first. The receipt lands in the PR
description as the `beamcraft-test-gate:v1` block. Publication edits that description, so a later
edit of the description removes the receipt unless the block is carried over verbatim.

The `CI` run that the push starts for the PR fails by design at `validate local test report`:
that job polls the live description for a receipt for two minutes and no longer, while a cold
gate takes longer. Publication starts no new run, so rerun the failed jobs of that run. `RUN_ID`
is its id, the newest in the list, and its head is the gated head. The rerun is a second attempt:
it replays the payload stored at the trigger, so it skips the snapshot and reads only the live
description, inside the same two-minute window. It is the rerun that puts green checks on the PR.

Dispatching `ci.yml` with `--ref BRANCH -f pr_number=NUMBER` is no substitute. That run reads the
published receipt and can pass, but GitHub does not attach it to the PR: its checks never reach
the PR's check card. The card keeps what the push run left, `validate local test report` and
`CI verdict` failed and the jobs that need the plan skipped, and the PR stays red or UNSTABLE
until its own run is rerun.

Measured cold, without a cache, on 2026-12-24: the whole gate took 13 and a half minutes, and
its tests stage 410 of the 600-second budget.

The workflow grants its job `contents: read` and `pull-requests: write`. Only the publication
step needs the write scope; it uses the default `GITHUB_TOKEN` through `GH_TOKEN`. The checkout
keeps no git credentials, because the job runs the pull request's own code: the base fetch and
the gate are anonymous on a public repository.
