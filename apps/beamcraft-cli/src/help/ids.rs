// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Help owned by the identity-minting command family.

pub(super) const HELP: &str = concat!(
    "Identities: id-new [--count N] (mints 1 to 1000 canonical lowercase UUIDv7 identities ",
    "from the same system source the modelling adapters use, no store opened; every ",
    "`--*-id` option of every command takes exactly this form, so the identities feed ",
    "straight into --op-id, --new-id and their siblings; a driver that needs more asks ",
    "again). Option values may be written --key=value as well as --key VALUE.",
);
