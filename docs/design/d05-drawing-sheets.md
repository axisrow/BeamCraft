# D05: drawing sheets

Scope: fork #229 (epic #224, roadmap M4). One sheet per document: chosen catalogue size,
frame, title block fields filled from authored attributes, several views side by side, and
the UI surface that moves and aligns them by hand. Baseline: verified fork `master`
`e7e7a436` (2026-10-31), which already carries D04's placed views.

## Sheet entities

The sheet data model lives in `beamcraft_model::sheet`, pure bounded intent: the fixed
A4–A0 portrait catalogue (moved here from the D08 print pipeline, whose `print::Sheet`
path re-exports it so both call sites keep one catalogue), a uniform frame inset
(`SheetFrame`, at least 1 mm and strictly inside the sheet) and two authored title block
fields (`TitleBlock`). Sizes outside the catalogue refuse — there is no nearest-size
substitution and no arbitrary millimetre paper. The drawing name and the primary view's
scale are derived from the document at render time and are deliberately not fields.

`DrawingSpec.sheet` is optional: absent keeps the loose unbounded paper of the earlier
contract, present, every export surface renders the same fixed sheet. The sheet holds no
UUID — it is furniture, not a document object — so admission gains no identity constraints,
only one more optional scope in the one-page budget (`MAX_INTENT_PAGE_ITEMS` stays 64 and
now binds documents whose sheet, views and drawn objects together exceed it). `Drawing::
with_sheet` / `without_sheet` are whole-document intent operations, exactly like
`with_views`.

## MVP drawing font setting

The [owner decision of 2026-12-12](../plan/decisions.md#2026-12-12) approves a font setting for
drawing text in [#954](https://github.com/Apibim-com/BeamCraft/issues/954). The MVP offers
Liberation Sans and Arial. Additional font families can be added after the MVP.

- Default to unmodified [Liberation Sans 2.1.5](https://github.com/liberationfonts/liberation-fonts/releases/tag/2.1.5),
  bundled with its OFL-1.1 licence, copyright notices and attribution. Render its Latin and
  Cyrillic text as vector outlines.
- Offer Arial from a licensed local installation. Omit the Arial font files from installers,
  project files, fixtures and exports. Verify that each output format uses the local font
  within the terms of its licence. See the [Microsoft font redistribution FAQ](https://learn.microsoft.com/en-us/typography/fonts/font-faq).
- Persist the selected family and exact font version in the drawing. Export requires that
  version and reports a missing or mismatched font so the user can choose a replacement.
  The engine, CLI and drawing settings expose the same selection. Exercise both the selection
  and missing-font behavior in end-to-end tests.
- Cap the rendered SVG at 50 MiB (52,428,800 bytes) per file for both sheet and loose-paper
  exports. Enforce the SVG file limit separately from the PDF file limit.

This fork shipped the setting in #842, and the renderer as built is described below. It
departs from the third bullet: the family is the drawing setting (`drawing_font`) or an
export option of the CLI, not a field of the drawing, so a drawing stores neither family nor
font version and an export cannot check the version against the drawing.

## Whole-sheet output

`drawing::sheet::export_svg` renders one exact published version as vector SVG bound to its
version id: frame, title block, every resolved placed view in document order and the
primary view's dimension groups. Geometry draws as strokes; text draws as filled glyph
paths derived from the chosen drawing font — the drawing font setting's two MVP choices
(upstream issue 954, the verdict recorded in its upstream PR 956) are the bundled
Liberation Sans (OFL-1.1, pinned release 2.1.5, provenance in `ATTRIBUTION.md`) by
default, or Arial from the licensed local installation's standard font directories,
which is never bundled and refuses typed when it is absent, unreadable or cannot draw
the whole admitted set. ASCII and Russian lowercase fold onto their capitals, so
admissible title text keeps every mark, and no font file, image or `<text>` element is
embedded in the output: the font leaves the engine only as resolved polygons. The
admitted set is a bounded policy — ASCII capitals, digits, space, the drawing
punctuation `,:;-/()+ =#&_% .`, the 33-letter Russian alphabet (А–Я plus Ё) and №;
everything else refuses at admission with the same typed errors as before, older
revisions still open at decode, and their drawn exports refuse honestly until
retitled. The same sheet reproduces byte-identical output across runs and processes per
chosen font — the render is a pure function of the published version bytes and the
chosen font's bytes, with no hinting or rasterizer — so the default stays identical on
every machine while a chosen Arial follows the installed file's bytes. Anything
unresolved, beyond the frame, or over the byte cap refuses instead of being rescaled or
clipped; the SVG cap is the decided 50 MiB per file (upstream issue 954), replacing the
256 KiB that filled glyph paths needed over the old monoline strokes, while the PDF
surfaces keep their own 256 KiB cap, enforced separately from the SVG one. Advances
follow the font's own proportional metrics: a wide capital takes roughly
4.2–4.8 mm of text width against the retired atlas's fixed 3.0 mm per glyph, so a long
title-block value can now refuse with `drawing content does not fit the sheet frame` where
the atlas let it through. Content may not cover the
title block either: every view, annotation, dimension and drawn-object stroke is clipped
against the block rectangle, and one that crosses its interior refuses `LIMIT_EXCEEDED`
(`drawing content overlaps the title block`) on both surfaces, since a stroke can cross the
block with both ends outside it; touching the block's border is allowed (issue 546). A document without a sheet
keeps the D03 loose-paper export, and the pdf print defaults its sheet to the document's
sheet size.

A detail's callout name beside its circle on the parent view clears every stroke already on
the sheet, the other callouts included: it steps one text line up, then down, until no body
edge, title or dimension crosses it, so a line never strikes through the name (the recheck of
visual audit item 8). An edit of the drawn objects authors every new or changed text, so a
text outside the admitted set refuses at `edit-drafting` instead of publishing a version
whose drawn export refuses; an unchanged standing object keeps the decode-time rule.

## Wire format and CLI

The canonical intent gains one optional `Scope "Sheet"` (size token, frame inset, project,
author); the schema descriptor gains the sheet entries in place, without a version bump. The
CLI mirrors `edit-views` with `edit-sheet`
(set/replace, or `--sheet-remove true`), `create-drawing`/`refresh-drawing` accept the
sheet options, and `inspect-drawing` reports `name`, `view` and `sheet` beside the placed
views. `export-drawing` renders a sheet document through the whole-sheet export.

## UI sheet editor

`apps/beamcraft-ui/src/sheet.rs` is the hand-placement surface: it reads the document
through the same `inspect-drawing` command a user runs, shows paper, frame, title block and
one marker per view, and applies moved origins through the same `edit-views` command with
fresh identities from the shared `IdSource`. Dropping a marker within the 0.5 mm tolerance
of another view's axis snaps it onto that axis. The UI computes no engineering geometry;
the reproducible output is the engine's. Visual acceptance stays with the owner's eyes.
