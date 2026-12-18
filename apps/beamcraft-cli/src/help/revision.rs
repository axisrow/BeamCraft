// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Help owned by the revision command family.

pub(super) const CONTROL: &str = concat!(
    "Control: [--timeout-ms 1..120000] [--cancel-after-ms 0..120000]. The blob and revision ",
    "commands (default 30000) and batch-commit run their whole operation under the timeout. ",
    "Every other command whose usage lists the two options runs each of its layer-engine ",
    "operations under the timeout (default 60000): a large model or a slow machine needs a ",
    "larger one, a command the deadline cancelled names it in its reply, and a command that ",
    "runs no such operation is not bounded by it. --cancel-after-ms stops the operations after ",
    "the delay.",
);

pub(super) const HELP: &str = concat!(
    "Revision: commit-revision --store ROOT --project-id UUID --workspace-id UUID ",
    "--revision-id UUID --op-id UUID --generation U64 --base none|REVISION_UUID --schema ",
    "SHA256 --root-layer NAME --layers ROLE:NAME:SHA256,... (ROLE authored|derived|external; ",
    "blobs must be stored first); open-revision --store ROOT (verifies the manifest and every ",
    "blob and reports schema: the store's layer-schema pins, this build's digest and ",
    "compatible; a project store pinned to another layer mapping is UNSUPPORTED_VERSION with ",
    "both digests as its diagnostic, never revision_verified: pre-alpha stores are not ",
    "migrated)",
);

pub(super) const RECOVERY: &str = concat!(
    "Recovery: recover-revision --store ROOT --min-age-secs U64 (0 asserts that no commit is ",
    "running; closes unresolved intents from the root, removes abandoned temporary files, ",
    "reports unreferenced blobs, deletes no blob); inspect-revision-outcome --store ROOT ",
    "--op-id UUID (host-ledger QueryOutcome: committed | aborted | not recorded | ",
    "OUTCOME_UNKNOWN)",
);
