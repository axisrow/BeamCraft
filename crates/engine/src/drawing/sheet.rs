// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! D05: the whole-sheet renderer of one exact published document version.
//!
//! A sheet renders the admitted furniture — frame and title block — and every resolved
//! view of the document side by side on the chosen fixed paper. Strokes, lines and
//! arrowheads are contributor-original vector geometry, exactly as in the single-view
//! export; the text glyphs are the outlines of the bundled Liberation Sans (SIL OFL-1.1,
//! recorded in `ATTRIBUTION.md`) drawn as closed fill paths: no font, image or external
//! resource is embedded or referenced. Output bytes depend only on
//! the verified published inputs; the caller's model and document are never touched. A
//! document without a sheet keeps the earlier loose-paper export, and content that does not
//! fit the frame refuses instead of being rescaled or clipped.

use super::font::{DrawingFont, TEXT_HEIGHT_MM, draws, text_fills, text_width};
use super::svg::{
    MAX_EXPORT_BYTES, StrokeGroups, TextFills, circle_strokes, contour_strokes, dash_array,
    drafting_layers, escape, fill_element, flipped_about, normalized, path, path_element,
    stroke_groups,
};
use super::{Drawing, SheetSpec};
use crate::drawing::pdf::{self, PageFill, PagePath};
use crate::drawing::projection::{
    MemberBody, MemberSection, MembersDetailGeometry, MembersDetailProjection, MembersProjection,
    MembersSectionProjection, ProjectedEdge, Projection,
};
use beamcraft_model::command::CommandError;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{DocumentVersionId, DrawingViewId, ElementId};
use std::collections::BTreeMap;

/// Title block width in millimetres, anchored inside the frame's bottom-right corner. Public
/// because the sheet editor preview draws the same block the export draws and enforces.
pub const TITLE_BLOCK_WIDTH_MM: f64 = 160.0;
/// Title block height in millimetres: four equal rows, shared with the preview like the width.
pub const TITLE_BLOCK_HEIGHT_MM: f64 = 44.0;
/// Width of the fixed label column inside the title block.
const TITLE_BLOCK_LABEL_MM: f64 = 30.0;
/// Number of title block rows, bottom to top: scale, author, drawing, project.
const TITLE_BLOCK_ROWS: usize = 4;
/// Gap between a title block cell edge and its text.
const TITLE_BLOCK_PAD_MM: f64 = 2.0;
/// Gap between a view's lowest stroke and its annotation line below it. Above the 3.5 mm
/// glyph height, so the title clears the geometry it annotates (visual audit finding 5).
const VIEW_TITLE_GAP_MM: f64 = 5.0;
/// Gap between a detail's parent-side circle and the callout text beside it.
const DETAIL_CALLOUT_GAP_MM: f64 = 1.0;
/// Line pitch of stacked detail callouts: the 3.5 mm glyph height plus a 1.5 mm gap.
const DETAIL_CALLOUT_LINE_MM: f64 = 5.0;
/// Glyph height of a detail callout name, the sheet text height.
const GLYPH_HEIGHT_MM: f64 = 3.5;
/// Gap between a member's projected bounding box and its position mark text (fork issue
/// 825). Above the glyph height, so the mark clears the geometry it names.
const MEMBER_MARK_GAP_MM: f64 = 2.0;
/// Lines a detail callout may step beyond those other names can block, each way.
const DETAIL_CALLOUT_SEARCH_LINES: usize = 6;
/// Exact contract of the whole-sheet export, independent of the loose-paper contract.
pub const SHEET_EXPORT_CONTRACT: &str = "beamcraft-drawing-sheet/1";

fn invalid(message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::InvalidArgument, "drawing_sheet", message)
}

/// One title block row: fixed label and the derived or authored value rendered beside it.
fn title_rows(sheet: &SheetSpec, name: &str, scale: String) -> Vec<(String, String)> {
    vec![
        ("SCALE".to_owned(), format!("1:{scale}")),
        ("AUTHOR".to_owned(), sheet.title.author.clone()),
        ("DRAWING".to_owned(), name.to_owned()),
        ("PROJECT".to_owned(), sheet.title.project.clone()),
    ]
}

/// One view's annotation line: the authored title and the display scale, e.g.
/// "SECTION A-A 1:50"; a view without a title renders its scale alone.
fn annotation(title: &Option<String>, scale_denominator: f64) -> String {
    let scale = format!("1:{scale_denominator}");
    match title {
        Some(title) => format!("{title} {scale}"),
        None => scale,
    }
}

/// One view's rendered sheet contribution: its id, geometry strokes and annotation glyph
/// fills, keyed for the SVG `data-view` paths.
type RenderedView = (String, Vec<[[f64; 2]; 2]>, TextFills);

/// One rendered sheet layer in draw order: the SVG class, its optional view or drafting
/// key, its authored dash pattern, its paper-millimetre strokes and its text's filled
/// glyph contours.
pub(super) struct SheetLayer {
    /// The SVG class: frame, titleblock, body, viewtitle, membermark, detailmark or
    /// drafting.
    pub class: &'static str,
    /// The placed view, section or detail id, the SVG `data-view` key.
    pub data_view: Option<String>,
    /// The drawn object's id, the SVG `data-drafting` key.
    pub data_drafting: Option<String>,
    /// The authored dash pattern; unbroken when `None`.
    pub dash: Option<&'static [f64]>,
    /// Paper-millimetre strokes of the layer.
    pub strokes: Vec<[[f64; 2]; 2]>,
    /// Paper-millimetre filled glyph contours of the layer's text.
    pub fills: TextFills,
}

/// The whole rendered sheet in paper millimetres, shared by the SVG and PDF writers so
/// every export surface renders the same fixed sheet.
pub(super) struct SheetLayout {
    /// Paper width.
    pub width_mm: f64,
    /// Paper height.
    pub height_mm: f64,
    /// The contract metadata line both surfaces quote.
    pub metadata: String,
    /// Furniture, view bodies and annotations and drawn objects, in draw order.
    pub layers: Vec<SheetLayer>,
    /// The primary view's dimension groups, keeping the loose-paper classes.
    pub primary: StrokeGroups,
    /// The primary view's dimension label, drawn as filled glyphs beside its line.
    pub label_fills: TextFills,
}

/// The `data-view` or `data-drafting` key of one layer, for the SVG path element.
fn layer_key(layer: &SheetLayer) -> Option<(&'static str, &str)> {
    if let Some(id) = &layer.data_drafting {
        return Some(("data-drafting", id));
    }
    layer.data_view.as_deref().map(|id| ("data-view", id))
}

/// Renders one view of the sheet: its resolved geometry strokes plus the annotation line
/// (title and scale) centred below the geometry's lowest stroke — below the view origin
/// when the geometry is empty, as for a section whose cut misses the member box.
/// `dimension` carries the flat stroke list of the view's own dimension when it has one:
/// the four groups and the label's glyph contours together, so the annotation
/// must clear them too, so a title never lands inside a dimension's extension lines
/// (visual audit finding 9). The geometry and the annotation are validated and
/// normalized; the id keys the SVG paths.
fn render_view(
    id: &DrawingViewId,
    title: &Option<String>,
    scale_denominator: f64,
    origin: [f64; 2],
    geometry: Vec<[[f64; 2]; 2]>,
    dimension: Option<&[[[f64; 2]; 2]]>,
    font: DrawingFont,
) -> Result<RenderedView, CommandError> {
    let strokes = normalized(geometry)?;
    // The annotation keeps the geometry's own horizontal centre and moves down to clear
    // the view's dimension group as well: a dimension hanging beside or under the view
    // widens the extent, so the centre stays geometry-owned while the bottom clears the
    // whole group (visual audit finding 9).
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for [start, end] in strokes.iter() {
        for [x, y] in [*start, *end] {
            low[0] = low[0].min(x);
            low[1] = low[1].min(y);
            high[0] = high[0].max(x);
            high[1] = high[1].max(y);
        }
    }
    let mut bottom = low[1];
    for stroke in dimension.into_iter().flatten() {
        for [_, y] in [stroke[0], stroke[1]] {
            bottom = bottom.min(y);
        }
    }
    let label = annotation(title, scale_denominator);
    // An empty geometry annotates at the view origin instead of a fabricated bound.
    let (centre_x, bottom) = if low[0] <= high[0] {
        ((low[0] + high[0]) / 2.0, bottom)
    } else {
        (origin[0], origin[1])
    };
    let place = [
        centre_x - text_width(font, &label)? / 2.0,
        bottom - VIEW_TITLE_GAP_MM,
    ];
    Ok((id.to_string(), strokes, text_fills(font, &label, place)?))
}

/// Finds the first candidate origin whose bounded text box clears every placed text box
/// and every stroke already on the sheet; when no candidate is clear of the strokes, the
/// nearest one clear of the placed boxes wins, so names never overwrite each other; the
/// start itself is the last resort. Shared by the detail callouts and the member position
/// marks, which differ only in their candidate steps.
fn clear_text_origin(
    start: [f64; 2],
    width: f64,
    candidates: impl Iterator<Item = [f64; 2]>,
    placed: &[[f64; 4]],
    drawn: &[[[f64; 2]; 2]],
) -> [f64; 2] {
    let candidates: Vec<[f64; 2]> = candidates.collect();
    let overlaps = |origin: [f64; 2], placed: &[[f64; 4]]| {
        placed.iter().any(|[lx, ly, hx, hy]| {
            origin[0] < *hx
                && origin[0] + width > *lx
                && origin[1] < *hy
                && origin[1] + DETAIL_CALLOUT_LINE_MM > *ly
        })
    };
    let struck = |origin: [f64; 2]| {
        let area = [
            [
                origin[0] - DETAIL_CALLOUT_GAP_MM / 2.0,
                origin[1] - DETAIL_CALLOUT_GAP_MM / 2.0,
            ],
            [
                origin[0] + width + DETAIL_CALLOUT_GAP_MM / 2.0,
                origin[1] + GLYPH_HEIGHT_MM + DETAIL_CALLOUT_GAP_MM / 2.0,
            ],
        ];
        drawn.iter().any(|stroke| crosses_interior(*stroke, area))
    };
    candidates
        .iter()
        .copied()
        .find(|at| !overlaps(*at, placed) && !struck(*at))
        .or_else(|| candidates.iter().copied().find(|at| !overlaps(*at, placed)))
        .unwrap_or(start)
}

/// One view's member position marks (fork issue 825): every member with a stored mark gets
/// its mark beside its own projected bounding box, anchored at the box's top-left corner
/// one gap outside the geometry, stepping up one text line at a time while the box would
/// strike through strokes already on the sheet or sit on an earlier mark. A member with an
/// empty projection (a detail clipped to nothing) carries no mark: nothing is fabricated.
/// The marks draw as one layer keyed to the view, on top of the view's own strokes.
fn member_mark_layer<'a>(
    view_id: &DrawingViewId,
    members: impl Iterator<Item = (&'a ElementId, &'a [ProjectedEdge])>,
    marks: &BTreeMap<ElementId, String>,
    placed: &mut Vec<[f64; 4]>,
    drawn: &[[[f64; 2]; 2]],
    font: DrawingFont,
) -> Result<Option<SheetLayer>, CommandError> {
    let mut fills: TextFills = TextFills::new();
    for (element, edges) in members {
        let Some(text) = marks.get(element) else {
            continue;
        };
        // A mark text the admitted set cannot draw draws nothing and the export would
        // silently lie about its content (visual audit finding 11): refuse the drawn
        // surface honestly, exactly like an undrawable title block field.
        if text.chars().any(|ch| !draws(ch)) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "drawing_sheet",
                "a member mark draws with the drawing's own stroke glyphs; a character \
                 outside the supported set cannot be drawn faithfully (use ASCII and \
                 Russian capitals, №, digits and , ; / ( ) + = # & _ % - : .)",
            ));
        }
        if edges.is_empty() {
            continue;
        }
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for edge in edges {
            for [x, y] in edge.paper_mm {
                low[0] = low[0].min(x);
                low[1] = low[1].min(y);
                high[0] = high[0].max(x);
                high[1] = high[1].max(y);
            }
        }
        let width = text_width(font, text)?;
        let start = [low[0], high[1] + MEMBER_MARK_GAP_MM];
        // The mark steps up one text line at a time, within the bounded search the detail
        // callouts use, grown by the marks already placed: the placed table is shared
        // across views, so enough candidate lines always remain clear of the placed boxes
        // for every marked member of every view, however many share one corner.
        let steps = (0..=DETAIL_CALLOUT_SEARCH_LINES + placed.len())
            .map(|step| [start[0], start[1] + step as f64 * DETAIL_CALLOUT_LINE_MM]);
        let origin = clear_text_origin(start, width, steps, placed, drawn);
        fills.extend(text_fills(font, text, origin)?);
        placed.push([
            origin[0],
            origin[1],
            origin[0] + width,
            origin[1] + DETAIL_CALLOUT_LINE_MM,
        ]);
    }
    if fills.is_empty() {
        return Ok(None);
    }
    Ok(Some(SheetLayer {
        class: "membermark",
        data_view: Some(view_id.to_string()),
        data_drafting: None,
        dash: None,
        strokes: Vec::new(),
        fills,
    }))
}

/// Lays out the exact resolved published geometry of every view plus every drawn object
/// on a visible layer. The document must carry an admitted sheet, the primary projection
/// must be fully resolved, and one resolved members projection must be supplied per
/// placed view, section and detail in document order; anything unresolved, out of the
/// frame or over the byte cap refuses. Every view is annotated below its geometry with
/// its title and display scale, and every member with a stored mark carries its position
/// mark beside its projected outline in every view.
#[allow(clippy::too_many_arguments)]
fn layout(
    drawing: &Drawing,
    version: DocumentVersionId,
    primary: &Projection,
    primary_members: &MembersProjection,
    placed_members: &[MembersProjection],
    section_members: &[MembersSectionProjection],
    detail_members: &[MembersDetailProjection],
    marks: &BTreeMap<ElementId, String>,
    font: DrawingFont,
) -> Result<SheetLayout, CommandError> {
    let Some(sheet) = drawing.sheet() else {
        return Err(invalid("the document carries no sheet"));
    };
    if placed_members.len() != drawing.views().len()
        || section_members.len() != drawing.sections().len()
        || detail_members.len() != drawing.details().len()
    {
        return Err(invalid(
            "a sheet render needs one resolved members projection per placed view, section and detail",
        ));
    }
    // Every view of the document draws the whole subject: one resolved members projection
    // per view, the primary member first, then the assembly subjects in caller order.
    let primary_resolved = match primary_members {
        MembersProjection::Resolved(members) => members,
        MembersProjection::Unresolved(_) => {
            return Err(invalid("unresolved drawing geometry cannot be exported"));
        }
    };
    let placed_resolved = placed_members
        .iter()
        .map(|projection| match projection {
            MembersProjection::Resolved(members) => Ok(members.as_slice()),
            MembersProjection::Unresolved(_) => {
                Err(invalid("unresolved drawing geometry cannot be exported"))
            }
        })
        .collect::<Result<Vec<&[MemberBody]>, _>>()?;
    let section_resolved = section_members
        .iter()
        .map(|projection| match projection {
            MembersSectionProjection::Resolved(members) => Ok(members.as_slice()),
            MembersSectionProjection::Unresolved(_) => {
                Err(invalid("unresolved drawing geometry cannot be exported"))
            }
        })
        .collect::<Result<Vec<&[MemberSection]>, _>>()?;
    let detail_resolved = detail_members
        .iter()
        .map(|projection| match projection {
            MembersDetailProjection::Resolved(geometry) => Ok(geometry),
            MembersDetailProjection::Unresolved(_) => {
                Err(invalid("unresolved drawing geometry cannot be exported"))
            }
        })
        .collect::<Result<Vec<&MembersDetailGeometry>, _>>()?;
    let (groups, label_fills, _) = stroke_groups(primary, font)?;
    let [width_mm, height_mm] = sheet.size.size_mm();
    let inset = sheet.frame.inset_mm;
    let [inner_x, inner_y] = [width_mm - inset, height_mm - inset];
    // The furniture must fit the frame interior; a sheet whose interior cannot hold the
    // title block refuses before any stroke is drawn.
    if inner_x - inset < TITLE_BLOCK_WIDTH_MM || inner_y - inset < TITLE_BLOCK_HEIGHT_MM {
        return Err(invalid(
            "the sheet interior is smaller than the title block",
        ));
    }
    let frame = normalized(vec![
        // Frame: one rectangle from the uniform inset to the opposite edges.
        [[inset, inset], [inner_x, inset]],
        [[inner_x, inset], [inner_x, inner_y]],
        [[inner_x, inner_y], [inset, inner_y]],
        [[inset, inner_y], [inset, inset]],
    ])?;
    let block_x = inner_x - TITLE_BLOCK_WIDTH_MM;
    let row_height = TITLE_BLOCK_HEIGHT_MM / TITLE_BLOCK_ROWS as f64;
    let mut block = Vec::new();
    for row in 1..TITLE_BLOCK_ROWS {
        let y = inset + row as f64 * row_height;
        block.push([[block_x, y], [inner_x, y]]);
    }
    // The block closes at the top: the frame owns the bottom, left and right edges.
    block.push([
        [block_x, inset + TITLE_BLOCK_HEIGHT_MM],
        [inner_x, inset + TITLE_BLOCK_HEIGHT_MM],
    ]);
    block.push([[block_x, inset], [block_x, inset + TITLE_BLOCK_HEIGHT_MM]]);
    // The divider follows the label column, so labels and values sit in separate cells
    // and a long value never strikes through its label (visual audit finding 6).
    block.push([
        [block_x + TITLE_BLOCK_LABEL_MM, inset],
        [
            block_x + TITLE_BLOCK_LABEL_MM,
            inset + TITLE_BLOCK_HEIGHT_MM,
        ],
    ]);
    let rows = title_rows(
        sheet,
        &drawing.spec().name,
        format!("{}", drawing.spec().view.scale_denominator),
    );
    let mut block_text: TextFills = TextFills::new();
    for (index, (label, value)) in rows.iter().enumerate() {
        let baseline = inset + index as f64 * row_height + (row_height - TEXT_HEIGHT_MM) / 2.0;
        block_text.extend(text_fills(
            font,
            label,
            [block_x + TITLE_BLOCK_PAD_MM, baseline],
        )?);
        block_text.extend(text_fills(
            font,
            value,
            [
                block_x + TITLE_BLOCK_LABEL_MM + TITLE_BLOCK_PAD_MM,
                baseline,
            ],
        )?);
    }
    let block = normalized(block)?;
    // Placed views draw their resolved wireframes in document order; the primary view's
    // geometry stays in the dimension groups, so only its annotation is a layer here.
    let spec = drawing.spec();
    // The primary view's dimension hangs under its body; the annotation must clear the
    // extension lines, the line, the arrowheads and the dimension label alike: the
    // label's glyph contours join the groups as one flat stroke list.
    let mut clearance: Vec<[[f64; 2]; 2]> = groups.iter().flatten().copied().collect();
    clearance.extend(contour_strokes(&label_fills));
    let (_, _, primary_title) = render_view(
        &spec.view.id,
        &spec.view.title,
        spec.view.scale_denominator,
        spec.view.paper_origin_mm,
        primary_resolved
            .iter()
            .flat_map(|member| member.edges.iter().map(|edge| edge.paper_mm))
            .collect(),
        Some(&clearance),
        font,
    )?;
    let mut layers = vec![
        SheetLayer {
            class: "frame",
            data_view: None,
            data_drafting: None,
            dash: None,
            strokes: frame,
            fills: TextFills::new(),
        },
        SheetLayer {
            class: "titleblock",
            data_view: None,
            data_drafting: None,
            dash: None,
            strokes: block,
            fills: block_text,
        },
    ];
    for (view, members) in drawing.views().iter().zip(placed_resolved.iter().copied()) {
        let (id, strokes, title) = render_view(
            &view.id,
            &view.title,
            view.scale_denominator,
            view.paper_origin_mm,
            members
                .iter()
                .flat_map(|member| member.edges.iter().map(|edge| edge.paper_mm))
                .collect(),
            None,
            font,
        )?;
        layers.push(SheetLayer {
            class: "body",
            data_view: Some(id.clone()),
            data_drafting: None,
            dash: None,
            strokes,
            fills: TextFills::new(),
        });
        layers.push(SheetLayer {
            class: "viewtitle",
            data_view: Some(id),
            data_drafting: None,
            dash: None,
            strokes: Vec::new(),
            fills: title,
        });
    }
    for (section, members) in drawing
        .sections()
        .iter()
        .zip(section_resolved.iter().copied())
    {
        let mut strokes: Vec<[[f64; 2]; 2]> = Vec::new();
        for member in members {
            strokes.extend(member.edges.iter().map(|edge| edge.paper_mm));
            // The member's exact cut contour closes along its boundary order.
            let contour = &member.cut_paper_mm;
            for (a, b) in contour.iter().zip(contour.iter().skip(1)) {
                strokes.push([*a, *b]);
            }
            if let [first, .., last] = contour.as_slice() {
                strokes.push([*last, *first]);
            }
        }
        let (id, body, title) = render_view(
            &section.id,
            &section.title,
            section.scale_denominator,
            section.paper_origin_mm,
            strokes,
            None,
            font,
        )?;
        layers.push(SheetLayer {
            class: "body",
            data_view: Some(id.clone()),
            data_drafting: None,
            dash: None,
            strokes: body,
            fills: TextFills::new(),
        });
        layers.push(SheetLayer {
            class: "viewtitle",
            data_view: Some(id),
            data_drafting: None,
            dash: None,
            strokes: Vec::new(),
            fills: title,
        });
    }
    for (detail, geometry) in drawing
        .details()
        .iter()
        .zip(detail_resolved.iter().copied())
    {
        // The detail draws its region's circular boundary: the ring is part of the view's
        // picture, so the annotation clears it too (visual audit finding 8).
        let mut strokes: Vec<[[f64; 2]; 2]> = geometry
            .members
            .iter()
            .flat_map(|member| member.edges.iter().map(|edge| edge.paper_mm))
            .collect();
        strokes.extend(circle_strokes(
            geometry.region_center_mm,
            geometry.region_radius_mm,
        )?);
        let (id, body, title) = render_view(
            &detail.id,
            &detail.title,
            detail.scale_denominator,
            detail.paper_origin_mm,
            strokes,
            None,
            font,
        )?;
        layers.push(SheetLayer {
            class: "body",
            data_view: Some(id.clone()),
            data_drafting: None,
            dash: None,
            strokes: body,
            fills: TextFills::new(),
        });
        layers.push(SheetLayer {
            class: "viewtitle",
            data_view: Some(id),
            data_drafting: None,
            dash: None,
            strokes: Vec::new(),
            fills: title,
        });
    }
    // Everything already drawn on the sheet, the primary view's dimension groups included:
    // a member mark or a callout name must not sit on a body edge, a title or a dimension,
    // where a line would strike through its text (the recheck of visual audit finding 8).
    // Text glyph contours contribute their polygon edges like any stroke.
    let mut drawn: Vec<[[f64; 2]; 2]> = layers
        .iter()
        .flat_map(|layer| layer.strokes.iter().copied())
        .chain(
            layers
                .iter()
                .flat_map(|layer| contour_strokes(&layer.fills)),
        )
        .chain(groups.iter().flatten().copied())
        .chain(contour_strokes(&label_fills))
        .collect();
    // Every member with a stored mark carries its position mark beside its own projected
    // outline in every view of the document (fork issue 825): the primary view first, then
    // the placed views, sections and details in document order. The mark text draws as one
    // layer keyed to its view, on top of that view's strokes, and a later view's marks
    // clear everything already placed.
    let mut placed_marks: Vec<[f64; 4]> = Vec::new();
    let primary_mark = member_mark_layer(
        &spec.view.id,
        primary_resolved
            .iter()
            .map(|member| (&member.element, member.edges.as_slice())),
        marks,
        &mut placed_marks,
        &drawn,
        font,
    )?;
    if let Some(layer) = primary_mark {
        drawn.extend(layer.strokes.iter().copied());
        drawn.extend(contour_strokes(&layer.fills));
        layers.push(layer);
    }
    for (view, members) in drawing.views().iter().zip(placed_resolved.iter().copied()) {
        let layer = member_mark_layer(
            &view.id,
            members
                .iter()
                .map(|member| (&member.element, member.edges.as_slice())),
            marks,
            &mut placed_marks,
            &drawn,
            font,
        )?;
        if let Some(layer) = layer {
            drawn.extend(layer.strokes.iter().copied());
            drawn.extend(contour_strokes(&layer.fills));
            layers.push(layer);
        }
    }
    for (section, members) in drawing
        .sections()
        .iter()
        .zip(section_resolved.iter().copied())
    {
        let layer = member_mark_layer(
            &section.id,
            members
                .iter()
                .map(|member| (&member.element, member.edges.as_slice())),
            marks,
            &mut placed_marks,
            &drawn,
            font,
        )?;
        if let Some(layer) = layer {
            drawn.extend(layer.strokes.iter().copied());
            drawn.extend(contour_strokes(&layer.fills));
            layers.push(layer);
        }
    }
    for (detail, geometry) in drawing
        .details()
        .iter()
        .zip(detail_resolved.iter().copied())
    {
        let layer = member_mark_layer(
            &detail.id,
            geometry
                .members
                .iter()
                .map(|member| (&member.element, member.edges.as_slice())),
            marks,
            &mut placed_marks,
            &drawn,
            font,
        )?;
        if let Some(layer) = layer {
            drawn.extend(layer.strokes.iter().copied());
            drawn.extend(contour_strokes(&layer.fills));
            layers.push(layer);
        }
    }
    // Every detail marks its region on the parent view: the circular callout that says
    // where the magnified content comes from (visual audit finding 8). The mark belongs
    // to the detail and draws in the parent's paper space, which the sheet shares.
    let mut callouts: Vec<[f64; 4]> = Vec::new();
    let mut callout_fills: TextFills = TextFills::new();
    for (detail, _) in drawing.details().iter().zip(detail_resolved) {
        let mark = circle_strokes(detail.center_paper_mm, detail.radius_mm)?;
        // The detail's own circle strikes too: a later callout must clear it like any
        // stroke already on the sheet.
        drawn.extend(mark.iter().copied());
        // The callout names the detail beside its circle, at the circle's upper right, so
        // two marked regions on one parent never leave the reader guessing which detail
        // each one feeds (the recheck of visual audit finding 8). An untitled detail keeps
        // the bare circle: nothing is fabricated. The callout steps up, then down, one
        // line at a time until its box clears every name already placed and every stroke
        // already drawn; when no line within reach is clear of the strokes, the nearest
        // line clear of the other names wins, so names never overwrite each other.
        if let Some(title) = &detail.title {
            let [cx, cy] = detail.center_paper_mm;
            let reach = detail.radius_mm * std::f64::consts::FRAC_1_SQRT_2 + DETAIL_CALLOUT_GAP_MM;
            let width = text_width(font, title)?;
            let start = [cx + reach, cy + reach];
            let reach_lines = 2 * callouts.len() + DETAIL_CALLOUT_SEARCH_LINES;
            let candidates = (0..=reach_lines).flat_map(|step| {
                let offset = step as f64 * DETAIL_CALLOUT_LINE_MM;
                let up = [start[0], start[1] + offset];
                let down = [start[0], start[1] - offset];
                if step == 0 { vec![up] } else { vec![up, down] }
            });
            let origin = clear_text_origin(start, width, candidates, &callouts, &drawn);
            callouts.push([
                origin[0],
                origin[1],
                origin[0] + width,
                origin[1] + DETAIL_CALLOUT_LINE_MM,
            ]);
            let text = text_fills(font, title, origin)?;
            drawn.extend(contour_strokes(&text));
            callout_fills.extend(text);
        }
        layers.push(SheetLayer {
            class: "detailmark",
            data_view: Some(detail.id.to_string()),
            data_drafting: None,
            dash: None,
            strokes: normalized(mark)?,
            fills: std::mem::take(&mut callout_fills),
        });
    }
    // Drawn objects on visible layers sit above the views they annotate.
    for layer in drafting_layers(drawing, font)? {
        layers.push(SheetLayer {
            class: "drafting",
            data_view: None,
            data_drafting: Some(layer.id),
            dash: dash_array(layer.line_type),
            strokes: layer.strokes,
            fills: layer.fills,
        });
    }
    layers.push(SheetLayer {
        class: "viewtitle",
        data_view: Some(spec.view.id.to_string()),
        data_drafting: None,
        dash: None,
        strokes: Vec::new(),
        fills: primary_title,
    });
    // Every stroke must lie inside the frame; content that does not fit refuses instead
    // of being silently rescaled or clipped.
    for [x, y] in layers
        .iter()
        .flat_map(|layer| {
            layer
                .strokes
                .iter()
                .flat_map(|stroke| [stroke[0], stroke[1]])
                .chain(layer.fills.iter().flatten().copied())
        })
        .chain(
            groups
                .iter()
                .flatten()
                .flat_map(|stroke| [stroke[0], stroke[1]]),
        )
        .chain(label_fills.iter().flatten().copied())
    {
        if x < inset || x > inner_x || y < inset || y > inner_y {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "drawing_sheet",
                "drawing content does not fit the sheet frame",
            ));
        }
    }
    // Nor may any content stroke cross the title block's interior: a view, its annotation or
    // a drafting object drawn over the block refuses like content beyond the frame (issue
    // 546). Segments are clipped against the block, since a stroke can cross it with both
    // ends outside; touching the block's border is allowed. A text's glyph contours
    // contribute their polygon edges the same way.
    let block_box = [[block_x, inset], [inner_x, inset + TITLE_BLOCK_HEIGHT_MM]];
    let overlaps_block = layers
        .iter()
        .filter(|layer| !matches!(layer.class, "frame" | "titleblock"))
        .flat_map(|layer| {
            layer
                .strokes
                .iter()
                .copied()
                .chain(contour_strokes(&layer.fills))
        })
        .chain(groups.iter().flatten().copied())
        .chain(contour_strokes(&label_fills))
        .any(|stroke| crosses_interior(stroke, block_box));
    if overlaps_block {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "drawing_sheet",
            "drawing content overlaps the title block",
        ));
    }

    let metadata = format!(
        "{SHEET_EXPORT_CONTRACT} drawing={} version={} sheet={} source_revision={} \
         source_manifest={} scale_denominator={}{}",
        escape(&spec.id.to_string()),
        escape(&version.to_string()),
        sheet.size.as_str(),
        escape(&spec.source.revision.to_string()),
        escape(&spec.source.manifest.to_string()),
        spec.view.scale_denominator,
        // A single-member document keeps its exact metadata line; an assembly subject
        // names its subject count beside the rest.
        if spec.subjects.is_empty() {
            String::new()
        } else {
            format!(" subjects={}", spec.subjects.len())
        },
    );
    Ok(SheetLayout {
        width_mm,
        height_mm,
        metadata,
        layers,
        primary: groups,
        label_fills,
    })
}

/// Renders the exact resolved published geometry of every view as deterministic vector
/// sheet SVG bytes, upright in SVG's Y-down space: strokes for geometry, filled glyph
/// paths for text drawn from `font`. The document must carry an admitted sheet and fully
/// resolved views; anything unresolved, out of the frame or over the byte cap refuses.
/// Every view is annotated below its geometry with its title and display scale, and every
/// drawn object on a visible layer renders on the sheet.
#[allow(clippy::too_many_arguments)]
pub fn export_svg(
    drawing: &Drawing,
    version: DocumentVersionId,
    primary: &Projection,
    primary_members: &MembersProjection,
    placed_members: &[MembersProjection],
    section_members: &[MembersSectionProjection],
    detail_members: &[MembersDetailProjection],
    marks: &BTreeMap<ElementId, String>,
    font: DrawingFont,
) -> Result<Vec<u8>, CommandError> {
    // A stored revision with a now-undrawable name, title or title block exports as blanks;
    // refuse the drawn surface honestly instead (visual audit finding 11).
    drawing.ensure_drawable_text()?;
    let layout = layout(
        drawing,
        version,
        primary,
        primary_members,
        placed_members,
        section_members,
        detail_members,
        marks,
        font,
    )?;
    let spec = drawing.spec();
    let mut text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <svg xmlns=\"http://www.w3.org/2000/svg\" version=\"1.1\" width=\"{:.2}mm\" \
         height=\"{:.2}mm\" viewBox=\"0 0 {:.2} {:.2}\">\n\
         <title>{}</title>\n<metadata>{}</metadata>\n\
         <g fill=\"none\" stroke=\"#000000\" stroke-width=\"0.25\" stroke-linecap=\"round\">\n",
        layout.width_mm,
        layout.height_mm,
        layout.width_mm,
        layout.height_mm,
        escape(&spec.name),
        layout.metadata,
    );
    for layer in &layout.layers {
        if !layer.strokes.is_empty() {
            text.push_str(&path_element(
                layer.class,
                layer_key(layer),
                layer.dash,
                &layer.strokes,
                layout.height_mm,
            ));
        }
        if !layer.fills.is_empty() {
            text.push_str(&fill_element(
                layer.class,
                layer_key(layer),
                &layer.fills,
                layout.height_mm,
            ));
        }
    }
    let [body, extension, line, arrows] = layout.primary;
    let top = layout.height_mm;
    text.push_str(&format!(
        "<path class=\"body\" d=\"{}\"/>\n<path class=\"extension\" d=\"{}\"/>\n\
         <path class=\"dimension\" d=\"{}\"/>\n<path class=\"arrow\" d=\"{}\"/>\n",
        path(&flipped_about(body, top)),
        path(&flipped_about(extension, top)),
        path(&flipped_about(line, top)),
        path(&flipped_about(arrows, top)),
    ));
    text.push_str(&fill_element("label", None, &layout.label_fills, top));
    text.push_str("</g>\n</svg>\n");
    if text.len() > MAX_EXPORT_BYTES {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "drawing_sheet",
            "the exported sheet exceeds its byte cap",
        ));
    }
    Ok(text.into_bytes())
}

/// Renders the exact resolved published sheet as a deterministic vector PDF on the sheet's
/// own paper: the same fixed sheet the SVG surface renders, with the frame, the title
/// block, every resolved view and every drawn object on a visible layer. Text draws as
/// filled glyph paths from `font`. Anything unresolved, out of the frame or over the byte
/// cap refuses.
#[allow(clippy::too_many_arguments)]
pub fn export_pdf(
    drawing: &Drawing,
    version: DocumentVersionId,
    primary: &Projection,
    primary_members: &MembersProjection,
    placed_members: &[MembersProjection],
    section_members: &[MembersSectionProjection],
    detail_members: &[MembersDetailProjection],
    marks: &BTreeMap<ElementId, String>,
    font: DrawingFont,
) -> Result<Vec<u8>, CommandError> {
    // A stored revision with a now-undrawable name, title or title block exports as blanks;
    // refuse the drawn surface honestly instead (visual audit finding 11).
    drawing.ensure_drawable_text()?;
    let layout = layout(
        drawing,
        version,
        primary,
        primary_members,
        placed_members,
        section_members,
        detail_members,
        marks,
        font,
    )?;
    let mut paths: Vec<PagePath> = layout
        .layers
        .iter()
        .map(|layer| PagePath {
            strokes: layer.strokes.clone(),
            dash_mm: layer.dash,
        })
        .collect();
    paths.extend(layout.primary.iter().map(|group| PagePath {
        strokes: group.clone(),
        dash_mm: None,
    }));
    let mut fill_runs: Vec<TextFills> = layout
        .layers
        .iter()
        .map(|layer| layer.fills.clone())
        .chain(std::iter::once(layout.label_fills.clone()))
        .collect();
    fill_runs.retain(|run| !run.is_empty());
    let fills: Vec<PageFill> = fill_runs
        .iter()
        .map(|run| PageFill {
            contours: run.clone(),
        })
        .collect();
    pdf::write_page(
        layout.width_mm,
        layout.height_mm,
        &paths,
        &fills,
        [0.0, 0.0],
        &drawing.spec().name,
        &layout.metadata,
    )
}

/// Whether the segment passes through the open interior of the axis-aligned box `[min, max]`
/// (Liang–Barsky clipping): a segment that only touches the border does not count.
fn crosses_interior(segment: [[f64; 2]; 2], [min, max]: [[f64; 2]; 2]) -> bool {
    let [[x0, y0], [x1, y1]] = segment;
    let (dx, dy) = (x1 - x0, y1 - y0);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, x0 - min[0]),
        (dx, max[0] - x0),
        (-dy, y0 - min[1]),
        (dy, max[1] - y0),
    ] {
        if p == 0.0 {
            // Parallel to this edge: outside or on its line means no interior crossing.
            if q <= 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    if t0 >= t1 {
        return false;
    }
    // The clipped piece lies inside the closed box; it crosses the interior unless it runs
    // along the border, which its midpoint decides.
    let t = 0.5 * (t0 + t1);
    let (mx, my) = (x0 + t * dx, y0 + t * dy);
    mx > min[0] && mx < max[0] && my > min[1] && my < max[1]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::drawing::projection::{
        AssemblyUnresolved, BodyProjection, DimensionGeometry, DimensionProjection, MemberBody,
        MemberSection, MembersDetailGeometry, MembersDetailProjection, MembersProjection,
        MembersSectionProjection, ProjectedEdge, UnresolvedReason,
    };
    use crate::drawing::{
        CutSide, DEFAULT_SCALE_DENOMINATOR, DetailSpec, DimensionSpec, Drawing, DrawingSpec,
        MAX_SUBJECTS, Plane, SectionSpec, SourceModelPin, ViewSpec,
    };

    // These tests pin the default drawing font's bytes; a choice test lives in the font
    // module, where the choice is made.
    #[allow(clippy::too_many_arguments)]
    fn export_svg(
        drawing: &Drawing,
        version: DocumentVersionId,
        primary: &Projection,
        primary_members: &MembersProjection,
        placed_members: &[MembersProjection],
        section_members: &[MembersSectionProjection],
        detail_members: &[MembersDetailProjection],
        marks: &BTreeMap<ElementId, String>,
    ) -> Result<Vec<u8>, CommandError> {
        super::export_svg(
            drawing,
            version,
            primary,
            primary_members,
            placed_members,
            section_members,
            detail_members,
            marks,
            DrawingFont::Liberation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn export_pdf(
        drawing: &Drawing,
        version: DocumentVersionId,
        primary: &Projection,
        primary_members: &MembersProjection,
        placed_members: &[MembersProjection],
        section_members: &[MembersSectionProjection],
        detail_members: &[MembersDetailProjection],
        marks: &BTreeMap<ElementId, String>,
    ) -> Result<Vec<u8>, CommandError> {
        super::export_pdf(
            drawing,
            version,
            primary,
            primary_members,
            placed_members,
            section_members,
            detail_members,
            marks,
            DrawingFont::Liberation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn layout(
        drawing: &Drawing,
        version: DocumentVersionId,
        primary: &Projection,
        primary_members: &MembersProjection,
        placed_members: &[MembersProjection],
        section_members: &[MembersSectionProjection],
        detail_members: &[MembersDetailProjection],
        marks: &BTreeMap<ElementId, String>,
    ) -> Result<SheetLayout, CommandError> {
        super::layout(
            drawing,
            version,
            primary,
            primary_members,
            placed_members,
            section_members,
            detail_members,
            marks,
            DrawingFont::Liberation,
        )
    }
    use crate::query::feature::FeatureId;
    use beamcraft_model::digest::ContentDigest;
    use beamcraft_model::id::{
        DimensionId, DrawingId, DrawingViewId, ElementId, ProjectId, RevisionId,
    };
    use beamcraft_model::sheet::{Sheet, SheetFrame, SheetSpec, TitleBlock};

    const A: &str = "01900000-0000-7000-8000-000000000001";
    const B: &str = "01900000-0000-7000-8000-000000000002";
    const C: &str = "01900000-0000-7000-8000-000000000003";
    const D: &str = "01900000-0000-7000-8000-000000000004";
    const MEMBER: &str = "01900000-0000-7000-8000-000000000005";
    const SUBJECT: &str = "01900000-0000-7000-8000-000000000006";

    fn sheet(size: Sheet) -> SheetSpec {
        SheetSpec {
            size,
            frame: SheetFrame { inset_mm: 10.0 },
            title: TitleBlock {
                project: "Bridge".to_owned(),
                author: "Drafter".to_owned(),
            },
        }
    }

    fn sheet_drawing(size: Sheet, placed: &[&str]) -> Drawing {
        Drawing::admit(DrawingSpec {
            id: DrawingId::parse(A).unwrap(),
            name: "Member drawing".to_owned(),
            source: SourceModelPin {
                project: ProjectId::parse(A).unwrap(),
                revision: RevisionId::parse(B).unwrap(),
                manifest: ContentDigest::from_bytes([1; 32]),
                schema: ContentDigest::from_bytes([2; 32]),
                generation: 42,
            },
            member: ElementId::parse(MEMBER).unwrap(),
            subjects: Vec::new(),
            view: ViewSpec {
                id: DrawingViewId::parse(B).unwrap(),
                plane: Plane::Front,
                scale_denominator: DEFAULT_SCALE_DENOMINATOR,
                paper_origin_mm: [30.0, 140.0],
                title: None,
            },
            dimension: DimensionSpec {
                id: DimensionId::parse(C).unwrap(),
                anchors: ["v.x0.y0.z0", "v.x0.y0.z1"]
                    .map(|role| FeatureId::parse(&format!("fid1:{MEMBER}:member:{role}")).unwrap()),
                paper_offset_mm: 10.0,
                decimal_places: 0,
            },
            drafting: Vec::new(),
            views: placed
                .iter()
                .map(|id| ViewSpec {
                    id: DrawingViewId::parse(id).unwrap(),
                    plane: Plane::Top,
                    scale_denominator: DEFAULT_SCALE_DENOMINATOR,
                    paper_origin_mm: [60.0, 140.0],
                    title: None,
                })
                .collect(),
            sections: Vec::new(),
            details: Vec::new(),
            sheet: Some(sheet(size)),
            layers: Vec::new(),
        })
        .unwrap()
    }

    fn projection() -> Projection {
        Projection {
            body: BodyProjection::Resolved(vec![ProjectedEdge {
                feature: FeatureId::parse(&format!("fid1:{MEMBER}:member:e.x0.y0")).unwrap(),
                paper_mm: [[35.0, 145.0], [45.0, 145.0]],
            }]),
            dimension: DimensionProjection::Resolved(DimensionGeometry {
                anchors_paper_mm: [[35.0, 145.0], [45.0, 145.0]],
                line_paper_mm: [[35.0, 155.0], [45.0, 155.0]],
                projected_length_mm: 1000.0,
                label_mm: "1000".to_owned(),
            }),
        }
    }

    fn member_body(paper_mm: [[f64; 2]; 2]) -> MemberBody {
        MemberBody {
            element: ElementId::parse(MEMBER).unwrap(),
            edges: vec![ProjectedEdge {
                feature: FeatureId::parse(&format!("fid1:{MEMBER}:member:e.x0.z0")).unwrap(),
                paper_mm,
            }],
        }
    }

    /// The primary view's members projection: one resolved body for the document member.
    fn primary_members() -> MembersProjection {
        MembersProjection::Resolved(vec![member_body([[35.0, 145.0], [45.0, 145.0]])])
    }

    fn placed_members(origin: [f64; 2]) -> MembersProjection {
        MembersProjection::Resolved(vec![member_body([origin, [origin[0] + 10.0, origin[1]]])])
    }

    /// The member position marks of one export: element id to its mark text.
    fn marks(entries: &[(&str, &str)]) -> BTreeMap<ElementId, String> {
        entries
            .iter()
            .map(|(id, text)| (ElementId::parse(id).unwrap(), (*text).to_owned()))
            .collect()
    }

    #[test]
    fn a_cyrillic_title_block_publishes_and_draws_filled_glyphs() {
        // Issue 826: a Cyrillic title block passes admission, renders as filled glyph
        // paths in the export and reproduces byte-identically across runs; the whole
        // admitted-set inventory stays under the byte cap.
        let fixture = sheet_drawing(Sheet::A4, &[]);
        let mut s = fixture.spec().clone();
        s.sheet.as_mut().unwrap().title.project = "30899-1.3-КМД".to_owned();
        s.sheet.as_mut().unwrap().title.author = "Кузнецов".to_owned();
        let drawing = Drawing::admit(s).unwrap();
        let version = DocumentVersionId::parse(C).unwrap();
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &[],
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        // The fill path is the SECOND titleblock element (the block's stroke path paints
        // first), so the split must reach it: a prefix-only contains would pass on the
        // stroke element alone.
        let fills = text
            .split("<path class=\"titleblock\" d=\"")
            .nth(2)
            .unwrap_or_default();
        assert!(
            fills.contains(" Z") && fills.contains("fill=\"#000000\""),
            "the title block's text paints as fills: {text}"
        );
        assert!(text.contains(" Z"), "{text}");
        assert!(!text.contains("<text"), "{text}");
        let second = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &[],
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            bytes, second,
            "the Cyrillic sheet reproduces byte-identically"
        );
        // The whole admitted-set inventory draws inside the sheet and the cap: the
        // alphabet across the project cell, the digits and punctuation in the author cell.
        let mut s = fixture.spec().clone();
        s.sheet.as_mut().unwrap().title.project = "АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ№".to_owned();
        s.sheet.as_mut().unwrap().title.author = "0123456789 ,.;:/()+ =#&_%-".to_owned();
        let drawing = Drawing::admit(s).unwrap();
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &[],
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(
            bytes.len() <= MAX_EXPORT_BYTES,
            "the whole inventory stays under the cap: {}",
            bytes.len()
        );
    }

    #[test]
    fn the_same_sheet_reproduces_the_same_output() {
        let drawing = sheet_drawing(Sheet::A4, &[D]);
        let version = DocumentVersionId::parse(C).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        let first = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let second = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(first, second);
        assert!(first.len() <= MAX_EXPORT_BYTES);
        let text = std::str::from_utf8(&first).unwrap();
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(text.ends_with("</svg>\n"));
        assert!(text.contains(&format!("version={version} sheet=a4")));
        assert!(text.contains("class=\"frame\""));
        assert!(text.contains("class=\"titleblock\""));
        assert!(text.contains("data-view"));
        // A different sheet size, title field or scale changes the bytes: the output is
        // bound to the whole sheet, not just the strokes.
        assert_ne!(
            export_svg(
                &sheet_drawing(Sheet::A3, &[D]),
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &[],
                &[],
                &BTreeMap::new(),
            )
            .unwrap(),
            first
        );
        let retitled = sheet_drawing(Sheet::A4, &[D]);
        let mut spec = retitled.spec().clone();
        spec.sheet.as_mut().unwrap().title.project = "Harbour".to_owned();
        let retitled = retitled.with_sheet(spec.sheet.clone().unwrap()).unwrap();
        assert_ne!(
            export_svg(
                &retitled,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &[],
                &[],
                &BTreeMap::new()
            )
            .unwrap(),
            first
        );
        // Glyph text of the title block is drawn, not embedded as font text.
        assert!(!text.contains("<text"));
        for hostile in ["<script", "<image", "href", "url(", "@import"] {
            assert!(!text.contains(hostile));
        }
    }

    #[test]
    fn the_sheet_svg_renders_upright_not_mirrored() {
        // Finding 1 of the visual audit: the sheet writer emitted Y-up paper straight
        // into Y-down SVG, so the title block drew at the top and every glyph mirrored.
        // The frame's bottom edge must land at the largest SVG y, the top edge at the
        // smallest: A4 is 210 x 297 mm with a 10 mm inset.
        let drawing = sheet_drawing(Sheet::A4, &[D]);
        let version = DocumentVersionId::parse(C).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        let frame = text
            .split("<path class=\"frame\" d=\"")
            .nth(1)
            .unwrap_or_default();
        let frame = frame.split("/>").next().unwrap_or_default();
        assert!(
            frame.contains("M 10.0000 287.0000 L 200.0000 287.0000"),
            "{frame}"
        );
        // The frame's sides run into each other, so they continue one polyline instead of
        // restarting a subpath at every corner.
        assert!(
            frame.contains("L 200.0000 10.0000 L 10.0000 10.0000"),
            "{frame}"
        );
    }

    #[test]
    fn a_view_title_clears_the_lowest_stroke_of_its_view() {
        // Finding 5: the 3.0 mm gap is smaller than the 3.5 mm glyphs, so the title rose
        // 0.5 mm into the geometry. The title's tallest glyph must stay below the view's
        // lowest stroke: in flipped SVG space the title's closest point sits below the
        // geometry's own edge.
        let base = sheet_drawing(Sheet::A4, &[D]);
        let mut spec = base.spec().clone();
        spec.view.title = Some("ELEVATION".to_owned());
        let drawing = Drawing::admit(spec).unwrap();
        let version = DocumentVersionId::parse(C).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        // The id prints as a UUID, so the prefix must be built: a literal here matched
        // nothing and the test passed vacuously.
        let prefix = format!("<path class=\"viewtitle\" data-view=\"{B}\" d=\"");
        let title = text.split(&prefix).nth(1).unwrap_or_default();
        let title = title.split("\"/>").next().unwrap_or_default();
        assert!(!title.is_empty(), "the primary title draws: {text}");
        // The primary geometry's lowest stroke sits at paper y 145, flipped to svg y 152;
        // the title hangs below the geometry, so even its topmost edge (the smallest svg
        // y among the fill's points) stays under the stroke.
        let numbers: Vec<f64> = title
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect();
        let topmost_title_y = numbers
            .iter()
            .enumerate()
            .filter(|(index, _)| index % 2 == 1)
            .fold(f64::INFINITY, |min, (_, value)| min.min(*value));
        assert!(topmost_title_y >= 152.0, "{title}");
    }

    #[test]
    fn the_title_block_closes_at_the_top_and_divides_after_the_label_column() {
        // Finding 6: the block was open at the top and its only vertical divider sat 30
        // mm from the frame's right edge, so labels and values shared one column and a
        // long project name struck through. The divider follows the label column and the
        // block closes at the top.
        let drawing = sheet_drawing(Sheet::A4, &[D]);
        let version = DocumentVersionId::parse(C).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        let block = text
            .split("<path class=\"titleblock\" d=\"")
            .nth(1)
            .unwrap_or_default();
        let block = block.split("\"/>").next().unwrap_or_default();
        // A4: inner_x 200, block_x 40; the block's top edge sits at paper y 54, flipped
        // to svg y 243.
        assert!(
            block.contains("M 40.0000 243.0000 L 200.0000 243.0000"),
            "{block}"
        );
        // The divider runs after the 30 mm label column: paper x 70, flipped top to
        // bottom of the block.
        assert!(
            block.contains("M 70.0000 287.0000 L 70.0000 243.0000"),
            "{block}"
        );
    }

    #[test]
    fn a_sheet_refuses_unsupported_inputs_instead_of_approximating() {
        let version = DocumentVersionId::parse(C).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        // A document without a sheet keeps the loose-paper export and refuses here.
        let loose = sheet_drawing(Sheet::A4, &[]).without_sheet();
        assert_eq!(
            export_svg(
                &loose,
                version,
                &projection(),
                &primary_members(),
                &[],
                &[],
                &[],
                &BTreeMap::new()
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidArgument
        );
        // Unresolved geometry refuses, for the primary and for a placed view alike.
        let unresolved = Projection {
            body: BodyProjection::Resolved(vec![ProjectedEdge {
                feature: FeatureId::parse(&format!("fid1:{MEMBER}:member:e.x0.y0")).unwrap(),
                paper_mm: [[35.0, 145.0], [45.0, 145.0]],
            }]),
            dimension: DimensionProjection::Unresolved(
                crate::drawing::projection::UnresolvedReason::MissingOwner,
            ),
        };
        let drawing = sheet_drawing(Sheet::A4, &[]);
        assert_eq!(
            export_svg(
                &drawing,
                version,
                &unresolved,
                &primary_members(),
                &[],
                &[],
                &[],
                &BTreeMap::new()
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidArgument
        );
        let drawing = sheet_drawing(Sheet::A4, &[D]);
        assert_eq!(
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &[MembersProjection::Unresolved(AssemblyUnresolved {
                    element: ElementId::parse(MEMBER).unwrap(),
                    reason: UnresolvedReason::MissingOwner,
                })],
                &[],
                &[],
                &BTreeMap::new(),
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidArgument
        );
        // A body count that disagrees with the placed views, sections or details refuses.
        assert_eq!(
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &[],
                &[],
                &[],
                &BTreeMap::new()
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &[section_members(Vec::new(), Vec::new())],
                &[],
                &BTreeMap::new(),
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidArgument
        );
        // Content beyond the frame refuses instead of being clipped.
        let far = vec![placed_members([900.0, 45.0])];
        assert_eq!(
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &far,
                &[],
                &[],
                &BTreeMap::new()
            )
            .unwrap_err()
            .code,
            ErrorCode::LimitExceeded
        );
        // A frame that leaves no room for the title block refuses before drawing.
        let mut tight = drawing.spec().clone();
        tight.sheet.as_mut().unwrap().frame.inset_mm = 100.0;
        let tight = drawing.with_sheet(tight.sheet.unwrap()).unwrap();
        assert_eq!(
            export_svg(
                &tight,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &[],
                &[],
                &BTreeMap::new()
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidArgument
        );
    }

    /// A resolved section projection: the visible-half edges plus the closed cut contour.
    fn section_members(
        edges: Vec<ProjectedEdge>,
        contour: Vec<[f64; 2]>,
    ) -> MembersSectionProjection {
        MembersSectionProjection::Resolved(vec![MemberSection {
            element: ElementId::parse(MEMBER).unwrap(),
            edges,
            cut_paper_mm: contour,
        }])
    }

    /// A resolved detail projection over the given mapped edges.
    fn detail_members(edges: Vec<ProjectedEdge>) -> MembersDetailProjection {
        MembersDetailProjection::Resolved(MembersDetailGeometry {
            members: vec![MemberBody {
                element: ElementId::parse(MEMBER).unwrap(),
                edges,
            }],
            region_center_mm: [70.0, 145.0],
            region_radius_mm: 5.0,
        })
    }

    fn section_spec(id: &str, title: Option<&str>) -> SectionSpec {
        SectionSpec {
            id: DrawingViewId::parse(id).unwrap(),
            plane: Plane::Right,
            cut_mm: 1500.0,
            side: CutSide::Positive,
            scale_denominator: 20.0,
            paper_origin_mm: [90.0, 140.0],
            title: title.map(str::to_owned),
        }
    }

    fn detail_spec(id: &str, parent: &str, title: Option<&str>) -> DetailSpec {
        DetailSpec {
            id: DrawingViewId::parse(id).unwrap(),
            parent: DrawingViewId::parse(parent).unwrap(),
            center_paper_mm: [15.0, 20.0],
            radius_mm: 5.0,
            scale_denominator: 20.0,
            paper_origin_mm: [120.0, 140.0],
            title: title.map(str::to_owned),
        }
    }

    fn section_edge(x: f64, y: f64) -> ProjectedEdge {
        ProjectedEdge {
            feature: FeatureId::parse(&format!("fid1:{MEMBER}:member:e.x0.y0")).unwrap(),
            paper_mm: [[x, y], [x + 10.0, y]],
        }
    }

    #[test]
    fn every_view_is_annotated_with_its_title_and_display_scale() {
        let version = DocumentVersionId::parse(C).unwrap();
        const SECTION: &str = "01900000-0000-7000-8000-000000000341";
        const DETAIL: &str = "01900000-0000-7000-8000-000000000342";
        let base = sheet_drawing(Sheet::A4, &[D]);
        let mut s = base.spec().clone();
        s.view.title = Some("FRONT".to_owned());
        s.views[0].title = Some("PLAN".to_owned());
        s.sections = vec![section_spec(SECTION, Some("SECTION A-A"))];
        s.details = vec![detail_spec(DETAIL, B, None)];
        let drawing = Drawing::admit(s).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        let sections = vec![section_members(
            vec![section_edge(95.0, 145.0)],
            vec![[95.0, 142.0], [105.0, 142.0], [105.0, 148.0]],
        )];
        let details = vec![detail_members(vec![section_edge(125.0, 145.0)])];
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &sections,
            &details,
            &BTreeMap::new(),
        )
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        // Every view — primary, placed, section and detail — carries one annotation path.
        assert_eq!(text.matches("class=\"viewtitle\"").count(), 4);
        for id in [B, D, SECTION, DETAIL] {
            assert!(text.contains(&format!("data-view=\"{id}\"")), "{id}");
        }
        // The same document renders the same bytes; an annotation change moves them.
        assert_eq!(
            bytes,
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &sections,
                &details,
                &BTreeMap::new(),
            )
            .unwrap()
        );
        let mut retitled = drawing.spec().clone();
        retitled.views[0].title = Some("PLAN VIEW".to_owned());
        let retitled = Drawing::admit(retitled).unwrap();
        assert_ne!(
            export_svg(
                &retitled,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &sections,
                &details,
                &BTreeMap::new(),
            )
            .unwrap(),
            bytes
        );
        // A scale change alone moves the annotation bytes of exactly that view: the same
        // resolved geometry under a different declared scale annotates differently.
        let mut scaled = drawing.spec().clone();
        scaled.sections[0].scale_denominator = 10.0;
        let scaled = Drawing::admit(scaled).unwrap();
        assert_ne!(
            export_svg(
                &scaled,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &sections,
                &details,
                &BTreeMap::new(),
            )
            .unwrap(),
            bytes
        );
        // Unresolved derived views refuse exactly like unresolved placed views.
        for refusal in [
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &[MembersSectionProjection::Unresolved(AssemblyUnresolved {
                    element: ElementId::parse(MEMBER).unwrap(),
                    reason: UnresolvedReason::MissingOwner,
                })],
                &details,
                &BTreeMap::new(),
            ),
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &sections,
                &[MembersDetailProjection::Unresolved(AssemblyUnresolved {
                    element: ElementId::parse(MEMBER).unwrap(),
                    reason: UnresolvedReason::MissingOwner,
                })],
                &BTreeMap::new(),
            ),
        ] {
            assert_eq!(refusal.unwrap_err().code, ErrorCode::InvalidArgument);
        }
        // An empty resolved section (the cut misses the member box) still annotates,
        // at the view origin instead of a fabricated bound.
        let empty = vec![section_members(Vec::new(), Vec::new())];
        let mut origin_based = drawing.spec().clone();
        origin_based.details = Vec::new();
        let origin_based = Drawing::admit(origin_based).unwrap();
        let annotated = export_svg(
            &origin_based,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &empty,
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(
            String::from_utf8(annotated)
                .unwrap()
                .contains(&format!("data-view=\"{SECTION}\""))
        );
    }

    #[test]
    fn an_annotation_outside_the_frame_refuses_instead_of_clipping() {
        let version = DocumentVersionId::parse(C).unwrap();
        // The body stroke sits inside the frame, but its annotation line below falls outside.
        let drawing = sheet_drawing(Sheet::A4, &[D]);
        let near = vec![placed_members([65.0, 12.0])];
        assert_eq!(
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &near,
                &[],
                &[],
                &BTreeMap::new()
            )
            .unwrap_err()
            .code,
            ErrorCode::LimitExceeded
        );
    }

    /// Issue 546: a detail whose body clears the A4 title block (x 40..200, y 10..54) but
    /// whose annotation, 5 mm under its lowest stroke, lands inside the block refuses like
    /// content beyond the frame; lifted clear, the same detail exports.
    #[test]
    fn an_annotation_inside_the_title_block_refuses_instead_of_overlapping() {
        let version = DocumentVersionId::parse(C).unwrap();
        const DETAIL: &str = "01900000-0000-7000-8000-000000000343";
        let base = sheet_drawing(Sheet::A4, &[D]);
        let mut s = base.spec().clone();
        s.details = vec![detail_spec(DETAIL, B, Some("DET-1"))];
        let drawing = Drawing::admit(s).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        let low = vec![detail_members(vec![section_edge(125.0, 58.0)])];
        assert_eq!(
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &[],
                &low,
                &BTreeMap::new()
            )
            .unwrap_err()
            .code,
            ErrorCode::LimitExceeded
        );
        assert_eq!(
            export_pdf(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &[],
                &low,
                &BTreeMap::new()
            )
            .unwrap_err()
            .code,
            ErrorCode::LimitExceeded
        );
        let clear = vec![detail_members(vec![section_edge(125.0, 70.0)])];
        assert!(
            export_svg(
                &drawing,
                version,
                &projection(),
                &primary_members(),
                &bodies,
                &[],
                &clear,
                &BTreeMap::new(),
            )
            .is_ok()
        );
    }

    #[test]
    fn the_primary_title_clears_the_dimension_hanging_under_the_view() {
        // Visual audit finding 9: the title cleared the body only, so a dimension under
        // the view boxed the title between its extension lines. The annotation now clears
        // the whole dimension group: extension lines, line, arrows and the dimension's
        // own label beneath the line.
        let base = sheet_drawing(Sheet::A4, &[]);
        let mut spec = base.spec().clone();
        spec.view.title = Some("ELEVATION".to_owned());
        let drawing = Drawing::admit(spec).unwrap();
        let version = DocumentVersionId::parse(C).unwrap();
        let mut projected = projection();
        if let DimensionProjection::Resolved(geometry) = &mut projected.dimension {
            // The dimension hangs under the body (paper y 145): the line at 135, its
            // label glyphs below the line around paper y 130.
            geometry.anchors_paper_mm = [[35.0, 145.0], [45.0, 145.0]];
            geometry.line_paper_mm = [[35.0, 135.0], [45.0, 135.0]];
        }
        let bytes = export_svg(
            &drawing,
            version,
            &projected,
            &primary_members(),
            &[],
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        // The id prints as a UUID, so the prefix must be built: a literal here matched
        // nothing and the test passed vacuously while the label regressed.
        let prefix = format!("<path class=\"viewtitle\" data-view=\"{B}\" d=\"");
        let title = text.split(&prefix).nth(1).unwrap_or_default();
        let title = title.split("\"/>").next().unwrap_or_default();
        // Paper y 130 is the dimension label's lowest reach; in flipped SVG space the
        // title must sit entirely below it.
        let numbers: Vec<f64> = title
            .split_whitespace()
            .filter_map(|token| token.parse::<f64>().ok())
            .collect();
        let highest_title_y = numbers
            .iter()
            .enumerate()
            .filter(|(index, _)| index % 2 == 1)
            .fold(f64::INFINITY, |min, (_, value)| min.min(*value));
        assert!(
            highest_title_y >= 297.0 - 130.0,
            "the title clears the dimension group: {title}"
        );
    }

    #[test]
    fn a_detail_draws_its_boundary_and_marks_its_region_on_the_parent() {
        // Visual audit finding 8: the detail drew a bare fragment with no region circle
        // on the parent and no boundary. The detail carries its region's ring, and the
        // sheet draws the callout circle on the parent at the detail's own region.
        let version = DocumentVersionId::parse(C).unwrap();
        const DETAIL: &str = "01900000-0000-7000-8000-000000000342";
        let base = sheet_drawing(Sheet::A4, &[D]);
        let mut s = base.spec().clone();
        s.details = vec![detail_spec(DETAIL, B, Some("DET-1"))];
        let drawing = Drawing::admit(s).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        let details = vec![detail_members(vec![section_edge(125.0, 145.0)])];
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &[],
            &details,
            &BTreeMap::new(),
        )
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        // The parent-side callout circle keyed to the detail.
        assert!(
            text.contains(&format!("class=\"detailmark\" data-view=\"{DETAIL}\"")),
            "{text}"
        );
        // The parent-side mark carries the detail's name beside the circle: the circle
        // paints as the stroke path and the name as the layer's filled glyph path.
        let prefix = format!("<path class=\"detailmark\" data-view=\"{DETAIL}\" d=\"");
        let mut parts = text.split(&prefix);
        assert!(
            parts.next().is_some(),
            "the circle stroke path draws: {text}"
        );
        let mark = parts.next().unwrap_or_default();
        let mark = mark.split("\"/>").next().unwrap_or_default();
        let circle_only = circle_strokes([0.0, 0.0], 5.0)
            .map(|c| c.len())
            .unwrap_or(0);
        assert!(
            mark.matches(" L ").count() >= circle_only - 1,
            "the circle strokes draw: {mark}"
        );
        let fills = parts.next().unwrap_or_default();
        let fills = fills.split("\"/>").next().unwrap_or_default();
        assert!(
            fills.contains(" Z"),
            "the callout names the detail beside its circle: {fills}"
        );
        // The detail's own boundary ring: its body layer holds the mapped circle, at
        // least the 16-chord floor of the tessellation.
        let body = text
            .split(&format!("<path class=\"body\" data-view=\"{DETAIL}\" d=\""))
            .nth(1)
            .unwrap_or_default();
        let body = body.split("\"/>").next().unwrap_or_default();
        assert!(
            body.matches(" L ").count() >= 16,
            "the boundary ring is in the detail's body: {body}"
        );
    }

    #[test]
    fn two_details_of_one_region_stack_their_callouts() {
        // Two details of the same region wrote their names over each other on the parent:
        // the second callout steps up a line, so both stay readable.
        let version = DocumentVersionId::parse(C).unwrap();
        const FIRST: &str = "01900000-0000-7000-8000-000000000343";
        const SECOND: &str = "01900000-0000-7000-8000-000000000344";
        let base = sheet_drawing(Sheet::A4, &[D]);
        let mut s = base.spec().clone();
        let mut second = detail_spec(SECOND, B, Some("DET-2"));
        second.paper_origin_mm = [120.0, 60.0];
        s.details = vec![detail_spec(FIRST, B, Some("DET-1")), second];
        let drawing = Drawing::admit(s).unwrap();
        let bodies = vec![placed_members([65.0, 145.0])];
        let details = vec![
            detail_members(vec![section_edge(125.0, 145.0)]),
            detail_members(vec![section_edge(125.0, 65.0)]),
        ];
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &[],
            &details,
            &BTreeMap::new(),
        )
        .unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        // Both marks share one circle; the second name sits a line further from it: the
        // names' filled glyph paths (one per layer) sit on different lines, whatever the
        // SVG's y direction.
        let low_of = |id: &str| -> f64 {
            let mark = text
                .split(&format!(
                    "<path class=\"detailmark\" data-view=\"{id}\" d=\""
                ))
                .nth(2)
                .unwrap_or_default();
            let mark = mark.split("\"/>").next().unwrap_or_default();
            let numbers: Vec<f64> = mark
                .split(|c: char| c == ' ' || c == ',' || c.is_ascii_alphabetic())
                .filter_map(|t| t.parse().ok())
                .collect();
            let ys: Vec<f64> = numbers
                .chunks(2)
                .filter_map(|p| p.get(1).copied())
                .collect();
            ys.iter().copied().fold(f64::INFINITY, f64::min)
        };
        assert!(
            (low_of(SECOND) - low_of(FIRST)).abs() >= 3.5,
            "the two callouts sit on different lines: {} vs {}",
            low_of(FIRST),
            low_of(SECOND)
        );
    }

    #[test]
    fn a_detail_callout_steps_off_a_line_that_would_strike_through_it() {
        // The name beside a detail's circle landed on the parent's body edge, which struck
        // through the text: the callout moves to a line clear of every drawn stroke.
        let version = DocumentVersionId::parse(C).unwrap();
        const DETAIL: &str = "01900000-0000-7000-8000-000000000345";
        let base = sheet_drawing(Sheet::A4, &[D]);
        let mut s = base.spec().clone();
        s.details = vec![detail_spec(DETAIL, B, Some("DET B"))];
        let drawing = Drawing::admit(s).unwrap();
        // The placed view's edge runs right through where the callout starts: the circle
        // is centred at (15, 20) with radius 5, so the name starts near (19.5, 24.5).
        let edge = [[12.0, 26.0], [40.0, 26.0]];
        let bodies = vec![MembersProjection::Resolved(vec![MemberBody {
            element: ElementId::parse(MEMBER).unwrap(),
            edges: vec![ProjectedEdge {
                feature: FeatureId::parse(&format!("fid1:{MEMBER}:member:e.x0.z0")).unwrap(),
                paper_mm: edge,
            }],
        }])];
        let details = vec![detail_members(vec![section_edge(125.0, 145.0)])];
        let layout = layout(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &bodies,
            &[],
            &details,
            &BTreeMap::new(),
        )
        .unwrap();
        let mark = layout
            .layers
            .iter()
            .find(|layer| layer.class == "detailmark")
            .unwrap();
        // The name's glyph contours are those off the circle.
        let off_circle = |[x, y]: [f64; 2]| ((x - 15.0).powi(2) + (y - 20.0).powi(2)).sqrt() > 5.5;
        let text: Vec<[f64; 2]> = mark
            .fills
            .iter()
            .flatten()
            .copied()
            .filter(|point| off_circle(*point))
            .collect();
        assert!(!text.is_empty(), "the callout carries its name");
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for point in &text {
            low = [low[0].min(point[0]), low[1].min(point[1])];
            high = [high[0].max(point[0]), high[1].max(point[1])];
        }
        assert!(
            !crosses_interior(edge, [low, high]),
            "the body edge strikes through the callout {low:?}..{high:?}"
        );
    }

    #[test]
    fn an_assembly_sheet_draws_every_member_and_marks_the_marked_ones() {
        let version = DocumentVersionId::parse(C).unwrap();
        let base = sheet_drawing(Sheet::A4, &[D]);
        let mut s = base.spec().clone();
        s.subjects = vec![ElementId::parse(SUBJECT).unwrap()];
        let drawing = Drawing::admit(s).unwrap();
        // One members projection carrying both members side by side.
        let two = |a: [f64; 2], b: [f64; 2]| {
            MembersProjection::Resolved(vec![
                member_body([a, [a[0] + 10.0, a[1]]]),
                MemberBody {
                    element: ElementId::parse(SUBJECT).unwrap(),
                    edges: vec![ProjectedEdge {
                        feature: FeatureId::parse(&format!("fid1:{SUBJECT}:member:e.x0.z0"))
                            .unwrap(),
                        paper_mm: [b, [b[0] + 10.0, b[1]]],
                    }],
                },
            ])
        };
        let primary = two([35.0, 145.0], [55.0, 145.0]);
        let placed = vec![two([65.0, 145.0], [85.0, 145.0])];
        let named = marks(&[(MEMBER, "B1"), (SUBJECT, "B2")]);
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &primary,
            &placed,
            &[],
            &[],
            &named,
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        // The metadata names the assembly subject, and both views carry their members'
        // marks: the primary view and the placed view each draw one membermark layer.
        assert!(text.contains("subjects=1"), "{text}");
        assert!(
            text.contains(&format!("class=\"membermark\" data-view=\"{B}\"")),
            "{text}"
        );
        assert!(
            text.contains(&format!("class=\"membermark\" data-view=\"{D}\"")),
            "{text}"
        );
        // Without marks nothing is fabricated: no membermark layer draws.
        let unmarked = export_svg(
            &drawing,
            version,
            &projection(),
            &primary,
            &placed,
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(!String::from_utf8(unmarked).unwrap().contains("membermark"));
        // A single-member document keeps its exact metadata line.
        let single = sheet_drawing(Sheet::A4, &[D]);
        let single_placed = vec![placed_members([65.0, 145.0])];
        let single_bytes = export_svg(
            &single,
            version,
            &projection(),
            &primary_members(),
            &single_placed,
            &[],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let single_text = String::from_utf8(single_bytes).unwrap();
        assert!(!single_text.contains("subjects="), "{single_text}");
    }

    #[test]
    fn two_member_marks_of_the_same_bounds_step_apart() {
        // Two members whose projected boxes coincide would write their marks over each
        // other: the second steps up one text line, like stacked detail callouts.
        let version = DocumentVersionId::parse(C).unwrap();
        let drawing = sheet_drawing(Sheet::A4, &[]);
        let overlapping = MembersProjection::Resolved(vec![
            member_body([[35.0, 145.0], [45.0, 145.0]]),
            MemberBody {
                element: ElementId::parse(SUBJECT).unwrap(),
                edges: vec![ProjectedEdge {
                    feature: FeatureId::parse(&format!("fid1:{SUBJECT}:member:e.x0.z0")).unwrap(),
                    paper_mm: [[35.0, 145.0], [45.0, 145.0]],
                }],
            },
        ]);
        let named = marks(&[(MEMBER, "B1"), (SUBJECT, "B2")]);
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &overlapping,
            &[],
            &[],
            &[],
            &named,
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let mark = text
            .split(&format!(
                "<path class=\"membermark\" data-view=\"{B}\" d=\""
            ))
            .nth(1)
            .unwrap_or_default();
        let mark = mark.split("\"/>").next().unwrap_or_default();
        let numbers: Vec<f64> = mark
            .split(|c: char| c == ' ' || c == ',' || c.is_ascii_alphabetic())
            .filter_map(|t| t.parse().ok())
            .collect();
        let ys: Vec<f64> = numbers
            .chunks(2)
            .filter_map(|p| p.get(1).copied())
            .collect();
        let high = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let low = ys.iter().copied().fold(f64::INFINITY, f64::min);
        // Two text lines: the vertical extent spans more than one glyph height.
        assert!(
            high - low >= GLYPH_HEIGHT_MM + 1.0,
            "the marks step apart: {high}..{low}"
        );
    }

    #[test]
    fn a_cyrillic_member_mark_draws_and_an_undrawable_one_refuses() {
        // A mark the admitted set cannot draw would advance a blank gap and the export
        // would silently lie about its content: the drawn surface refuses, typed. A
        // Cyrillic mark draws (issue 826).
        let version = DocumentVersionId::parse(C).unwrap();
        let drawing = sheet_drawing(Sheet::A4, &[]);
        let named = marks(&[(MEMBER, "Б1")]);
        export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &[],
            &[],
            &[],
            &named,
        )
        .expect("the Cyrillic mark draws");
        let named = marks(&[(MEMBER, "Б1Ω")]);
        let refusal = export_svg(
            &drawing,
            version,
            &projection(),
            &primary_members(),
            &[],
            &[],
            &[],
            &named,
        )
        .unwrap_err();
        assert_eq!(refusal.code, ErrorCode::InvalidArgument);
        assert_eq!(refusal.field, "drawing_sheet");
    }

    #[test]
    fn seventeen_marks_of_one_corner_step_onto_distinct_lines() {
        // The placed table is shared across views and the search grows with the marks
        // already placed, so every marked member of one corner finds its own line: none
        // of the seventeen names draws over another.
        let version = DocumentVersionId::parse(C).unwrap();
        let drawing = sheet_drawing(Sheet::A4, &[]);
        let crowd: Vec<MemberBody> = std::iter::once(member_body([[35.0, 145.0], [45.0, 145.0]]))
            .chain((0..MAX_SUBJECTS as u64).map(|index| MemberBody {
                element: ElementId::parse(&format!("019e0000-0000-7000-8000-{index:012}")).unwrap(),
                edges: vec![ProjectedEdge {
                    feature: FeatureId::parse(&format!(
                        "fid1:019e0000-0000-7000-8000-{index:012}:member:e.x0.z0"
                    ))
                    .unwrap(),
                    paper_mm: [[35.0, 145.0], [45.0, 145.0]],
                }],
            }))
            .collect();
        let named: BTreeMap<ElementId, String> =
            std::iter::once((ElementId::parse(MEMBER).unwrap(), "B1".to_owned()))
                .chain((0..MAX_SUBJECTS as u64).map(|index| {
                    (
                        ElementId::parse(&format!("019e0000-0000-7000-8000-{index:012}")).unwrap(),
                        format!("B{}", index + 2),
                    )
                }))
                .collect();
        let bytes = export_svg(
            &drawing,
            version,
            &projection(),
            &MembersProjection::Resolved(crowd),
            &[],
            &[],
            &[],
            &named,
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let mark = text
            .split(&format!(
                "<path class=\"membermark\" data-view=\"{B}\" d=\""
            ))
            .nth(1)
            .unwrap_or_default();
        let mark = mark.split("\"/>").next().unwrap_or_default();
        let numbers: Vec<f64> = mark
            .split(|c: char| c == ' ' || c == ',' || c.is_ascii_alphabetic())
            .filter_map(|t| t.parse().ok())
            .collect();
        let ys: Vec<f64> = numbers
            .chunks(2)
            .filter_map(|p| p.get(1).copied())
            .collect();
        // Sixteen line pitches plus one glyph height: any shared line undercuts the span.
        let high = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let low = ys.iter().copied().fold(f64::INFINITY, f64::min);
        assert!(
            high - low >= MAX_SUBJECTS as f64 * DETAIL_CALLOUT_LINE_MM + GLYPH_HEIGHT_MM,
            "every mark sits on its own line: {high}..{low}"
        );
    }

    #[test]
    fn only_a_crossing_of_the_open_box_counts_as_an_overlap() {
        let b = [[40.0, 10.0], [200.0, 54.0]];
        // Both ends outside, crossing the interior.
        assert!(crosses_interior([[30.0, 30.0], [210.0, 30.0]], b));
        // Entirely inside.
        assert!(crosses_interior([[50.0, 20.0], [60.0, 20.0]], b));
        // Along the top border, touching a corner, and fully outside.
        assert!(!crosses_interior([[40.0, 54.0], [200.0, 54.0]], b));
        assert!(!crosses_interior([[30.0, 64.0], [50.0, 54.0]], b));
        assert!(!crosses_interior([[30.0, 60.0], [210.0, 60.0]], b));
        // A diagonal clipping the corner region.
        assert!(crosses_interior([[30.0, 40.0], [50.0, 60.0]], b));
    }

    #[test]
    fn the_title_block_admits_cyrillic_and_refuses_outside_the_set() {
        // Issue 826: the title block draws Russian text as filled glyph paths, so a
        // Cyrillic project or author admits at both entry points and renders its marks; a
        // character outside the admitted set still refuses (visual audit finding 11).
        let fixture = sheet_drawing(Sheet::A4, &[]);
        let mut s = fixture.spec().clone();
        s.sheet.as_mut().unwrap().title.author = "Кузнецов".to_owned();
        assert!(
            Drawing::admit(s.clone()).is_ok(),
            "the Cyrillic author admits"
        );
        s.sheet.as_mut().unwrap().title.project = "Мост".to_owned();
        assert!(Drawing::admit(s).is_ok(), "the Cyrillic project admits");
        let mut project_sheet = sheet(Sheet::A4);
        project_sheet.title.project = "Мост".to_owned();
        assert!(
            fixture
                .clone()
                .without_sheet()
                .with_sheet(project_sheet)
                .is_ok(),
            "with_sheet admits Cyrillic like admit"
        );
        let mut s = fixture.spec().clone();
        s.sheet.as_mut().unwrap().title.author = "Ω".to_owned();
        assert_eq!(
            Drawing::admit(s).unwrap_err().field,
            "sheet_author",
            "a character outside the set refuses"
        );
        let mut project_sheet = sheet(Sheet::A4);
        project_sheet.title.project = "Ω".to_owned();
        assert_eq!(
            fixture
                .without_sheet()
                .with_sheet(project_sheet)
                .unwrap_err()
                .field,
            "sheet_project",
            "with_sheet refuses like admit"
        );
    }
}
