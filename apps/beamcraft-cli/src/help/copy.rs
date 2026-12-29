// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Help owned by the copy command family.

pub(super) const HELP: &str = concat!(
    "Copy (P05): copy-element --store ROOT --id UUID[,UUID...] [--name TEXT] [--offset X,Y,Z] [--new-id ",
    "UUID[,UUID...]] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] [--project-id UUID] ",
    "[--workspace-id UUID] (new elements with the sources' authored inputs; copying multiple parts ",
    "together carries along every bolt or hole group whose connected parts are all included, while ",
    "copying a single part strips group-owned bolt holes from uncopied joints; ",
    "--copy-from X,Y,Z --copy-to X,Y,Z is the two-point form of the offset; --rotate-about X,Y,Z --rotate-axis X,Y,Z ",
    "--rotate-angle RAD or --mirror-point X,Y,Z --mirror-normal X,Y,Z turns or mirrors the copies instead)\n",
    "Transform (T03): transform-elements --store ROOT --id UUID[,UUID...] moves (--move-from, --move-to), ",
    "rotates (--rotate-about, --rotate-axis, --rotate-angle) or mirrors (--mirror-point, --mirror-normal) ",
    "the parts in one revision; a bolt or hole group whose parts are all named goes with them\n",
    "Instance (P11): copy-instance takes the same part options as copy-element. Shape, profile, ",
    "material and operations share the canonical source definition; edits affect the whole group. ",
    "Identity, placement, name, level and other relationships stay per instance. Deleting a ",
    "definition owner with linked instances is refused; delete its instances first.\n",
    "Arrays (T03): array-linear --store ROOT --id UUID[,UUID...] --direction X,Y,Z --distances \"2*5000 3000\" ",
    "[--name TEXT] and array-polar --store ROOT --id UUID --count N --point X,Y,Z --axis X,Y,Z --angle RAD ",
    "(independent copies of the source at the stepped placements, one per distance or --count of them, created in one revision so ",
    "one undo step takes every copy back; each copy mints fresh identities and operation records ",
    "and keeps the source's level; the source is only read; array-linear with several sources ",
    "arrays every one of them by the same step in one revision)\n",
);
