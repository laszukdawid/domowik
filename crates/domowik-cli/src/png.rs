//! PNG export (issue 0017).
//!
//! Rasterises the same semantic paint model [`crate::svg`] renders, so the two
//! exports show the same plan. Issue 0017 puts "a new internal anti-aliased
//! renderer" out of scope, so the rasterisation is `tiny-skia`'s: correct
//! anti-aliasing, path filling and stroking are a large amount of subtle code
//! with no Domowik-specific content in it.
//!
//! # Explicit output contract (issue 0017's first criterion)
//!
//! - **Pixel dimensions.** Derived from the plan extent and `scale`, in pixels
//!   per millimetre, and clamped by [`MAX_DIMENSION`] and [`MAX_PIXELS`].
//! - **DPI.** Not written. A PNG's `pHYs` chunk carries physical resolution,
//!   and stating one would be a claim about print size that this exporter has
//!   no basis for. `scale` is the honest control and it is reported to the
//!   caller.
//! - **Colour space.** sRGB, untagged. No colour-management chunk is written,
//!   so a viewer applies its default, which for untagged PNG is sRGB.
//! - **Alpha.** Premultiplied internally by tiny-skia, unpremultiplied on
//!   encode. The background is painted opaque, so the output has no
//!   transparency to get wrong.
//! - **Antialiasing.** On, analytic, from tiny-skia.
//! - **Metadata.** None beyond what the encoder writes. No timestamp, no
//!   generator string — both would make byte-identical output impossible for
//!   identical input.
//! - **Encoder settings.** `png` crate defaults through
//!   `tiny_skia::Pixmap::encode_png`: 8-bit RGBA, non-interlaced, deflate.
//!
//! # Determinism
//!
//! **Pixel equality is the target; encoded-byte equality is a consequence, not
//! a promise.** The same document at the same scale produces the same pixels,
//! and a test asserts it. Byte equality additionally requires the encoder to
//! be deterministic and its version to be pinned — true today for the pinned
//! `png` version, and not something this module can guarantee across an
//! upgrade. A test asserts byte equality within one build, which is what makes
//! a regression visible, and the distinction is recorded rather than blurred.
//!
//! # Fonts
//!
//! ONE, pinned and embedded: Noto Sans Regular 2.015 under the SIL Open Font
//! License 1.1, recorded in `docs/third-party/assets.json` and `NOTICE`. It
//! arrived with room labels (BEHAVIOR-SPEC §5.3, issue 0060), which this
//! module said would make a font issue 0017's problem again.
//!
//! No shaping engine is linked, and that limit is enforced rather than left
//! implicit: [`crate::label`] draws glyph OUTLINES from the font's `cmap` for
//! a fixed repertoire of left-to-right, non-combining scripts, and REFUSES any
//! name outside it with a warning instead of drawing it incorrectly. The
//! outlines are the same ones the SVG export draws, so the two agree by
//! construction rather than by review.

use crate::label::{self, LabelWarning};
use crate::refs;
use crate::view_preset::{
    candidate_anchors_for_aabb, classify_construction, compact_asset_label, contours_bounds,
    label_order_indices, passes_auto_label_threshold, prepare_level_assets, ClassifiedConstruction,
    ExportViewOptions, ItemVisualStyle, LabelKind, LabelMode, LabelPlacer, PlacedLabelBox,
    PlanItemCategory, PlanRect, PlanViewPreset, ResolvedPlanAsset,
};
use crate::{plan_on_level, CliError};
use domowik_format::layout::{resolve_asset_dimensions, resolve_asset_pose_with_dims};
use domowik_format::{
    AssetInstance, AssetRole, Document, FloorFinish, OpeningKind, OpeningMechanism, Point, Side,
};
use domowik_geometry::cuts::{level_drawn_region, level_has_openings, Aperture};
use domowik_geometry::polygon::Polygon;
use domowik_geometry::rooms;
use domowik_geometry::walls;
use std::collections::{BTreeMap, HashMap};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, StrokeDash, Transform};
use uuid::Uuid;

/// Margin around the drawing, in millimetres. Matches the SVG export.
const MARGIN_MM: f64 = 500.0;

/// Largest side length this exporter will produce, in pixels.
///
/// Issue 0017 requires maximum dimensions and memory use to be BOUNDED. A
/// bound stated in pixels is the one a user can reason about; the memory it
/// implies is four bytes per pixel.
pub const MAX_DIMENSION: u32 = 16_384;

/// Largest total pixel count, which is the real memory bound.
///
/// 64 megapixels is 256 MiB of RGBA. Two dimensions each under
/// [`MAX_DIMENSION`] can still multiply to far more than any machine should
/// allocate for a floor plan, so the product is bounded separately rather than
/// left implied by the sides.
pub const MAX_PIXELS: u64 = 64 << 20;

/// Colours, shared with the SVG export so the two agree.
///
/// As RGB triples rather than `Color` constants: `Color::from_rgba8` is not a
/// const function, and a `LazyLock` for six opaque colours would be more
/// machinery than the thing it holds.
const BACKGROUND: (u8, u8, u8) = (0xf7, 0xf6, 0xf3);
const ROOM_FILL: (u8, u8, u8) = (0xff, 0xff, 0xff);
const FURNITURE_FILL: (u8, u8, u8) = (0xe4, 0xdb, 0xcb);
const FIXTURE_FILL: (u8, u8, u8) = (0xd6, 0xe3, 0xea);
const FURNITURE_STROKE: (u8, u8, u8) = (0x64, 0x5a, 0x4c);
const WALL_FILL: (u8, u8, u8) = (0x3c, 0x3a, 0x36);
const WALL_STROKE: (u8, u8, u8) = (0x1b, 0x1a, 0x18);
const DOOR_SILL: (u8, u8, u8) = (0x8a, 0x6f, 0x3c);
const WINDOW_FILL: (u8, u8, u8) = (0xbc, 0xd3, 0xe8);
/// Room label ink. The same value the SVG export writes for its label paths.
const LABEL_INK: (u8, u8, u8) = (0x1b, 0x1a, 0x18);

fn rgb((r, g, b): (u8, u8, u8)) -> Color {
    Color::from_rgba8(r, g, b, 255)
}

fn rgba((r, g, b): (u8, u8, u8), a: u8) -> Color {
    Color::from_rgba8(r, g, b, a)
}

/// What a render produced, so the caller can report it rather than guess.
#[derive(Debug)]
pub struct Raster {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Pixels per millimetre actually used, after clamping.
    pub scale: f64,
    /// The plan point that output pixel `(0, 0)` shows.
    ///
    /// Reported because the extent is derived from the content — walls plus
    /// any background image — so a caller cannot reconstruct the mapping from
    /// the document alone. With this and `scale`, plan `(x, y)` is at
    /// `((x - origin.x) * scale, (origin.y - y) * scale)`.
    pub origin_mm: [f64; 2],
    /// Room names this export declined to draw, and why.
    ///
    /// Part of the result rather than a log line: an export missing a label is
    /// invisible to whoever receives the file, so the caller has to be able to
    /// say it happened.
    pub label_warnings: Vec<LabelWarning>,
    /// Architectural assemblies omitted from an invalid document, in order.
    pub construction_diagnostics: Vec<String>,
    /// Bounding boxes of all labels emitted into this raster, in plan mm.
    pub placed_labels: Vec<PlacedLabelBox>,
}

/// Renders `level_id` to a PNG at `scale` pixels per millimetre.
///
/// The scale is REDUCED when it would exceed the bounds, rather than the
/// render being refused: a user who asks for too much detail wants a picture,
/// not an error, and the scale actually used is returned so the caller can say
/// what happened.
pub fn render_level(doc: &Document, level_id: Uuid, scale: f64) -> Result<Raster, CliError> {
    render_level_with_assets(doc, level_id, scale, &BTreeMap::new())
}

/// [`render_level`], with the blob store available so background images can be
/// drawn beneath the plan.
///
/// A background whose blob is absent, or whose bytes this build cannot decode,
/// is SKIPPED rather than failing the render: a missing scan should not stop a
/// user exporting their walls, and FORMAT-SPEC §6 requires safe behaviour when
/// optional assets are missing. Only PNG is decodable here, because tiny-skia
/// decodes only PNG — a JPEG scan imports and stores fine and simply does not
/// appear, which is a limitation worth stating rather than a silent success.
pub fn render_level_with_assets(
    doc: &Document,
    level_id: Uuid,
    scale: f64,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<Raster, CliError> {
    render_level_with_options(
        doc,
        level_id,
        scale,
        assets,
        false,
        &ExportViewOptions::default(),
    )
}

/// [`render_level_with_assets`] plus the review overlay (issue 0103): each
/// wall's label, short ID and length, each opening's label and width, and a
/// 1 m scale bar — what an agent comparing a draft with measurements and
/// photos needs to read off the image. Defaults to the furnished preset with
/// collision-free auto labels unless overridden via [`render_level_with_options`].
pub fn render_level_review(
    doc: &Document,
    level_id: Uuid,
    scale: f64,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<Raster, CliError> {
    render_level_with_options(
        doc,
        level_id,
        scale,
        assets,
        true,
        &ExportViewOptions::default(),
    )
}

/// Renders `level_id` to PNG honoring view presets, elevation ranges, dashed
/// overhead outlines, draw priority, and deterministic collision-free labels.
///
/// When `options.is_legacy_plain(review)` is `true`, delegates verbatim to the
/// legacy plain rasterizer so existing default PNG output stays pixel- and
/// byte-identical.
pub fn render_level_with_options(
    doc: &Document,
    level_id: Uuid,
    scale: f64,
    assets: &BTreeMap<String, Vec<u8>>,
    review: bool,
    options: &ExportViewOptions,
) -> Result<Raster, CliError> {
    options.validate().map_err(CliError::Usage)?;
    if options.is_legacy_plain(review) {
        return render_legacy(doc, level_id, scale, assets);
    }
    render_with_preset(doc, level_id, scale, assets, review, options)
}

fn render_legacy(
    doc: &Document,
    level_id: Uuid,
    scale: f64,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<Raster, CliError> {
    let review = false;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(CliError::Usage(format!(
            "scale must be a positive number of pixels per millimetre, got {scale}"
        )));
    }

    // The extent covers walls, background images, AND placed furniture/appliances
    // on this level so furniture on an empty plan or outside walls is never clipped.
    let mut dim_cache: HashMap<String, Option<[f64; 3]>> = HashMap::new();
    let asset_extents = asset_extents_on_level(doc, level_id, assets, &mut dim_cache);
    let mut bounds = doc.bounds();
    for (a, b) in background_extents(doc, level_id, assets)
        .into_iter()
        .chain(asset_extents)
    {
        bounds = Some(match bounds {
            Some((cur_min, cur_max)) => (
                Point::new(cur_min.x.min(a.x), cur_min.y.min(a.y)),
                Point::new(cur_max.x.max(b.x), cur_max.y.max(b.y)),
            ),
            None => (a, b),
        });
    }
    let (min, max) = bounds.unwrap_or((Point::new(0.0, 0.0), Point::new(1000.0, 1000.0)));
    // Review labels on an outer wall sit outside it, at a constant size in
    // PIXELS, so the padding they need is fixed in pixels too: about twelve
    // em of text. Converted to millimetres at the scale actually used, which
    // the clamp may lower — and a lower scale needs a wider margin in
    // millimetres, which may lower it again. A few rounds settle it.
    let (extent_w, extent_h) = (max.x - min.x, max.y - min.y);
    let margin_at = |s: f64| {
        if review {
            MARGIN_MM + REVIEW_PAD_PX / s
        } else {
            MARGIN_MM
        }
    };
    let mut fitted = clamp_scale(
        scale,
        extent_w + 2.0 * margin_at(scale),
        extent_h + 2.0 * margin_at(scale),
    );
    for _ in 0..8 {
        let m = margin_at(fitted);
        let next = clamp_scale(scale, extent_w + 2.0 * m, extent_h + 2.0 * m);
        if next >= fitted {
            break;
        }
        fitted = next;
    }
    let (scale, margin) = (fitted, margin_at(fitted));
    let plan_w = extent_w + 2.0 * margin;
    let plan_h = extent_h + 2.0 * margin;

    // FLOOR, not ceil. Rounding each side up can push the product past
    // MAX_PIXELS even when the scale that produced them was exactly at the
    // bound — 9116 x 7363 is 67.1 million against a 67.108 million cap. The
    // fraction of a pixel lost is inside the 500 mm margin.
    let width = ((plan_w * scale).floor() as u32).max(1);
    let height = ((plan_h * scale).floor() as u32).max(1);
    debug_assert!(width <= MAX_DIMENSION && height <= MAX_DIMENSION);
    debug_assert!(u64::from(width) * u64::from(height) <= MAX_PIXELS);
    let mut pixmap = Pixmap::new(width, height)
        .ok_or_else(|| CliError::Failure(format!("could not allocate a {width}x{height} image")))?;
    pixmap.fill(rgb(BACKGROUND));

    // Plan millimetres to pixels. The plan plane is +Y up (BEHAVIOR-SPEC
    // §1.1) and an image's Y axis points down, so the transform flips Y
    // rather than every coordinate being negated at its use site.
    let ox = min.x - margin;
    let oy = max.y + margin;
    let to_px =
        |p: Point| -> (f32, f32) { (((p.x - ox) * scale) as f32, ((oy - p.y) * scale) as f32) };

    // Background images first, under everything (BEHAVIOR-SPEC §2.5), in
    // stack order.
    if let Some(level) = doc.level(level_id) {
        let mut images = level.background_images.clone();
        images.sort_by_key(|b| b.stack_ordinal);
        for image in images {
            // Two guards reach the same safe outcome, and this one is the
            // redundant half: removing it leaves an absent blob as empty
            // bytes, which the decode below then rejects. Kept because
            // "the blob is not here" and "the bytes are not a PNG" are
            // different facts, and a future change that makes decoding
            // tolerant of empty input would silently lose the first.
            let Some(bytes) = assets.get(&image.digest) else {
                continue;
            };
            let Some(source) = Pixmap::decode_png(bytes).ok() else {
                continue;
            };
            // The anchor is millimetres per image pixel, plus a translation in
            // plan millimetres; combined with the plan-to-pixel scale it gives
            // image pixels to output pixels.
            let mm_per_px = image.anchor.scale_uniform;
            if !mm_per_px.is_finite() || mm_per_px <= 0.0 {
                continue;
            }
            let (tx, ty) = (
                image.anchor.translation_mm[0],
                image.anchor.translation_mm[1],
            );
            let theta = image.anchor.rotation_deg;
            if !theta.is_finite() {
                continue;
            }
            // BEHAVIOR-SPEC §2.5: p = t + s·R(θ)·q, θ in degrees
            // COUNTER-CLOCKWISE in plan. See `anchor_to_plan` for what q is
            // and why.
            //
            // The output pixmap's Y runs downward and plan Y runs up, and
            // composing that flip with the one inside q turns a plan-CCW
            // rotation into a pixel-space rotation by −θ. Derived rather than
            // guessed: M·R(θ)·M = R(−θ) for M = diag(1, −1).
            let (px, py) = to_px(Point::new(tx, ty));
            let k = (mm_per_px * scale) as f32;
            let transform = Transform::from_translate(px, py)
                .pre_rotate(-theta as f32)
                .pre_scale(k, k);
            let paint = tiny_skia::PixmapPaint::default();
            pixmap.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
        }
    }

    let (region, faces) = plan_on_level(doc, level_id);
    let projection = rooms::project_against(doc, level_id, region, faces);

    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };

    // Rooms first, underneath: the floor a person would stand on.
    for room in &domowik_geometry::architecture::cut_surfaces(
        doc,
        domowik_format::OpeningHost::LevelFloor(level_id),
        &projection.faces,
    ) {
        if let Some(path) = polygon_path(room, &to_px) {
            paint.set_color(rgb(ROOM_FILL));
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
        }
    }

    // Placed furniture, appliances, and fixtures on top of room floors and
    // underneath walls/doors/labels so footprint collisions and rotations are
    // directly visible in PNG exports and MCP visual reviews.
    paint_assets(
        &mut pixmap,
        doc,
        level_id,
        assets,
        &mut dim_cache,
        scale,
        &to_px,
    );

    // Aperture tint first, BENEATH the wall mass: the drawn region already has
    // the cuts (R4.2.2), so a tint painted over it would erase join patches
    // and other walls' material. Footprints are R4.2.1's: partial depth
    // from the named face.
    for wall in doc.walls_on_level(level_id) {
        let host = walls::WallSolid::new(wall.start(), wall.end(), wall.thickness_mm);
        for opening in doc.openings_on_wall(wall.id) {
            let Some(rect) = Aperture::of(opening, 0, &host).and_then(|a| a.footprint(&host))
            else {
                continue;
            };
            let Some(path) = ring_path(&rect, &to_px) else {
                continue;
            };
            paint.set_color(rgb(match opening.kind {
                OpeningKind::Door => BACKGROUND,
                OpeningKind::Window => WINDOW_FILL,
            }));
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    // The wall mass: the drawn region (occupied region with opening cuts,
    // R4.2.2), one path per connected component, holes as subpaths under the
    // even-odd rule. Rooms above stay unamended (R4.2.5).
    let stroke = Stroke {
        width: (4.0 * scale) as f32,
        ..Stroke::default()
    };
    // With no opening on the level the drawn region IS the occupied region
    // already built above: do not build the arrangement twice.
    let cut;
    let drawn = if level_has_openings(doc, level_id) {
        cut = level_drawn_region(doc, level_id);
        &cut
    } else {
        &projection.occupied
    };
    for component in drawn {
        if let Some(path) = polygon_path(component, &to_px) {
            paint.set_color(rgb(WALL_FILL));
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
            if stroke.width > 0.0 {
                paint.set_color(rgb(WALL_STROKE));
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }

    let wall_paints = domowik_geometry::cuts::wall_paints(doc, level_id);
    if !wall_paints.is_empty() {
        let mut mask = tiny_skia::Mask::new(pixmap.width(), pixmap.height())
            .ok_or_else(|| CliError::Failure("wall color mask allocation failed".into()))?;
        for component in drawn {
            if let Some(path) = polygon_path(component, &to_px) {
                mask.fill_path(&path, FillRule::EvenOdd, false, Transform::identity());
            }
        }
        for part in wall_paints {
            let p = Polygon {
                outer: part.outer.into_iter().map(Point::from).collect(),
                holes: vec![],
            };
            if let Some(path) = polygon_path(&p, &to_px) {
                let [r, g, b] =
                    part.color
                        .map(|c| c.0)
                        .unwrap_or([WALL_FILL.0, WALL_FILL.1, WALL_FILL.2]);
                paint.set_color(rgb((r, g, b)));
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::EvenOdd,
                    Transform::identity(),
                    Some(&mask),
                );
            }
        }
        for component in drawn {
            if let Some(path) = polygon_path(component, &to_px) {
                paint.set_color(rgb(WALL_STROKE));
                pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
    }

    let (construction, construction_diagnostics) =
        domowik_geometry::architecture::plan_reporting(doc, level_id);
    let font = label::Annotator::new()?;
    for item in construction {
        let p = Polygon {
            outer: item.outline_mm.iter().copied().map(Point::from).collect(),
            holes: item
                .holes_mm
                .iter()
                .map(|h| h.iter().copied().map(Point::from).collect())
                .collect(),
        };
        if let Some(path) = polygon_path(&p, &to_px) {
            paint.set_color(rgb((0xe6, 0xdf, 0xd2)));
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
            paint.set_color(rgb((0x40, 0x53, 0x63)));
            pixmap.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: (12.0 * scale).max(1.0) as f32,
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
        paint.set_color(rgb((0x40, 0x53, 0x63)));
        for [a, b] in item.segments_mm {
            let (ax, ay) = to_px(a.into());
            let (bx, by) = to_px(b.into());
            let mut pb = PathBuilder::new();
            pb.move_to(ax, ay);
            pb.line_to(bx, by);
            if let Some(path) = pb.finish() {
                pixmap.stroke_path(
                    &path,
                    &paint,
                    &Stroke {
                        width: (12.0 * scale).max(1.0) as f32,
                        ..Stroke::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
        if !item.direction.is_empty() {
            if let Some((contours, _)) = font.text(
                item.direction,
                120.0,
                item.label_mm[0],
                item.label_mm[1] + 80.0,
            ) {
                let mut pb = PathBuilder::new();
                for ring in contours {
                    for (i, p) in ring.iter().enumerate() {
                        let (x, y) = to_px((*p).into());
                        if i == 0 {
                            pb.move_to(x, y);
                        } else {
                            pb.line_to(x, y);
                        }
                    }
                    pb.close();
                }
                if let Some(path) = pb.finish() {
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
    }

    // Door sills and leaves over the wall mass.
    for wall in doc.walls_on_level(level_id) {
        for opening in doc.openings_on_wall(wall.id) {
            let Some((s0, s1)) = opening.span(wall.length_mm()) else {
                continue;
            };
            let a = lerp(wall.start(), wall.end(), s0.clamp(0.0, 1.0));
            let b = lerp(wall.start(), wall.end(), s1.clamp(0.0, 1.0));
            match opening.kind {
                OpeningKind::Door => {
                    // A sill line across the gap, so a door reads as a door.
                    let mut sill = PathBuilder::new();
                    let (ax, ay) = to_px(a);
                    let (bx, by) = to_px(b);
                    sill.move_to(ax, ay);
                    sill.line_to(bx, by);
                    if let Some(line) = sill.finish() {
                        paint.set_color(rgb(DOOR_SILL));
                        pixmap.stroke_path(
                            &line,
                            &paint,
                            &Stroke {
                                width: (24.0 * scale) as f32,
                                ..Stroke::default()
                            },
                            Transform::identity(),
                            None,
                        );
                    }

                    let color = domowik_format::appearance::door_plan_color(opening)
                        .ok()
                        .flatten()
                        .map(|c| c.0.into())
                        .unwrap_or(DOOR_SILL);
                    paint.set_color(rgb(color));
                    match opening.effective_mechanism() {
                        OpeningMechanism::DoorSliding => {
                            let axis = (b.x - a.x, b.y - a.y);
                            let len = axis.0.hypot(axis.1);
                            if len > 0.0 {
                                let n = (-axis.1 / len, axis.0 / len);
                                let off = wall.thickness_mm * 0.5 + 30.0;
                                let p0 = to_px(Point::new(a.x + n.0 * off, a.y + n.1 * off));
                                let p1 = to_px(Point::new(b.x + n.0 * off, b.y + n.1 * off));
                                let mut bar = PathBuilder::new();
                                bar.move_to(p0.0, p0.1);
                                bar.line_to(p1.0, p1.1);
                                if let Some(line) = bar.finish() {
                                    pixmap.stroke_path(
                                        &line,
                                        &paint,
                                        &Stroke {
                                            width: (26.0 * scale) as f32,
                                            ..Stroke::default()
                                        },
                                        Transform::identity(),
                                        None,
                                    );
                                }
                            }
                        }
                        OpeningMechanism::DoorGarage => {
                            let axis = (b.x - a.x, b.y - a.y);
                            let len = axis.0.hypot(axis.1);
                            if len > 0.0 {
                                let n = (-axis.1 / len, axis.0 / len);
                                let half = (wall.thickness_mm * 0.22).max(28.0);
                                let sign = match opening.opens_toward {
                                    Side::Left => 1.0,
                                    Side::Right => -1.0,
                                };
                                let track = (len * 0.14).clamp(160.0, 320.0) * sign;
                                let mut pb = PathBuilder::new();
                                for d in [-half, half] {
                                    let p0 = to_px(Point::new(a.x + n.0 * d, a.y + n.1 * d));
                                    let p1 = to_px(Point::new(b.x + n.0 * d, b.y + n.1 * d));
                                    pb.move_to(p0.0, p0.1);
                                    pb.line_to(p1.0, p1.1);
                                }
                                for end in [a, b] {
                                    let c0 =
                                        to_px(Point::new(end.x - n.0 * half, end.y - n.1 * half));
                                    let c1 =
                                        to_px(Point::new(end.x + n.0 * half, end.y + n.1 * half));
                                    pb.move_to(c0.0, c0.1);
                                    pb.line_to(c1.0, c1.1);
                                    let t0 = to_px(end);
                                    let t1 =
                                        to_px(Point::new(end.x + n.0 * track, end.y + n.1 * track));
                                    pb.move_to(t0.0, t0.1);
                                    pb.line_to(t1.0, t1.1);
                                }
                                if let Some(lines) = pb.finish() {
                                    pixmap.stroke_path(
                                        &lines,
                                        &paint,
                                        &Stroke {
                                            width: (24.0 * scale) as f32,
                                            ..Stroke::default()
                                        },
                                        Transform::identity(),
                                        None,
                                    );
                                }
                            }
                        }
                        _ => {
                            let (hinge, tip) =
                                domowik_geometry::walls::leaf_endpoints(opening, a, b);
                            let mut leaf = PathBuilder::new();
                            let (hx, hy) = to_px(hinge);
                            let (tx, ty) = to_px(tip);
                            leaf.move_to(hx, hy);
                            leaf.line_to(tx, ty);
                            if let Some(line) = leaf.finish() {
                                pixmap.stroke_path(
                                    &line,
                                    &paint,
                                    &Stroke {
                                        width: (30.0 * scale) as f32,
                                        ..Stroke::default()
                                    },
                                    Transform::identity(),
                                    None,
                                );
                            }
                        }
                    }
                }
                OpeningKind::Window => {}
            }
        }
    }

    // Room labels last, on top (BEHAVIOR-SPEC R5.3.3). The contours come from
    // the SAME module the SVG export uses, so the two agree on what a label
    // says and where it sits by construction; only the ink differs, and only
    // because one writes a hex string and the other an RGBA colour.
    let labels = label::labels_for(doc, &projection)?;
    paint.set_color(rgb(LABEL_INK));
    for placed in &labels.placed {
        for line in &placed.lines {
            let mut builder = PathBuilder::new();
            for contour in &line.contours {
                let mut points = contour.iter();
                let Some(first) = points.next() else { continue };
                let (x, y) = to_px(Point::new(first[0], first[1]));
                builder.move_to(x, y);
                for p in points {
                    let (x, y) = to_px(Point::new(p[0], p[1]));
                    builder.line_to(x, y);
                }
                builder.close();
            }
            if let Some(path) = builder.finish() {
                // Winding, not even-odd: a glyph's counters wind against its
                // outer contour and both rules agree there, but a
                // self-overlapping outline gets spurious holes under even-odd.
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    let mut placed_labels = Vec::new();
    for placed in &labels.placed {
        let all_contours: Vec<Vec<[f64; 2]>> = placed
            .lines
            .iter()
            .flat_map(|l| l.contours.iter().cloned())
            .collect();
        if let Some(bounds_mm) = contours_bounds(&all_contours) {
            let text = placed
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            placed_labels.push(PlacedLabelBox {
                kind: LabelKind::Room,
                entity_id: Some(placed.record),
                text,
                bounds_mm,
            });
        }
    }

    let png = pixmap
        .encode_png()
        .map_err(|e| CliError::Failure(format!("could not encode PNG: {e}")))?;
    Ok(Raster {
        png,
        width,
        height,
        scale,
        origin_mm: [ox, oy],
        label_warnings: labels.warnings,
        construction_diagnostics,
        placed_labels,
    })
}

fn render_with_preset(
    doc: &Document,
    level_id: Uuid,
    scale: f64,
    assets: &BTreeMap<String, Vec<u8>>,
    review: bool,
    options: &ExportViewOptions,
) -> Result<Raster, CliError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(CliError::Usage(format!(
            "scale must be a positive number of pixels per millimetre, got {scale}"
        )));
    }

    let preset = options
        .effective_preset(review)
        .unwrap_or(PlanViewPreset::Furnished);
    let label_mode = options.effective_labels(review).unwrap_or(LabelMode::Auto);
    let custom_range = options.effective_custom_range();

    let mut dim_cache: HashMap<String, Option<[f64; 3]>> = HashMap::new();
    let prepared_assets =
        prepare_level_assets(doc, level_id, assets, &mut dim_cache, preset, custom_range);

    let mut bounds = doc.bounds();
    for (a, b) in background_extents(doc, level_id, assets) {
        bounds = Some(match bounds {
            Some((cur_min, cur_max)) => (
                Point::new(cur_min.x.min(a.x), cur_min.y.min(a.y)),
                Point::new(cur_max.x.max(b.x), cur_max.y.max(b.y)),
            ),
            None => (a, b),
        });
    }
    for asset in &prepared_assets {
        bounds = Some(match bounds {
            Some((cur_min, cur_max)) => (
                Point::new(
                    cur_min.x.min(asset.aabb.min_x),
                    cur_min.y.min(asset.aabb.min_y),
                ),
                Point::new(
                    cur_max.x.max(asset.aabb.max_x),
                    cur_max.y.max(asset.aabb.max_y),
                ),
            ),
            None => (
                Point::new(asset.aabb.min_x, asset.aabb.min_y),
                Point::new(asset.aabb.max_x, asset.aabb.max_y),
            ),
        });
    }
    let (min, max) = bounds.unwrap_or((Point::new(0.0, 0.0), Point::new(1000.0, 1000.0)));

    let (extent_w, extent_h) = (max.x - min.x, max.y - min.y);
    let margin_at = |s: f64| {
        if review {
            MARGIN_MM + REVIEW_PAD_PX / s
        } else {
            MARGIN_MM
        }
    };
    let mut fitted = clamp_scale(
        scale,
        extent_w + 2.0 * margin_at(scale),
        extent_h + 2.0 * margin_at(scale),
    );
    for _ in 0..8 {
        let m = margin_at(fitted);
        let next = clamp_scale(scale, extent_w + 2.0 * m, extent_h + 2.0 * m);
        if next >= fitted {
            break;
        }
        fitted = next;
    }
    let (scale, margin) = (fitted, margin_at(fitted));
    let plan_w = extent_w + 2.0 * margin;
    let plan_h = extent_h + 2.0 * margin;

    let width = ((plan_w * scale).floor() as u32).max(1);
    let height = ((plan_h * scale).floor() as u32).max(1);
    debug_assert!(width <= MAX_DIMENSION && height <= MAX_DIMENSION);
    debug_assert!(u64::from(width) * u64::from(height) <= MAX_PIXELS);
    let mut pixmap = Pixmap::new(width, height)
        .ok_or_else(|| CliError::Failure(format!("could not allocate a {width}x{height} image")))?;
    pixmap.fill(rgb(BACKGROUND));

    let ox = min.x - margin;
    let oy = max.y + margin;
    let to_px =
        |p: Point| -> (f32, f32) { (((p.x - ox) * scale) as f32, ((oy - p.y) * scale) as f32) };
    let canvas_bounds = PlanRect::new(ox, oy - plan_h, ox + plan_w, oy);

    // 1. Background images first, under everything.
    if let Some(level) = doc.level(level_id) {
        let mut images = level.background_images.clone();
        images.sort_by_key(|b| b.stack_ordinal);
        for image in images {
            let Some(bytes) = assets.get(&image.digest) else {
                continue;
            };
            let Some(source) = Pixmap::decode_png(bytes).ok() else {
                continue;
            };
            let mm_per_px = image.anchor.scale_uniform;
            if !mm_per_px.is_finite() || mm_per_px <= 0.0 {
                continue;
            }
            let (tx, ty) = (
                image.anchor.translation_mm[0],
                image.anchor.translation_mm[1],
            );
            let theta = image.anchor.rotation_deg;
            if !theta.is_finite() {
                continue;
            }
            let (px, py) = to_px(Point::new(tx, ty));
            let k = (mm_per_px * scale) as f32;
            let transform = Transform::from_translate(px, py)
                .pre_rotate(-theta as f32)
                .pre_scale(k, k);
            let pix_paint = tiny_skia::PixmapPaint::default();
            pixmap.draw_pixmap(0, 0, source.as_ref(), &pix_paint, transform, None);
        }
    }

    let (region, faces) = plan_on_level(doc, level_id);
    let projection = rooms::project_against(doc, level_id, region, faces);
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };

    // 2. Room floors & resolved floor finishes.
    let floor_surfaces = domowik_geometry::architecture::cut_surfaces(
        doc,
        domowik_format::OpeningHost::LevelFloor(level_id),
        &projection.faces,
    );
    for (idx, room) in floor_surfaces.iter().enumerate() {
        let fill = if preset == PlanViewPreset::Architecture {
            ROOM_FILL
        } else {
            projection
                .effective_record(idx)
                .and_then(|id| doc.room_record(id))
                .and_then(|rec| rec.floor_style_ref.as_deref())
                .and_then(FloorFinish::resolve)
                .map(|finish| blend_rgb_with_white(finish.color.0, 0.25))
                .unwrap_or(ROOM_FILL)
        };
        if let Some(path) = polygon_path(room, &to_px) {
            paint.set_color(rgb(fill));
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
        }
    }

    // 3. Floor-surface assets (rugs / mats).
    for asset in prepared_assets.iter().filter(|a| a.draw_priority < 20) {
        paint_classified_asset(&mut pixmap, asset, scale, &to_px);
    }

    // 4. Low architectural features (low bodies and stairs).
    let (raw_construction, construction_diagnostics) =
        domowik_geometry::architecture::plan_reporting(doc, level_id);
    let construction = classify_construction(doc, raw_construction, preset, custom_range);
    for item in construction.iter().filter(|c| !c.is_overhead) {
        paint_classified_construction(&mut pixmap, item, scale, &to_px);
    }

    // 5. Aperture tints, wall mass, wall paints, and door sills/leaves.
    for wall in doc.walls_on_level(level_id) {
        let host = walls::WallSolid::new(wall.start(), wall.end(), wall.thickness_mm);
        for opening in doc.openings_on_wall(wall.id) {
            let Some(rect) = Aperture::of(opening, 0, &host).and_then(|a| a.footprint(&host))
            else {
                continue;
            };
            let Some(path) = ring_path(&rect, &to_px) else {
                continue;
            };
            paint.set_color(rgb(match opening.kind {
                OpeningKind::Door => BACKGROUND,
                OpeningKind::Window => WINDOW_FILL,
            }));
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }

    let wall_stroke = Stroke {
        width: (4.0 * scale) as f32,
        ..Stroke::default()
    };
    let cut;
    let drawn = if level_has_openings(doc, level_id) {
        cut = level_drawn_region(doc, level_id);
        &cut
    } else {
        &projection.occupied
    };
    for component in drawn {
        if let Some(path) = polygon_path(component, &to_px) {
            paint.set_color(rgb(WALL_FILL));
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
            if wall_stroke.width > 0.0 {
                paint.set_color(rgb(WALL_STROKE));
                pixmap.stroke_path(&path, &paint, &wall_stroke, Transform::identity(), None);
            }
        }
    }

    let wall_paints = domowik_geometry::cuts::wall_paints(doc, level_id);
    if !wall_paints.is_empty() {
        let mut mask = tiny_skia::Mask::new(pixmap.width(), pixmap.height())
            .ok_or_else(|| CliError::Failure("wall color mask allocation failed".into()))?;
        for component in drawn {
            if let Some(path) = polygon_path(component, &to_px) {
                mask.fill_path(&path, FillRule::EvenOdd, false, Transform::identity());
            }
        }
        for part in wall_paints {
            let p = Polygon {
                outer: part.outer.into_iter().map(Point::from).collect(),
                holes: vec![],
            };
            if let Some(path) = polygon_path(&p, &to_px) {
                let [r, g, b] =
                    part.color
                        .map(|c| c.0)
                        .unwrap_or([WALL_FILL.0, WALL_FILL.1, WALL_FILL.2]);
                paint.set_color(rgb((r, g, b)));
                pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::EvenOdd,
                    Transform::identity(),
                    Some(&mask),
                );
            }
        }
        for component in drawn {
            if let Some(path) = polygon_path(component, &to_px) {
                paint.set_color(rgb(WALL_STROKE));
                pixmap.stroke_path(&path, &paint, &wall_stroke, Transform::identity(), None);
            }
        }
    }

    for wall in doc.walls_on_level(level_id) {
        for opening in doc.openings_on_wall(wall.id) {
            if opening.kind != OpeningKind::Door {
                continue;
            }
            let Some((s0, s1)) = opening.span(wall.length_mm()) else {
                continue;
            };
            let a = lerp(wall.start(), wall.end(), s0.clamp(0.0, 1.0));
            let b = lerp(wall.start(), wall.end(), s1.clamp(0.0, 1.0));
            let mut sill = PathBuilder::new();
            let (ax, ay) = to_px(a);
            let (bx, by) = to_px(b);
            sill.move_to(ax, ay);
            sill.line_to(bx, by);
            if let Some(line) = sill.finish() {
                paint.set_color(rgb(DOOR_SILL));
                pixmap.stroke_path(
                    &line,
                    &paint,
                    &Stroke {
                        width: (24.0 * scale) as f32,
                        ..Stroke::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
            let color = domowik_format::appearance::door_plan_color(opening)
                .ok()
                .flatten()
                .map(|c| c.0.into())
                .unwrap_or(DOOR_SILL);
            paint.set_color(rgb(color));
            match opening.effective_mechanism() {
                OpeningMechanism::DoorSliding => {
                    let axis = (b.x - a.x, b.y - a.y);
                    let len = axis.0.hypot(axis.1);
                    if len > 0.0 {
                        let n = (-axis.1 / len, axis.0 / len);
                        let off = wall.thickness_mm * 0.5 + 30.0;
                        let p0 = to_px(Point::new(a.x + n.0 * off, a.y + n.1 * off));
                        let p1 = to_px(Point::new(b.x + n.0 * off, b.y + n.1 * off));
                        let mut bar = PathBuilder::new();
                        bar.move_to(p0.0, p0.1);
                        bar.line_to(p1.0, p1.1);
                        if let Some(line) = bar.finish() {
                            pixmap.stroke_path(
                                &line,
                                &paint,
                                &Stroke {
                                    width: (26.0 * scale) as f32,
                                    ..Stroke::default()
                                },
                                Transform::identity(),
                                None,
                            );
                        }
                    }
                }
                OpeningMechanism::DoorGarage => {
                    let axis = (b.x - a.x, b.y - a.y);
                    let len = axis.0.hypot(axis.1);
                    if len > 0.0 {
                        let n = (-axis.1 / len, axis.0 / len);
                        let half = (wall.thickness_mm * 0.22).max(28.0);
                        let sign = match opening.opens_toward {
                            Side::Left => 1.0,
                            Side::Right => -1.0,
                        };
                        let track = (len * 0.14).clamp(160.0, 320.0) * sign;
                        let mut pb = PathBuilder::new();
                        for d in [-half, half] {
                            let p0 = to_px(Point::new(a.x + n.0 * d, a.y + n.1 * d));
                            let p1 = to_px(Point::new(b.x + n.0 * d, b.y + n.1 * d));
                            pb.move_to(p0.0, p0.1);
                            pb.line_to(p1.0, p1.1);
                        }
                        for end in [a, b] {
                            let c0 = to_px(Point::new(end.x - n.0 * half, end.y - n.1 * half));
                            let c1 = to_px(Point::new(end.x + n.0 * half, end.y + n.1 * half));
                            pb.move_to(c0.0, c0.1);
                            pb.line_to(c1.0, c1.1);
                            let t0 = to_px(end);
                            let t1 = to_px(Point::new(end.x + n.0 * track, end.y + n.1 * track));
                            pb.move_to(t0.0, t0.1);
                            pb.line_to(t1.0, t1.1);
                        }
                        if let Some(lines) = pb.finish() {
                            pixmap.stroke_path(
                                &lines,
                                &paint,
                                &Stroke {
                                    width: (24.0 * scale) as f32,
                                    ..Stroke::default()
                                },
                                Transform::identity(),
                                None,
                            );
                        }
                    }
                }
                _ => {
                    let (hinge, tip) = domowik_geometry::walls::leaf_endpoints(opening, a, b);
                    let mut leaf = PathBuilder::new();
                    let (hx, hy) = to_px(hinge);
                    let (tx, ty) = to_px(tip);
                    leaf.move_to(hx, hy);
                    leaf.line_to(tx, ty);
                    if let Some(line) = leaf.finish() {
                        pixmap.stroke_path(
                            &line,
                            &paint,
                            &Stroke {
                                width: (30.0 * scale) as f32,
                                ..Stroke::default()
                            },
                            Transform::identity(),
                            None,
                        );
                    }
                }
            }
        }
    }

    // 6. Floor furniture, cabinetry, countertops, appliances, and floor fixtures.
    for asset in prepared_assets
        .iter()
        .filter(|a| a.draw_priority >= 20 && a.draw_priority < 70)
    {
        paint_classified_asset(&mut pixmap, asset, scale, &to_px);
    }

    // 7. Overhead architectural bodies (bulkheads / soffits) and overhead assets
    //    (upper cabinets 1200–2100 mm, ceiling fixtures 2100+ mm).
    for item in construction.iter().filter(|c| c.is_overhead) {
        paint_classified_construction(&mut pixmap, item, scale, &to_px);
    }
    for asset in prepared_assets.iter().filter(|a| a.draw_priority >= 70) {
        paint_classified_asset(&mut pixmap, asset, scale, &to_px);
    }

    // 8. Collision-managed labels last, on top of everything.
    let mut label_warnings = Vec::new();
    let pad_mm = (4.0 / scale.max(0.01)).clamp(20.0, 60.0);
    let mut placer = LabelPlacer::new(Some(canvas_bounds), pad_mm);
    let annotator = label::Annotator::new()?;

    if review {
        // Draw the 1 m scale bar in the bottom margin regardless of label mode.
        let y = min.y - margin * 0.6;
        let (x0, y0) = to_px(Point::new(min.x, y));
        let (x1, _) = to_px(Point::new(min.x + 1000.0, y));
        let thickness = (3.0f32).max((2.0 * scale) as f32);
        if let Some(rect) = tiny_skia::Rect::from_xywh(x0, y0 - thickness / 2.0, x1 - x0, thickness)
        {
            let mut bar_paint = Paint::default();
            bar_paint.set_color(rgb(LABEL_INK));
            pixmap.fill_rect(rect, &bar_paint, Transform::identity(), None);
        }
    }

    if label_mode != LabelMode::None {
        let force = label_mode == LabelMode::All;

        // Reserve & paint room labels first (BEHAVIOR-SPEC R5.3.3).
        let room_labels = label::labels_for(doc, &projection)?;
        label_warnings = room_labels.warnings;
        paint.set_color(rgb(LABEL_INK));
        for placed in &room_labels.placed {
            let all_contours: Vec<Vec<[f64; 2]>> = placed
                .lines
                .iter()
                .flat_map(|l| l.contours.iter().cloned())
                .collect();
            if let Some(bounds_mm) = contours_bounds(&all_contours) {
                let text = placed
                    .lines
                    .iter()
                    .map(|l| l.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                placer.reserve(PlacedLabelBox {
                    kind: LabelKind::Room,
                    entity_id: Some(placed.record),
                    text,
                    bounds_mm,
                });
            }
            for line in &placed.lines {
                fill_contours(&mut pixmap, &line.contours, LABEL_INK, &to_px);
            }
        }

        // Reserve & paint stair direction labels next.
        for item in &construction {
            if item.item.direction.is_empty() {
                continue;
            }
            if let Some((contours, _)) = annotator.text(
                item.item.direction,
                120.0,
                item.item.label_mm[0],
                item.item.label_mm[1] + 80.0,
            ) {
                if let Some(bounds_mm) = contours_bounds(&contours) {
                    placer.reserve(PlacedLabelBox {
                        kind: LabelKind::Stair,
                        entity_id: Some(item.item.id),
                        text: item.item.direction.to_owned(),
                        bounds_mm,
                    });
                }
                fill_contours(&mut pixmap, &contours, (0x24, 0x3b, 0x53), &to_px);
            }
        }

        // Review dimensions (1 m scale bar label, walls, openings).
        if review {
            let em = REVIEW_EM_PX / scale;
            let gap = 0.4 * em;
            let y = min.y - margin * 0.6;
            if let Some((contours, _)) = annotator.text("1 m", em, min.x + 500.0, y + gap) {
                if let Some(bounds_mm) = contours_bounds(&contours) {
                    placer.reserve(PlacedLabelBox {
                        kind: LabelKind::ScaleBar,
                        entity_id: None,
                        text: "1 m".into(),
                        bounds_mm,
                    });
                }
                fill_contours(&mut pixmap, &contours, LABEL_INK, &to_px);
            }

            let numbering = refs::Numbering::new(doc);
            for wall in doc.walls.iter().filter(|w| w.level_id == level_id) {
                let (a, b) = (wall.start(), wall.end());
                let len = wall.length_mm();
                if len <= 0.0 {
                    continue;
                }
                let t = ((b.x - a.x) / len, (b.y - a.y) / len);
                let n = (-t.1, t.0);
                let text = format!(
                    "W{} {} · {:.0}",
                    numbering.wall(wall.id),
                    refs::short_id(wall.id),
                    len
                );
                let mid = Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                place_review_beside(
                    &mut pixmap,
                    &annotator,
                    &mut placer,
                    LabelKind::Wall,
                    Some(wall.id),
                    &text,
                    em,
                    mid,
                    t,
                    n,
                    wall.thickness_mm / 2.0 + gap,
                    REVIEW_WALL_INK,
                    force,
                    &to_px,
                );
                for opening in doc.openings_on_wall(wall.id) {
                    let centre =
                        Point::new(a.x + (b.x - a.x) * opening.u, a.y + (b.y - a.y) * opening.u);
                    let text = format!(
                        "{}{} {:.0}",
                        refs::opening_letter(opening.kind),
                        numbering.opening(opening.id),
                        opening.width_mm
                    );
                    place_review_beside(
                        &mut pixmap,
                        &annotator,
                        &mut placer,
                        LabelKind::Opening,
                        Some(opening.id),
                        &text,
                        em * 0.9,
                        centre,
                        t,
                        (-n.0, -n.1),
                        wall.thickness_mm / 2.0 + gap,
                        REVIEW_OPENING_INK,
                        force,
                        &to_px,
                    );
                }
            }
        }

        // Collision-managed asset labels in deterministic priority order.
        let asset_em = if review {
            (REVIEW_EM_PX * 0.78 / scale).clamp(40.0, 140.0)
        } else {
            (10.5 / scale.max(0.01)).clamp(55.0, 110.0)
        };
        let cap = annotator.cap_height(asset_em);
        let label_h = (cap + 0.35 * asset_em).max(asset_em);
        let gap_mm = 0.45 * asset_em;

        for idx in label_order_indices(&prepared_assets) {
            let asset = &prepared_assets[idx];
            if !force && !passes_auto_label_threshold(asset, scale) {
                continue;
            }
            if force && matches!(asset.style, ItemVisualStyle::DimmedReference) {
                continue;
            }
            let Some(text) = compact_asset_label(asset.inst, review) else {
                continue;
            };
            let Some(label_w) = annotator.width(&text, asset_em) else {
                continue;
            };
            let candidates = candidate_anchors_for_aabb(asset.aabb, label_w, label_h, gap_mm);
            let Some(placed) = placer.try_place(
                LabelKind::Asset,
                Some(asset.inst.id),
                text.clone(),
                label_w,
                label_h,
                &candidates,
                force,
            ) else {
                continue;
            };
            let [cx, cy] = placed.bounds_mm.center();
            if let Some((contours, _)) = annotator.text(&text, asset_em, cx, cy - cap * 0.5) {
                let ink = match asset.style {
                    ItemVisualStyle::DashedOverhead => (0x45, 0x5a, 0x6e),
                    ItemVisualStyle::EmphasizedElevated => (0x1b, 0x43, 0x61),
                    ItemVisualStyle::EmphasizedCeiling => (0x3f, 0x32, 0x6b),
                    _ => REVIEW_FURNITURE_INK,
                };
                fill_contours(&mut pixmap, &contours, ink, &to_px);
            }
        }
    }

    let png = pixmap
        .encode_png()
        .map_err(|e| CliError::Failure(format!("could not encode PNG: {e}")))?;
    Ok(Raster {
        png,
        width,
        height,
        scale,
        origin_mm: [ox, oy],
        label_warnings,
        construction_diagnostics,
        placed_labels: placer.into_placed(),
    })
}

fn blend_rgb_with_white([r, g, b]: [u8; 3], factor: f64) -> (u8, u8, u8) {
    let blend = |c: u8| -> u8 { ((255.0 * (1.0 - factor) + f64::from(c) * factor).round()) as u8 };
    (blend(r), blend(g), blend(b))
}

fn paint_classified_asset(
    pixmap: &mut Pixmap,
    asset: &ResolvedPlanAsset<'_>,
    scale: f64,
    to_px: &impl Fn(Point) -> (f32, f32),
) {
    let [w, d] = asset.footprint_mm;
    let center = asset.center_mm;
    let rot_deg = asset.rotation_deg;
    let hw = w * 0.5;
    let hd = d * 0.5;
    let symbol = asset
        .inst
        .parametric()
        .map(domowik_models::parametric::plan_symbol);
    let ring: Vec<Point> = match symbol.as_ref().and_then(|s| s.outline.as_ref()) {
        Some(poly) if poly.len() >= 3 => poly
            .iter()
            .map(|p| rotate_local(center, p[0] * w, p[1] * d, rot_deg))
            .collect(),
        _ => vec![
            rotate_local(center, -hw, -hd, rot_deg),
            rotate_local(center, hw, -hd, rot_deg),
            rotate_local(center, hw, hd, rot_deg),
            rotate_local(center, -hw, hd, rot_deg),
        ],
    };

    let is_ceiling_lamp = matches!(asset.inst.role, Some(AssetRole::LampCeiling));
    let base_w = (1.5_f32).max((14.0 * scale) as f32);
    let (fill_color, stroke_color, stroke_w, dashed) = match asset.style {
        ItemVisualStyle::Hidden => return,
        ItemVisualStyle::Solid => {
            if asset.category == PlanItemCategory::FloorFinish {
                (
                    Some(rgb((0xed, 0xe6, 0xda))),
                    rgb((0x9d, 0x92, 0x82)),
                    (1.2_f32).max((10.0 * scale) as f32),
                    false,
                )
            } else {
                (
                    Some(rgb(FURNITURE_FILL)),
                    rgb(FURNITURE_STROKE),
                    base_w,
                    false,
                )
            }
        }
        ItemVisualStyle::Countertop => (
            Some(rgba((0xf0, 0xec, 0xe4), 200)),
            rgb((0x7a, 0x70, 0x62)),
            (1.2_f32).max((12.0 * scale) as f32),
            false,
        ),
        ItemVisualStyle::Appliance => {
            if asset.category == PlanItemCategory::TechnicalFixture {
                (
                    Some(rgb(FIXTURE_FILL)),
                    rgb((0x4c, 0x64, 0x75)),
                    (1.2_f32).max((12.0 * scale) as f32),
                    false,
                )
            } else {
                (
                    Some(rgb((0xd8, 0xe2, 0xe8))),
                    rgb((0x45, 0x58, 0x66)),
                    base_w,
                    false,
                )
            }
        }
        ItemVisualStyle::DashedOverhead => (
            None,
            rgb((0x5b, 0x6f, 0x82)),
            (1.4_f32).max((12.0 * scale) as f32),
            true,
        ),
        ItemVisualStyle::EmphasizedElevated => (
            Some(rgb((0xd5, 0xe4, 0xee))),
            rgb((0x24, 0x55, 0x7a)),
            (2.0_f32).max((18.0 * scale) as f32),
            false,
        ),
        ItemVisualStyle::EmphasizedCeiling => {
            if is_ceiling_lamp {
                (
                    Some(rgb((0xf5, 0xe6, 0xc8))),
                    rgb((0x9a, 0x65, 0x10)),
                    (2.0_f32).max((18.0 * scale) as f32),
                    false,
                )
            } else {
                (
                    Some(rgb((0xe8, 0xdf, 0xf2))),
                    rgb((0x4a, 0x3d, 0x7a)),
                    (2.0_f32).max((18.0 * scale) as f32),
                    false,
                )
            }
        }
        ItemVisualStyle::DimmedReference => (
            None,
            rgba((0xb5, 0xaf, 0xa4), 140),
            (1.0_f32).max((8.0 * scale) as f32),
            false,
        ),
    };

    let dash = if dashed {
        StrokeDash::new(
            vec![
                (60.0 * scale).max(4.0) as f32,
                (45.0 * scale).max(3.0) as f32,
            ],
            0.0,
        )
    } else {
        None
    };

    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    if let Some(path) = ring_path(&ring, to_px) {
        if let Some(fc) = fill_color {
            paint.set_color(fc);
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        paint.set_color(stroke_color);
        pixmap.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: stroke_w,
                dash: dash.clone(),
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }

    if is_ceiling_lamp {
        let mut cross = PathBuilder::new();
        for (a, b) in [
            (
                rotate_local(center, -hw * 0.65, -hd * 0.65, rot_deg),
                rotate_local(center, hw * 0.65, hd * 0.65, rot_deg),
            ),
            (
                rotate_local(center, -hw * 0.65, hd * 0.65, rot_deg),
                rotate_local(center, hw * 0.65, -hd * 0.65, rot_deg),
            ),
        ] {
            let (x0, y0) = to_px(a);
            let (x1, y1) = to_px(b);
            cross.move_to(x0, y0);
            cross.line_to(x1, y1);
        }
        if let Some(path) = cross.finish() {
            paint.set_color(stroke_color);
            pixmap.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: (stroke_w * 0.85).max(1.0),
                    dash,
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
        return;
    }

    if matches!(asset.style, ItemVisualStyle::DimmedReference) {
        return;
    }

    if let Some(symbol) = symbol {
        for [a, b] in symbol.lines {
            let p0 = rotate_local(center, a[0] * w, a[1] * d, rot_deg);
            let p1 = rotate_local(center, b[0] * w, b[1] * d, rot_deg);
            let mut seg = PathBuilder::new();
            let (x0, y0) = to_px(p0);
            let (x1, y1) = to_px(p1);
            seg.move_to(x0, y0);
            seg.line_to(x1, y1);
            if let Some(line) = seg.finish() {
                paint.set_color(stroke_color);
                pixmap.stroke_path(
                    &line,
                    &paint,
                    &Stroke {
                        width: (stroke_w * 0.85).max(1.0),
                        dash: dash.clone(),
                        ..Stroke::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
    } else if !matches!(
        asset.category,
        PlanItemCategory::FloorFinish | PlanItemCategory::Countertop
    ) {
        let front_mid = rotate_local(center, 0.0, hd, rot_deg);
        let tick_inner = rotate_local(center, 0.0, hd - (d * 0.25).min(150.0), rot_deg);
        let mut tick = PathBuilder::new();
        let (x0, y0) = to_px(tick_inner);
        let (x1, y1) = to_px(front_mid);
        tick.move_to(x0, y0);
        tick.line_to(x1, y1);
        if let Some(line) = tick.finish() {
            paint.set_color(stroke_color);
            pixmap.stroke_path(
                &line,
                &paint,
                &Stroke {
                    width: stroke_w,
                    dash,
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
    }
}

fn paint_classified_construction(
    pixmap: &mut Pixmap,
    entry: &ClassifiedConstruction,
    scale: f64,
    to_px: &impl Fn(Point) -> (f32, f32),
) {
    let item = &entry.item;
    let p = Polygon {
        outer: item.outline_mm.iter().copied().map(Point::from).collect(),
        holes: item
            .holes_mm
            .iter()
            .map(|h| h.iter().copied().map(Point::from).collect())
            .collect(),
    };
    let (fill_color, stroke_color, stroke_w, dashed) = match entry.style {
        ItemVisualStyle::Hidden => return,
        ItemVisualStyle::DashedOverhead => (
            None,
            rgb((0x5b, 0x6f, 0x82)),
            (1.4_f32).max((12.0 * scale) as f32),
            true,
        ),
        ItemVisualStyle::EmphasizedElevated => (
            Some(rgb((0xd5, 0xe4, 0xee))),
            rgb((0x24, 0x55, 0x7a)),
            (1.8_f32).max((16.0 * scale) as f32),
            false,
        ),
        ItemVisualStyle::EmphasizedCeiling => (
            Some(rgb((0xdc, 0xe8, 0xf5))),
            rgb((0x24, 0x55, 0x7a)),
            (2.0_f32).max((18.0 * scale) as f32),
            false,
        ),
        ItemVisualStyle::DimmedReference => (
            None,
            rgba((0x9a, 0xa4, 0xad), 140),
            (1.0_f32).max((8.0 * scale) as f32),
            false,
        ),
        _ => (
            Some(rgb((0xe6, 0xdf, 0xd2))),
            rgb((0x40, 0x53, 0x63)),
            (1.0_f32).max((12.0 * scale) as f32),
            false,
        ),
    };
    let dash = if dashed {
        StrokeDash::new(
            vec![
                (60.0 * scale).max(4.0) as f32,
                (45.0 * scale).max(3.0) as f32,
            ],
            0.0,
        )
    } else {
        None
    };

    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    if let Some(path) = polygon_path(&p, to_px) {
        if let Some(fc) = fill_color {
            paint.set_color(fc);
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::EvenOdd,
                Transform::identity(),
                None,
            );
        }
        paint.set_color(stroke_color);
        pixmap.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: stroke_w,
                dash: dash.clone(),
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
    paint.set_color(stroke_color);
    for [a, b] in &item.segments_mm {
        let (ax, ay) = to_px((*a).into());
        let (bx, by) = to_px((*b).into());
        let mut pb = PathBuilder::new();
        pb.move_to(ax, ay);
        pb.line_to(bx, by);
        if let Some(path) = pb.finish() {
            pixmap.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: stroke_w,
                    dash: dash.clone(),
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn place_review_beside(
    pixmap: &mut Pixmap,
    annotator: &label::Annotator,
    placer: &mut LabelPlacer,
    kind: LabelKind,
    entity_id: Option<Uuid>,
    text: &str,
    em: f64,
    anchor: Point,
    tangent: (f64, f64),
    n: (f64, f64),
    clearance: f64,
    ink: (u8, u8, u8),
    force: bool,
    to_px: &impl Fn(Point) -> (f32, f32),
) {
    let Some(width) = annotator.width(text, em) else {
        return;
    };
    let cap = annotator.cap_height(em);
    let label_h = (cap + 0.35 * em).max(em);
    let reach = clearance + (n.0.abs() * width + n.1.abs() * label_h) * 0.5;
    let step = width * 0.65 + em;
    let candidates = [
        [anchor.x + n.0 * reach, anchor.y + n.1 * reach],
        [
            anchor.x + n.0 * reach + tangent.0 * step,
            anchor.y + n.1 * reach + tangent.1 * step,
        ],
        [
            anchor.x + n.0 * reach - tangent.0 * step,
            anchor.y + n.1 * reach - tangent.1 * step,
        ],
        [
            anchor.x + n.0 * (reach + label_h * 1.15),
            anchor.y + n.1 * (reach + label_h * 1.15),
        ],
    ];
    let Some(placed) = placer.try_place(
        kind,
        entity_id,
        text.to_owned(),
        width,
        label_h,
        &candidates,
        force,
    ) else {
        return;
    };
    let [cx, cy] = placed.bounds_mm.center();
    if let Some((contours, _)) = annotator.text(text, em, cx, cy - cap * 0.5) {
        fill_contours(pixmap, &contours, ink, to_px);
    }
}

/// BEHAVIOR-SPEC §2.5's anchor transform, written as the specification writes
/// it: `p = t + s·R(θ)·q`, with `R(θ) = [[cosθ, −sinθ], [sinθ, cosθ]]` and θ
/// in degrees counter-clockwise.
///
/// `q` is the image point `(column, −row)`. §2.5 does not say which way an
/// image's own Y axis runs, and its worked example has `q_y = 0`, so the
/// example does not decide it. This is the reading under which θ = 0 places
/// the image by its top-left corner and grows it downward in plan — what
/// every document written so far assumes, and what the un-rotated renderer
/// already did.
pub fn anchor_to_plan(tx: f64, ty: f64, s: f64, theta_deg: f64, col: f64, row: f64) -> Point {
    let (sin, cos) = theta_deg.to_radians().sin_cos();
    let (qx, qy) = (col, -row);
    Point::new(
        tx + s * (cos * qx - sin * qy),
        ty + s * (sin * qx + cos * qy),
    )
}

/// The plan extent of each decodable background image on `level_id`.
///
/// Requires decoding, because an image's plan size is its PIXEL size times its
/// anchor scale and nothing records the pixel size separately. An image that
/// does not decode contributes no extent, which is consistent with it not
/// being drawn.
pub(crate) fn background_extents(
    doc: &Document,
    level_id: Uuid,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Vec<(Point, Point)> {
    let Some(level) = doc.level(level_id) else {
        return Vec::new();
    };
    level
        .background_images
        .iter()
        .filter_map(|image| {
            let mm = image.anchor.scale_uniform;
            if !mm.is_finite() || mm <= 0.0 {
                return None;
            }
            let theta = image.anchor.rotation_deg;
            if !theta.is_finite() {
                return None;
            }
            let source = Pixmap::decode_png(assets.get(&image.digest)?).ok()?;
            let (tx, ty) = (
                image.anchor.translation_mm[0],
                image.anchor.translation_mm[1],
            );
            // The AXIS-ALIGNED bound of the PLACED image. A rotated rectangle
            // is not its own bounding box, and sizing an export to the
            // unrotated one crops a rotated scan — which looks exactly like
            // the image having failed to load.
            let (w, h) = (f64::from(source.width()), f64::from(source.height()));
            let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)]
                .map(|(col, row)| anchor_to_plan(tx, ty, mm, theta, col, row));
            let min_x = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
            let max_x = corners
                .iter()
                .map(|p| p.x)
                .fold(f64::NEG_INFINITY, f64::max);
            let min_y = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
            let max_y = corners
                .iter()
                .map(|p| p.y)
                .fold(f64::NEG_INFINITY, f64::max);
            Some((Point::new(min_x, min_y), Point::new(max_x, max_y)))
        })
        .collect()
}

/// Reduces `scale` until the image fits both bounds.
///
/// Returns the largest scale at or below the request that satisfies
/// [`MAX_DIMENSION`] on each side and [`MAX_PIXELS`] on the product.
fn clamp_scale(scale: f64, plan_w: f64, plan_h: f64) -> f64 {
    let mut s = scale;
    let longest = plan_w.max(plan_h).max(f64::MIN_POSITIVE);
    s = s.min(f64::from(MAX_DIMENSION) / longest);
    let area = (plan_w * plan_h).max(f64::MIN_POSITIVE);
    s = s.min((MAX_PIXELS as f64 / area).sqrt());
    // Never round down to nothing: a 1x1 image is a poor picture but an
    // honest one, where a zero-sized image is a failed allocation.
    s.max(f64::MIN_POSITIVE)
}

fn polygon_path(poly: &Polygon, to_px: &impl Fn(Point) -> (f32, f32)) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    for ring in std::iter::once(&poly.outer).chain(poly.holes.iter()) {
        push_ring(&mut builder, ring, to_px);
    }
    builder.finish()
}

fn ring_path(ring: &[Point], to_px: &impl Fn(Point) -> (f32, f32)) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    push_ring(&mut builder, ring, to_px);
    builder.finish()
}

fn push_ring(builder: &mut PathBuilder, ring: &[Point], to_px: &impl Fn(Point) -> (f32, f32)) {
    for (i, p) in ring.iter().enumerate() {
        let (x, y) = to_px(*p);
        if i == 0 {
            builder.move_to(x, y);
        } else {
            builder.line_to(x, y);
        }
    }
    if !ring.is_empty() {
        builder.close();
    }
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    Point::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
}

/// On-screen size of review text, in pixels per em.
const REVIEW_EM_PX: f64 = 13.0;
/// Room beside the plan for review labels on outer walls, in pixels.
const REVIEW_PAD_PX: f64 = 12.0 * REVIEW_EM_PX;
const REVIEW_WALL_INK: (u8, u8, u8) = (0x1f, 0x5f, 0xa8);
const REVIEW_OPENING_INK: (u8, u8, u8) = (0xa8, 0x4f, 0x1f);
const REVIEW_FURNITURE_INK: (u8, u8, u8) = (0x26, 0x66, 0x44);

/// Resolves an asset instance's effective 2D pose and scaled dimensions
/// (`translation_mm`, `rotation_deg`, `footprint_mm: [width, depth]`, `height_mm`),
/// matching `domowik-scene::asset_pose` and `domowik_format::layout::resolve_asset_pose`.
///
/// Decodes model meshes lazily and caches results in `dim_cache` by digest so
/// repeated instances of the same model decode at most once.
pub(crate) fn resolved_asset_2d_pose_cached(
    doc: &Document,
    asset: &AssetInstance,
    assets: &BTreeMap<String, Vec<u8>>,
    dim_cache: &mut HashMap<String, Option<[f64; 3]>>,
) -> ([f64; 2], f64, [f64; 2], f64) {
    let probe = resolve_asset_dimensions(asset, None, [1000.0, 1000.0], Some(1000.0));
    // Only decode the triangle mesh if metadata does not already supply both
    // footprint and height.
    let decoded = if !probe.footprint_approximate && !probe.height_approximate {
        None
    } else if let Some(digest) = asset.model_digest() {
        *dim_cache.entry(digest.to_owned()).or_insert_with(|| {
            assets
                .get(digest)
                .and_then(|bytes| domowik_models::dimensions(bytes).ok())
                .map(|d| d.dimensions_mm)
        })
    } else {
        None
    };

    let dims = resolve_asset_dimensions(asset, decoded, [1000.0, 1000.0], Some(1000.0));
    let footprint_mm = [dims.scaled_mm[0], dims.scaled_mm[1]];
    let height_mm = dims.scaled_mm[2];

    // `resolve_asset_pose_with_dims` passes unscaled dimensions into
    // `resolve_asset_pose`, matching `domowik-scene::asset_pose`.
    let (translation_mm, rotation_deg) = if asset.attachment.is_some() {
        let p = resolve_asset_pose_with_dims(doc, asset, dims);
        (p.translation_mm, p.rotation_deg)
    } else {
        (asset.transform.translation_mm, asset.transform.rotation_deg)
    };
    (translation_mm, rotation_deg, footprint_mm, height_mm)
}

/// Convenience wrapper for single-instance callers without an existing cache.
pub(crate) fn resolved_asset_2d_pose(
    doc: &Document,
    asset: &AssetInstance,
    assets: &BTreeMap<String, Vec<u8>>,
) -> ([f64; 2], f64, [f64; 2], f64) {
    let mut cache = HashMap::new();
    resolved_asset_2d_pose_cached(doc, asset, assets, &mut cache)
}

fn asset_extents_on_level(
    doc: &Document,
    level_id: Uuid,
    assets: &BTreeMap<String, Vec<u8>>,
    dim_cache: &mut HashMap<String, Option<[f64; 3]>>,
) -> Vec<(Point, Point)> {
    doc.asset_instances
        .iter()
        .filter(|a| a.level_id == level_id)
        .filter_map(|inst| {
            let (center, rot_deg, [w, d], _) =
                resolved_asset_2d_pose_cached(doc, inst, assets, dim_cache);
            if !center[0].is_finite()
                || !center[1].is_finite()
                || !rot_deg.is_finite()
                || !w.is_finite()
                || !d.is_finite()
                || w <= 0.0
                || d <= 0.0
            {
                return None;
            }
            let (hw, hd) = (w / 2.0, d / 2.0);
            let corners = [
                rotate_local(center, -hw, -hd, rot_deg),
                rotate_local(center, hw, -hd, rot_deg),
                rotate_local(center, hw, hd, rot_deg),
                rotate_local(center, -hw, hd, rot_deg),
            ];
            let min_x = corners.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
            let max_x = corners
                .iter()
                .map(|p| p.x)
                .fold(f64::NEG_INFINITY, f64::max);
            let min_y = corners.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
            let max_y = corners
                .iter()
                .map(|p| p.y)
                .fold(f64::NEG_INFINITY, f64::max);
            Some((Point::new(min_x, min_y), Point::new(max_x, max_y)))
        })
        .collect()
}

fn rotate_local(center: [f64; 2], dx: f64, dy: f64, rotation_deg: f64) -> Point {
    let rad = rotation_deg.to_radians();
    let (s, c) = rad.sin_cos();
    Point::new(center[0] + c * dx - s * dy, center[1] + s * dx + c * dy)
}

fn is_fixture_role(role: Option<AssetRole>) -> bool {
    matches!(
        role,
        Some(
            AssetRole::Switch
                | AssetRole::Receptacle
                | AssetRole::LampCeiling
                | AssetRole::LampWall
                | AssetRole::LampFloor
                | AssetRole::LampTable
                | AssetRole::Radiator
                | AssetRole::Thermostat
        )
    )
}

fn paint_assets(
    pixmap: &mut Pixmap,
    doc: &Document,
    level_id: Uuid,
    assets: &BTreeMap<String, Vec<u8>>,
    dim_cache: &mut HashMap<String, Option<[f64; 3]>>,
    scale: f64,
    to_px: &impl Fn(Point) -> (f32, f32),
) {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    let stroke_w = (1.5_f32).max((18.0 * scale) as f32);
    for inst in doc
        .asset_instances
        .iter()
        .filter(|a| a.level_id == level_id)
    {
        let (center, rot_deg, [w, d], _) =
            resolved_asset_2d_pose_cached(doc, inst, assets, dim_cache);
        if !center[0].is_finite()
            || !center[1].is_finite()
            || !rot_deg.is_finite()
            || !w.is_finite()
            || !d.is_finite()
            || w <= 0.0
            || d <= 0.0
        {
            continue;
        }
        let hw = w / 2.0;
        let hd = d / 2.0;
        let symbol = inst
            .parametric()
            .map(domowik_models::parametric::plan_symbol);
        let ring: Vec<Point> = match symbol.as_ref().and_then(|s| s.outline.as_ref()) {
            Some(poly) if poly.len() >= 3 => poly
                .iter()
                .map(|p| rotate_local(center, p[0] * w, p[1] * d, rot_deg))
                .collect(),
            _ => vec![
                rotate_local(center, -hw, -hd, rot_deg),
                rotate_local(center, hw, -hd, rot_deg),
                rotate_local(center, hw, hd, rot_deg),
                rotate_local(center, -hw, hd, rot_deg),
            ],
        };
        if let Some(path) = ring_path(&ring, to_px) {
            let fill = if is_fixture_role(inst.role) {
                FIXTURE_FILL
            } else {
                FURNITURE_FILL
            };
            paint.set_color(rgb(fill));
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
            paint.set_color(rgb(FURNITURE_STROKE));
            pixmap.stroke_path(
                &path,
                &paint,
                &Stroke {
                    width: stroke_w,
                    ..Stroke::default()
                },
                Transform::identity(),
                None,
            );
        }

        // Architectural plan symbol for parametric furniture (doors, tracks,
        // front orientation) or a clean front-edge orientation tick for models.
        if let Some(symbol) = symbol {
            for [a, b] in symbol.lines {
                let p0 = rotate_local(center, a[0] * w, a[1] * d, rot_deg);
                let p1 = rotate_local(center, b[0] * w, b[1] * d, rot_deg);
                let mut seg = PathBuilder::new();
                let (x0, y0) = to_px(p0);
                let (x1, y1) = to_px(p1);
                seg.move_to(x0, y0);
                seg.line_to(x1, y1);
                if let Some(line) = seg.finish() {
                    paint.set_color(rgb(FURNITURE_STROKE));
                    pixmap.stroke_path(
                        &line,
                        &paint,
                        &Stroke {
                            width: (stroke_w * 0.85).max(1.0),
                            ..Stroke::default()
                        },
                        Transform::identity(),
                        None,
                    );
                }
            }
        } else {
            let front_mid = rotate_local(center, 0.0, hd, rot_deg);
            let tick_inner = rotate_local(center, 0.0, hd - (d * 0.25).min(150.0), rot_deg);
            let mut tick = PathBuilder::new();
            let (x0, y0) = to_px(tick_inner);
            let (x1, y1) = to_px(front_mid);
            tick.move_to(x0, y0);
            tick.line_to(x1, y1);
            if let Some(line) = tick.finish() {
                paint.set_color(rgb(FURNITURE_STROKE));
                pixmap.stroke_path(
                    &line,
                    &paint,
                    &Stroke {
                        width: stroke_w,
                        ..Stroke::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
    }
}

fn fill_contours(
    pixmap: &mut Pixmap,
    contours: &[Vec<[f64; 2]>],
    ink: (u8, u8, u8),
    to_px: &impl Fn(Point) -> (f32, f32),
) {
    let mut builder = PathBuilder::new();
    for contour in contours {
        let mut points = contour.iter();
        let Some(first) = points.next() else { continue };
        let (x, y) = to_px(Point::new(first[0], first[1]));
        builder.move_to(x, y);
        for p in points {
            let (x, y) = to_px(Point::new(p[0], p[1]));
            builder.line_to(x, y);
        }
        builder.close();
    }
    if let Some(path) = builder.finish() {
        let mut paint = Paint::default();
        paint.set_color(rgb(ink));
        paint.anti_alias = true;
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domowik_format::{Level, Wall};

    const P: fn(f64, f64) -> Point = Point::new;

    fn closed_room() -> (Document, Uuid) {
        let mut doc = Document::with_ground_floor();
        let level = doc.levels[0].id;
        let corners = [(0.0, 0.0), (4000.0, 0.0), (4000.0, 3000.0), (0.0, 3000.0)];
        for i in 0..4 {
            let (x0, y0) = corners[i];
            let (x1, y1) = corners[(i + 1) % 4];
            doc.walls
                .push(Wall::new(level, P(x0, y0), P(x1, y1), 200.0, 2500.0));
        }
        (doc, level)
    }

    /// Issue 0103: review labels are a constant size in pixels, so when the
    /// requested scale is clamped the margin must still leave that much room.
    #[test]
    fn a_clamped_review_export_keeps_label_room_beside_the_plan() {
        let mut doc = Document::with_ground_floor();
        let level = doc.levels[0].id;
        let corners = [
            (0.0, 0.0),
            (0.0, 100_000.0),
            (100_000.0, 100_000.0),
            (100_000.0, 0.0),
        ];
        for i in 0..4 {
            let (x0, y0) = corners[i];
            let (x1, y1) = corners[(i + 1) % 4];
            doc.walls
                .push(Wall::new(level, P(x0, y0), P(x1, y1), 200.0, 2500.0));
        }
        let raster = render_level_review(&doc, level, 10.0, &BTreeMap::new()).expect("renders");
        assert!(
            raster.scale < 1.0,
            "the scale was clamped: {}",
            raster.scale
        );
        // The wall band's outer face is at x = -100 mm.
        let left_px = (-100.0 - raster.origin_mm[0]) * raster.scale;
        assert!(
            left_px >= REVIEW_PAD_PX - 1.0,
            "only {left_px} px of label room"
        );
        let plain = render_level_with_assets(&doc, level, 10.0, &BTreeMap::new()).expect("renders");
        assert!(((-100.0 - plain.origin_mm[0]) * plain.scale) < REVIEW_PAD_PX);
    }

    fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
        let pixmap = Pixmap::decode_png(png).expect("valid png");
        (pixmap.width(), pixmap.height(), pixmap.data().to_vec())
    }

    /// SVG and PNG must agree about what a document looks like. PNG omitted
    /// the door leaf entirely once the opening fields became typed, so the two
    /// exports gave different answers for the same plan.
    #[test]
    fn a_door_leaf_reaches_the_pixels_in_png_too() {
        let render = |toward| {
            let (mut doc, level) = closed_room();
            let wall = doc.walls[0].clone();
            let mut o =
                domowik_format::Opening::door(wall.id, 0.5, 900.0, 2100.0, wall.thickness_mm);
            o.opens_toward = toward;
            o.swing_deg = 90.0;
            doc.openings.push(o);
            assert!(doc.validate().is_empty(), "{:?}", doc.validate());
            render_level(&doc, level, 1.0).expect("renders")
        };
        // A leaf that swings one way must not produce the same pixels as one
        // that swings the other.
        assert_ne!(
            render(domowik_format::Side::Left).png,
            render(domowik_format::Side::Right).png,
            "the swing direction must be visible in the raster"
        );
    }

    #[test]
    fn output_is_a_png_of_the_expected_size() {
        let (doc, level) = closed_room();
        let out = render_level(&doc, level, 0.1).expect("render");
        assert_eq!(&out.png[..8], b"\x89PNG\r\n\x1a\n", "PNG signature");
        // Extent is 4200 x 3200 mm (walls plus half thickness), plus 500 mm of
        // margin on each side, at 0.1 px/mm.
        assert_eq!(out.width, 520);
        assert_eq!(out.height, 420);
        assert_eq!(out.scale, 0.1, "no clamping at this size");
        let (w, h, _) = decode(&out.png);
        assert_eq!((w, h), (out.width, out.height));
    }

    #[test]
    fn the_same_document_renders_the_same_pixels() {
        // The determinism target: PIXEL equality.
        let (doc, level) = closed_room();
        let a = render_level(&doc, level, 0.2).expect("a");
        let b = render_level(&doc, level, 0.2).expect("b");
        assert_eq!(decode(&a.png).2, decode(&b.png).2);
    }

    #[test]
    fn the_same_document_encodes_the_same_bytes_within_one_build() {
        // Byte equality is a CONSEQUENCE of a deterministic encoder at a
        // pinned version, not a promise across upgrades. Asserting it here is
        // what makes a regression visible; the distinction is in the module
        // documentation so nobody reads this as the stronger claim.
        let (doc, level) = closed_room();
        let a = render_level(&doc, level, 0.2).expect("a");
        let b = render_level(&doc, level, 0.2).expect("b");
        assert_eq!(a.png, b.png);
    }

    #[test]
    fn a_room_is_painted_lighter_than_the_walls_around_it() {
        // The cheapest assertion that the paint model actually ran: sample the
        // centre of the room and a point inside a wall.
        let (doc, level) = closed_room();
        let out = render_level(&doc, level, 0.1).expect("render");
        let pixmap = Pixmap::decode_png(&out.png).expect("valid png");
        let at = |x: f64, y: f64| -> [u8; 4] {
            let px = ((x + 500.0 - -100.0) * out.scale) as u32;
            let py = ((3100.0 + 500.0 - y) * out.scale) as u32;
            let i = ((py * pixmap.width() + px) * 4) as usize;
            let d = pixmap.data();
            [d[i], d[i + 1], d[i + 2], d[i + 3]]
        };
        let room = at(2000.0, 1500.0);
        let wall = at(2000.0, 0.0);
        assert!(
            room[0] > wall[0] && room[1] > wall[1] && room[2] > wall[2],
            "room {room:?} should be lighter than wall {wall:?}"
        );
    }

    /// The pixel colour at plan point `(x, y)` of a raster.
    fn pixel(out: &Raster, x: f64, y: f64) -> [u8; 4] {
        let pixmap = Pixmap::decode_png(&out.png).expect("valid png");
        let px = ((x - out.origin_mm[0]) * out.scale) as u32;
        let py = ((out.origin_mm[1] - y) * out.scale) as u32;
        let i = ((py * pixmap.width() + px) * 4) as usize;
        let d = pixmap.data();
        [d[i], d[i + 1], d[i + 2], d[i + 3]]
    }

    /// R4.2.2 in pixels: a partial-depth window (100 of 200 mm, Left face)
    /// leaves wall below its notch; a full-depth door cutting INTO a join
    /// patch leaves the patch wall-coloured.
    #[test]
    fn cuts_are_taken_from_the_wall_mass_and_never_erase_kept_material() {
        let (mut doc, level) = closed_room();
        let bottom = doc.walls[0].id;
        let mut window = domowik_format::Opening::door(bottom, 0.5, 1200.0, 1300.0, 100.0);
        window.side = domowik_format::Side::Left;
        doc.openings.push(window);
        let out = render_level(&doc, level, 0.5).expect("renders");
        let wall = pixel(&out, 500.0, 0.0);
        assert_eq!(pixel(&out, 2000.0, -50.0), wall, "material below the notch");
        assert_ne!(pixel(&out, 2000.0, 50.0), wall, "the notch is cut");

        // The corner joined at (4000, 0) by a patch; a door on the right
        // wall whose footprint reaches down into the corner square.
        let (mut doc, level) = closed_room();
        let (bottom, right) = (doc.walls[0].id, doc.walls[1].id);
        doc.joins.push(domowik_format::WallJoin::new(vec![
            domowik_format::JoinMember::new(bottom, domowik_format::Role::End),
            domowik_format::JoinMember::new(right, domowik_format::Role::Start),
        ]));
        let door = domowik_format::Opening::door(doc.walls[1].id, 0.1, 500.0, 2100.0, 200.0);
        doc.openings.push(door);
        let out = render_level(&doc, level, 0.5).expect("renders");
        let wall = pixel(&out, 500.0, 0.0);
        // (4030, 60) lies in the right wall's cut (y ∈ [50, 550]) and inside
        // the patch diamond |x − 4000| + |y| ≤ 100, clear of the sill and
        // leaf strokes on the axis: kept. (4060, 400) is in the gap: cut.
        assert_eq!(
            pixel(&out, 4030.0, 60.0),
            wall,
            "the patch survives the cut"
        );
        assert_ne!(pixel(&out, 4060.0, 400.0), wall, "the door gap is cut");
    }

    #[test]
    fn an_empty_level_still_renders() {
        let doc = Document::with_ground_floor();
        let out = render_level(&doc, doc.levels[0].id, 0.1).expect("render");
        assert!(out.width > 0 && out.height > 0);
        assert_eq!(&out.png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn an_absurd_scale_is_clamped_rather_than_refused() {
        // Issue 0017: maximum dimensions and memory use are BOUNDED. A user
        // who asks for too much detail wants a picture, not an error.
        let (doc, level) = closed_room();
        let out = render_level(&doc, level, 1000.0).expect("render");
        assert!(out.width <= MAX_DIMENSION, "got {}", out.width);
        assert!(out.height <= MAX_DIMENSION, "got {}", out.height);
        assert!(
            u64::from(out.width) * u64::from(out.height) <= MAX_PIXELS,
            "{}x{} exceeds the pixel bound",
            out.width,
            out.height
        );
        assert!(out.scale < 1000.0, "the scale must be reported as reduced");
    }

    #[test]
    fn a_long_thin_plan_is_bounded_on_its_long_side() {
        // The dimension bound and the pixel bound catch different shapes: this
        // one is far under 64 megapixels and far over 16,384 on one side.
        let mut doc = Document::with_ground_floor();
        let level = doc.levels[0].id;
        doc.walls.push(Wall::new(
            level,
            P(0.0, 0.0),
            P(1_000_000.0, 0.0),
            200.0,
            2500.0,
        ));
        let out = render_level(&doc, level, 1.0).expect("render");
        assert!(out.width <= MAX_DIMENSION, "got {}", out.width);
    }

    #[test]
    fn a_non_positive_scale_is_a_usage_error() {
        let (doc, level) = closed_room();
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let err = render_level(&doc, level, bad).expect_err("must reject");
            assert_eq!(err.code(), crate::exit::USAGE, "scale {bad}");
        }
    }

    #[test]
    fn levels_render_independently() {
        let (mut doc, level) = closed_room();
        let upper = Level::new("Level 2");
        let upper_id = upper.id;
        doc.levels.push(upper);
        let ground = render_level(&doc, level, 0.1).expect("ground");
        let empty = render_level(&doc, upper_id, 0.1).expect("upper");
        assert_ne!(
            decode(&ground.png).2,
            decode(&empty.png).2,
            "an empty level must not render the ground floor's walls"
        );
    }

    // ---- background images (FORMAT-SPEC §6, BEHAVIOR-SPEC §2.5) ----

    /// A 2x1 PNG: one red pixel then one blue one.
    ///
    /// Synthetic rather than a fixture file, so the test asserts PLACEMENT
    /// against known pixels instead of against whatever a screenshot happens
    /// to contain. Eyeballing a real scan is how a correct render gets
    /// reported as broken.
    fn two_pixel_png() -> (String, Vec<u8>) {
        let mut source = Pixmap::new(2, 1).expect("2x1");
        source.pixels_mut()[0] =
            tiny_skia::PremultipliedColorU8::from_rgba(255, 0, 0, 255).expect("red");
        source.pixels_mut()[1] =
            tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 255, 255).expect("blue");
        let bytes = source.encode_png().expect("encodes");
        (domowik_container::digest_of(&bytes), bytes)
    }

    /// `with_background`, with the anchor rotated.
    fn with_rotated_background(
        scale_mm_per_px: f64,
        rotation_deg: f64,
    ) -> (Document, Uuid, BTreeMap<String, Vec<u8>>) {
        let (mut doc, level, assets) = with_background(scale_mm_per_px);
        doc.levels[0].background_images[0].anchor.rotation_deg = rotation_deg;
        (doc, level, assets)
    }

    #[test]
    fn a_rotated_anchor_moves_the_extent_and_the_pixels_together() {
        // The 2x1 image is WIDE. A counter-clockwise quarter turn must make
        // its plan extent TALL — and must move the painted pixels with it.
        // Asserting only the extent would pass against a renderer that
        // resized the canvas and then drew the image unrotated inside it.
        let s = 1000.0;
        let (doc, level, assets) = with_rotated_background(s, 90.0);

        // cos(90°) is not exactly zero in binary floating point, so the
        // rotated extent is compared within a tolerance far below a
        // millimetre rather than for bit equality.
        let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let extents = background_extents(&doc, level, &assets);
        let (min, max) = extents[0];
        assert!(close(max.x - min.x, s), "width {}", max.x - min.x);
        assert!(close(max.y - min.y, 2.0 * s), "height {}", max.y - min.y);

        let unrotated = with_background(s);
        let (umin, umax) = background_extents(&unrotated.0, unrotated.1, &unrotated.2)[0];
        assert!(close(umax.x - umin.x, 2.0 * s));
        assert!(close(umax.y - umin.y, s));

        // The red pixel is image column 0; under a CCW quarter turn it sits
        // at the BOTTOM of the rotated pair, and blue above it. Derived from
        // the §2.5 transform, not from looking at the output.
        let red_centre = anchor_to_plan(0.0, 0.0, s, 90.0, 0.5, 0.5);
        let blue_centre = anchor_to_plan(0.0, 0.0, s, 90.0, 1.5, 0.5);
        assert!(
            blue_centre.y > red_centre.y,
            "expected blue above red after a CCW turn, got {red_centre:?} and {blue_centre:?}"
        );

        let rendered = render_level_with_assets(&doc, level, 0.02, &assets).expect("render");
        let (w, h, pixels) = decode(&rendered.png);
        let at = |p: Point| -> (u8, u8, u8) {
            let x = ((p.x - rendered.origin_mm[0]) * rendered.scale) as usize;
            let y = ((rendered.origin_mm[1] - p.y) * rendered.scale) as usize;
            let i = (y.min(h as usize - 1) * w as usize + x.min(w as usize - 1)) * 4;
            (pixels[i], pixels[i + 1], pixels[i + 2])
        };
        let (rr, rg, rb) = at(red_centre);
        assert!(
            rr > 200 && rg < 60 && rb < 60,
            "red pixel is ({rr},{rg},{rb})"
        );
        let (br, bg, bb) = at(blue_centre);
        assert!(
            bb > 200 && br < 60 && bg < 60,
            "blue pixel is ({br},{bg},{bb})"
        );
    }

    fn with_background(scale_mm_per_px: f64) -> (Document, Uuid, BTreeMap<String, Vec<u8>>) {
        let (digest, bytes) = two_pixel_png();
        let mut doc = Document::with_ground_floor();
        let level = doc.levels[0].id;
        // A wall well clear of the image, so the extent is predictable and
        // the image is not painted over.
        doc.walls.push(Wall::new(
            level,
            P(0.0, -4000.0),
            P(4000.0, -4000.0),
            200.0,
            2500.0,
        ));
        doc.levels[0]
            .background_images
            .push(domowik_format::BackgroundImage {
                unknown: Default::default(),
                digest: digest.clone(),
                anchor: domowik_format::Anchor {
                    translation_mm: [0.0, 0.0],
                    scale_uniform: scale_mm_per_px,
                    rotation_deg: 0.0,
                    unknown: Default::default(),
                },
                stack_ordinal: 0,
            });
        let mut assets = BTreeMap::new();
        assets.insert(digest, bytes);
        (doc, level, assets)
    }

    #[test]
    fn a_background_image_is_placed_at_its_anchor_and_scale() {
        // 1000 mm per image pixel at 0.01 output px/mm means each image pixel
        // covers 10 output pixels, anchored with its top-left at plan (0,0).
        let (doc, level, assets) = with_background(1000.0);
        let out = render_level_with_assets(&doc, level, 0.01, &assets).expect("render");
        let pixmap = Pixmap::decode_png(&out.png).expect("valid png");

        let [ox, oy] = out.origin_mm;
        let at = |mm_x: f64, mm_y: f64| -> [u8; 4] {
            let px = ((mm_x - ox) * out.scale) as u32;
            let py = ((oy - mm_y) * out.scale) as u32;
            let i = ((py * pixmap.width() + px) * 4) as usize;
            let d = pixmap.data();
            [d[i], d[i + 1], d[i + 2], d[i + 3]]
        };
        // The red pixel spans plan x 0..1000, the blue one 1000..2000, both
        // running DOWN from y = 0.
        assert_eq!(at(500.0, -500.0), [255, 0, 0, 255], "red half");
        assert_eq!(at(1500.0, -500.0), [0, 0, 255, 255], "blue half");
        // Outside the image, the background colour shows through.
        assert_eq!(at(2500.0, -500.0), [247, 246, 243, 255], "past the image");
    }

    #[test]
    fn a_background_image_scales_with_its_anchor() {
        // Doubling millimetres-per-pixel doubles the plan area each image
        // pixel covers, so the boundary between red and blue moves.
        let (doc, level, assets) = with_background(2000.0);
        let out = render_level_with_assets(&doc, level, 0.01, &assets).expect("render");
        let pixmap = Pixmap::decode_png(&out.png).expect("valid png");
        let [ox, oy] = out.origin_mm;
        let at = |mm_x: f64, mm_y: f64| -> [u8; 4] {
            let px = ((mm_x - ox) * out.scale) as u32;
            let py = ((oy - mm_y) * out.scale) as u32;
            let i = ((py * pixmap.width() + px) * 4) as usize;
            let d = pixmap.data();
            [d[i], d[i + 1], d[i + 2], d[i + 3]]
        };
        // At 1500 mm the RED pixel now reaches, where at 1000 mm/px it was blue.
        assert_eq!(at(1500.0, -500.0), [255, 0, 0, 255]);
        assert_eq!(at(2500.0, -500.0), [0, 0, 255, 255]);
    }

    #[test]
    fn a_background_whose_blob_is_missing_is_skipped_not_fatal() {
        // FORMAT-SPEC §6: safe behaviour when optional assets are missing. A
        // missing scan must not stop a user exporting their walls.
        let (doc, level, _) = with_background(1000.0);
        let out = render_level_with_assets(&doc, level, 0.01, &BTreeMap::new())
            .expect("must still render");
        assert!(out.width > 0);
        let pixmap = Pixmap::decode_png(&out.png).expect("valid png");
        let d = pixmap.data();
        assert_eq!([d[0], d[1], d[2], d[3]], [247, 246, 243, 255]);
    }

    #[test]
    fn a_background_whose_bytes_are_not_a_png_is_skipped_not_fatal() {
        // Only PNG decodes here. A JPEG scan stores fine and does not appear —
        // a limitation, not a crash.
        let (mut doc, level, mut assets) = with_background(1000.0);
        let digest = doc.levels[0].background_images[0].digest.clone();
        assets.insert(digest, b"\xff\xd8\xff not a png".to_vec());
        doc.levels[0].background_images[0].anchor.scale_uniform = 1000.0;
        assert!(render_level_with_assets(&doc, level, 0.01, &assets).is_ok());
    }

    #[test]
    fn a_background_with_a_non_positive_scale_is_skipped() {
        let (mut doc, level, assets) = with_background(1000.0);
        for bad in [0.0, -1.0, f64::NAN] {
            doc.levels[0].background_images[0].anchor.scale_uniform = bad;
            assert!(
                render_level_with_assets(&doc, level, 0.01, &assets).is_ok(),
                "scale {bad} must be skipped, not fatal"
            );
        }
    }
}
