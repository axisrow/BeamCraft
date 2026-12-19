// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use beamcraft_model::digest::ContentDigest;
use serde::{Deserialize, Deserializer, Serializer, de::Error};

pub(super) fn serialize<S: Serializer>(value: &ContentDigest, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(value)
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<ContentDigest, D::Error> {
    String::deserialize(d)?.parse().map_err(D::Error::custom)
}

/// The same text form for an optional digest: `null` when absent.
pub(super) mod option {
    use beamcraft_model::digest::ContentDigest;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub(crate) fn serialize<S: Serializer>(
        value: &Option<ContentDigest>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(digest) => s.collect_str(digest),
            None => s.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<ContentDigest>, D::Error> {
        Option::<String>::deserialize(d)?
            .map(|text| text.parse().map_err(D::Error::custom))
            .transpose()
    }
}
