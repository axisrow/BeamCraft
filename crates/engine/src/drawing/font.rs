// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Sheet-text rendering from the pinned bundled Liberation Sans (issue 826).
//!
//! The admitted set folds ASCII and Russian lowercase onto its capitals and draws every
//! character from the font's own outlines: each glyph's contours flatten to straight
//! polylines at one fixed subdivision, scale to the 3.5 mm sheet text height and paint as
//! filled vector paths on the export surfaces. No font data reaches the output — the
//! export embeds only the resulting polygons, so the drawn sheet stays font-free
//! (`AGENTS.md` §1; provenance in `ATTRIBUTION.md`). The set is a bounded policy — ASCII
//! capitals, digits, space, the drawing punctuation, the Russian alphabet and № — not the
//! font's whole cmap, so admission's refusal keeps its bounded message and stays stable
//! across font updates.

use beamcraft_model::command::CommandError;
use beamcraft_model::error::ErrorCode;
use ttf_parser::OutlineBuilder;

/// The pinned Liberation Sans 2.1.5 face. Unmodified upstream release file; the SHA-256
/// and redistribution terms are recorded in `ATTRIBUTION.md` and `licenses/`.
const FONT_TTF: &[u8] =
    include_bytes!("../../../../assets/fonts/liberation/LiberationSans-Regular.ttf");

/// The sheet text height in millimetres: the font's cap height scales onto it.
pub(super) const TEXT_HEIGHT_MM: f64 = 3.5;
/// The pinned font's cap height in font units (OS/2 `sCapHeight`; a unit test pins the
/// constant to the bundled bytes, so a font bump cannot move text height silently).
const CAP_HEIGHT_UNITS: f64 = 1409.0;
/// Fixed quadratic subdivision per curve segment: deterministic bytes, smooth at 3.5 mm.
const CURVE_STEPS: f32 = 4.0;

fn invalid(message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::InvalidArgument, "drawing_text", message)
}

/// Views the pinned bytes as a font face. The bytes are a committed release artifact whose
/// parse is unit-tested, so the error is unreachable in practice — but a corrupted bundle
/// refuses instead of panicking, and the render surfaces draw no marks.
fn try_face() -> Result<ttf_parser::Face<'static>, CommandError> {
    ttf_parser::Face::parse(FONT_TTF, 0)
        .map_err(|_| invalid("the bundled drawing font failed to parse"))
}

/// Folds one character onto its drawing capital: ASCII through the byte table, the Russian
/// lowercase alphabet through its contiguous block, `ё` onto `Ё`. Every other character
/// passes unchanged, so an unadmitted character keeps refusing as before.
pub(super) fn fold(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_uppercase();
    }
    match ch {
        'ё' => 'Ё',
        c if ('а'..='я').contains(&c) => char::from_u32(c as u32 - 0x20).unwrap_or(c),
        _ => ch,
    }
}

/// Whether one character draws as filled glyph paths: everything the admitted set names,
/// after folding. The set is the drawing contract's bounded policy, so the supported-set
/// clause of the admission refusals stays a bounded promise.
pub(super) fn draws(ch: char) -> bool {
    matches!(
        fold(ch),
        'A'..='Z'
            | '0'..='9'
            | ' '
            | '.'
            | ':'
            | '-'
            | ','
            | ';'
            | '/'
            | '('
            | ')'
            | '+'
            | '='
            | '#'
            | '&'
            | '_'
            | '%'
            | 'А'..='Я'
            | 'Ё'
            | '№'
    )
}

/// One character's advance width in millimetres at the sheet text height.
fn advance_mm(face: &ttf_parser::Face, ch: char) -> Option<f64> {
    let id = face.glyph_index(ch)?;
    Some(f64::from(face.glyph_hor_advance(id)?) * TEXT_HEIGHT_MM / CAP_HEIGHT_UNITS)
}

/// Total advance width of one text run exactly as [`text_fills`] lays it out, so callers
/// can centre a run without duplicating the layout rule. A corrupted bundle measures
/// nothing rather than panicking (the parse itself is unit-tested against the bytes).
pub(super) fn text_width(text: &str) -> f64 {
    let Ok(face) = try_face() else {
        return 0.0;
    };
    text.chars()
        .map(|ch| advance_mm(&face, fold(ch)).unwrap_or(0.0))
        .sum()
}

/// Collects a glyph's contours as straight polylines, flattening every curve at the fixed
/// subdivision. TrueType contours close implicitly, so a trailing point equal to the first
/// is dropped before the contour completes.
struct ContourBuilder {
    contours: Vec<Vec<[f32; 2]>>,
    current: Vec<[f32; 2]>,
}

impl OutlineBuilder for ContourBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.current = vec![[x, y]];
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.current.push([x, y]);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let Some([x0, y0]) = self.current.last().copied() else {
            return;
        };
        // The bound follows the constant: a literal here would truncate every curve at
        // `4 / CURVE_STEPS` of its length the day the constant moves.
        for step in 1..=CURVE_STEPS as u32 {
            let t = step as f32 / CURVE_STEPS;
            let mt = 1.0 - t;
            self.current.push([
                mt * mt * x0 + 2.0 * mt * t * x1 + t * t * x,
                mt * mt * y0 + 2.0 * mt * t * y1 + t * t * y,
            ]);
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let Some([x0, y0]) = self.current.last().copied() else {
            return;
        };
        // The bound follows the constant, as in `quad_to`.
        for step in 1..=CURVE_STEPS as u32 {
            let t = step as f32 / CURVE_STEPS;
            let mt = 1.0 - t;
            self.current.push([
                mt * mt * mt * x0 + 3.0 * mt * mt * t * x1 + 3.0 * mt * t * t * x2 + t * t * t * x,
                mt * mt * mt * y0 + 3.0 * mt * mt * t * y1 + 3.0 * mt * t * t * y2 + t * t * t * y,
            ]);
        }
    }

    fn close(&mut self) {
        if let (Some(first), Some(last)) =
            (self.current.first().copied(), self.current.last().copied())
            && first == last
            && self.current.len() > 1
        {
            self.current.pop();
        }
        if !self.current.is_empty() {
            self.contours.push(std::mem::take(&mut self.current));
        }
    }
}

/// One character's closed contours in paper millimetres, baseline at `y = 0`, left edge at
/// `x = 0`. `None` when the character has no glyph or no outline (a space), or the font
/// cannot be parsed.
fn glyph_contours(face: &ttf_parser::Face, ch: char) -> Option<Vec<Vec<[f64; 2]>>> {
    let id = face.glyph_index(ch)?;
    let mut builder = ContourBuilder {
        contours: Vec::new(),
        current: Vec::new(),
    };
    face.outline_glyph(id, &mut builder)?;
    let scale = TEXT_HEIGHT_MM / CAP_HEIGHT_UNITS;
    Some(
        builder
            .contours
            .into_iter()
            .map(|contour| {
                contour
                    .into_iter()
                    .map(|[x, y]| [f64::from(x) * scale, f64::from(y) * scale])
                    .collect()
            })
            .collect(),
    )
}

/// Closed glyph contours of one bounded text run, bottom-left corner at `origin`, in paper
/// millimetres. Each glyph paints as filled subpaths; an unknown character draws nothing,
/// which admission's refusal makes unreachable for authored text.
pub(super) fn text_fills(text: &str, origin: [f64; 2]) -> Vec<Vec<[f64; 2]>> {
    let Ok(face) = try_face() else {
        return Vec::new();
    };
    let mut pen_x = origin[0];
    let mut fills = Vec::new();
    for ch in text.chars() {
        let folded = fold(ch);
        if let Some(contours) = glyph_contours(&face, folded) {
            for mut contour in contours {
                for [x, y] in &mut contour {
                    *x += pen_x;
                    *y += origin[1];
                }
                fills.push(contour);
            }
        }
        pen_x += advance_mm(&face, folded).unwrap_or(0.0);
    }
    fills
}

/// [`text_fills`] scaled about the anchor from the sheet text height to `scale` of it and
/// rotated counter-clockwise by `rotation` — the drawn-object text contract.
pub(super) fn transformed_fills(
    text: &str,
    anchor: [f64; 2],
    scale: f64,
    rotation: f64,
) -> Vec<Vec<[f64; 2]>> {
    let (sin, cos) = rotation.sin_cos();
    let place = |[x, y]: [f64; 2]| {
        [
            anchor[0] + (x * cos - y * sin) * scale,
            anchor[1] + (x * sin + y * cos) * scale,
        ]
    };
    text_fills(text, [0.0, 0.0])
        .into_iter()
        .map(|contour| contour.into_iter().map(place).collect())
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_font_parses_and_carries_the_pinned_cap_height() {
        let face = try_face().expect("the committed font parses");
        assert_eq!(
            face.capital_height(),
            Some(i16::try_from(CAP_HEIGHT_UNITS as u64).unwrap())
        );
        assert_eq!(face.units_per_em(), 2048);
    }

    #[test]
    fn every_admitted_character_has_glyphs_and_the_set_is_closed() {
        let face = try_face().expect("the committed font parses");
        let mut set = String::new();
        set.extend('A'..='Z');
        set.extend('0'..='9');
        set.push_str(" .,:;-/()+ =#&_%");
        set.extend('А'..='Я');
        set.push('Ё');
        set.push('№');
        for ch in set.chars() {
            assert!(draws(ch), "{ch} must draw");
            assert!(
                face.glyph_index(ch).is_some() || ch == ' ',
                "{ch} must have a glyph"
            );
            assert!(
                face.glyph_hor_advance(face.glyph_index(ch).expect("glyph"))
                    .is_some(),
                "{ch} must advance"
            );
        }
        // The folding lands on the same set: every Russian lowercase letter and ё fold
        // onto admitted capitals, everything outside the set stays refused.
        for ch in "абвгдеёжзийклмнопрстуфхцчшщъыьэюя".chars() {
            assert!(draws(ch), "lowercase {ch} must fold onto its capital");
            assert!(draws(fold(ch)));
        }
        for hostile in "ΩЇІЄҐЂЉàéñß°«»\"?!".chars() {
            assert!(!draws(hostile), "{hostile} must refuse");
        }
    }

    #[test]
    fn fills_are_closed_contours_in_millimetres() {
        let contours = text_fills("КМ", [10.0, 20.0]);
        assert!(!contours.is_empty());
        for contour in &contours {
            assert!(contour.len() >= 3, "a contour is a polygon");
            let first = contour[0];
            let last = *contour.last().unwrap();
            assert_ne!(first, last, "no duplicated endpoint");
        }
        // The run's height is the cap height and the width is the advance sum. (Д carries
        // its own sub-baseline feet in this font, so the height check uses КМ.)
        let width = text_width("КМ");
        let xs: Vec<f64> = contours
            .iter()
            .flat_map(|c| c.iter().map(|[x, _]| *x))
            .collect();
        let ys: Vec<f64> = contours
            .iter()
            .flat_map(|c| c.iter().map(|[_, y]| *y))
            .collect();
        let max_x = xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let max_y = ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let min_y = ys.iter().cloned().fold(f64::INFINITY, f64::min);
        assert!(
            (max_y - min_y - TEXT_HEIGHT_MM).abs() < 0.05,
            "{max_y} {min_y}"
        );
        assert!((width - (max_x - 10.0)).abs() < 0.5, "{width} vs {max_x}");
        // Д draws its sub-baseline feet and stays inside its advance.
        let de = text_fills("Д", [10.0, 20.0]);
        let de_min_y = de
            .iter()
            .flatten()
            .map(|[_, y]| *y)
            .fold(f64::INFINITY, f64::min);
        assert!(
            de_min_y < 20.0,
            "Д's feet sit below the baseline: {de_min_y}"
        );
    }

    #[test]
    fn a_space_advances_without_drawing() {
        let with = text_width("A A");
        let without = text_width("AA");
        assert!(with > without, "the space advances: {with} vs {without}");
        let solo = text_fills(" ", [0.0, 0.0]);
        assert!(solo.is_empty(), "a space draws nothing: {solo:?}");
    }

    #[test]
    fn transformed_fills_rotate_and_scale_about_the_anchor() {
        let flat = text_fills("А", [0.0, 0.0]);
        let moved = transformed_fills("А", [10.0, 20.0], 1.0, 0.0);
        let first_flat = flat[0][0];
        let first_moved = moved[0][0];
        assert!((first_moved[0] - (10.0 + first_flat[0])).abs() < 1e-9);
        assert!((first_moved[1] - (20.0 + first_flat[1])).abs() < 1e-9);
        // A quarter turn about the anchor keeps every point at its distance: compare each
        // turned point with the same point rotated by nothing, at the same anchor and
        // scale — a non-zero distance alone would pass on any transform.
        let scaled = transformed_fills("А", [10.0, 10.0], 2.0, 0.0);
        let turned = transformed_fills("А", [10.0, 10.0], 2.0, std::f64::consts::FRAC_PI_2);
        for (contour, straight) in turned.iter().zip(&scaled) {
            for (point, base) in contour.iter().zip(straight) {
                let dx = point[0] - 10.0;
                let dy = point[1] - 10.0;
                let ux = base[0] - 10.0;
                let uy = base[1] - 10.0;
                assert!(((dx * dx + dy * dy) - (ux * ux + uy * uy)).abs() < 1e-9);
            }
        }
    }
}
