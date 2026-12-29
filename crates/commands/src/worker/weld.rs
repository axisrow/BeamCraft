// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, malformed, unknown_outcome};
use crate::project::creation::fresh_id;
use crate::weld::{WeldView, update_weld, welds};
use beamcraft_host::{control::Control, revision::NoFault};
use beamcraft_model::id::ElementId;
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::model::command::{
    CreateWeld, Groove, GrooveEdit, UpdateWeld, WeldAssemble, WeldContour, WeldGeometry, WeldLine,
    WeldLineEdit, WeldLocation, WeldSide, WeldSizeEdit, WeldSpec, WeldSymbol, WeldType,
};

/// Carries an enumeration of the weld command as its stored token.
macro_rules! token_wire {
    ($name:ident, $kind:ty) => {
        mod $name {
            use serde::{Deserialize, Deserializer, Serializer, de::Error};

            pub(super) fn serialize<S: Serializer>(
                value: &$kind,
                to: S,
            ) -> Result<S::Ok, S::Error> {
                to.serialize_str(value.as_token())
            }

            pub(super) fn deserialize<'de, D: Deserializer<'de>>(
                from: D,
            ) -> Result<$kind, D::Error> {
                let token = String::deserialize(from)?;
                <$kind>::parse(&token).ok_or_else(|| D::Error::custom("unknown weld token"))
            }

            pub(super) mod option {
                use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

                pub(in super::super) fn serialize<S: Serializer>(
                    value: &Option<$kind>,
                    to: S,
                ) -> Result<S::Ok, S::Error> {
                    value.map(|value| value.as_token()).serialize(to)
                }

                pub(in super::super) fn deserialize<'de, D: Deserializer<'de>>(
                    from: D,
                ) -> Result<Option<$kind>, D::Error> {
                    Option::<String>::deserialize(from)?
                        .map(|token| {
                            <$kind>::parse(&token)
                                .ok_or_else(|| D::Error::custom("unknown weld token"))
                        })
                        .transpose()
                }
            }
        }
    };
}

token_wire!(type_wire, steel::model::command::WeldType);
token_wire!(location_wire, steel::model::command::WeldLocation);
token_wire!(side_wire, steel::model::command::WeldSide);
token_wire!(contour_wire, steel::model::command::WeldContour);

/// The line of a weld as the window asks for it or shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WeldPath {
    /// No line: the weld is a link between two parts and has no solid.
    None,
    /// The line where the two parts meet.
    Contact,
    /// World points in millimetres.
    Points(Vec<[f64; 3]>),
}

impl WeldPath {
    fn line(self) -> Option<WeldLine> {
        match self {
            Self::None => None,
            Self::Contact => Some(WeldLine::Contact),
            Self::Points(points) => Some(WeldLine::Manual(points)),
        }
    }
}

/// The size an edit gives a weld.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum WeldSize {
    /// Leg or depth in millimetres.
    Mm(f64),
    /// Full penetration.
    Full,
}

/// The groove of a weld as the window sends and shows it; a dimension its type lacks is 0.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WeldGrooveValues {
    /// Root gap in millimetres.
    pub gap_mm: f64,
    /// Root face in millimetres.
    pub root_face_mm: f64,
    /// Groove angle in radians.
    pub angle_rad: f64,
    /// Root radius in millimetres.
    pub radius_mm: f64,
    /// Whether the weld cuts the edges of its parts.
    pub prepare: bool,
}

impl From<Groove> for WeldGrooveValues {
    fn from(groove: Groove) -> Self {
        Self {
            gap_mm: groove.gap_mm,
            root_face_mm: groove.root_face_mm,
            angle_rad: groove.angle_rad,
            radius_mm: groove.radius_mm,
            prepare: groove.prepare,
        }
    }
}

impl From<WeldGrooveValues> for Groove {
    fn from(values: WeldGrooveValues) -> Self {
        Self {
            gap_mm: values.gap_mm,
            root_face_mm: values.root_face_mm,
            angle_rad: values.angle_rad,
            radius_mm: values.radius_mm,
            prepare: values.prepare,
        }
    }
}

/// Creates a weld on two parts selected in the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewWeld {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Weld label.
    pub name: String,
    /// Main part identity.
    #[serde(with = "crate::view::identity")]
    pub main: ElementId,
    /// Secondary part identity.
    #[serde(with = "crate::view::identity")]
    pub secondary: ElementId,
    /// The weld type.
    #[serde(with = "type_wire")]
    pub weld_type: WeldType,
    /// Leg of a fillet weld or depth of a groove weld in millimetres; `None` for full
    /// penetration.
    pub size_mm: Option<f64>,
    /// The groove of a weld that is not a fillet.
    pub groove: Option<WeldGrooveValues>,
    /// Workshop or site.
    #[serde(with = "location_wire")]
    pub location: WeldLocation,
    /// The side of the joint relative to the main part.
    #[serde(with = "side_wire")]
    pub side: WeldSide,
    /// The line the weld runs along.
    pub path: WeldPath,
    /// The all-around flag of a weld with a line.
    pub all_around: bool,
    /// The contour symbol of a weld with a line.
    #[serde(with = "contour_wire")]
    pub contour: WeldContour,
}

/// Edits one weld; an absent field keeps its value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeldPatch {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// The weld to edit.
    #[serde(with = "crate::view::identity")]
    pub target: ElementId,
    /// New label.
    pub name: Option<String>,
    /// New type.
    #[serde(with = "type_wire::option")]
    pub weld_type: Option<WeldType>,
    /// New size.
    pub size: Option<WeldSize>,
    /// New groove as a whole.
    pub groove: Option<WeldGrooveValues>,
    /// New location.
    #[serde(with = "location_wire::option")]
    pub location: Option<WeldLocation>,
    /// New side.
    #[serde(with = "side_wire::option")]
    pub side: Option<WeldSide>,
    /// New line; the contact line again derives it from the parts as they are now.
    pub path: Option<WeldPath>,
    /// New all-around flag.
    pub all_around: Option<bool>,
    /// New contour symbol.
    #[serde(with = "contour_wire::option")]
    pub contour: Option<WeldContour>,
}

/// One weld as the window lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeldRow {
    /// Identity.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Label.
    pub name: String,
    /// The main part.
    #[serde(with = "crate::view::identity")]
    pub main: ElementId,
    /// The part welded to it.
    #[serde(with = "crate::view::identity")]
    pub secondary: ElementId,
    /// The weld type.
    #[serde(with = "type_wire")]
    pub weld_type: WeldType,
    /// Leg of a fillet weld or depth of a groove weld in millimetres; `None` for full
    /// penetration.
    pub size_mm: Option<f64>,
    /// The groove of a weld that is not a fillet.
    pub groove: Option<WeldGrooveValues>,
    /// Workshop or site.
    #[serde(with = "location_wire")]
    pub location: WeldLocation,
    /// The side of the joint relative to the main part.
    #[serde(with = "side_wire")]
    pub side: WeldSide,
    /// Where the line comes from.
    pub path: WeldPath,
    /// The all-around flag; false without a line.
    pub all_around: bool,
    /// The contour symbol; none without a line.
    #[serde(with = "contour_wire")]
    pub contour: WeldContour,
    /// Length of the placed line; zero when the weld has no solid now.
    pub length_mm: f64,
    /// Whether the weld should cut the edges of its parts and has cut none of them.
    pub uncut: bool,
}

impl From<WeldView> for WeldRow {
    fn from(weld: WeldView) -> Self {
        let uncut = weld.uncut();
        let length_mm = weld.line.as_ref().map_or(0.0, |line| line.length_mm);
        let (path, all_around, contour) = match weld.line {
            None => (WeldPath::None, false, WeldContour::None),
            Some(line) => (
                match line.geometry.line {
                    WeldLine::Contact => WeldPath::Contact,
                    WeldLine::Manual(points) => WeldPath::Points(points),
                },
                line.geometry.symbol.all_around,
                line.geometry.symbol.contour,
            ),
        };
        Self {
            id: weld.id,
            name: weld.name,
            main: weld.main,
            secondary: weld.secondary,
            weld_type: weld.spec.weld_type,
            size_mm: weld.spec.size_mm,
            groove: weld.spec.groove.map(WeldGrooveValues::from),
            location: weld.spec.location,
            side: weld.spec.side,
            path,
            all_around,
            contour,
            length_mm,
            uncut,
        }
    }
}

/// The welds of a model with the verified revision that supplied them.
#[derive(Debug, Serialize, Deserialize)]
pub struct WeldListing {
    /// The welds.
    pub welds: Vec<WeldRow>,
    /// Revision that supplied the values.
    pub revision: Option<crate::catalog::Revision>,
}

/// Authors a weld through the same admission and publication as the CLI.
pub fn create_weld_at(
    worker: &Path,
    request: NewWeld,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    match exchange(
        worker,
        Request::CreateWeld(Box::new(request)),
        Some(control),
    )? {
        (Reply::WeldChanged(change), bundle) if bundle.is_empty() => Ok(change),
        _ => Err(unknown_outcome()),
    }
}

/// Edits a weld through the same admission and publication as the CLI.
pub fn update_weld_at(
    worker: &Path,
    request: WeldPatch,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let target = request.target;
    match exchange(
        worker,
        Request::UpdateWeld(Box::new(request)),
        Some(control),
    )? {
        (Reply::WeldChanged(change), bundle) if bundle.is_empty() && change.id == target => {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

/// Lists the welds of the verified head.
pub fn welds_at(worker: &Path, store: PathBuf, control: &Control) -> Result<WeldListing, Failure> {
    match exchange(worker, Request::ListWelds { store }, Some(control))? {
        (Reply::Welds(listing), bundle) if bundle.is_empty() => Ok(listing),
        _ => Err(malformed()),
    }
}

pub(super) fn list(store: &Path) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    let (welds, revision) = super::bolt::at_one_revision(&store, welds)?;
    let welds = welds.into_iter().map(WeldRow::from).collect();
    Ok((Reply::Welds(WeldListing { welds, revision }), Vec::new()))
}

pub(super) fn commit(request: NewWeld) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let id = ElementId::from_uuid(fresh_id()?);
    let symbol = WeldSymbol {
        all_around: request.all_around,
        contour: request.contour,
    };
    let command = CreateWeld {
        new_id: id,
        name: request.name,
        main_id: request.main,
        secondary_id: request.secondary,
        weld: WeldSpec {
            weld_type: request.weld_type,
            size_mm: request.size_mm,
            groove: request.groove.map(Groove::from),
            location: request.location,
            side: request.side,
        },
        geometry: request
            .path
            .line()
            .map(|line| WeldGeometry { line, symbol }),
        // The amendment default: a workshop weld joins its parts into one assembly.
        assemble: WeldAssemble::Auto,
    };
    let change = crate::weld::create_weld(&store, &context, &command, &mut NoFault)?;
    Ok(changed(id, &change))
}

pub(super) fn update(request: WeldPatch) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let command = UpdateWeld {
        target_id: request.target,
        name: request.name,
        weld_type: request.weld_type,
        size: request.size.map(|size| match size {
            WeldSize::Mm(size) => WeldSizeEdit::Mm(size),
            WeldSize::Full => WeldSizeEdit::Full,
        }),
        groove: request
            .groove
            .map_or_else(GrooveEdit::default, |groove| GrooveEdit {
                gap_mm: Some(groove.gap_mm),
                root_face_mm: Some(groove.root_face_mm),
                angle_rad: Some(groove.angle_rad),
                radius_mm: Some(groove.radius_mm),
                prepare: Some(groove.prepare),
            }),
        location: request.location,
        side: request.side,
        all_around: request.all_around,
        contour: request.contour,
        line: request
            .path
            .map(|path| path.line().map_or(WeldLineEdit::Remove, WeldLineEdit::Set)),
    };
    let change = update_weld(&store, &context, &command, &mut NoFault)?;
    Ok(changed(request.target, &change))
}

fn changed(id: ElementId, change: &crate::weld::WeldChange) -> (Reply, Vec<u8>) {
    (
        Reply::WeldChanged(ChangedElement {
            id,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    )
}
