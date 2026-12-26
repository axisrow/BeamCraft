# Issue 851: what a write costs against a large store

Date: 2026-12-19. Status: **partly implemented.** The composition reuse measured below changed
performance only; the ceilings lifted later changed more (the compact write reply and the paged
`used_by` of `definitions` changed the replies, the delta journal intents changed the ledger,
all of issue 865), and the ceiling table says which. Built and measured in the fork on
`feat/authoring-write-cost` over `master` `ab980bbe`. Remainder of
[issue 851](https://github.com/axisrow/BeamCraft/issues/851) of the fork: how many times a write
composes the stage, and what else stands between a large store and the target of the issue.
What one composition costs against a per-element derived stack is
[issue 853](https://github.com/axisrow/BeamCraft/issues/853), whose fold is in that `master`.

## Problem

Every editing command composes the whole stage more than once. A `create-member` that runs in
its own process composed it nine times on `master 9fc350bb` (temporary timers, not committed):

| Step of `create-member` | Compositions |
|---|---:|
| read the head, to resolve the pinned definitions and the used identities | 1 |
| `Author::open` the same bytes | 1 |
| `prepare`: compose the candidate | 1 |
| commit verifier: compose the committed bytes | 1 |
| `checks` summary of the reply: records, welds and an inspection of the same head | 5 |
| **Total** | **9** |

A write inside a batch session composes three times (the summary is not evaluated for a
draft), a write outside one nine. They resolve to at most two different stages: the head and
the candidate.

With one sublayer per element a composition was quadratic besides, and that dominated: at 97
existing elements one composition took 0.78 s of a 3.6 s `create_member`, and everything else
in the command (decode, the kernel's re-evaluation of every element, validation, the edit and
the commit) 0.4 s.

## Decision

**Reuse the previous composition (kept).** The layer engine keeps the last composition of the
process. An open whose verified bytes, layers, owned layers, root, backend pin and budgets
equal those of that composition gets its snapshot back, under the identity of the request that
asks; every other open composes as before and replaces it. A composition is a function of
exactly those inputs, so the reused snapshot is the one the open would have built.

* The key is a SHA-256 over what the composition depends on, not the manifest digest of the
  request: the manifest commits to the revision identity as well, and the head of a batch is
  opened under a new draft pin after every drafted command.
* The layers enter the key by name, not in the order of the request. A stage is composed from
  them by name; the candidate of an edit carries its new element file at the end of the list,
  and the verifier of the commit reads the committed revision, whose manifest lists the layers
  in their order. The first version of the key hashed the list as given, and the verifier
  composed again: three compositions per write, not two.
* Only the last composition is kept: one stage, whatever the number of readers in the process.
* Every budget is part of the key: the budgets refuse, and the open hands them back (a reused
  snapshot answered a request for pages of 3 with the page size of 64 until the page size
  joined the key; the review of the PR found it).
* The snapshot is kept by an `Arc` and cloned for a reused open, so the process holds one
  snapshot more than before while the next one is built.

**Considered and not taken: the element files behind reference arcs.** A second mechanism for
the composition cost of issue 853 was built on a local branch before the work was split
(`feat/authoring-write-cost-fold`, not pushed): the stack layer without the element files, one
group layer sublayering each 32 of them, and an arc layer that references an element's group
from its element root, with the same fallback to the flat stack and a unit test that compares
every prim. It is equivalent and linear to about 10,000 elements. Beyond that the composer
rebuilt its layer graph once per new layer stack, and one stack per group added up: one
composition of a synthetic store, `openusd` optimized, 1.5 s at 6,400 elements, 5.1 s at
12,800 and 24 s at 25,600. The fold of issue 853 merges the files into the stack layer and has
no such ceiling.

## Trust: what still runs on every open

* Every layer's bytes are hashed and compared with the digest the request names, on a reused
  open as on a composed one. Bytes that do not match are refused, never reused.
* The structural rules (`u02-structural-v1`), the schema pins, the read-only rule for foreign
  sources and the U03 index check run on the snapshot of every open, reused or composed.
* The kernel's re-evaluation of every element in the commit verifier is unchanged; it reads
  the snapshot.
* The verifier's snapshot is the composition of the bytes the candidate was composed from. A
  second composition of the same bytes could differ only if the composer were not a function
  of its inputs.

## Results

`master ab980bbe` (with the fold) against the branch, then `master 9fc350bb` (before the fold
and the reuse) against the branch. Machine: an M5 with 24 GiB shared with other sessions. Every
row is the median of alternating runs of the two binaries on fresh copies after one warm-up
each: 5 runs for the write itself, 3 where the default reply takes tens of seconds and 1 where
it takes minutes. In every run the reply bytes and the manifest of the resulting head were the
same for both binaries (the batch builds differ in one manifest line, the base, because the
definition commands take no operation id and get a time-based one).

**The write itself**: `create-member`, one process, `BEAMCRAFT_CHECKS_SUMMARY=off`, `dist`.

| Existing elements | `master` | + reuse | Ratio |
|---:|---:|---:|---:|
| 0 | 0.103 s | 0.101 s | 1.02 |
| 11 | 0.140 s | 0.123 s | 1.14 |
| 31 | 0.197 s | 0.166 s | 1.19 |
| 61 | 0.334 s | 0.292 s | 1.14 |
| 97 | 0.454 s | 0.355 s | 1.28 |
| 1,000 | 3.14 s | 2.24 s | 1.40 |
| 2,000 | 5.27 s | 3.51 s | 1.50 |
| 3,000 | 7.12 s | 4.96 s | 1.44 |
| 3,400 | 8.90 s | 6.62 s | 1.35 |

**The default reply** (the same command with its `checks` summary), `dist`.

| Existing elements | `master` | + reuse | Ratio |
|---:|---:|---:|---:|
| 97 | 0.87 s | 0.51 s | 1.70 |
| 298 | 3.19 s | 2.24 s | 1.43 |
| 598 | 10.6 s | 8.86 s | 1.19 |
| 1,000 | 27.6 s | 26.0 s | 1.06 |
| 2,000 | 65.4 s | 62.2 s | 1.05 |
| 3,000 | 222 s | 220 s | 1.01 |
| 3,400 | 281 s | 269 s | 1.04 |

**A batch session**: 300 drafted `create-member` commands from an empty store, then
`batch-commit`, checks summary off, `dist`.

| | `master` | + reuse |
|---|---:|---:|
| Command 1 | 0.008 s | 0.008 s |
| Command 100 | 0.210 s | 0.089 s |
| Command 200 | 0.360 s | 0.180 s |
| Command 300 | 0.549 s | 0.262 s |
| The 300 commands | 83.0 s | 42.4 s |
| `batch-commit` | 2.0 s | 1.7 s |

**The hall replica** (657 members in 23 revisions), one `create-member`, `dist`: checks summary
off 1.88 s against 1.36 s; default reply 12.3 s against 10.8 s.

**The read commands of the acceptance**, `dist`: `open-revision` and `inspect-elements` do not
change (one composition, nothing to reuse), `check-model` opens the stage three times and gains
what the two saved compositions cost.

| Command | 97 | 298 | 598 | 1,000 | 3,000 |
|---|---:|---:|---:|---:|---:|
| `open-revision` | 0.016 s | 0.040 s | 0.071 s | | 0.47 s |
| `inspect-elements` | 0.096 s | 0.246 s | 0.475 s | 0.86 s | 2.98 s |
| `check-model` | | | 10.0 s → 8.45 s | 27.8 s → 25.3 s | |

`inspect-elements` exits 2 from about 300 elements on because the whole-model reply does not
fit the output budget; its time is still the whole inspection.

**`master 9fc350bb` against the branch**, `dist`: the issue as filed.

| Existing elements | Write itself | Default reply |
|---:|---|---|
| 97 | 0.67 s → 0.39 s | 1.22 s → 0.41 s |
| 298 | 4.19 s → 1.48 s | 6.55 s → 1.76 s |
| 598 | 11.4 s → 1.65 s | 25.5 s → 8.17 s |
| 1,000 | 27.2 s → 1.82 s | |

The hall replica, default reply: 31.2 s → 10.8 s. Rebuilt end to end by the script of
2026-12-17 with the branch (`dist`: 657 members in 23 revisions, `open-revision`,
`check-model` on every page, green, and the summary): 66 s, against about 35 minutes then.

**The `release` profile**: it keeps `openusd` at optimization level 0 on purpose
(`docs/development.md`; `dist` is the profile for performance measurements), so a composition
costs more there and the write itself gains more.

| Existing elements | Write itself | Default reply |
|---:|---|---|
| 97 | 1.46 s → 0.93 s | 2.95 s → 1.05 s |
| 298 | 4.23 s → 2.79 s | 10.7 s → 5.02 s |
| 598 | 7.68 s → 4.85 s | 22.0 s → 12.7 s |
| 1,000 | 11.45 s → 6.96 s | |
| 2,000 | 20.7 s → 12.1 s | |
| 3,000 | 31.4 s → 18.2 s | |
| 3,400 | 45.4 s → 24.6 s | |

Peak memory of one `create-member` with the default reply (`release`): 43 MiB against 44 MiB
at 97 elements, 223 MiB against 234 MiB at 1,000.

## What is left

**The write is linear in the store, not bounded by what it changes.** One `create-member` in
its own process costs about 1.9 ms per existing element over the fold and the reuse (`dist`,
6.6 s at 3,400 elements), against 2.6 ms over the fold alone. Where the 2.2 s at 1,000 elements
go (temporary timers): two compositions of 0.42 s each (the head and the candidate), the blob
digests of the base 0.33 s, the schema pins 0.20 s, the edit 0.13 s, the commit about 0.4 s,
and the rest validation and decode. The first and the last `create-member` of a store built by
script are 0.10 s and 6.6 s: the acceptance line of the issue, the last within a small factor
of the first up to 26,000 elements, is not met. It needs a composition of the touched layers
and an authored layer that an edit does not re-serialize whole (the U10/U15 follow-up).

**The `checks` summary of the reply is the largest part of a one-process write** beyond a few
hundred elements: 23.8 s of the 26 s at 1,000 elements are the rules of `check-model`, which
grow faster than the store. From about 3,300 elements the summary no longer fits the reply
budget and is reported as `unavailable`, after it was computed. `BEAMCRAFT_CHECKS_SUMMARY=off`
skips it.

**Four ceilings that no speed change lifts.** They stopped the 5,000-element store of the
acceptance three times:

| Ceiling | Where it bites | What happens |
|---|---|---|
| The journal (`ledger/outcomes.log`) is capped at 16 MiB, and the intent of every write lists the digest of every layer of the new revision: 65 bytes per element | about 700 writes of one element each; 3,172 elements when growing by arrays | `LIMIT_EXCEEDED`, "revision store rejected the operation", until `compact-history --keep-head --ledger-tail N`. Lifted by the delta intents of issue 865 (2026-12-24): an intent lists only the layer and evidence digests its accepted base does not already reference, 916 bytes per one-element write and about 4 KB per array of 50 at any store size, so the cap counts commits again (about 18,000 of one element) |
| A reply is capped at 1 MiB of text and 65,536 tokens, and the reply of a write carries the revision with every layer: about 165 bytes and 19 tokens per element | `array-linear` of 50 copies near 2,550 elements, of 10 near 3,250, of 1 near 3,400; `create-member` near 3,410; `definitions` near 3,400 through the same layer list, and near 26,760 plates of one material through one `used_by` entry | `LIMIT_EXCEEDED`, "the reply exceeds the output budget". Lifted for writes by the compact revision of issue 865 (2026-12-23): a write reply names `layer_count` and the full list is the `open-revision` answer; `definitions` near 3,400 was the same layer list and answers since. The `used_by` entry of `definitions` answers to `--used-by-offset` and `--used-by-limit` (issue 865, 2026-12-25): a material that more than about 26,760 plates pin is refused unpaged with the way out named; the 4,096-entry footprint cap of `array-linear` stays |
| The `checks` summary: the rules of `check-model` | 25 s at 1,000 elements, 269 s at 3,400 | nothing refuses; the command waits |
| The layer budgets: `authored.usda` is about 1.4 KB per element against 32 MiB, the whole stage against 64 MiB | about 22,000 and 16,000 elements | `LIMIT_EXCEEDED` |

The second one was a defect before it was a ceiling: at 3,410 elements a `create-member` was
committed (`inspect-revision-outcome` answers `outcome_committed`) and then reported
`{"outcome":"rejected","code":"LIMIT_EXCEEDED"}` with exit 2, so the client was told that a
write which landed was rejected. It is fixed twice over: a write that landed answers
`committed` with exit 0 and its `op_id`, `revision_id` and `sequence` when its reply does not
fit the budget (since #877; the message names `inspect-revision-outcome --op-id`), and since
the compact revision the layer list no longer carries a write there. `compact-history` also
exits with 3 while a session has the store open.

## Reproduction

Fixtures are synthetic stores made with the public CLI and not committed: a rectangular
100 × 200 profile, a 7850 kg/m³ material, straight members of 3,000 mm on a 4,000 mm grid.

| Store | Elements | How it was made |
|---|---:|---|
| S1000 | 1,000 | 97 `create-member`, then arrays of 50 copies of one member; its history is complete, so every smaller size is a cut of it |
| S2000, S3000, S3400 | 2,000, 3,000, 3,408 | grown from S1000 by arrays, then by single members once the reply budget refused arrays; the history was compacted when the ledger reached its cap |
| hall | 657 members in 23 revisions | the script of the hall replica of 2026-12-17 |

A cut copies the store without the revision records after a sequence. Every row is the median
of alternating runs of the two binaries on fresh copies, after one warm-up each; in every run
the reply bytes and the manifest of the resulting head had to agree between the binaries.
"Checks summary off" is `BEAMCRAFT_CHECKS_SUMMARY=off`. Machine: an M5 with 24 GiB shared
with other sessions; `dist` is the profile of the tables, `release` the one a local build and
the issue use.

```sh
cargo build --locked --profile dist -p beamcraft-cli
/usr/bin/time -l target/dist/beamcraft create-member --store "$s" --start 0,0,0 \
  --end 3000,0,0 --profile-digest "$profile" --material-digest "$material" \
  --new-id "$element" --op-id "$operation" --revision-id "$revision" --actor-id "$actor"
```
