// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `id-new`: mints canonical lowercase UUIDv7 identities (`#854`). Every command input that
//! takes an identity (`--op-id`, `--new-id`, `--revision-id`, ...) is refused unless it is a
//! full canonical UUIDv7, and before this command the only way to mint one was a shell
//! recipe over `uuidgen`. The command reads no store: it answers from the same system id
//! source the modelling adapters use, so its identities are canonical by construction and
//! safe to feed back into any `--*-id` option. One call mints at most
//! [`MAX_IDS`] identities — a driver that needs more calls again, which keeps the reply
//! inside the shared JSON budget.

use beamcraft_host::ids::IdSource;
use beamcraft_json::Json;
use beamcraft_model::error::ErrorCode;
use session::Refusal;
use std::ffi::OsString;

/// Most identities one `id-new` call mints; beyond it the reply would approach the shared
/// JSON budget, and a driver that needs more asks again.
const MAX_IDS: usize = 1000;

fn invalid(message: &'static str) -> Refusal {
    Refusal::new(ErrorCode::InvalidArgument, message)
}

/// Runs `id-new`: `--count N` (default 1, 1..=[`MAX_IDS`]) mints N identities. The command
/// word itself is not an option pair.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    match run(args.get(1..).unwrap_or_default()) {
        Ok(json) => (json, 0),
        Err(refusal) => (
            Json::object([
                ("outcome", Json::text("rejected")),
                ("code", Json::text(refusal.code.as_str())),
                ("message", Json::text(refusal.message)),
                ("observed_context", Json::Null),
                ("diagnostics", Json::Array(vec![])),
            ]),
            2,
        ),
    }
}

fn run(args: &[OsString]) -> Result<Json, Refusal> {
    let (pairs, remainder) = args.as_chunks::<2>();
    let mut count = 1usize;
    for [key, value] in pairs {
        let key = key
            .to_str()
            .ok_or_else(|| invalid("options are not text"))?;
        let value = value
            .to_str()
            .ok_or_else(|| invalid("options are not text"))?;
        match key {
            "--count" => {
                count = value
                    .parse::<usize>()
                    .map_err(|_| invalid("count is not a whole number"))?;
                if !(1..=MAX_IDS).contains(&count) {
                    return Err(invalid("count is 1 to 1000"));
                }
            }
            _ => {
                return Err(invalid(
                    "unknown or repeated option; id-new takes only --count",
                ));
            }
        }
    }
    if !remainder.is_empty() {
        return Err(invalid("a value is missing"));
    }
    let mut ids = IdSource::system();
    let minted = (0..count)
        .map(|_| {
            ids.next_id()
                .map(|id| Json::text(id.to_string()))
                .map_err(|_| invalid("no identity could be generated"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json::object([
        ("outcome", Json::text("ids_minted")),
        ("count", Json::uint(minted.len() as u64)),
        ("ids", Json::Array(minted)),
    ]))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;
    use beamcraft_model::id::OpId;

    fn args(values: &[&str]) -> Vec<OsString> {
        let mut all = vec![OsString::from("id-new")];
        all.extend(values.iter().map(OsString::from));
        all
    }

    #[test]
    fn id_new_mints_canonical_identities_the_commands_accept() {
        let (json, exit) = execute(&args(&["--count", "3"]));
        assert_eq!(exit, 0);
        assert_eq!(json.get("outcome").unwrap(), &Json::text("ids_minted"));
        let ids = match json.get("ids").unwrap() {
            Json::Array(list) => list.clone(),
            _ => Vec::new(),
        };
        assert_eq!(ids.len(), 3);
        // Each identity parses as the canonical UUIDv7 every `--*-id` option demands.
        for id in &ids {
            let text = id.string().unwrap();
            assert_eq!(text, text.to_lowercase());
            OpId::parse(text).unwrap();
        }
        // One call with no count mints exactly one.
        let (json, exit) = execute(&args(&[]));
        assert_eq!(exit, 0);
        assert_eq!(
            match json.get("ids").unwrap() {
                Json::Array(list) => list.len(),
                _ => 0,
            },
            1
        );
    }

    #[test]
    fn id_new_refuses_counts_and_options_out_of_bounds() {
        assert_eq!(execute(&args(&["--count", "0"])).1, 2);
        assert_eq!(execute(&args(&["--count", "1001"])).1, 2);
        assert_eq!(execute(&args(&["--count", "x"])).1, 2);
        assert_eq!(execute(&args(&["--store", "/tmp/s"])).1, 2);
        assert_eq!(execute(&args(&["--count"])).1, 2);
    }
}
