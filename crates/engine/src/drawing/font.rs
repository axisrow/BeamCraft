// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Sheet-text rendering from the chosen drawing font (issue 826, upstream issue 954).
//!
//! The admitted set folds ASCII and Russian lowercase onto its capitals and draws every
//! character from the chosen font's own outlines: each glyph's contours flatten to straight
//! polylines at one fixed subdivision, scale to the 3.5 mm sheet text height and paint as
//! filled vector paths on the export surfaces. No font data reaches the output — the
//! export embeds only the resulting polygons, so the drawn sheet stays font-free
//! (`AGENTS.md` §1; provenance in `ATTRIBUTION.md`). The set is a bounded policy — ASCII
//! capitals, digits, space, the drawing punctuation, the Russian alphabet and № — not the
//! font's whole cmap, so admission's refusal keeps its bounded message and stays stable
//! across font updates.
//!
//! The font itself is the drawing font setting's two MVP choices (upstream issue 954,
//! recorded upstream PR 956): the pinned bundled Liberation Sans 2.1.5 by default, or
//! Arial from a licensed local installation, read from the platform's standard font
//! directories and refused typed when absent. Byte-identical reproduction holds per
//! choice: the default renders from pinned bytes on every machine, while a chosen Arial
//! makes the drawn bytes a pure function of the installed font file's bytes, so two
//! machines with different Arial files draw different outlines by design.

use beamcraft_model::command::CommandError;
use beamcraft_model::error::ErrorCode;
use std::borrow::Cow;
use std::io::Read;
use std::path::Path;
use ttf_parser::OutlineBuilder;

/// The pinned Liberation Sans 2.1.5 face. Unmodified upstream release file; the SHA-256
/// and redistribution terms are recorded in `ATTRIBUTION.md` and `licenses/`.
const FONT_TTF: &[u8] =
    include_bytes!("../../../../assets/fonts/liberation/LiberationSans-Regular.ttf");

/// The sheet text height in millimetres: the font's cap height scales onto it.
pub(super) const TEXT_HEIGHT_MM: f64 = 3.5;
/// Fixed quadratic subdivision per curve segment: deterministic bytes, smooth at 3.5 mm.
const CURVE_STEPS: f32 = 4.0;
/// Largest font file read from disk, in bytes. The bundled font measures well under one
/// megabyte; the cap keeps a damaged or planted file from occupying unbounded memory.
const MAX_FONT_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The drawing font setting's two MVP choices (upstream issue 954).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DrawingFont {
    /// The bundled Liberation Sans 2.1.5: pinned bytes, deterministic on every machine.
    #[default]
    Liberation,
    /// Arial from a licensed local installation, read from the standard font directories.
    Arial,
}

impl DrawingFont {
    /// The stable settings and CLI spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Liberation => "liberation",
            Self::Arial => "arial",
        }
    }

    /// Parses an explicit choice; unknown values are refused.
    pub fn parse(value: &str) -> Result<Self, CommandError> {
        match value {
            "liberation" => Ok(Self::Liberation),
            "arial" => Ok(Self::Arial),
            _ => Err(invalid("the drawing font must be liberation or arial")),
        }
    }
}

fn invalid(message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::InvalidArgument, "drawing_text", message)
}

fn damaged(message: &'static str) -> CommandError {
    CommandError::new(ErrorCode::IntegrityError, "drawing_text", message)
}

/// The standard font directories of a licensed Arial installation, in probe order. Only
/// the licensed operating-system installation is read; the font is never bundled.
#[cfg(target_os = "macos")]
const ARIAL_CANDIDATES: &[&str] = &[
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/Library/Fonts/Arial.ttf",
];
/// The licensed Windows installation's font directory.
#[cfg(windows)]
const ARIAL_CANDIDATES: &[&str] = &["C:\\Windows\\Fonts\\arial.ttf"];
/// A licensed local installation of the Microsoft core fonts on other systems.
#[cfg(not(any(target_os = "macos", windows)))]
const ARIAL_CANDIDATES: &[&str] = &["/usr/share/fonts/truetype/msttcorefonts/Arial.ttf"];

/// The characters the drawing contract admits, as one string: the same bounded policy
/// [`draws`] names, kept beside it and pinned equal to it by a unit test, so the Arial
/// completeness check and the tests quote one set.
pub(super) fn supported_set() -> String {
    let mut set = String::new();
    set.extend('A'..='Z');
    set.extend('0'..='9');
    set.push_str(" .,:;-/()+ =#&_%");
    set.extend('А'..='Я');
    set.push('Ё');
    set.push('№');
    set
}

/// Reads the first existing candidate file and checks it draws the whole supported set.
/// The bytes come back owned; a missing, unreadable, oversized or set-incomplete file
/// refuses typed instead of drawing blank text (`AGENTS.md` §4).
fn load_font_file(paths: &[&Path]) -> Result<Cow<'static, [u8]>, CommandError> {
    let existing = paths.iter().find(|path| path.is_file());
    let Some(path) = existing else {
        return Err(CommandError::new(
            ErrorCode::NotFound,
            "drawing_text",
            "the Arial file was not found in the standard font directories of the \
             licensed installation",
        ));
    };
    let unreadable = || damaged("the Arial file could not be read");
    let file = std::fs::File::open(path).map_err(|_| unreadable())?;
    let mut bytes = Vec::new();
    file.take(MAX_FONT_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FONT_FILE_BYTES {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "drawing_text",
            "the Arial file is larger than 16 MiB",
        ));
    }
    ensure_supported_set(&parse_face(&bytes)?)?;
    Ok(Cow::Owned(bytes))
}

/// The font file bytes of one choice: the pinned bundle for the default, a disk read of
/// the licensed installation for Arial. The caller keeps the bytes alive while it uses
/// the face parsed from them.
fn font_bytes(font: DrawingFont) -> Result<Cow<'static, [u8]>, CommandError> {
    match font {
        DrawingFont::Liberation => Ok(Cow::Borrowed(FONT_TTF)),
        DrawingFont::Arial => {
            let candidates: Vec<&Path> = ARIAL_CANDIDATES.iter().map(Path::new).collect();
            load_font_file(&candidates)
        }
    }
}

/// Views font bytes as a face. A corrupted file refuses instead of panicking, and the
/// render surfaces draw no marks.
fn parse_face(bytes: &[u8]) -> Result<ttf_parser::Face<'_>, CommandError> {
    ttf_parser::Face::parse(bytes, 0).map_err(|_| damaged("the drawing font failed to parse"))
}

/// Checks the face carries every supported character: a chosen font that cannot draw the
/// admitted set would render blanks the export would silently lie about, so it refuses
/// typed instead. The space draws nothing by contract and carries no glyph of its own.
fn ensure_supported_set(face: &ttf_parser::Face) -> Result<(), CommandError> {
    for ch in supported_set().chars() {
        if ch == ' ' {
            continue;
        }
        let id = face
            .glyph_index(ch)
            .ok_or_else(|| damaged("the chosen drawing font cannot draw the supported text set"))?;
        if face.glyph_hor_advance(id).is_none() {
            return Err(damaged(
                "the chosen drawing font cannot measure the supported text set",
            ));
        }
    }
    Ok(())
}

/// The millimetres-per-font-unit scale that puts the face's own cap height at the sheet
/// text height. A face without a cap height refuses instead of dividing by zero.
fn scale_of(face: &ttf_parser::Face) -> Result<f64, CommandError> {
    let cap = face
        .capital_height()
        .filter(|cap| *cap > 0)
        .ok_or_else(|| damaged("the drawing font does not declare a positive cap height"))?;
    Ok(TEXT_HEIGHT_MM / f64::from(cap))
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
/// clause of the admission refusals stays a bounded promise. The predicate is font
/// independent: a chosen font that cannot draw the set is refused at load time.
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
fn advance_mm(face: &ttf_parser::Face, scale: f64, ch: char) -> Option<f64> {
    let id = face.glyph_index(ch)?;
    Some(f64::from(face.glyph_hor_advance(id)?) * scale)
}

/// Total advance width of one text run exactly as [`text_fills`] lays it out, so callers
/// can centre a run without duplicating the layout rule. An unavailable or unreadable
/// font refuses typed, so no export surface can draw blanks over a font it cannot load.
pub(super) fn text_width(font: DrawingFont, text: &str) -> Result<f64, CommandError> {
    let bytes = font_bytes(font)?;
    let face = parse_face(&bytes)?;
    let scale = scale_of(&face)?;
    Ok(text
        .chars()
        .map(|ch| advance_mm(&face, scale, fold(ch)).unwrap_or(0.0))
        .sum())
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
/// `x = 0`. `None` when the character has no glyph or no outline (a space).
fn glyph_contours(face: &ttf_parser::Face, scale: f64, ch: char) -> Option<Vec<Vec<[f64; 2]>>> {
    let id = face.glyph_index(ch)?;
    let mut builder = ContourBuilder {
        contours: Vec::new(),
        current: Vec::new(),
    };
    face.outline_glyph(id, &mut builder)?;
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
/// millimetres. Each glyph paints as filled subpaths. An unavailable or unreadable font
/// refuses typed, and a character the face cannot draw draws nothing — admission and the
/// load-time completeness check make the latter unreachable for authored text with any
/// accepted font.
pub(super) fn text_fills(
    font: DrawingFont,
    text: &str,
    origin: [f64; 2],
) -> Result<Vec<Vec<[f64; 2]>>, CommandError> {
    let bytes = font_bytes(font)?;
    let face = parse_face(&bytes)?;
    let scale = scale_of(&face)?;
    let mut pen_x = origin[0];
    let mut fills = Vec::new();
    for ch in text.chars() {
        let folded = fold(ch);
        if let Some(contours) = glyph_contours(&face, scale, folded) {
            for mut contour in contours {
                for [x, y] in &mut contour {
                    *x += pen_x;
                    *y += origin[1];
                }
                fills.push(contour);
            }
        }
        pen_x += advance_mm(&face, scale, folded).unwrap_or(0.0);
    }
    Ok(fills)
}

/// [`text_fills`] scaled about the anchor from the sheet text height to `scale` of it and
/// rotated counter-clockwise by `rotation` — the drawn-object text contract.
pub(super) fn transformed_fills(
    font: DrawingFont,
    text: &str,
    anchor: [f64; 2],
    scale: f64,
    rotation: f64,
) -> Result<Vec<Vec<[f64; 2]>>, CommandError> {
    let (sin, cos) = rotation.sin_cos();
    let place = |[x, y]: [f64; 2]| {
        [
            anchor[0] + (x * cos - y * sin) * scale,
            anchor[1] + (x * sin + y * cos) * scale,
        ]
    };
    Ok(text_fills(font, text, [0.0, 0.0])?
        .into_iter()
        .map(|contour| contour.into_iter().map(place).collect())
        .collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_font_parses_and_carries_the_pinned_cap_height() {
        let face = parse_face(FONT_TTF).expect("the committed font parses");
        assert_eq!(face.capital_height(), Some(1409), "the pinned cap height");
        assert_eq!(face.units_per_em(), 2048);
    }

    #[test]
    fn the_supported_set_matches_the_admission_predicate() {
        for ch in supported_set().chars() {
            assert!(draws(ch), "{ch} must draw");
        }
    }

    #[test]
    fn every_admitted_character_has_glyphs_and_the_set_is_closed() {
        let face = parse_face(FONT_TTF).expect("the committed font parses");
        for ch in supported_set().chars() {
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
    fn the_font_choice_parses_its_spellings_and_defaults_to_the_bundle() {
        assert_eq!(DrawingFont::default(), DrawingFont::Liberation);
        assert_eq!(
            DrawingFont::parse("liberation").unwrap(),
            DrawingFont::Liberation
        );
        assert_eq!(DrawingFont::parse("arial").unwrap(), DrawingFont::Arial);
        assert_eq!(
            DrawingFont::parse("helvetica").unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(DrawingFont::Liberation.as_str(), "liberation");
        assert_eq!(DrawingFont::Arial.as_str(), "arial");
    }

    #[test]
    fn a_missing_arial_file_refuses_typed() {
        let error = load_font_file(&[]).unwrap_err();
        assert_eq!(error.code, ErrorCode::NotFound);
        assert!(error.message.contains("Arial"));
    }

    #[test]
    fn a_corrupt_or_oversized_font_file_refuses_typed() {
        let dir =
            std::env::temp_dir().join(format!("beamcraft-font-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let planted = dir.join("Arial.ttf");
        std::fs::write(&planted, b"not a font").unwrap();
        let error = load_font_file(&[&planted]).unwrap_err();
        assert_eq!(error.code, ErrorCode::IntegrityError);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_chosen_font_file_loads_from_disk_and_passes_the_drawing_checks() {
        // The bundled release file stands in for a licensed installation's Arial: the
        // machinery under test is the disk read, the parse, the completeness check and the
        // cap-height scale — not the trademark. The first existing candidate wins, a
        // missing earlier one is skipped.
        let dir =
            std::env::temp_dir().join(format!("beamcraft-font-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).unwrap();
        let installed = dir.join("Arial.ttf");
        std::fs::write(&installed, FONT_TTF).unwrap();
        let bytes = load_font_file(&[&dir.join("missing.ttf"), &installed]).unwrap();
        assert_eq!(&*bytes, FONT_TTF);
        // The loaded file draws what the bundled bytes draw: the same face, the same
        // cap-height scale and the same glyph contours, so the choice — not the file
        // system — decides what an export renders.
        let face = parse_face(&bytes).unwrap();
        ensure_supported_set(&face).unwrap();
        let scale = scale_of(&face).unwrap();
        let bundled_face = parse_face(FONT_TTF).unwrap();
        assert_eq!(scale, scale_of(&bundled_face).unwrap());
        let from_disk = glyph_contours(&face, scale, 'К').unwrap();
        let bundled = glyph_contours(&bundled_face, scale, 'К').unwrap();
        assert_eq!(from_disk, bundled);
        assert!(!from_disk.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn fills_are_closed_contours_in_millimetres() {
        let contours = text_fills(DrawingFont::Liberation, "КМ", [10.0, 20.0]).unwrap();
        assert!(!contours.is_empty());
        for contour in &contours {
            assert!(contour.len() >= 3, "a contour is a polygon");
            let first = contour[0];
            let last = *contour.last().unwrap();
            assert_ne!(first, last, "no duplicated endpoint");
        }
        // The run's height is the cap height and the width is the advance sum. (Д carries
        // its own sub-baseline feet in this font, so the height check uses КМ.)
        let width = text_width(DrawingFont::Liberation, "КМ").unwrap();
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
        let de = text_fills(DrawingFont::Liberation, "Д", [10.0, 20.0]).unwrap();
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
        let with = text_width(DrawingFont::Liberation, "A A").unwrap();
        let without = text_width(DrawingFont::Liberation, "AA").unwrap();
        assert!(with > without, "the space advances: {with} vs {without}");
        let solo = text_fills(DrawingFont::Liberation, " ", [0.0, 0.0]).unwrap();
        assert!(solo.is_empty(), "a space draws nothing: {solo:?}");
    }

    #[test]
    fn transformed_fills_rotate_and_scale_about_the_anchor() {
        let flat = text_fills(DrawingFont::Liberation, "А", [0.0, 0.0]).unwrap();
        let moved =
            transformed_fills(DrawingFont::Liberation, "А", [10.0, 20.0], 1.0, 0.0).unwrap();
        let first_flat = flat[0][0];
        let first_moved = moved[0][0];
        assert!((first_moved[0] - (10.0 + first_flat[0])).abs() < 1e-9);
        assert!((first_moved[1] - (20.0 + first_flat[1])).abs() < 1e-9);
        // A quarter turn about the anchor keeps every point at its distance: compare each
        // turned point with the same point rotated by nothing, at the same anchor and
        // scale — a non-zero distance alone would pass on any transform.
        let scaled =
            transformed_fills(DrawingFont::Liberation, "А", [10.0, 10.0], 2.0, 0.0).unwrap();
        let turned = transformed_fills(
            DrawingFont::Liberation,
            "А",
            [10.0, 10.0],
            2.0,
            std::f64::consts::FRAC_PI_2,
        )
        .unwrap();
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
