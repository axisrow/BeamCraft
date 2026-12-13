// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Help owned by the weld command family.

pub(super) const HELP: &str = concat!(
    "Weld (A06, a connection element; A15 adds an optional solid along a path): create-weld ",
    "--store ROOT --name TEXT --main PART_UUID --secondary PART_UUID --size MM --location ",
    "workshop|site --side arrow|other|both [--assemble auto|off] [--type fillet] ",
    "[--path X,Y,Z;X,Y,Z;...] [--all-around true|false] [--contour none|flush|concave|convex] ",
    "[--new-id UUID] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] ",
    "[--project-id UUID] [--workspace-id UUID] (authors the weld's properties and its one ",
    "bim:connects record towards two distinct plates, beams or columns, main part first; ",
    "no default for size, location or side; --path derives the fillet solid along the ",
    "polyline and stores the symbol data, --all-around and --contour need --path; a ",
    "workshop weld under --assemble auto, the default, also joins its two parts into one ",
    "assembly named after the main part in the same revision, or attaches the second part ",
    "to the main part's assembly, and refuses a part that is in another assembly, while ",
    "--assemble off never touches assemblies); welds ",
    "--store ROOT (verified head: welds, parts, properties, path length and volume; ",
    "[--offset N --limit N] pages it in stored order, each page carrying weld_count, ",
    "offset, page_size and next_offset, null on the last page). ",
    "delete-element refuses a welded part while the weld connects it and deletes a weld, ",
    "and deleting the weld keeps its assembly",
);
