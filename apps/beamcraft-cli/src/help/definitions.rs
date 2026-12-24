// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Help owned by the definitions command family.

pub(super) const HELP: &str = concat!(
    "Definitions (P02, immutable USD assets pinned by full digest; a material without ",
    "--density keeps an unknown density, so mass stays unknown): define-material --store ROOT ",
    "[--density KG_M3] [--op-id UUID] [--revision-id UUID] [--actor-id UUID] ",
    "[--project-id UUID] [--workspace-id UUID]; define-material --store ROOT (--library FILE | --environment FILE) ",
    "--designation GRADE [--name TEXT] [same ids] (#636: every value comes from one material ",
    "library entry — a single file, or the material libraries an environment lists — so the ",
    "definition never needs the file again; an unknown grade is refused); define-profile ",
    "--store ROOT --width MM --height MM [same ids] ",
    "(rectangle section); define-profile --store ROOT --family ",
    "i_shape|channel|angle|rhs|chs|lipped_c|plain_c|lipped_z|omega --h MM --b MM ... (A07.1: ",
    "one --<parameter> per family parameter: i_shape/channel h,b,tw,tf,r; angle/rhs/plain_c ",
    "h,b,t,r; chs d,t; lipped_c/lipped_z/omega h,b,c,t,r; r is the root, outer (rhs) or inner ",
    "bend radius, 0 is sharp) [--designation TEXT] [--standard TEXT] [--area-mm2 F] ",
    "[--mass-per-meter-kg F] [--surface-per-meter-m2 F] [same ids]; define-profile --store ",
    "ROOT --family custom --outer X,Y;X,Y;... [--cavity X,Y;...|X,Y;...] (outer ",
    "counter-clockwise, cavities clockwise, kept as authored); define-fastener --store ROOT ",
    "--fastener-library FILE --designation TEXT [--name TEXT] [same ids] (A14.1: every value ",
    "comes from one fastener library entry, so the definition never needs the file again; an ",
    "unknown designation is refused). A given --op-id is the operation's replay key (#854): ",
    "the same id under the same values replays instead of minting a fresh one, and a script ",
    "or batch retry keeps its fingerprint stable. definitions --store ROOT [--name TEXT] ",
    "[--offset N] [--limit N] [--used-by-offset N] [--used-by-limit N] ",
    "(verified head: digest, kind, units, values and the plates that pin it in used_by; ",
    "--offset and --limit page the definitions; --used-by-offset and --used-by-limit page the ",
    "plates of every listed definition instead, with used_by_count and used_by_next_offset, for ",
    "a definition that more plates pin than the output budget holds; environment_materials ",
    "lists the grades of the project's environment the model does not define yet). A definition ",
    "already in the head is not rewritten (definition_exists). A member or plate --material ",
    "GRADE of the project's environment is defined on first use, so a grade is selectable ",
    "without a separate define-material; create-plate --material-digest pins an existing ",
    "material.",
);
