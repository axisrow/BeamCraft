// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Help owned by the dimension calculator (issue 858).

pub(super) const HELP: &str = concat!(
    "Dimension calculator (#858, read-only): calc [--rule ID] [--input NAME=VALUE ...] [--store ROOT] [--profile NAME]. ",
    "A dimension the source does not show is calculated here, never assumed: each rule derives its results from stated inputs and names its basis, a geometric identity or the document, edition and clause of a public standard. ",
    "A value is a number, a point X,Y,Z (millimetres, Z up) or a token the rule names; a roll is in radians. With no --rule the reply lists the pinned rules with their bases and inputs. ",
    "A reply carries the rule, its basis, the inputs as read and each result with its value, unit and formula. ",
    "To make a length or a point of a reply a value the model must meet, record it: record-create --kind derived_requirement takes the same rule and inputs, the name of the result and the value calc gave (a size with --axis, a point with --measure), and re-derives it before check-model judges the model against it (the record family). ",
    "A rule that is not pinned is refused (NOT_FOUND) with the pinned ids named, never guessed; a missing input, or a value the standard leaves to the design calculation, is refused with missing_inputs named, never as unreadable. ",
    "--profile DESIGNATION with --store ROOT reads the height h and the width b of a catalogue entry from the libraries of the project's chain (its environment copy, the firm libraries and the neutral environment; a profile defined only in the model's head is not read) and names the library and the standard as the source of both. ",
    "The member rules take a section as its centred rectangle with a face at +h/2 and at -h/2 across the axis; for them --profile refuses an angle, a Z, an omega section or a custom outline and says why, while section-frame, which needs only the box, takes every shape. ",
    "Rules: points (length, run, rise, slope, angle, cos and sin between two points); ",
    "member-station (axis, top and underside of a sloped or rolled member at a station: the vertical offset from the axis is h / (2 cos a)); ",
    "member-intersection (where a line meets the top, underside or axis line of a member); ",
    "end-cut (the corners of a square or plumb end face; with corner=top or corner=underside the axis end is set back so that this corner lies in the vertical plane through p2, which keeps two chords at a ridge apart); ",
    "section-frame (the orientation and world extents of a section on a vertical, sloped or rolled axis, in the engine's member frame: for a vertical member the width b lies along X and the height h along Y); ",
    "plate-outline (length and width from bolt rows, pitch, gauge and edge distances); ",
    "sp16-2017-bolt-spacing, sp16-2017-hole-diameter, sp16-2017-fillet-weld and sp16-2017-truss-gap (SP 16.13330.2017: 14.2.2 with Table 40, Table 40 note 1 with 14.2.8, 14.1.7 with Table 38, and 15.2.3; their retrieval is recorded in docs/contracts/q03-model-checks-draft-v0.1.md). ",
    "Not pinned, so refused: every clause of the other standards and the stiffener thickness of SP 16 (its formula is not retrieved). ",
    "A point at a distance along a line is resolve-construction-point. docs/design/calc.md records what each rule was checked against."
);
