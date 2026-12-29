# W02: review notes and missing-input blockers

A review note and a missing-input blocker are records of the existing `record` kind in the
authored layer (`RecordPayload::Review`), and every decision on them is one more record. The
status is therefore read from the saved project, survives reopening and takes part in the
ordinary revision pipeline: atomic commit, read-back verification, undo. Nothing of this is a
`review.usda` layer, a session file or an external report. BCF exchange is out of scope.

PR #937 delivered the mechanism with the CLI and the inspector. The follow-up on its head
added what the fork issue asks for beyond it: blockers linked to elements, the listing of
what is blocked and what can proceed, the reason of an unresolved target, and the evidence
that a blocker is not a model check.

## Threads

| Record type | Stores |
|-------------|--------|
| `review_note` | the target element, the head revision at placement, the pin of the target's body (mesh digest, placement, orientation), the world point, the camera as a copied saved view (W01) |
| `missing_input` | the stage key (may be empty), the missing document or parameter, its source, the reason, the elements it affects |
| `review_status` | the thread, the event the decision was appended to, the new status, the evidence of a resolution |

A thread starts open. The engine resolves all records of one revision into threads: history
follows the predecessor, never the UUID; a fork, an orphan decision, a repeated status, a
`resolved` on a note or an `approved` on a blocker is refused at creation, and a stored one
refuses the whole listing. Review records cannot be deleted: a wrong note is rejected, and
history stays.

## What is answered

- **Target of a note.** `resolved`; or `unresolved` with the reason `changed` (the element
  exists, but its body or placement is no longer the pinned one) or `deleted`. The note keeps
  its pin and is never re-bound.
- **Blocked scopes.** While a blocker is open it blocks its stage and its elements. The ids
  are stored verbatim: a stage has no element yet, and an element may stop existing.
- **Proceedable.** Everything the blocked stages and elements do not name. `record-list`
  reports the blocked stages and elements under `blocking`; `--scope STAGE` answers for one
  stage, `--elements UUID,...` splits the given elements into `blocked` and `proceedable`.
  Blocking is advisory: it locks no edit.

## Storage

The prim is an ordinary `record` prim; `bim:record:reviewV1` is one `string[]` of positional
fields. A blocker stores its elements after its four fields, so a blocker stored without them
still reads. The request fingerprint covers the same fields.

## Model checks

A review record is never an input of `check-model` and never a finding: an unknown input is a
statement about what is not known, and no value is substituted for it. A record is an element
of the model scope, as any recorded input is, so `check-model` counts it and lists it in its
coverage as not a part. `tests/review.rs` pins that status, rule counts and findings are the
same before and after blockers are opened.

## Window

Manage → Annotations carries three tabs: Markup, Review notes, Missing inputs. A note needs a
face hit; the point and the camera of the displayed revision are captured together. A blocker
names a stage, elements as comma-separated ids, or both. The tab lists the blocked stages and
elements, each once as the listing reports them, and each thread with its history; Approve,
Reject, Reopen and Resolve (with evidence) append through the same record pipeline as the CLI.

## Limits

- The CLI takes the camera of a note from a saved view (`--views-file`, `--view`); the
  inspector captures the camera the operator looks through.
- Elements of a blocker are typed as ids in the inspector; they are not picked in the view.
- `--scope` names element ids on a joint intent and a stage key on a blocker. Stage keys are
  exact and case-sensitive.
- A note carries no author or comment field of its own; the creator of the record and the
  revision that holds it are its provenance.
- A program built before a blocker could name elements refuses to list a store that holds
  such a blocker. As everywhere before the alpha, a store is not migrated across a change
  of its stored form.
