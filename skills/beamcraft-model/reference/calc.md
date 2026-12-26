# Derive, record and check a dimension with the BeamCraft CLI

"I cannot read it" is not a result. A dimension the source does not show is derived by a pinned
rule of `calc`, recorded as a requirement, and checked: `record-create` proves the value before
it stores it, `check-model` judges the model against it, and `check-calculations` recomputes it.
Wrap only the `beamcraft` binary. Every reply below was captured on 2026-12-26 from real runs
of two stores: in the first, the bolt rows of a plate give its length and the length is
recorded; the second holds a plate cut to another length, which the same record catches. The
blocks are trimmed to the keys the text names; every value is as captured.

## 1. Compute with `calc`

```sh
beamcraft calc --store STORE --rule plate-outline --input edge_along=55 --input edge_across=30 \
  --input pitch=70 --input count=8 --input rows=2 --input gauge=340
```

Captured (exit 0; `inputs`, which echo each input as given, are left out):

```json
{
  "basis": {"kind":"geometry","statement":"a rectangular bolt pattern: the edge distances bound each row"},
  "outcome": "calculated",
  "results": [
    {"formula":"2 edge_along + pitch (count - 1)","name":"length_mm","unit":"mm","value":600},
    {"formula":"2 edge_across + gauge (rows - 1)","name":"width_mm","unit":"mm","value":400}
  ],
  "rule": "plate-outline"
}
```

Quote the `basis` and the `results`: each result carries its `value`, its `unit` and the
`formula` or the clause it rests on. `beamcraft calc` with no `--rule` lists the pinned rules
with their inputs. An input name is the one the rule names, underscore included.

A rule that is not pinned, or a value the standard leaves to the design calculation, is refused
with what is missing named:

```sh
beamcraft calc --store STORE --rule sp16-2017-fillet-weld --input t=10 --input T=50 --input joint=double
```

Captured (exit 2):

```json
{"code":"DEPENDENCY_UNAVAILABLE","diagnostics":[{"missing_inputs":["the design calculation of the fillet weld (SP 16.13330.2017, 14.1.7 b and Table 38)"],"rule":"sp16-2017-fillet-weld"}],"message":"Table 38 gives no least leg for T = 50 mm and t = 10 mm: the clause leaves it to the design calculation","observed_context":null,"outcome":"rejected"}
```

Report that as a missing basis, here the design calculation, never as permission to assume.

## 2. Record the value with `record-create`

The value belongs to a model. Follow `model.md` for `define-material`; `create-plate` lays the
width of a plate along X and its length along Y:

```sh
beamcraft create-plate --store STORE --name plate --width 400 --length 600 --thickness 12 \
  --material-digest DIGEST
```

Captured (exit 0; trimmed):

```json
{
  "outcome": "plate_created",
  "plate": {"dimensions_mm":{"length":600,"thickness":12,"width":400},"element_id":"01a2b0fa-50b9-70fb-bb82-9cdd0d9053ce"},
  "revision": {"revision_id":"01a2b0fa-50ba-71a2-be3d-2b7fbdac7e70","sequence":"5"}
}
```

Then the record: the rule and the inputs of the `calc` call, the result and the value it gave,
the world axis the size is measured along, a tolerance and what the inputs were read from.

```sh
beamcraft record-create --store STORE --name plate_length --kind derived_requirement \
  --target 01a2b0fa-50b9-70fb-bb82-9cdd0d9053ce --axis y --rule plate-outline \
  --input edge_along=55 --input edge_across=30 --input pitch=70 --input count=8 \
  --input rows=2 --input gauge=340 --result length_mm --required-mm 600 --tolerance-mm 1 \
  --read-from drawing_sheet_5
```

Captured (exit 0; trimmed):

```json
{
  "element_id": "01a2b0fa-510f-764b-bd5d-13bdb17b635d",
  "outcome": "record_created",
  "records": [
    {"axis":"y","id":"01a2b0fa-510f-764b-bd5d-13bdb17b635d","inputs":["edge_along=55","edge_across=30","pitch=70","count=8","rows=2","gauge=340"],"kind":"derived_requirement","measure":"extent","name":"plate_length","read_from":"drawing_sheet_5","required_mm":600,"required_point_mm":null,"result":"length_mm","rule":"plate-outline","target":"01a2b0fa-50b9-70fb-bb82-9cdd0d9053ce","tolerance_mm":1}
  ],
  "revision": {"revision_id":"01a2b0fa-510f-7647-8b34-a15cd6cbcb73","sequence":"6"}
}
```

The write reply also carries `checks`, the model check of the revision it produced: `status`
`green`, `findings_total` 0. `record-list --store STORE` answers `outcome` `records` with the
same record. A point result is recorded with `--measure axis-start`, `axis-end`, `top` or
`underside` and `--required-mm X,Y,Z` instead of `--axis` (`beamcraft record --help`).

The calculator re-derives the value before anything is stored: one that is not the rule's own
is refused with both values named. A tolerance at or below 0.25 mm is refused too, because no
measurement of the check is finer. The same command with `--tolerance-mm 0.25` (exit 2):

```json
{"code":"INVALID_ARGUMENT","diagnostics":[],"message":"a derived requirement takes a tolerance above 0.25 mm, half the contact tolerance: no measurement of the model check is finer, so a body that meets the value exactly could never pass","observed_context":null,"outcome":"rejected"}
```

## 3. Check with `check-model` and `check-calculations`

```sh
beamcraft check-model --store STORE
beamcraft check-calculations --store STORE
```

`check-model` judges the model against its records and its clashes. Captured (exit 0; of the
ten rules of `counts` one is shown, and `coverage` carries more keys):

```json
{
  "contact_tolerance_mm": 0.5,
  "counts": {"DERIVED_MISMATCH":{"fail":0,"unknown":0}},
  "coverage": {"checked":1,"not_applicable":1,"unknown":0},
  "findings": [],
  "findings_total": 0,
  "outcome": "model_checked",
  "status": "green"
}
```

`check-calculations` recomputes every recorded value by its recorded rule, judges it on the
body and runs no clash rule. Captured (exit 0; trimmed):

```json
{
  "counts": {"DERIVED_MISMATCH":{"fail":0,"unknown":0},"DERIVED_VALUE_STALE":{"fail":0,"unknown":0}},
  "coverage": {"recomputed":1,"records":[{"bucket":"recomputed","id":"01a2b0fa-510f-764b-bd5d-13bdb17b635d","reason":null,"target":"01a2b0fa-50b9-70fb-bb82-9cdd0d9053ce"}],"stale":0,"unjudged":0},
  "findings_total": 0,
  "outcome": "calculations_checked",
  "scope": {"element":null,"mode":"model","records":1},
  "status": "green"
}
```

## The same record catches a wrong plate

The same steps on a second store, whose plate is cut 650 long where its bolts need 600: the
record names that plate and the same 600. `check-model`, captured (exit 2; of the ten rules of
`counts` one is shown):

```json
{
  "counts": {"DERIVED_MISMATCH":{"fail":1,"unknown":0}},
  "findings": [
    {"basis":"recorded derived requirement 01a2b0fa-52bc-751c-bf31-3447110db5e1 (contract 15.5): calc rule plate-outline, result length_mm, from edge_along=55; edge_across=30; pitch=70; count=8; rows=2; gauge=340; read from: drawing_sheet_5; measured as the y extent of the final evaluated body","bounds":[{"bound_mm":600,"name":"required","source":"derived","tolerance_mm":1},{"bound_mm":650,"name":"extent","source":"measured","tolerance_mm":0.25}],"effective_tolerance_mm":0.25,"elements":[{"id":"01a2b0fa-5278-77c0-81b6-affc0149aeab","name":"plate"}],"fix":null,"measured_mm":650,"mesh_bound_mm":0,"message":"the y extent of the final evaluated body is 650 mm, outside the 600 mm the recorded rule plate-outline derives for length_mm with the tolerance 1 mm","missing_inputs":[],"required_mm":600,"rule":"DERIVED_MISMATCH","status":"fail","tolerance_mm":1}
  ],
  "findings_total": 1,
  "outcome": "model_checked",
  "status": "red"
}
```

The finding carries the rule, the inputs, where they were read from and both values, and no
`fix`: whether the geometry or the inputs are wrong is not the check's to decide.
`check-calculations` on the same store, captured (exit 2; trimmed):

```json
{
  "counts": {"DERIVED_MISMATCH":{"fail":1,"unknown":0},"DERIVED_VALUE_STALE":{"fail":0,"unknown":0}},
  "coverage": {"recomputed":1,"records":[{"bucket":"recomputed","id":"01a2b0fa-52bc-751c-bf31-3447110db5e1","reason":null,"target":"01a2b0fa-5278-77c0-81b6-affc0149aeab"}],"stale":0,"unjudged":0},
  "findings_total": 1,
  "outcome": "calculations_checked",
  "scope": {"element":null,"mode":"model","records":1},
  "status": "red"
}
```

The stored value is still the rule's own, so the record is `recomputed`; the audit reports the
same mismatch and no stale record. Exit 2 with `outcome` `model_checked` or
`calculations_checked` is a completed red check, not a refusal.

## Apply it to the request

1. Compute every dimension the source does not show with `calc`; quote `basis` and `results`.
2. Record each value the model must meet with `record-create --kind derived_requirement`, with
   a tolerance above 0.25 mm.
3. Run `check-model` and `check-calculations`; quote `status`, `counts` and `findings`.
4. Report a red or unknown reply with its findings. The record is the requirement: correct the
   model, or derive again when an input was read wrong; never edit a record to turn a check
   green.
