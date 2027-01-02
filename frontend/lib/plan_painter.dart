// The plan canvas: the document models the core hands back, and the painter
// that draws them (issue 0051).
//
// Extracted from `main.dart` and extended with passive level rendering.
//
// Every polygon, aperture and room here was computed by the Rust core. NO
// geometry is derived in Dart: rooms are measured to the INNER wall faces,
// which is what a person means by floor area and is several square metres
// away from what the centre lines enclose, and a second implementation in the
// view would disagree with the core the first time a join rule changed
// (ED-0101).

import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart' show listEquals, setEquals;
import 'package:flutter/material.dart';

import 'editor_fonts.dart';
import 'furniture_resize.dart';
import 'plan_view_presets.dart';
import 'plan_viewport.dart';
import 'stair_resize.dart';
import 'measurement_units.dart';
import 'asset_library.dart';
import 'asset_rotation.dart';
import 'clearance_overlay.dart';
import 'room_placement.dart';
import 'solid_colors_dialog.dart' show solidColor;

class Wall {
  const Wall(
    this.id,
    this.start,
    this.end,
    this.thicknessMm,
    this.heightMm, {
    this.color,
  });
  final String? color;

  final String id;
  final Offset start;
  final Offset end;
  final double thicknessMm;

  /// Authoritative per wall (R3.0.6). It affects vertical extrusion only, so
  /// the 2D canvas never draws with it — the inspector edits and shows it.
  final double heightMm;

  /// Centreline length, derived from the stored axis for display.
  double get lengthMm => (end - start).distance;
}

/// A polygon with holes, in plan millimetres.
///
/// For a ROOM face this also carries what the core decided about its label
/// (BEHAVIOR-SPEC §5.2/§5.3): which record is effectively associated, the text
/// to show, the rounded area string, where to anchor it, and a point inside
/// the face that a new record could be seeded at. None of that is computed
/// here. ED-0101: a front end chooses what the user is trying to do and never
/// decides what it means, and "which of two records names this room" is
/// exactly a meaning.
class Ring {
  const Ring(
    this.outer,
    this.holes,
    this.areaMm2, {
    this.recordId,
    this.label,
    this.displayAreaM2,
    this.labelAnchorMm,
    this.seedCandidateMm,
  });

  final List<Offset> outer;
  final List<List<Offset>> holes;

  /// Set for rooms; zero for occupied-region components.
  final double areaMm2;

  /// The effectively associated record (R5.2.4), or null when the face has no
  /// candidates and therefore no label at all (R5.3.3 absence).
  final String? recordId;

  /// The label text the core resolved: the record's name, or `Room`.
  final String? label;

  /// The area under the R5.3.2 display rule. A string, because the rounding is
  /// normative — square metres, two decimals, exact halves to EVEN — and
  /// `toStringAsFixed(2)` is not that rule.
  final String? displayAreaM2;

  /// Where R5.3.3 anchors the label: the effective record's seed.
  final Offset? labelAnchorMm;

  /// A point strictly inside the face, for seeding a new record.
  final Offset? seedCandidateMm;

  static Ring fromJson(Map<String, Object?> j) {
    List<Offset> pts(Object? v) => (v as List<Object?>)
        .map((e) => (e as List<Object?>).cast<num>())
        .map((p) => Offset(p[0].toDouble(), p[1].toDouble()))
        .toList();
    Offset? point(Object? v) {
      if (v == null) return null;
      final p = (v as List<Object?>).cast<num>();
      return Offset(p[0].toDouble(), p[1].toDouble());
    }

    return Ring(
      pts(j['outer']),
      (j['holes'] as List<Object?>).map(pts).toList(),
      (j['areaMm2'] as num?)?.toDouble() ?? 0.0,
      recordId: j['recordId'] as String?,
      label: j['label'] as String?,
      displayAreaM2: j['displayAreaM2'] as String?,
      labelAnchorMm: point(j['labelAnchorMm']),
      seedCandidateMm: point(j['seedCandidateMm']),
    );
  }
}

/// One room record as the core projected it (BEHAVIOR-SPEC §5.2).
///
/// `status` is DERIVED and arrives already decided: `associated`,
/// `superseded`, `seed-on-boundary`, `seed-in-wall` or `seed-in-exterior`.
/// The editor displays it and never computes it.
class RoomRecordView {
  const RoomRecordView(
    this.id,
    this.seedMm,
    this.name,
    this.status, {
    this.floorStyleRef,
    this.ceilingStyleRef,
  });

  final String id;
  final Offset seedMm;

  /// The AUTHORITATIVE name. Null and the empty string are different values
  /// here and stay different; only the display collapses both to `Room`.
  final String? name;
  final String status;
  final String? floorStyleRef;
  final String? ceilingStyleRef;

  bool get isAssociated => status == 'associated';

  static RoomRecordView fromJson(Map<String, Object?> j) {
    final seed = (j['seedMm'] as List<Object?>).cast<num>();
    return RoomRecordView(
      j['id'] as String,
      Offset(seed[0].toDouble(), seed[1].toDouble()),
      j['name'] as String?,
      j['status'] as String,
      floorStyleRef: j['floorStyleRef'] as String?,
      ceilingStyleRef: j['ceilingStyleRef'] as String?,
    );
  }
}

/// Built-in room floor finish presets matching `domowik-format::layout::FLOOR_FINISH_PRESETS`.
const List<(String id, String label, Color color)> floorFinishPresets = [
  ('wood-oak', 'Warm oak', Color(0xFFC6A072)),
  ('wood-light', 'Pale birch', Color(0xFFDEC8A5)),
  ('wood-walnut', 'Dark walnut', Color(0xFF7C583B)),
  ('tile-light', 'Light ceramic tile', Color(0xFFDCD8CE)),
  ('tile-slate', 'Slate tile', Color(0xFF60666E)),
  ('carpet-beige', 'Beige carpet', Color(0xFFCFC2AC)),
  ('carpet-grey', 'Grey carpet', Color(0xFF9A9D9E)),
  ('concrete', 'Polished concrete', Color(0xFFA9AAA6)),
];

Color? resolveFloorFinishColor(String? styleRef) {
  if (styleRef == null || styleRef.isEmpty) return null;
  for (final (id, _, color) in floorFinishPresets) {
    if (id == styleRef) return color;
  }
  if (RegExp(r'^#[0-9a-fA-F]{6}$').hasMatch(styleRef)) {
    return solidColor(styleRef);
  }
  return null;
}

/// One opening's derived geometry: the aperture cut and the door leaf.
class Aperture {
  const Aperture(
    this.id,
    this.isDoor,
    this.cut,
    this.hinge,
    this.tip,
    this.swingDeg, {
    this.hostWallId,
    this.u,
    this.widthMm,
    this.heightMm,
    this.sillMm,
    this.depthMm,
    this.opensToward,
    this.hingeEnd,
    this.mechanism,
    this.color,
    this.doorStyle = 'solid',
    this.leafColor,
    this.originalColor,
    this.windowSill,
    this.sillOutline = const [],
    this.glyphSegments = const [],
  });

  final String id;
  final bool isDoor;
  final List<Offset> cut;
  final Offset hinge;
  final Offset tip;
  final double swingDeg;
  final String? hostWallId;
  final double? u;
  final double? widthMm;
  final double? heightMm;
  final double? sillMm;
  final double? depthMm;
  final String? opensToward;
  final String? hingeEnd;
  final String? mechanism;
  final String? color;
  final String doorStyle;
  final String? leafColor;
  final String? originalColor;
  final Map<String, Object?>? windowSill;
  final List<Offset> sillOutline;
  final List<(Offset, Offset)> glyphSegments;

  static Aperture fromJson(Map<String, Object?> j) {
    Offset pt(Object? v) {
      final p = (v as List<Object?>).cast<num>();
      return Offset(p[0].toDouble(), p[1].toDouble());
    }

    final leaf = (j['leaf'] as List<Object?>);
    return Aperture(
      j['id'] as String,
      j['kind'] == 'door',
      (j['cut'] as List<Object?>).map(pt).toList(),
      pt(leaf[0]),
      pt(leaf[1]),
      (j['swingDeg'] as num).toDouble(),
      hostWallId: j['hostWallId'] as String?,
      u: (j['u'] as num?)?.toDouble(),
      widthMm: (j['widthMm'] as num?)?.toDouble(),
      heightMm: (j['heightMm'] as num?)?.toDouble(),
      sillMm: (j['sillMm'] as num?)?.toDouble(),
      depthMm: (j['depthMm'] as num?)?.toDouble(),
      opensToward: j['opensToward'] as String?,
      hingeEnd: j['hingeEnd'] as String?,
      mechanism: j['mechanism'] as String?,
      color: j['color'] as String?,
      doorStyle: j['doorStyle'] as String? ?? 'solid',
      leafColor: j['leafColor'] as String?,
      originalColor: j['originalColor'] as String?,
      windowSill: (j['windowSill'] as Map?)?.cast<String, Object?>(),
      sillOutline: [
        for (final p in (j['sillOutlineMm'] as List<Object?>? ?? const []))
          pt(p),
      ],
      glyphSegments: [
        for (final segment
            in (j['glyphSegments'] as List<Object?>? ?? const []))
          (pt((segment as List<Object?>)[0]), pt(segment[1])),
      ],
    );
  }
}

/// What the core derived for the level: the region walls occupy and the rooms
/// their complement encloses.
///
/// Never recomputed here. Rooms are measured to the INNER wall faces, which is
/// what a person means by floor area and is several square metres away from
/// what the centre lines enclose; a second implementation in the view would
/// disagree with the core the first time a join rule changed.
class Derived {
  const Derived(
    this.occupied,
    this.rooms,
    this.openings,
    this.floorAreaMm2, {
    this.roomRecords = const [],
    this.construction = const [],
    this.constructionDiagnostics = const [],
    this.floorSurfaces,
    this.wallPaints = const [],
    this.wallSides = const {},
    List<Ring>? drawn,
  }) : _drawn = drawn;

  /// The UNAMENDED occupied region (R3.2.1): what rooms, snapping and hit
  /// testing use. Walls are painted from [drawn].
  final List<Ring> occupied;

  final List<Ring>? _drawn;

  /// The region to PAINT: the occupied region with opening cuts (R4.2.2),
  /// computed by the core; the unamended region when there are no cuts.
  List<Ring> get drawn => _drawn ?? occupied;
  final List<Ring> rooms;
  final List<Aperture> openings;
  final double floorAreaMm2;

  /// Every room record on the level, in stable-UUID order. Separate from
  /// `rooms` because faces and records are separate things: a face exists with
  /// no record, and a record persists with no face.
  final List<RoomRecordView> roomRecords;
  final List<PlanConstruction> construction;
  final List<String> constructionDiagnostics;
  final List<Ring>? floorSurfaces;
  final List<WallPaintView> wallPaints;

  /// Per wall id: the room beside, and effective colour of, each
  /// `[Left, Right]` face, as resolved by the core.
  final Map<String, WallSidesView> wallSides;

  static const empty = Derived([], [], [], 0.0);
}

class WallPaintView {
  WallPaintView.fromJson(Map<String, Object?> j)
    : color = j['color'] as String?,
      ring = Ring.fromJson({...j, 'holes': const <Object?>[]});
  final String? color;
  final Ring ring;
}

class WallSidesView {
  WallSidesView.fromJson(Map<String, Object?> j)
    : rooms = (j['rooms'] as List<Object?>).cast<String?>(),
      colors = (j['colors'] as List<Object?>).cast<String?>();
  final List<String?> rooms;
  final List<String?> colors;
}

/// Paint-only architectural geometry supplied by Rust, on either stair level.
class PlanConstruction {
  const PlanConstruction({
    required this.id,
    required this.kind,
    required this.name,
    required this.outline,
    required this.holes,
    required this.segments,
    required this.labelAt,
    required this.direction,
    this.staircase,
  });
  final String id, kind, name, direction;
  final List<Offset> outline;
  final List<List<Offset>> holes;
  final List<(Offset, Offset)> segments;
  final Offset labelAt;
  final Map<String, Object?>? staircase;
  factory PlanConstruction.fromJson(Map<String, Object?> j) {
    Offset pt(Object? p) {
      final a = p as List<Object?>;
      return Offset((a[0] as num).toDouble(), (a[1] as num).toDouble());
    }

    return PlanConstruction(
      id: j['id'] as String,
      kind: j['kind'] as String,
      name: j['name'] as String,
      outline: (j['outlineMm'] as List<Object?>).map(pt).toList(),
      holes: (j['holesMm'] as List<Object?>)
          .map((h) => (h as List<Object?>).map(pt).toList())
          .toList(),
      segments: (j['segmentsMm'] as List<Object?>).map((s) {
        final a = s as List<Object?>;
        return (pt(a[0]), pt(a[1]));
      }).toList(),
      labelAt: pt(j['labelMm']),
      direction: j['direction'] as String,
      staircase: j['staircase'] as Map<String, Object?>?,
    );
  }
}

/// One NON-ACTIVE level, drawn beneath the active one (BEHAVIOR-SPEC §2.4).
///
/// Carries no selection state. The editor must independently exclude passive
/// levels from targeting, snapping and document edits; rendering alone cannot
/// enforce that boundary.
///
/// Geometry lists are borrowed, not copied. Callers must not mutate them after
/// publication; replace changed payloads so identity-based repaint detection
/// remains valid without walking or copying every polygon each frame.
///
/// `ghosted` distinguishes the two rendered non-active tiers: `false` is the
/// VISIBLE tier (normal rendering, below the active level), `true` the GHOSTED
/// tier (reduced emphasis, below visible). Hidden levels are not represented:
/// they are simply absent from [PlanPainter.backgroundLevels].
@immutable
class PlanLayer {
  const PlanLayer({
    required this.levelId,
    required this.walls,
    required this.derived,
    this.ghosted = false,
    this.assets = const [],
  });

  final String levelId;
  final List<Wall> walls;
  final Derived derived;
  final bool ghosted;
  final List<AssetFootprint> assets;

  /// Identity comparison on `walls` and `derived`, matching the convention
  /// [PlanPainter.shouldRepaint] already uses for the active level: these
  /// lists are rebuilt wholesale when the document changes, so identity is
  /// both correct and O(1). Deep equality would walk every polygon on every
  /// frame to learn what a pointer comparison already knows.
  @override
  bool operator ==(Object other) =>
      other is PlanLayer &&
      other.levelId == levelId &&
      other.ghosted == ghosted &&
      other.walls == walls &&
      other.derived == derived &&
      listEquals(other.assets, assets);

  @override
  int get hashCode =>
      Object.hash(levelId, ghosted, walls, derived, Object.hashAll(assets));
}

/// Presentation-only ghost footprint shown under the cursor while placing a
/// furniture or appliance model before the user clicks to commit it.
class AssetPlacementPreview {
  const AssetPlacementPreview({
    required this.centerMm,
    this.widthMm,
    this.depthMm,
    required this.name,
    this.previewKey,
  });

  final Offset centerMm;

  /// Known footprint dimensions in mm (from catalog metadata), or `null` for
  /// unmeasured local/custom models whose physical size is computed on import.
  final double? widthMm;
  final double? depthMm;
  final String name;
  final String? previewKey;

  bool get hasDimensions => widthMm != null && depthMm != null;

  @override
  bool operator ==(Object other) =>
      other is AssetPlacementPreview &&
      other.centerMm == centerMm &&
      other.widthMm == widthMm &&
      other.depthMm == depthMm &&
      other.name == name &&
      other.previewKey == previewKey;

  @override
  int get hashCode => Object.hash(centerMm, widthMm, depthMm, name, previewKey);
}

/// Presentation-only ghost opening shown under the cursor while placing a door
/// or window before clicking a wall.
class OpeningPlacementPreview {
  const OpeningPlacementPreview({
    required this.kind,
    required this.mechanism,
    required this.cursorMm,
    required this.widthMm,
    this.startMm,
    this.endMm,
    this.thicknessMm = 200.0,
    this.fits = true,
    this.blockedReason,
  });

  /// `'door'` or `'window'`.
  final String kind;
  final String mechanism;
  final Offset cursorMm;
  final double widthMm;

  /// Non-null when hovering over a host wall; endpoints along the host wall
  /// centerline at the exact projected placement candidate.
  final Offset? startMm;
  final Offset? endMm;
  final double thicknessMm;

  /// Whether the default opening fits strictly inside the wall span.
  final bool fits;
  final String? blockedReason;

  bool get onWall => startMm != null && endMm != null;

  @override
  bool operator ==(Object other) =>
      other is OpeningPlacementPreview &&
      other.kind == kind &&
      other.mechanism == mechanism &&
      other.cursorMm == cursorMm &&
      other.widthMm == widthMm &&
      other.startMm == startMm &&
      other.endMm == endMm &&
      other.thicknessMm == thicknessMm &&
      other.fits == fits &&
      other.blockedReason == blockedReason;

  @override
  int get hashCode => Object.hash(
    kind,
    mechanism,
    cursorMm,
    widthMm,
    startMm,
    endMm,
    thicknessMm,
    fits,
    blockedReason,
  );
}

class PlanPainter extends CustomPainter {
  const PlanPainter(
    this.walls,
    this.derived,
    this.selected,
    this.draft, {
    required this.view,
    this.units = UnitSystem.metric,
    this.showGrid = true,
    this.selectedJoin,
    this.selectedIds = const {},
    this.selectedJoins = const {},
    this.backgroundLevels = const [],
    this.marqueeRect,
    this.editPreview,
    this.openingPreview,
    this.warningIds = const {},
    this.doorSwingPreview,
    this.snapPoint,
    this.snapGuide,
    this.assets = const [],
    this.assetPreview,
    this.assetPlacementPreview,
    this.openingPlacementPreview,
    this.wallStartPreview,
    this.rotatingAssetId,
    this.groupPreview,
    this.modelPreviews = const {},
    this.constructionPreview = const [],
    this.roomPreview,
    this.roomCommitPulse,
    this.clearanceOverlay,
    this.resizingStairId,
    this.showStairResizeHandles = true,
    this.furnitureResizePreview,
    this.showFurnitureResizeHandles = true,
    this.visibleLayers = const {'furniture', 'lighting', 'electrical'},
    this.viewConfig = const PlanViewConfig(),
  });

  final List<Wall> walls;
  final Derived derived;
  final List<AssetFootprint> assets;
  final (String, Offset)? assetPreview;
  final AssetPlacementPreview? assetPlacementPreview;
  final OpeningPlacementPreview? openingPlacementPreview;
  final Offset? wallStartPreview;
  final String? rotatingAssetId;

  /// Same logical-pixel handle position used by canvas hit testing.
  Offset? get assetRotationHandle {
    final asset = assets.where((a) => a.id == rotatingAssetId).firstOrNull;
    return asset == null ? null : assetRotationHandlePosition(asset, view);
  }

  final (Set<String>, Offset)? groupPreview;
  final Map<String, ui.Image> modelPreviews;
  final List<PlanConstruction> constructionPreview;
  final RoomPreviewState? roomPreview;
  final RoomCommitPulse? roomCommitPulse;
  final AssetClearanceResult? clearanceOverlay;
  final String? resizingStairId;
  final bool showStairResizeHandles;
  final FurnitureResizePreview? furnitureResizePreview;
  final bool showFurnitureResizeHandles;
  final Set<String> visibleLayers;
  final PlanViewConfig viewConfig;

  List<FurnitureResizeHandle> get furnitureHandles {
    if (!showFurnitureResizeHandles ||
        selected == null ||
        selectedIds.length > 1 ||
        groupPreview != null ||
        rotatingAssetId != null) {
      return const [];
    }
    final asset = assets
        .where(
          (a) =>
              a.id == selected &&
              a.isParametric &&
              visibleLayers.contains(a.layer) &&
              preparePlanAssets([a], viewConfig, visibleLayers).isNotEmpty,
        )
        .firstOrNull;
    if (asset == null) return const [];
    final overrideCorners =
        furnitureResizePreview != null &&
            furnitureResizePreview!.instanceId == asset.id
        ? furnitureResizePreview!.cornersMm
        : null;
    return furnitureResizeHandles(
      asset,
      view,
      overrideCornersMm: overrideCorners,
    );
  }

  List<StairResizeHandle> get stairHandles {
    if (!showStairResizeHandles ||
        selected == null ||
        selectedIds.length > 1 ||
        groupPreview != null)
      return const [];
    final item =
        (resizingStairId == selected && constructionPreview.isNotEmpty
                ? constructionPreview
                : derived.construction)
            .where((s) => s.id == selected && s.kind == 'staircase')
            .firstOrNull;
    return item == null ? const [] : stairResizeHandles(item.outline, view);
  }

  final PlanViewport view;
  final UnitSystem units;
  final bool showGrid;

  /// Non-active levels, painted beneath the active one in the order given.
  ///
  /// The CALLER owns the order and must supply it bottom-to-top: ghosted
  /// levels first, then visible ones, each tier by ascending elevation with a
  /// stable-ID tie-break (§2.4, §2.2). The painter does not sort — it has no
  /// elevation to sort by, and inventing one here would put a second ordering
  /// rule beside the level controls' own.
  final List<PlanLayer> backgroundLevels;

  /// Selected wall or join identity, if any.
  final String? selected;
  final Offset? selectedJoin;
  final Set<String> selectedIds;
  final Map<String, Offset> selectedJoins;

  /// The wall being dragged out right now, before it is committed.
  final (Offset, Offset)? draft;

  /// The marquee rectangle being dragged out right now (issue 0059), as two
  /// opposite corners in plan mm, either order. VIEW-ONLY: no native query
  /// backs this while it is shown — see `_marqueeRect` in `main.dart`.
  final (Offset, Offset)? marqueeRect;

  /// Transient edited wall axes and thicknesses, before commit.
  final List<(Offset, Offset, double)>? editPreview;

  /// The candidate aperture span (id, endpoints in plan mm, host thickness).
  final (String, Offset, Offset, double)? openingPreview;
  final Set<String> warningIds;

  /// Candidate leaf tip; hinge remains at the core-derived point.
  final (String, Offset)? doorSwingPreview;

  final Offset? snapPoint;
  final (Offset, Offset)? snapGuide;

  /// How many walls the most recent `paint` drew FOR THE ACTIVE LEVEL.
  ///
  /// Written from inside `paint` so the first-frame probe reports what the
  /// render path did, not what the state object believed it would do.
  ///
  /// Background layers are deliberately NOT counted. The probe asks "did the
  /// document I am editing reach the canvas", and a count that grew with the
  /// number of levels merely visible underneath would answer a different
  /// question and would stop failing on exactly the bug it exists to catch.
  static int wallsPainted = 0;

  /// Screen-space bounding boxes of labels emitted during the most recent
  /// active-level `paint` pass (for deterministic collision-free verification).
  static List<PlacedPlanLabel> lastPlacedLabels = const [];

  /// Reduced-emphasis alpha for a ghosted layer.
  ///
  /// Applied PER PAINT rather than through `saveLayer`. `saveLayer` would give
  /// true group opacity — overlapping shapes inside one layer would not
  /// darken each other — but it allocates and composites an offscreen buffer
  /// per layer per frame, which is the expensive thing to do on every pan of a
  /// multi-level plan. The visible trade is that a ghosted layer's own
  /// overlapping geometry (a wall crossing its room fill) composites slightly
  /// darker than a grouped version would. That is acceptable for a tier whose
  /// only job is spatial context, and it is recorded here rather than
  /// discovered later.
  static const double ghostOpacity = 0.32;

  /// Content bounds of the walls and derived geometry SUPPLIED, computed only
  /// after document changes.
  ///
  /// Describes its arguments and nothing else: it takes one level's content
  /// and returns that level's extent. Which levels a fit should span is the
  /// CALLER's decision — call it per level and union the results to fit
  /// everything drawable, or pass the active level alone. `null` when the
  /// supplied content has no extent.
  static Rect? boundsOf(
    List<Wall> walls,
    Derived derived, {
    List<AssetFootprint> assets = const [],
  }) {
    var minX = double.infinity, minY = double.infinity;
    var maxX = -double.infinity, maxY = -double.infinity;
    void see(Offset p) {
      minX = math.min(minX, p.dx);
      minY = math.min(minY, p.dy);
      maxX = math.max(maxX, p.dx);
      maxY = math.max(maxY, p.dy);
    }

    for (final w in walls) {
      see(w.start);
      see(w.end);
    }
    for (final asset in assets) {
      asset.corners.forEach(see);
    }
    for (final r in derived.occupied) {
      r.outer.forEach(see);
    }
    for (final item in derived.construction) {
      item.outline.forEach(see);
      for (final segment in item.segments) {
        see(segment.$1);
        see(segment.$2);
      }
    }
    for (final opening in derived.openings) {
      opening.cut.forEach(see);
      for (final segment in opening.glyphSegments) {
        see(segment.$1);
        see(segment.$2);
      }
      if (opening.isDoor && opening.glyphSegments.isEmpty) {
        see(opening.hinge);
        see(opening.tip);
      }
    }
    if (minX > maxX) return null;
    return Rect.fromLTRB(minX, minY, maxX, maxY);
  }

  Offset toScreen(Offset mm) => view.toScreen(mm);

  Path _pathOf(Ring r) {
    final path = Path();
    void ring(List<Offset> pts) {
      if (pts.isEmpty) return;
      path.moveTo(toScreen(pts.first).dx, toScreen(pts.first).dy);
      for (final p in pts.skip(1)) {
        path.lineTo(toScreen(p).dx, toScreen(p).dy);
      }
      path.close();
    }

    ring(r.outer);
    // Holes wind the other way; `evenOdd` turns them into voids rather than
    // overdrawing them.
    for (final h in r.holes) {
      ring(h);
    }
    path.fillType = PathFillType.evenOdd;
    return path;
  }

  /// `base` at `opacity`, multiplying whatever alpha it already carries.
  static Color _fade(Color base, double opacity) =>
      opacity >= 1.0 ? base : base.withValues(alpha: base.a * opacity);

  @override
  void paint(Canvas canvas, Size size) {
    // Labels and footprints near an edge must not spill past the plan pane
    // (over the rulers' neighbours, the split divider or the 3D view).
    canvas.clipRect(Offset.zero & size);
    // ONE grid, under everything. Drawing it per layer would darken it in
    // proportion to how many levels happen to be visible.
    if (showGrid) _paintGrid(canvas, size, rulers: false);

    // Passive levels, bottom to top in the order the caller supplied. No
    // selection is available to them and none is drawn: §2.4 makes non-active
    // levels visual only.
    for (final layer in backgroundLevels) {
      final layerOpacity = layer.ghosted ? ghostOpacity : 1.0;
      _paintLevel(
        canvas,
        layer.walls,
        layer.derived,
        opacity: layerOpacity,
        countWalls: false,
        paintRoomLabels: viewConfig.labelMode != PlanLabelMode.none,
        paintOverheadConstruction: true,
      );
      _paintPreparedAssets(
        canvas,
        preparePlanAssets(layer.assets, viewConfig, visibleLayers),
        opacity: layerOpacity,
        active: false,
      );
    }

    // Active level painted in deterministic architectural priority order:
    // 1. Floor finishes -> 2. Floor-surface rugs -> 3. Low architectural
    // features & wall mass -> 4. Main footprints, cabinetry, countertops,
    // major appliances -> 5. Overhead bulkheads & dashed overhead outlines ->
    // 6. Selection overlays -> 7. Collision-managed labels.
    final preparedActive = preparePlanAssets(assets, viewConfig, visibleLayers);
    _paintRoomFloors(canvas, derived, opacity: 1.0);
    _paintPreparedAssets(
      canvas,
      [
        for (final item in preparedActive)
          if (item.drawPriority < 20) item,
      ],
      opacity: 1.0,
      active: true,
    );
    _paintLevel(
      canvas,
      walls,
      derived,
      opacity: 1.0,
      countWalls: true,
      paintRoomFloors: false,
      paintRoomLabels: false,
      paintOverheadConstruction: false,
    );
    _paintPreparedAssets(
      canvas,
      [
        for (final item in preparedActive)
          if (item.drawPriority >= 20 && item.drawPriority < 70) item,
      ],
      opacity: 1.0,
      active: true,
    );
    _paintConstructionPass(
      canvas,
      derived.construction,
      opacity: 1.0,
      countWalls: true,
      overheadOnly: true,
      paintDirectionLabels: false,
    );
    _paintPreparedAssets(
      canvas,
      [
        for (final item in preparedActive)
          if (item.drawPriority >= 70) item,
      ],
      opacity: 1.0,
      active: true,
    );
    if (constructionPreview.isNotEmpty) {
      _paintLevel(
        canvas,
        const [],
        Derived(
          const [],
          const [],
          const [],
          0,
          construction: constructionPreview,
        ),
        opacity: 0.65,
        countWalls: false,
        paintRoomFloors: false,
        paintRoomLabels: false,
        paintOverheadConstruction: true,
      );
    }
    if (roomCommitPulse != null) {
      _paintRoomCommitPulse(canvas, roomCommitPulse!);
    }
    if (roomPreview != null) {
      _paintRoomPreview(canvas, size, roomPreview!);
    }

    _paintSelectionAndDraft(canvas);
    if (clearanceOverlay != null) {
      paintClearanceOverlay(canvas, size, clearanceOverlay!, toScreen);
    }

    _paintActiveLabels(canvas, size, derived, preparedActive);

    if (showGrid) _paintGrid(canvas, size, rulers: true);
    for (final handle in stairHandles) {
      final rect = Rect.fromCenter(
        center: handle.position,
        width: 10,
        height: 10,
      );
      canvas.drawRect(rect, Paint()..color = Colors.white);
      canvas.drawRect(
        rect,
        Paint()
          ..color = const Color(0xFFE0663A)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2,
      );
    }
    if (furnitureResizePreview case final preview?) {
      if (preview.cornersMm.length == 4) {
        final screenCorners = [for (final c in preview.cornersMm) toScreen(c)];
        final Path path;
        final outline = preview.outlineNormalized;
        if (outline != null && outline.length >= 3) {
          final p0 = screenCorners[0];
          final ux = screenCorners[1] - p0;
          final uy = screenCorners[3] - p0;
          final poly = <Offset>[
            for (final pt in outline)
              p0 + ux * (pt.dx + 0.5) + uy * (pt.dy + 0.5),
          ];
          path = Path()..addPolygon(poly, true);
        } else {
          path = Path()..addPolygon(screenCorners, true);
        }
        canvas.drawPath(
          path,
          Paint()..color = const Color(0xFF1F6FEB).withValues(alpha: 0.14),
        );
        canvas.drawPath(
          path,
          Paint()
            ..color = preview.clamped
                ? const Color(0xFFD97706)
                : const Color(0xFF1F6FEB)
            ..style = PaintingStyle.stroke
            ..strokeWidth = 2.0,
        );
        final center = toScreen(
          (preview.cornersMm[0] + preview.cornersMm[2]) / 2,
        );
        final label =
            '${units.length(preview.widthMm)} × ${units.length(preview.depthMm)}';
        final tp = TextPainter(
          text: TextSpan(
            text: label,
            style: const TextStyle(
              color: Colors.white,
              fontSize: 11.5,
              fontWeight: FontWeight.w600,
            ),
          ),
          textDirection: TextDirection.ltr,
        )..layout();
        final badge = RRect.fromRectAndRadius(
          Rect.fromCenter(
            center: Offset(center.dx, center.dy - 26),
            width: tp.width + 14,
            height: tp.height + 8,
          ),
          const Radius.circular(6),
        );
        canvas.drawRRect(
          badge,
          Paint()
            ..color = preview.clamped
                ? const Color(0xFFB45309)
                : const Color(0xFF1F2937),
        );
        tp.paint(
          canvas,
          Offset(
            badge.center.dx - tp.width / 2,
            badge.center.dy - tp.height / 2,
          ),
        );
      }
    }
    for (final handle in furnitureHandles) {
      final isActive =
          furnitureResizePreview != null &&
          furnitureResizePreview!.edge == handle.edge;
      final rect = Rect.fromCenter(
        center: handle.position,
        width: isActive ? 11 : 9,
        height: isActive ? 11 : 9,
      );
      canvas.drawRRect(
        RRect.fromRectAndRadius(rect, const Radius.circular(2.5)),
        Paint()..color = isActive ? const Color(0xFF1F6FEB) : Colors.white,
      );
      canvas.drawRRect(
        RRect.fromRectAndRadius(rect, const Radius.circular(2.5)),
        Paint()
          ..color = const Color(0xFF1F6FEB)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2,
      );
    }
    final handle = assetRotationHandle;
    if (handle != null) {
      final asset = assets.firstWhere((a) => a.id == rotatingAssetId);
      final ink = Paint()
        ..color = const Color(0xFF167D8D)
        ..strokeWidth = 2;
      canvas.drawLine(toScreen(asset.position), handle, ink);
      canvas.drawCircle(handle, 10, Paint()..color = Colors.white);
      canvas.drawCircle(handle, 10, ink..style = PaintingStyle.stroke);
      canvas.drawArc(
        Rect.fromCircle(center: handle, radius: 5),
        -math.pi / 2,
        math.pi * 1.5,
        false,
        ink,
      );
    }
  }

  void _paintPreparedAssets(
    Canvas canvas,
    List<ClassifiedPlanAsset> items, {
    required double opacity,
    required bool active,
  }) {
    for (final item in items) {
      final asset = item.asset;
      final style = item.style;
      if (!style.isVisible) continue;
      final delta = active && (groupPreview?.$1.contains(asset.id) ?? false)
          ? groupPreview!.$2
          : active && assetPreview?.$1 == asset.id
          ? assetPreview!.$2
          : Offset.zero;
      final points = asset.corners.map((p) => toScreen(p + delta)).toList();
      if (points.length != 4 ||
          points.any((p) => !p.dx.isFinite || !p.dy.isFinite)) {
        continue;
      }
      final path = _assetOutlinePath(asset, points);
      final chosen =
          active && (selected == asset.id || selectedIds.contains(asset.id));
      final screenCenter = toScreen(asset.position + delta);
      if (_paintTechnicalSymbol(
        canvas,
        asset,
        screenCenter,
        opacity,
        chosen,
        style: style,
      )) {
        continue;
      }

      // Skip opaque top-down model preview images for dashed overhead outlines
      // and dimmed reference outlines so base cabinetry underneath stays clear.
      final allowPreviewImage =
          style != PlanItemVisualStyle.dashedOverhead &&
          style != PlanItemVisualStyle.dimmedReference;
      final image =
          !allowPreviewImage ||
              asset.rotationXDeg % 360 != 0 ||
              asset.rotationYDeg % 360 != 0
          ? null
          : modelPreviews[asset.previewKey];

      if (image != null) {
        // Native footprint corners transport the transform, including rotation.
        // Image top-left is local (-width/2,+depth/2), hence corner 3.
        final x = (points[2] - points[3]) / image.width.toDouble();
        final y = (points[0] - points[3]) / image.height.toDouble();
        canvas.save();
        canvas.transform(
          Float64List.fromList([
            x.dx,
            x.dy,
            0,
            0,
            y.dx,
            y.dy,
            0,
            0,
            0,
            0,
            1,
            0,
            points[3].dx,
            points[3].dy,
            0,
            1,
          ]),
        );
        canvas.drawImage(
          image,
          Offset.zero,
          Paint()
            ..filterQuality = FilterQuality.medium
            ..color = Color.fromRGBO(255, 255, 255, opacity),
        );
        canvas.restore();
      } else {
        final fillColor = _assetFillColor(item, chosen);
        if (fillColor != null) {
          canvas.drawPath(path, Paint()..color = _fade(fillColor, opacity));
        }
      }

      if (chosen || image == null) {
        final strokePaint = Paint()
          ..color = _fade(_assetStrokeColor(item, chosen), opacity)
          ..style = PaintingStyle.stroke
          ..strokeWidth = chosen
              ? 2.0
              : (style == PlanItemVisualStyle.emphasizedElevated ||
                    style == PlanItemVisualStyle.emphasizedCeiling)
              ? 1.7
              : 1.0;
        if (style.isDashed) {
          _drawDashedPath(canvas, path, strokePaint, dash: 7.0, gap: 5.0);
        } else {
          canvas.drawPath(path, strokePaint);
        }
      }
      if (style != PlanItemVisualStyle.dimmedReference) {
        _paintParametricPlanSymbol(
          canvas,
          asset,
          points,
          opacity,
          chosen,
          dashed: style.isDashed,
        );
      }
    }
  }

  Color? _assetFillColor(ClassifiedPlanAsset item, bool chosen) {
    if (chosen && !item.style.isDashed) return const Color(0xFFB8DDD5);
    switch (item.style) {
      case PlanItemVisualStyle.hidden:
      case PlanItemVisualStyle.dashedOverhead:
      case PlanItemVisualStyle.dimmedReference:
        return null;
      case PlanItemVisualStyle.solid:
        return item.category == PlanItemCategory.floorFinish
            ? const Color(0xFFEDE6DA)
            : const Color(0xFFE0D6C5);
      case PlanItemVisualStyle.countertop:
        return const Color(0xC7F0ECE4);
      case PlanItemVisualStyle.appliance:
        return item.category == PlanItemCategory.technicalFixture
            ? const Color(0xFFD6E3EA)
            : const Color(0xFFD8E2E8);
      case PlanItemVisualStyle.emphasizedElevated:
        return const Color(0xFFD5E4EE);
      case PlanItemVisualStyle.emphasizedCeiling:
        return item.asset.role == 'lampCeiling'
            ? const Color(0xFFF5E6C8)
            : const Color(0xFFE8DFF2);
    }
  }

  Color _assetStrokeColor(ClassifiedPlanAsset item, bool chosen) {
    if (chosen) return const Color(0xFF28796C);
    switch (item.style) {
      case PlanItemVisualStyle.hidden:
        return Colors.transparent;
      case PlanItemVisualStyle.solid:
        return item.category == PlanItemCategory.floorFinish
            ? const Color(0xFF9D9282)
            : const Color(0xFF80725F);
      case PlanItemVisualStyle.countertop:
        return const Color(0xFF7A7062);
      case PlanItemVisualStyle.appliance:
        return const Color(0xFF455866);
      case PlanItemVisualStyle.dashedOverhead:
        return const Color(0xFF5B6F82);
      case PlanItemVisualStyle.emphasizedElevated:
        return const Color(0xFF24557A);
      case PlanItemVisualStyle.emphasizedCeiling:
        return item.asset.role == 'lampCeiling'
            ? const Color(0xFF9A6510)
            : const Color(0xFF4A3D7A);
      case PlanItemVisualStyle.dimmedReference:
        return const Color(0x8CB5AFA4);
    }
  }

  void _paintActiveLabels(
    Canvas canvas,
    Size size,
    Derived levelDerived,
    List<ClassifiedPlanAsset> preparedAssets,
  ) {
    if (viewConfig.labelMode == PlanLabelMode.none) {
      lastPlacedLabels = const [];
      return;
    }

    final force = viewConfig.labelMode == PlanLabelMode.all;
    final placer = LabelCollisionPlacer(
      bounds: Offset.zero & size,
      padding: 3.0,
    );

    // 1. Reserve & paint room labels first (BEHAVIOR-SPEC R5.3.3).
    for (final room in levelDerived.rooms) {
      final rect = _labelRoom(canvas, room, 1.0);
      if (rect != null && room.label != null) {
        placer.reserve(
          PlacedPlanLabel(
            kind: 'room',
            entityId: room.recordId,
            text: room.label!,
            rect: rect,
          ),
        );
      }
    }

    // 2. Reserve & paint stair direction badges next.
    for (final item in levelDerived.construction) {
      if (item.direction.isEmpty) continue;
      if (item.id == resizingStairId &&
          constructionPreview.isNotEmpty &&
          !identical(levelDerived.construction, constructionPreview)) {
        continue;
      }
      final rect = _paintStairDirectionLabel(canvas, item, 1.0);
      if (rect != null) {
        placer.reserve(
          PlacedPlanLabel(
            kind: 'stair',
            entityId: item.id,
            text: item.direction,
            rect: rect,
          ),
        );
      }
    }

    // 3. Collision-managed asset labels in deterministic priority order.
    final ordered = sortForLabelPlacement(
      preparedAssets,
      selectedId: selected,
      selectedIds: selectedIds,
    );
    for (final item in ordered) {
      final asset = item.asset;
      final chosen = selected == asset.id || selectedIds.contains(asset.id);
      if (!force &&
          !passesAutoLabelThreshold(item, view.zoom, isSelected: chosen)) {
        continue;
      }
      if (force && item.style == PlanItemVisualStyle.dimmedReference) {
        continue;
      }
      if (asset.name.trim().isEmpty) continue;

      final delta = (groupPreview?.$1.contains(asset.id) ?? false)
          ? groupPreview!.$2
          : assetPreview?.$1 == asset.id
          ? assetPreview!.$2
          : Offset.zero;
      final points = asset.corners.map((p) => toScreen(p + delta)).toList();
      if (points.length != 4 ||
          points.any((p) => !p.dx.isFinite || !p.dy.isFinite)) {
        continue;
      }
      final screenRect = view.planRectToScreen(item.aabbMm.shift(delta));
      final allowPreviewImage =
          item.style != PlanItemVisualStyle.dashedOverhead &&
          item.style != PlanItemVisualStyle.dimmedReference;
      final hasImage =
          allowPreviewImage &&
          asset.rotationXDeg % 360 == 0 &&
          asset.rotationYDeg % 360 == 0 &&
          modelPreviews[asset.previewKey] != null;

      final labelColor = switch (item.style) {
        PlanItemVisualStyle.dashedOverhead => const Color(0xFF455A6E),
        PlanItemVisualStyle.emphasizedElevated => const Color(0xFF1B4361),
        PlanItemVisualStyle.emphasizedCeiling => const Color(0xFF3F326B),
        _ => const Color(0xFF33475B),
      };
      final tp = TextPainter(
        text: TextSpan(
          text: asset.name,
          style: TextStyle(
            fontFamily: editorFontFamily,
            fontFamilyFallback: editorFontFallback,
            fontSize: 11,
            fontWeight: chosen ? FontWeight.w600 : FontWeight.w400,
            color: labelColor,
          ),
        ),
        maxLines: 1,
        ellipsis: '…',
        textAlign: TextAlign.center,
        textDirection: TextDirection.ltr,
      )..layout(maxWidth: 180);

      final candidates = LabelCollisionPlacer.candidateCentersForRect(
        screenRect,
        tp.size,
        gap: 6.0,
        preferBelowFirst: hasImage,
      );
      final placed = placer.tryPlace(
        kind: 'asset',
        entityId: asset.id,
        text: asset.name,
        labelSize: tp.size,
        candidates: candidates,
        force: force,
      );
      if (placed != null) {
        tp.paint(canvas, placed.rect.topLeft);
      }
      tp.dispose();
    }

    lastPlacedLabels = placer.placed;
  }

  /// Builds the exact 2D perimeter path for an asset, honoring non-rectangular
  /// Rust-authored outlines (`planSymbol.outline`, e.g. L-sectionals, L-desks,
  /// and round tables/rugs) when present.
  Path _assetOutlinePath(AssetFootprint asset, List<Offset> points) {
    final outline = asset.planSymbol?['outline'] as List?;
    if (outline != null && outline.length >= 3 && points.length == 4) {
      final p0 = points[0];
      final ux = points[1] - p0;
      final uy = points[3] - p0;
      final poly = <Offset>[];
      for (final pt in outline) {
        if (pt is List && pt.length >= 2 && pt[0] is num && pt[1] is num) {
          final nx = (pt[0] as num).toDouble();
          final ny = (pt[1] as num).toDouble();
          final mapped = p0 + ux * (nx + 0.5) + uy * (ny + 0.5);
          if (mapped.dx.isFinite && mapped.dy.isFinite) {
            poly.add(mapped);
          }
        }
      }
      if (poly.length >= 3) {
        return Path()..addPolygon(poly, true);
      }
    }
    return Path()..addPolygon(points, true);
  }

  /// Paints shared Rust-authored architectural 2D schematic lines for parametric
  /// furniture (`planSymbol.lines` in normalized `[-0.5, 0.5]` local space).
  void _paintParametricPlanSymbol(
    Canvas canvas,
    AssetFootprint asset,
    List<Offset> points,
    double opacity,
    bool chosen, {
    bool dashed = false,
  }) {
    final symbol = asset.planSymbol;
    if (symbol == null || points.length != 4) return;
    final lines = symbol['lines'] as List?;
    if (lines == null || lines.isEmpty) return;
    final p0 = points[0];
    final ux = points[1] - p0;
    final uy = points[3] - p0;
    // Skip fine schematic ticks when footprint is very small on screen.
    if (ux.distance < 14 && uy.distance < 14) return;
    Offset mapLocal(double nx, double ny) =>
        p0 + ux * (nx + 0.5) + uy * (ny + 0.5);
    final paint = Paint()
      ..color = _fade(
        chosen
            ? const Color(0xFF1F6358)
            : dashed
            ? const Color(0xFF5B6F82)
            : const Color(0xFF4F473D),
        opacity * 0.72,
      )
      ..style = PaintingStyle.stroke
      ..strokeWidth = chosen ? 1.3 : 1.0
      ..strokeCap = StrokeCap.round;
    for (final raw in lines) {
      List? a;
      List? b;
      if (raw is List && raw.length >= 2) {
        a = raw[0] as List?;
        b = raw[1] as List?;
      } else if (raw is Map) {
        a = raw['a'] as List?;
        b = raw['b'] as List?;
      }
      if (a == null || b == null || a.length < 2 || b.length < 2) continue;
      final start = mapLocal(
        (a[0] as num).toDouble(),
        (a[1] as num).toDouble(),
      );
      final end = mapLocal((b[0] as num).toDouble(), (b[1] as num).toDouble());
      if (dashed) {
        final linePath = Path()
          ..moveTo(start.dx, start.dy)
          ..lineTo(end.dx, end.dy);
        _drawDashedPath(canvas, linePath, paint, dash: 5.0, gap: 4.0);
      } else {
        canvas.drawLine(start, end, paint);
      }
    }
  }

  /// Paints crisp 2D architectural symbols for small electrical/lighting
  /// fixtures so they stay legible at whole-floor zoom levels.
  bool _paintTechnicalSymbol(
    Canvas canvas,
    AssetFootprint asset,
    Offset center,
    double opacity,
    bool chosen, {
    PlanItemVisualStyle style = PlanItemVisualStyle.appliance,
  }) {
    final role = asset.role;
    if (role != 'switch' &&
        role != 'receptacle' &&
        role != 'lampCeiling' &&
        role != 'lampWall' &&
        role != 'thermostat') {
      return false;
    }
    final effectiveOpacity = style == PlanItemVisualStyle.dimmedReference
        ? opacity * 0.35
        : opacity;
    final ink = Paint()
      ..color = _fade(
        chosen ? const Color(0xFF28796C) : const Color(0xFF2B4C7E),
        effectiveOpacity,
      )
      ..style = PaintingStyle.stroke
      ..strokeWidth = chosen ? 2.2 : 1.5;
    final fill = Paint()
      ..color = _fade(
        chosen ? const Color(0xFFD6EFE9) : const Color(0xFFFAF9F6),
        effectiveOpacity,
      );
    const r = 7.0;
    if (role == 'lampCeiling' || role == 'lampWall') {
      final emphasized =
          style == PlanItemVisualStyle.emphasizedCeiling ||
          style == PlanItemVisualStyle.emphasizedElevated;
      final lampInk = Paint()
        ..color = _fade(
          chosen
              ? const Color(0xFF28796C)
              : style.isDashed
              ? const Color(0xFF5B6F82)
              : const Color(0xFFB57614),
          effectiveOpacity,
        )
        ..style = PaintingStyle.stroke
        ..strokeWidth = chosen
            ? 2.2
            : emphasized
            ? 2.0
            : 1.5;
      final circleRect = Rect.fromCircle(center: center, radius: r);
      if (style.isDashed) {
        final circlePath = Path()..addOval(circleRect);
        _drawDashedPath(canvas, circlePath, lampInk, dash: 4.0, gap: 3.0);
      } else {
        final lampFill = Paint()
          ..color = _fade(
            chosen
                ? const Color(0xFFD6EFE9)
                : emphasized
                ? const Color(0xFFF5E6C8)
                : const Color(0xFFFAF9F6),
            effectiveOpacity,
          );
        canvas.drawCircle(center, r, lampFill);
        canvas.drawCircle(center, r, lampInk);
      }
      const d = r * 0.7;
      canvas.drawLine(
        center + const Offset(-d, -d),
        center + const Offset(d, d),
        lampInk,
      );
      canvas.drawLine(
        center + const Offset(d, -d),
        center + const Offset(-d, d),
        lampInk,
      );
      return true;
    }
    if (role == 'switch') {
      canvas.drawCircle(center, 4.5, fill);
      canvas.drawCircle(center, 4.5, ink);
      canvas.drawLine(
        center + const Offset(3, -3),
        center + const Offset(10, -10),
        ink,
      );
      canvas.drawLine(
        center + const Offset(10, -10),
        center + const Offset(13, -7),
        ink,
      );
      final gangs = (asset.parametricSummary?['resolvedGangs'] as num?)
          ?.toInt();
      if (gangs != null && gangs > 1) {
        final tp = TextPainter(
          text: TextSpan(
            text: '$gangs',
            style: TextStyle(
              fontFamily: editorFontFamily,
              fontSize: 8.5,
              fontWeight: FontWeight.w700,
              color: ink.color,
            ),
          ),
          textDirection: TextDirection.ltr,
        )..layout();
        tp.paint(canvas, center + const Offset(6, 1));
        tp.dispose();
      }
      return true;
    }
    if (role == 'receptacle') {
      canvas.drawCircle(center, 5.5, fill);
      canvas.drawCircle(center, 5.5, ink);
      canvas.drawLine(
        center + const Offset(-2.2, -5.5),
        center + const Offset(-2.2, 5.5),
        ink,
      );
      canvas.drawLine(
        center + const Offset(2.2, -5.5),
        center + const Offset(2.2, 5.5),
        ink,
      );
      final gangs = (asset.parametricSummary?['resolvedGangs'] as num?)
          ?.toInt();
      if (gangs != null && gangs > 1) {
        final tp = TextPainter(
          text: TextSpan(
            text: '$gangs',
            style: TextStyle(
              fontFamily: editorFontFamily,
              fontSize: 8.5,
              fontWeight: FontWeight.w700,
              color: ink.color,
            ),
          ),
          textDirection: TextDirection.ltr,
        )..layout();
        tp.paint(canvas, center + const Offset(6.5, 1));
        tp.dispose();
      }
      return true;
    }
    // Thermostat badge ("T")
    canvas.drawCircle(center, r, fill);
    canvas.drawCircle(center, r, ink);
    final tp = TextPainter(
      text: TextSpan(
        text: 'T',
        style: TextStyle(
          fontFamily: editorFontFamily,
          fontSize: 9,
          fontWeight: FontWeight.w600,
          color: ink.color,
        ),
      ),
      textDirection: TextDirection.ltr,
    )..layout();
    tp.paint(canvas, center - Offset(tp.width / 2, tp.height / 2));
    tp.dispose();
    return true;
  }

  /// One level's geometry, all of it from the core.
  ///
  /// Every tier renders the SAME things — rooms, their area labels, the
  /// occupied region, centre-line fallback and apertures — and differs only in
  /// `opacity`. §2.4 defines the visible tier as "normal rendering" below the
  /// active level, so dropping an annotation the active level shows would be a
  /// rendering decision the specification has not made; tiering the existing
  /// output is not.
  void _paintRoomFloors(
    Canvas canvas,
    Derived levelDerived, {
    required double opacity,
  }) {
    final scale = view.zoom;
    final defaultRoomFill = Paint()
      ..color = _fade(const Color(0xFFEFF3F7), opacity);
    final recordStyles = viewConfig.preset == PlanViewPreset.architecture
        ? const <String, (String, Color)>{}
        : <String, (String, Color)>{
            for (final rec in levelDerived.roomRecords)
              if (rec.floorStyleRef != null &&
                  resolveFloorFinishColor(rec.floorStyleRef) != null)
                rec.id: (
                  rec.floorStyleRef!,
                  resolveFloorFinishColor(rec.floorStyleRef)!,
                ),
          };
    final floorRings = levelDerived.floorSurfaces ?? levelDerived.rooms;
    for (final room in floorRings) {
      final recId = room.recordId;
      final style = recId == null ? null : recordStyles[recId];
      final path = _pathOf(room);
      final paint = style == null
          ? defaultRoomFill
          : (Paint()
              ..color = _fade(
                Color.lerp(const Color(0xFFEFF3F7), style.$2, 0.35)!,
                opacity,
              ));
      canvas.drawPath(path, paint);
      if (style != null &&
          (style.$1.startsWith('wood-') || style.$1.startsWith('tile-'))) {
        final bounds = path.getBounds();
        if (!bounds.isEmpty && bounds.width < 4000 && bounds.height < 4000) {
          canvas.save();
          canvas.clipPath(path);
          final stepPx = (style.$1.startsWith('tile-') ? 400.0 : 180.0) * scale;
          if (stepPx >= 6.0) {
            final linePaint = Paint()
              ..color = _fade(style.$2.withValues(alpha: 0.25), opacity)
              ..strokeWidth = 0.8;
            for (var y = bounds.top; y <= bounds.bottom; y += stepPx) {
              canvas.drawLine(
                Offset(bounds.left, y),
                Offset(bounds.right, y),
                linePaint,
              );
            }
            if (style.$1.startsWith('tile-')) {
              for (var x = bounds.left; x <= bounds.right; x += stepPx) {
                canvas.drawLine(
                  Offset(x, bounds.top),
                  Offset(x, bounds.bottom),
                  linePaint,
                );
              }
            }
          }
          canvas.restore();
        }
      }
    }
  }

  void _paintConstructionPass(
    Canvas canvas,
    List<PlanConstruction> items, {
    required double opacity,
    required bool countWalls,
    required bool overheadOnly,
    required bool paintDirectionLabels,
  }) {
    final scale = view.zoom;
    for (final item in items) {
      if (item.id == resizingStairId &&
          constructionPreview.isNotEmpty &&
          !identical(items, constructionPreview)) {
        continue;
      }
      final visual = classifyConstructionVisual(item, viewConfig);
      if (!visual.style.isVisible) continue;
      if (visual.isOverhead != overheadOnly) continue;

      canvas.save();
      final moving = groupPreview;
      // Both floor drawings represent the same assembly. Move the passive
      // drawing too, but keep selection emphasis exclusive to the active one.
      if (moving != null && moving.$1.contains(item.id)) {
        canvas.translate(moving.$2.dx * scale, -moving.$2.dy * scale);
      }
      final selectedConstruction =
          countWalls && (item.id == selected || selectedIds.contains(item.id));
      final path = Path()..fillType = PathFillType.evenOdd;
      for (final ring in [item.outline, ...item.holes]) {
        if (ring.isEmpty) continue;
        final first = toScreen(ring.first);
        path.moveTo(first.dx, first.dy);
        for (final p in ring.skip(1)) {
          final s = toScreen(p);
          path.lineTo(s.dx, s.dy);
        }
        path.close();
      }
      final Color? fillColor = selectedConstruction
          ? const Color(0x66E0663A)
          : switch (visual.style) {
              PlanItemVisualStyle.dashedOverhead ||
              PlanItemVisualStyle.dimmedReference ||
              PlanItemVisualStyle.hidden => null,
              PlanItemVisualStyle.emphasizedElevated => const Color(0xFFD5E4EE),
              PlanItemVisualStyle.emphasizedCeiling => const Color(0xFFDCE8F5),
              _ => const Color(0xFFE6DFD2),
            };
      if (fillColor != null) {
        canvas.drawPath(path, Paint()..color = _fade(fillColor, opacity));
      }
      final strokeColor = selectedConstruction
          ? (item.id == selected
                ? const Color(0xFFE0663A)
                : const Color(0xFF73A7A0))
          : switch (visual.style) {
              PlanItemVisualStyle.dashedOverhead => const Color(0xFF5B6F82),
              PlanItemVisualStyle.emphasizedElevated ||
              PlanItemVisualStyle.emphasizedCeiling => const Color(0xFF24557A),
              PlanItemVisualStyle.dimmedReference => const Color(0x8C9AA4AD),
              _ => const Color(0xFF405363),
            };
      final ink = Paint()
        ..color = _fade(strokeColor, opacity)
        ..style = PaintingStyle.stroke
        ..strokeWidth = math.max(1.0, 12 * scale);
      if (visual.style.isDashed) {
        _drawDashedPath(canvas, path, ink, dash: 7.0, gap: 5.0);
      } else {
        canvas.drawPath(path, ink);
      }
      for (final segment in item.segments) {
        canvas.drawLine(toScreen(segment.$1), toScreen(segment.$2), ink);
      }
      if (paintDirectionLabels && item.direction.isNotEmpty) {
        _paintStairDirectionLabel(canvas, item, opacity);
      }
      canvas.restore();
    }
  }

  Rect? _paintStairDirectionLabel(
    Canvas canvas,
    PlanConstruction item,
    double opacity,
  ) {
    if (item.direction.isEmpty) return null;
    final moving = groupPreview;
    final shift = (moving != null && moving.$1.contains(item.id))
        ? moving.$2
        : Offset.zero;
    final text = TextPainter(
      text: TextSpan(
        text: item.direction,
        style: TextStyle(
          fontSize: 11,
          color: _fade(const Color(0xFF243B53), opacity),
          backgroundColor: _fade(const Color(0xFFE6DFD2), opacity),
        ),
      ),
      textDirection: TextDirection.ltr,
    )..layout();
    final at = toScreen(item.labelAt + shift);
    final topLeft = at - Offset(text.width / 2, text.height + 3);
    text.paint(canvas, topLeft);
    final rect = topLeft & text.size;
    text.dispose();
    return rect;
  }

  void _paintLevel(
    Canvas canvas,
    List<Wall> levelWalls,
    Derived levelDerived, {
    required double opacity,
    required bool countWalls,
    bool paintRoomFloors = true,
    bool paintRoomLabels = true,
    bool paintOverheadConstruction = true,
  }) {
    final scale = view.zoom;

    if (paintRoomFloors) {
      _paintRoomFloors(canvas, levelDerived, opacity: opacity);
    }
    if (paintRoomLabels) {
      for (final room in levelDerived.rooms) {
        _labelRoom(canvas, room, opacity);
      }
    }

    // Aperture tint BENEATH the wall mass: the core's drawn region already
    // has the cuts (R4.2.2), so a fill painted over it would erase join
    // patches and other walls' material that the cut never removes.
    for (final o in levelDerived.openings) {
      if (o.cut.isEmpty) continue;
      final path = Path()
        ..moveTo(toScreen(o.cut.first).dx, toScreen(o.cut.first).dy);
      for (final p in o.cut.skip(1)) {
        path.lineTo(toScreen(p).dx, toScreen(p).dy);
      }
      path.close();
      canvas.drawPath(
        path,
        Paint()
          ..color = _fade(
            o.isDoor ? const Color(0xFFF7F6F3) : const Color(0xFFBCD3E8),
            opacity,
          ),
      );
      if (!o.isDoor && o.sillOutline.length == 4) {
        final sillPath = Path()
          ..addPolygon(o.sillOutline.map(toScreen).toList(), true);
        final sillHex = o.windowSill?['color'] as String?;
        final sillColor = sillHex != null
            ? solidColor(sillHex)
            : const Color(0xFFECEAE4);
        canvas.drawPath(sillPath, Paint()..color = _fade(sillColor, opacity));
        canvas.drawPath(
          sillPath,
          Paint()
            ..color = _fade(const Color(0xFF6B7785), opacity)
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.0,
        );
      }
    }

    // The drawn region: one filled path per component, holes included.
    final colored = levelDerived.wallPaints.isNotEmpty;
    if (colored && opacity < 1) {
      // Composite the wall mass once: overlapping source contours must not
      // make a ghosted colored level darker than an ordinary ghosted level.
      canvas.saveLayer(
        null,
        Paint()..color = Colors.white.withValues(alpha: opacity),
      );
    }
    final wallOpacity = colored ? 1.0 : opacity;
    final wallFill = Paint()
      ..color = _fade(const Color(0xFF33475B), wallOpacity);
    for (final part in levelDerived.drawn) {
      canvas.drawPath(_pathOf(part), wallFill);
    }
    if (levelDerived.wallPaints.isNotEmpty) {
      final clip = Path()..fillType = PathFillType.evenOdd;
      for (final part in levelDerived.drawn) {
        clip.addPath(_pathOf(part), Offset.zero);
      }
      canvas.save();
      canvas.clipPath(clip, doAntiAlias: false);
      for (final part in levelDerived.wallPaints) {
        canvas.drawPath(
          _pathOf(part.ring),
          Paint()
            ..color = _fade(
              part.color == null
                  ? const Color(0xFF33475B)
                  : solidColor(part.color!),
              wallOpacity,
            ),
        );
      }
      canvas.restore();
    }
    if (colored && opacity < 1) canvas.restore();

    _paintConstructionPass(
      canvas,
      levelDerived.construction,
      opacity: opacity,
      countWalls: countWalls,
      overheadOnly: false,
      paintDirectionLabels: paintRoomLabels,
    );
    if (paintOverheadConstruction) {
      _paintConstructionPass(
        canvas,
        levelDerived.construction,
        opacity: opacity,
        countWalls: countWalls,
        overheadOnly: true,
        paintDirectionLabels: paintRoomLabels,
      );
    }

    // Centre lines are drawn only when the core has not produced a region yet
    // — a single unjoined wall still has one, but an empty plan does not.
    var drawn = 0;
    if (levelDerived.occupied.isEmpty) {
      for (final w in levelWalls) {
        final paint = Paint()
          ..color = _fade(const Color(0xFF33475B), opacity)
          ..strokeWidth = math.max(1.0, w.thicknessMm * scale)
          ..strokeCap = StrokeCap.butt;
        canvas.drawLine(toScreen(w.start), toScreen(w.end), paint);
        drawn++;
      }
    } else {
      drawn = levelWalls.length;
    }
    if (countWalls) wallsPainted = drawn;

    // The leaf and glyph over the wall mass: a door reads as a gap in the
    // wall with a leaf swinging out of it. Every point came from the core.
    for (final o in levelDerived.openings) {
      final glyph = o.glyphSegments.isNotEmpty
          ? o.glyphSegments
          : o.isDoor
          ? [(o.hinge, o.tip)]
          : <(Offset, Offset)>[];
      for (final segment in glyph) {
        canvas.drawLine(
          toScreen(segment.$1),
          toScreen(segment.$2),
          Paint()
            ..color = _fade(
              o.isDoor
                  ? (o.leafColor == null
                        ? const Color(0xFF8A6F3C)
                        : solidColor(o.leafColor!))
                  : const Color(0xFF517B9C),
              opacity,
            )
            ..strokeWidth = math.max(1.0, (o.isDoor ? 30.0 : 20.0) * scale),
        );
      }
    }
  }

  /// Selection and the uncommitted drag, over everything.
  ///
  /// Reads only the ACTIVE level's walls. A passive layer has no selection to
  /// draw, and could not supply one: [PlanLayer] carries none.
  void _paintSelectionAndDraft(Canvas canvas) {
    final scale = view.zoom;
    for (final wall in walls) {
      if (!warningIds.contains(wall.id)) continue;
      canvas.drawLine(
        toScreen(wall.start),
        toScreen(wall.end),
        Paint()
          ..color = const Color(0xCCFFB300)
          ..strokeWidth = math.max(8, wall.thicknessMm * scale + 12)
          ..strokeCap = StrokeCap.butt,
      );
    }
    for (final opening in derived.openings) {
      if (opening.id != selected && !selectedIds.contains(opening.id)) continue;
      final path = Path();
      if (opening.cut.isEmpty) continue;
      path.moveTo(
        toScreen(opening.cut.first).dx,
        toScreen(opening.cut.first).dy,
      );
      for (final point in opening.cut.skip(1)) {
        path.lineTo(toScreen(point).dx, toScreen(point).dy);
      }
      path.close();
      canvas.drawPath(
        path,
        Paint()
          ..color = opening.id == selected
              ? const Color(0x66E0663A)
              : const Color(0x6673A7A0),
      );
      canvas.drawPath(
        path,
        Paint()
          ..color = opening.id == selected
              ? const Color(0xFFE0663A)
              : const Color(0xFF73A7A0)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2,
      );
    }
    if (openingPreview case (final _, final a, final b, final thickness)) {
      canvas.drawLine(
        toScreen(a),
        toScreen(b),
        Paint()
          ..color = const Color(0x9928796C)
          ..strokeWidth = math.max(2, thickness * scale)
          ..strokeCap = StrokeCap.butt,
      );
    }
    if (doorSwingPreview case (final id, final tip)) {
      final opening = derived.openings.where((o) => o.id == id).firstOrNull;
      if (opening != null) {
        canvas.drawLine(
          toScreen(opening.hinge),
          toScreen(tip),
          Paint()
            ..color = const Color(0xFF28796C)
            ..strokeWidth = 3,
        );
      }
    }
    final chosen = walls.where(
      (w) => w.id == selected || selectedIds.contains(w.id),
    );
    for (final w in chosen) {
      canvas.drawLine(
        toScreen(w.start),
        toScreen(w.end),
        Paint()
          ..color = w.id == selected
              ? const Color(0xFFE0663A)
              : const Color(0x9973A7A0)
          ..strokeWidth = math.max(2.0, w.thicknessMm * scale)
          ..strokeCap = StrokeCap.butt,
      );
    }

    for (final edit in editPreview ?? const <(Offset, Offset, double)>[]) {
      canvas.drawLine(
        toScreen(edit.$1),
        toScreen(edit.$2),
        Paint()
          ..color = const Color(0x9973A7D8)
          ..strokeWidth = math.max(2.0, edit.$3 * scale)
          ..strokeCap = StrokeCap.butt,
      );
    }

    for (final entry in selectedJoins.entries) {
      if (entry.key == selected) continue;
      canvas.drawCircle(
        toScreen(entry.value),
        5,
        Paint()..color = const Color(0x9973A7A0),
      );
    }
    final corner = selectedJoin;
    if (corner != null) {
      canvas.drawCircle(
        toScreen(corner),
        6,
        Paint()..color = const Color(0xFFE0663A),
      );
      canvas.drawCircle(toScreen(corner), 3, Paint()..color = Colors.white);
    }
    // The wall being dragged out, so the drag is visible before it commits.
    final d = draft;
    if (d != null) {
      final a = toScreen(d.$1);
      final b = toScreen(d.$2);
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = const Color(0xAA176B52)
          ..strokeWidth = math.max(3.0, 200.0 * scale)
          ..strokeCap = StrokeCap.butt,
      );
      final lengthMm = (d.$2 - d.$1).distance;
      if (lengthMm >= 50) {
        final label = units.length(lengthMm);
        _paintPreviewPill(canvas, (a + b) / 2 - const Offset(0, 18), label);
      }
    } else if (wallStartPreview case final startMm?) {
      // Snapped start-point crosshair before the first click of a wall chain.
      final p = toScreen(startMm);
      final radius = math.max(6.0, 100.0 * scale);
      canvas.drawCircle(p, radius, Paint()..color = const Color(0x22176B52));
      canvas.drawCircle(
        p,
        radius,
        Paint()
          ..color = const Color(0xCC176B52)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.6,
      );
      canvas.drawLine(
        p - const Offset(10, 0),
        p + const Offset(10, 0),
        Paint()
          ..color = const Color(0xFF176B52)
          ..strokeWidth = 1.4,
      );
      canvas.drawLine(
        p - const Offset(0, 10),
        p + const Offset(0, 10),
        Paint()
          ..color = const Color(0xFF176B52)
          ..strokeWidth = 1.4,
      );
    }
    if (openingPlacementPreview case final op?) {
      _paintOpeningPlacementPreview(canvas, op);
    }
    if (assetPlacementPreview case final ap?) {
      _paintAssetPlacementPreview(canvas, ap);
    }
    final guide = snapGuide;
    if (guide != null) {
      canvas.drawLine(
        toScreen(guide.$1),
        toScreen(guide.$2),
        Paint()
          ..color = const Color(0xCC28796C)
          ..strokeWidth = 1.5,
      );
    }
    final point = snapPoint;
    if (point != null) {
      canvas.drawCircle(
        toScreen(point),
        5,
        Paint()
          ..color = const Color(0xFF28796C)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2,
      );
    }
    // The marquee rectangle being dragged out (issue 0059). Purely a VIEW of
    // the two corners the pointer is at right now: no native query informs
    // this shape, and none of its content previews what would be selected.
    final m = marqueeRect;
    if (m != null) {
      final rect = Rect.fromPoints(toScreen(m.$1), toScreen(m.$2));
      canvas.drawRect(rect, Paint()..color = const Color(0x2233475B));
      canvas.drawRect(
        rect,
        Paint()
          ..color = const Color(0xFF33475B)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.0,
      );
    }
  }

  /// Iterates only visible grid lines: work scales with viewport pixels, not
  /// document extent or zoom. Rulers are a final overlay over plan geometry.
  void _paintGrid(Canvas canvas, Size size, {required bool rulers}) {
    final step = view.gridStepMm;
    final minor = Paint()..color = const Color(0xFFECEDE8);
    final major = Paint()..color = const Color(0xFFD9DED6);
    final axis = Paint()..color = const Color(0xFF97B4AB);
    if (rulers) {
      // Opaque: a translucent band let plan labels show through the scale.
      final background = Paint()..color = const Color(0xFFFAFAF7);
      canvas.drawRect(Rect.fromLTWH(0, 0, size.width, 18), background);
      canvas.drawRect(Rect.fromLTWH(0, 0, 36, size.height), background);
    }
    void label(double mm, Offset position) {
      final rulerUnitMm = units == UnitSystem.metric ? 1.0 : 304.8;
      final digits = math.max(
        0,
        (-math.log(step / rulerUnitMm) / math.ln10).ceil(),
      );
      final text = TextPainter(
        text: TextSpan(
          text: (mm / rulerUnitMm).toStringAsFixed(digits),
          style: const TextStyle(
            fontFamily: editorFontFamily,
            fontFamilyFallback: editorFontFallback,
            fontSize: 9,
            color: Color(0xFF65746C),
          ),
        ),
        textDirection: TextDirection.ltr,
      )..layout();
      text.paint(canvas, position);
      text.dispose();
    }

    for (final line in view.gridLines(size.width)) {
      final x = line.pixel;
      if (rulers) {
        if (line.major && x >= 36 && line.millimetres != null) {
          label(line.millimetres!, Offset(x + 2, 2));
        }
      } else {
        canvas.drawLine(
          Offset(x, 0),
          Offset(x, size.height),
          line.axis
              ? axis
              : line.major
              ? major
              : minor,
        );
      }
    }
    for (final line in view.gridLines(size.height, horizontal: true)) {
      final y = line.pixel;
      if (rulers) {
        if (line.major && y >= 18 && line.millimetres != null) {
          label(line.millimetres!, Offset(2, y + 2));
        }
      } else {
        canvas.drawLine(
          Offset(0, y),
          Offset(size.width, y),
          line.axis
              ? axis
              : line.major
              ? major
              : minor,
        );
      }
    }
    if (rulers) {
      final text = TextPainter(
        text: TextSpan(
          text: units == UnitSystem.metric ? 'mm' : 'ft',
          style: const TextStyle(
            fontFamily: editorFontFamily,
            fontSize: 9,
            color: Color(0xFF65746C),
          ),
        ),
        textDirection: TextDirection.ltr,
      )..layout();
      text.paint(canvas, const Offset(2, 2));
      text.dispose();
    }
  }

  /// The room's label: its name and the area, both as the CORE resolved them.
  ///
  /// Three things here come from the other side of the bridge and are not
  /// recomputed: WHETHER there is a label at all (a face with no candidates
  /// shows none, R5.3.3), WHAT it says (the effective record's name, or the
  /// `Room` fallback), and WHERE it sits (that record's seed, not the ring's
  /// centroid — which for an L-shaped room is outside the room).
  ///
  /// Metric uses the core's area string. It used to be `toStringAsFixed(2)` of
  /// the raw area, which is not R5.3.2: that rule resolves a half to the EVEN last
  /// digit, so 30.245 m² shows as 30.24 and Dart's rounding gives 30.25. A
  /// normative rule implemented twice is a rule implemented differently.
  /// Imperial is only a display conversion of the core's unrounded area.
  Rect? _labelRoom(Canvas canvas, Ring room, double opacity) {
    final anchor = room.labelAnchorMm;
    final label = room.label;
    final area = room.displayAreaM2;
    if (anchor == null || label == null || area == null) return null;

    final at = toScreen(anchor);
    final tp = TextPainter(
      text: TextSpan(
        children: [
          TextSpan(
            text: '$label\n',
            style: TextStyle(
              fontFamily: editorFontFamily,
              fontFamilyFallback: editorFontFallback,
              color: _fade(const Color(0xFF33475B), opacity),
              fontSize: 13,
              fontWeight: FontWeight.w600,
            ),
          ),
          TextSpan(
            text: units.area(room.areaMm2, metricText: area),
            style: TextStyle(
              fontFamily: editorFontFamily,
              fontFamilyFallback: editorFontFallback,
              color: _fade(const Color(0xFF6B7A88), opacity),
              fontSize: 12,
            ),
          ),
        ],
      ),
      textAlign: TextAlign.center,
      textDirection: TextDirection.ltr,
    )..layout();
    final topLeft = at - Offset(tp.width / 2, tp.height / 2);
    tp.paint(canvas, topLeft);
    final rect = topLeft & tp.size;
    tp.dispose();
    return rect;
  }

  void _paintRoomPreview(Canvas canvas, Size size, RoomPreviewState preview) {
    final ring = preview.displayRingMm;
    if (ring.length < 3) return;

    final visualState = preview.snapVisualState;
    final snapped = preview.isSnapped;
    final invalid = visualState == RoomSnapVisualState.invalid;
    final join = preview.resolveSnapJoinVisual();

    final Color accent;
    final Color fill;
    final Color labelFg;
    if (invalid) {
      accent = const Color(0xFFDC2626);
      fill = const Color(0x2ADC2626);
      labelFg = const Color(0xFFB91C1C);
    } else if (snapped) {
      accent = const Color(0xFF047857);
      fill = const Color(0x2E10B981);
      labelFg = const Color(0xFF065F46);
    } else {
      accent = const Color(0xFFD97706);
      fill = const Color(0x1FF59E0B);
      labelFg = const Color(0xFF92400E);
    }

    final screenRing = ring.map(toScreen).toList(growable: false);
    final path = Path()..addPolygon(screenRing, true);

    // 1. Clear room interior polygon fill.
    canvas.drawPath(path, Paint()..color = fill);

    // 2. Final wall segments (when valid): highlight reused shared hosts in
    //    bright emerald and newly constructed walls in state-appropriate tint.
    for (final w in preview.finalWalls) {
      final a = toScreen(w.startMm);
      final b = toScreen(w.endMm);
      final strokePx = math.max(3.0, w.thicknessMm * view.zoom);
      final paint = Paint()
        ..color = w.isNew
            ? accent.withValues(alpha: snapped ? 0.44 : 0.30)
            : const Color(0xFF10B981).withValues(alpha: 0.78)
        ..strokeWidth = strokePx
        ..strokeCap = StrokeCap.square
        ..style = PaintingStyle.stroke;
      canvas.drawLine(a, b, paint);
    }

    // 3. Ghost perimeter outline: crisp solid architectural emerald + soft
    //    halo when snapped vs unmistakable dashed amber/red when unsnapped/invalid.
    if (snapped) {
      canvas.drawPath(
        path,
        Paint()
          ..color = const Color(0x3810B981)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 7.5
          ..strokeJoin = StrokeJoin.round,
      );
      canvas.drawPath(
        path,
        Paint()
          ..color = accent
          ..style = PaintingStyle.stroke
          ..strokeWidth = 3.0
          ..strokeJoin = StrokeJoin.round,
      );
    } else {
      _drawDashedPath(
        canvas,
        path,
        Paint()
          ..color = accent
          ..style = PaintingStyle.stroke
          ..strokeWidth = invalid ? 2.6 : 2.3
          ..strokeCap = StrokeCap.round,
        dash: invalid ? 7.0 : 9.0,
        gap: invalid ? 5.0 : 6.0,
      );
    }

    // 4. Opening indicators along ghost edges.
    for (final op in preview.ghostOpenings) {
      final a = toScreen(op.startMm);
      final b = toScreen(op.endMm);
      final opColor = invalid
          ? const Color(0xFFB91C1C)
          : op.matchedExisting
          ? const Color(0xFF10B981)
          : (op.kind == 'door'
                ? (snapped ? const Color(0xFF047857) : const Color(0xFFB45309))
                : const Color(0xFF0284C7));
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = opColor
          ..strokeWidth = op.matchedExisting ? 6.0 : 4.5
          ..strokeCap = StrokeCap.round,
      );
    }

    // 5. High-contrast join alignment indicator at the matched doorway or
    //    shared wall attachment zone.
    if (join != null) {
      _paintSnapJoinIndicator(canvas, join);
    }

    // 6. Centered ghost room label + area.
    Rect? roomLabelRect;
    final anchor = preview.labelAnchorMm;
    if (anchor != null) {
      final screenAt = toScreen(anchor);
      final areaLine = preview.enclosedAreaM2 != null
          ? '\n${preview.enclosedAreaM2!.toStringAsFixed(2)} m²'
          : '';
      final tp = TextPainter(
        text: TextSpan(
          text: '${preview.roomName}$areaLine',
          style: TextStyle(
            fontFamily: editorFontFamily,
            fontFamilyFallback: editorFontFallback,
            color: labelFg,
            fontSize: 12.5,
            fontWeight: FontWeight.w600,
          ),
        ),
        textAlign: TextAlign.center,
        textDirection: TextDirection.ltr,
      )..layout();
      final labelRect = Rect.fromCenter(
        center: screenAt,
        width: tp.width + 12,
        height: tp.height + 6,
      );
      roomLabelRect = labelRect;
      final bg = RRect.fromRectAndRadius(labelRect, const Radius.circular(6));
      canvas.drawRRect(bg, Paint()..color = const Color(0xE8FFFFFF));
      canvas.drawRRect(
        bg,
        Paint()
          ..color = accent.withValues(alpha: 0.55)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.1,
      );
      tp.paint(canvas, screenAt - Offset(tp.width / 2, tp.height / 2));
      tp.dispose();
    }

    // 7. Constant screen-space floating snap status pill badge.
    _paintRoomSnapPillBadge(
      canvas,
      size,
      preview: preview,
      visualState: visualState,
      join: join,
      screenRing: screenRing,
      roomLabelRect: roomLabelRect,
    );
  }

  void _paintSnapJoinIndicator(Canvas canvas, RoomSnapJoinVisual join) {
    const brightEmerald = Color(0xFF10B981);
    const deepEmerald = Color(0xFF047857);
    const haloWhite = Color(0xF2FFFFFF);

    if (join.kind == RoomFusionKind.doorway) {
      // Subtle emerald sheen on every reused host wall segment involved in the join.
      for (final seg in join.sharedWallSegments) {
        final sa = toScreen(seg.startMm);
        final sb = toScreen(seg.endMm);
        final wPx = math.max(7.0, seg.thicknessMm * view.zoom);
        canvas.drawLine(
          sa,
          sb,
          Paint()
            ..color = brightEmerald.withValues(alpha: 0.28)
            ..strokeWidth = wPx + 8.0
            ..strokeCap = StrokeCap.square,
        );
      }

      final a = toScreen(join.primarySegment.startMm);
      final b = toScreen(join.primarySegment.endMm);
      final delta = b - a;
      final spanPx = delta.distance;
      final mid = Offset((a.dx + b.dx) * 0.5, (a.dy + b.dy) * 0.5);
      final thickPx = math.max(
        8.0,
        join.primarySegment.thicknessMm * view.zoom,
      );
      final tangent = spanPx > 1e-3 ? delta / spanPx : const Offset(1, 0);
      final normal = Offset(-tangent.dy, tangent.dx);

      // Highlighted doorway threshold bar (glow + emerald bar + crisp white core).
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = brightEmerald.withValues(alpha: 0.36)
          ..strokeWidth = thickPx + 12.0
          ..strokeCap = StrokeCap.round,
      );
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = brightEmerald
          ..strokeWidth = math.max(6.5, thickPx * 0.62)
          ..strokeCap = StrokeCap.round,
      );
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = haloWhite
          ..strokeWidth = 2.4
          ..strokeCap = StrokeCap.round,
      );

      // Doorway jamb brackets `[ ]` at both opening ends.
      if (spanPx >= 6.0) {
        final halfBracket = math.max(7.5, thickPx * 0.55 + 2.0);
        final hookLen = math.min(6.0, spanPx * 0.28);
        _drawJambBracket(
          canvas,
          point: a,
          inwardTangent: tangent,
          normal: normal,
          halfDepth: halfBracket,
          hookLength: hookLen,
          color: deepEmerald,
        );
        _drawJambBracket(
          canvas,
          point: b,
          inwardTangent: -tangent,
          normal: normal,
          halfDepth: halfBracket,
          hookLength: hookLen,
          color: deepEmerald,
        );
      }

      // High-contrast center target ring + opposing alignment chevrons.
      const ringRadius = 11.5;
      canvas.drawCircle(
        mid,
        ringRadius,
        Paint()
          ..color = haloWhite
          ..style = PaintingStyle.stroke
          ..strokeWidth = 5.0,
      );
      canvas.drawCircle(
        mid,
        ringRadius,
        Paint()
          ..color = deepEmerald
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2.6,
      );
      canvas.drawCircle(mid, 3.2, Paint()..color = brightEmerald);

      final chevronDist = math.max(19.0, thickPx * 0.5 + 12.0);
      _drawAlignmentChevron(
        canvas,
        tip: mid + normal * chevronDist,
        direction: -normal,
        color: deepEmerald,
      );
      _drawAlignmentChevron(
        canvas,
        tip: mid - normal * chevronDist,
        direction: normal,
        color: deepEmerald,
      );
      return;
    }

    // Wall-face snap: render each clipped shared-wall attachment interval
    // separately so disjoint spans never visually bridge missing gaps.
    final segments = join.sharedWallSegments.isNotEmpty
        ? join.sharedWallSegments
        : [join.primarySegment];
    for (final seg in segments) {
      final a = toScreen(seg.startMm);
      final b = toScreen(seg.endMm);
      final delta = b - a;
      final spanPx = delta.distance;
      final thickPx = math.max(8.0, seg.thicknessMm * view.zoom);
      final tangent = spanPx > 1e-3 ? delta / spanPx : const Offset(1, 0);
      final normal = Offset(-tangent.dy, tangent.dx);

      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = brightEmerald.withValues(alpha: 0.34)
          ..strokeWidth = thickPx + 12.0
          ..strokeCap = StrokeCap.square,
      );
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = brightEmerald.withValues(alpha: 0.88)
          ..strokeWidth = math.max(6.0, thickPx * 0.65)
          ..strokeCap = StrokeCap.square,
      );
      if (spanPx > 4.0) {
        final centerPath = Path()
          ..moveTo(a.dx, a.dy)
          ..lineTo(b.dx, b.dy);
        _drawDashedPath(
          canvas,
          centerPath,
          Paint()
            ..color = haloWhite
            ..style = PaintingStyle.stroke
            ..strokeWidth = 2.1
            ..strokeCap = StrokeCap.round,
          dash: 7.0,
          gap: 5.0,
        );
      }

      // Perpendicular end-cap ticks at both ends of this attachment interval.
      final tickHalf = math.max(9.0, thickPx * 0.6 + 4.5);
      for (final endPt in [a, b]) {
        canvas.drawLine(
          endPt - normal * tickHalf,
          endPt + normal * tickHalf,
          Paint()
            ..color = haloWhite
            ..strokeWidth = 5.0
            ..strokeCap = StrokeCap.round,
        );
        canvas.drawLine(
          endPt - normal * tickHalf,
          endPt + normal * tickHalf,
          Paint()
            ..color = deepEmerald
            ..strokeWidth = 2.6
            ..strokeCap = StrokeCap.round,
        );
      }

      // Opposing alignment chevrons along this attachment interval.
      final chevronDist = math.max(15.0, thickPx * 0.5 + 10.0);
      final fractions = spanPx >= 150.0 ? const [0.25, 0.5, 0.75] : const [0.5];
      for (final f in fractions) {
        final pt = Offset(a.dx + delta.dx * f, a.dy + delta.dy * f);
        _drawAlignmentChevron(
          canvas,
          tip: pt + normal * chevronDist,
          direction: -normal,
          color: deepEmerald,
        );
        _drawAlignmentChevron(
          canvas,
          tip: pt - normal * chevronDist,
          direction: normal,
          color: deepEmerald,
        );
      }
    }
  }

  void _paintRoomCommitPulse(Canvas canvas, RoomCommitPulse pulse) {
    final t = pulse.progress.clamp(0.0, 1.0);
    if (t >= 1.0) return;
    final eased = Curves.easeOutCubic.transform(t);
    final fade = (1.0 - eased).clamp(0.0, 1.0);
    if (fade <= 0.005) return;

    const brightEmerald = Color(0xFF10B981);
    const deepEmerald = Color(0xFF047857);

    if (pulse.kind == RoomFusionKind.doorway) {
      // Subtle fading sheen along every shared wall segment that locked in.
      for (final seg in pulse.sharedWallSegments) {
        final sa = toScreen(seg.startMm);
        final sb = toScreen(seg.endMm);
        final wPx = math.max(7.0, seg.thicknessMm * view.zoom);
        canvas.drawLine(
          sa,
          sb,
          Paint()
            ..color = brightEmerald.withValues(alpha: 0.34 * fade)
            ..strokeWidth = wPx + 5.0 + 12.0 * eased
            ..strokeCap = StrokeCap.square,
        );
      }

      final a = toScreen(pulse.primarySegment.startMm);
      final b = toScreen(pulse.primarySegment.endMm);
      final mid = Offset((a.dx + b.dx) * 0.5, (a.dy + b.dy) * 0.5);
      final thickPx = math.max(
        7.5,
        pulse.primarySegment.thicknessMm * view.zoom,
      );

      // Expanding concentric ripple right at the fused doorway.
      canvas.drawCircle(
        mid,
        10.0 + 22.0 * eased,
        Paint()..color = brightEmerald.withValues(alpha: 0.24 * fade),
      );
      canvas.drawCircle(
        mid,
        14.0 + 38.0 * eased,
        Paint()
          ..color = brightEmerald.withValues(alpha: 0.80 * fade)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 3.6 * (1.0 - 0.45 * eased),
      );
      canvas.drawCircle(
        mid,
        9.0 + 20.0 * eased,
        Paint()
          ..color = const Color(0xFFFFFFFF).withValues(alpha: 0.78 * fade)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2.0,
      );

      // Glowing doorway threshold highlight bar decaying cleanly.
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = brightEmerald.withValues(alpha: 0.46 * fade)
          ..strokeWidth = thickPx + 8.0 + 16.0 * eased
          ..strokeCap = StrokeCap.round,
      );
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = deepEmerald.withValues(alpha: 0.86 * fade)
          ..strokeWidth = math.max(5.0, thickPx * 0.5)
          ..strokeCap = StrokeCap.round,
      );
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = const Color(0xFFFFFFFF).withValues(alpha: 0.90 * fade)
          ..strokeWidth = 2.4
          ..strokeCap = StrokeCap.round,
      );
      return;
    }

    // Shared-wall fusion pulse: render each clipped attachment interval
    // separately with an expanding glow wave, crisp decaying bar, and ticks.
    final segments = pulse.sharedWallSegments.isNotEmpty
        ? pulse.sharedWallSegments
        : [pulse.primarySegment];
    for (final seg in segments) {
      final a = toScreen(seg.startMm);
      final b = toScreen(seg.endMm);
      final delta = b - a;
      final spanPx = delta.distance;
      final thickPx = math.max(7.5, seg.thicknessMm * view.zoom);
      final tangent = spanPx > 1e-3 ? delta / spanPx : const Offset(1, 0);
      final normal = Offset(-tangent.dy, tangent.dx);

      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = brightEmerald.withValues(alpha: 0.40 * fade)
          ..strokeWidth = thickPx + 8.0 + 24.0 * eased
          ..strokeCap = StrokeCap.square,
      );
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = brightEmerald.withValues(alpha: 0.78 * fade)
          ..strokeWidth = math.max(5.5, thickPx * 0.65)
          ..strokeCap = StrokeCap.square,
      );
      canvas.drawLine(
        a,
        b,
        Paint()
          ..color = const Color(0xFFFFFFFF).withValues(alpha: 0.88 * fade)
          ..strokeWidth = 2.3
          ..strokeCap = StrokeCap.round,
      );

      final tickHalf = math.max(9.0, thickPx * 0.6 + 4.0) + 6.0 * eased;
      for (final endPt in [a, b]) {
        canvas.drawLine(
          endPt - normal * tickHalf,
          endPt + normal * tickHalf,
          Paint()
            ..color = deepEmerald.withValues(alpha: 0.85 * fade)
            ..strokeWidth = 2.6
            ..strokeCap = StrokeCap.round,
        );
      }
    }
  }

  void _paintRoomSnapPillBadge(
    Canvas canvas,
    Size size, {
    required RoomPreviewState preview,
    required RoomSnapVisualState visualState,
    required RoomSnapJoinVisual? join,
    required List<Offset> screenRing,
    required Rect? roomLabelRect,
  }) {
    final text = preview.canvasSnapBadgeLabel;
    if (text.isEmpty) return;

    final Color bgColor;
    final Color borderColor;
    final Color fgColor;
    switch (visualState) {
      case RoomSnapVisualState.doorwaySnap:
      case RoomSnapVisualState.wallFaceSnap:
        bgColor = const Color(0xFF065F46);
        borderColor = const Color(0xFF34D399);
        fgColor = const Color(0xFFFFFFFF);
      case RoomSnapVisualState.free:
        bgColor = const Color(0xFFFEF3C7);
        borderColor = const Color(0xFFD97706);
        fgColor = const Color(0xFF92400E);
      case RoomSnapVisualState.freeWithWarning:
        bgColor = const Color(0xFFB45309);
        borderColor = const Color(0xFFFCD34D);
        fgColor = const Color(0xFFFFFFFF);
      case RoomSnapVisualState.invalid:
        bgColor = const Color(0xFFB91C1C);
        borderColor = const Color(0xFFFCA5A5);
        fgColor = const Color(0xFFFFFFFF);
    }

    final tp = TextPainter(
      text: TextSpan(
        text: text,
        style: TextStyle(
          fontFamily: editorFontFamily,
          fontFamilyFallback: editorFontFallback,
          color: fgColor,
          fontSize: 12.0,
          fontWeight: FontWeight.w700,
          letterSpacing: 0.15,
        ),
      ),
      textDirection: TextDirection.ltr,
    )..layout();

    const padLeft = 10.0;
    const padRight = 12.0;
    const iconDiameter = 14.0;
    const iconGap = 6.0;
    final pillW = padLeft + iconDiameter + iconGap + tp.width + padRight;
    final pillH = math.max(26.0, tp.height + 11.0);

    Offset center;
    if (join != null) {
      final joinMid = toScreen(join.primarySegment.midpointMm);
      Offset outwardScreen;
      if (join.primarySegment.inwardNormalMm != null) {
        final inMm = join.primarySegment.inwardNormalMm!;
        final rawOut =
            toScreen(join.primarySegment.midpointMm - inMm * 100.0) - joinMid;
        final len = rawOut.distance;
        outwardScreen = len > 1e-3 ? rawOut / len : const Offset(0, -1);
      } else {
        final a = toScreen(join.primarySegment.startMm);
        final b = toScreen(join.primarySegment.endMm);
        final d = b - a;
        final len = d.distance;
        outwardScreen = len > 1e-3
            ? Offset(d.dy / len, -d.dx / len)
            : const Offset(0, -1);
      }
      final projectedHalf =
          outwardScreen.dx.abs() * (pillW * 0.5) +
          outwardScreen.dy.abs() * (pillH * 0.5);
      final clearance = 30.0 + projectedHalf;
      center = joinMid + outwardScreen * clearance;
    } else {
      var minX = double.infinity;
      var minY = double.infinity;
      var maxX = -double.infinity;
      var maxY = -double.infinity;
      for (final p in screenRing) {
        minX = math.min(minX, p.dx);
        minY = math.min(minY, p.dy);
        maxX = math.max(maxX, p.dx);
        maxY = math.max(maxY, p.dy);
      }
      center = Offset((minX + maxX) * 0.5, minY - pillH * 0.5 - 14.0);
    }

    // Clamp cleanly inside the canvas viewport so the pill is always readable.
    const margin = 12.0;
    Offset clampCenter(Offset c) {
      final minCx = math.min(size.width * 0.5, margin + pillW * 0.5);
      final maxCx = math.max(
        size.width * 0.5,
        size.width - margin - pillW * 0.5,
      );
      final minCy = math.min(size.height * 0.5, margin + pillH * 0.5);
      final maxCy = math.max(
        size.height * 0.5,
        size.height - margin - pillH * 0.5,
      );
      return Offset(c.dx.clamp(minCx, maxCx), c.dy.clamp(minCy, maxCy));
    }

    center = clampCenter(center);

    // Avoid overlapping the centered ghost room name/area label.
    if (roomLabelRect != null) {
      final pillRect = Rect.fromCenter(
        center: center,
        width: pillW,
        height: pillH,
      );
      final paddedLabel = roomLabelRect.inflate(6.0);
      if (pillRect.overlaps(paddedLabel)) {
        final above = clampCenter(
          Offset(center.dx, paddedLabel.top - pillH * 0.5 - 4.0),
        );
        final below = clampCenter(
          Offset(center.dx, paddedLabel.bottom + pillH * 0.5 + 4.0),
        );
        final aboveRect = Rect.fromCenter(
          center: above,
          width: pillW,
          height: pillH,
        );
        center = !aboveRect.overlaps(paddedLabel) ? above : below;
      }
    }

    final pillRect = Rect.fromCenter(
      center: center,
      width: pillW,
      height: pillH,
    );
    final radius = Radius.circular(pillH * 0.5);
    final rrect = RRect.fromRectAndRadius(pillRect, radius);

    // Subtle elevation shadow for legibility on video/projector screens.
    canvas.drawRRect(
      RRect.fromRectAndRadius(pillRect.shift(const Offset(0, 2.5)), radius),
      Paint()
        ..color = const Color(0x33000000)
        ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 4.0),
    );
    canvas.drawRRect(rrect, Paint()..color = bgColor);
    canvas.drawRRect(
      rrect,
      Paint()
        ..color = borderColor
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.4,
    );
    final iconCenter = Offset(
      pillRect.left + padLeft + iconDiameter * 0.5,
      center.dy,
    );
    _drawSnapPillIcon(
      canvas,
      center: iconCenter,
      radius: iconDiameter * 0.5,
      visualState: visualState,
      fgColor: fgColor,
    );
    tp.paint(
      canvas,
      Offset(
        pillRect.left + padLeft + iconDiameter + iconGap,
        center.dy - tp.height * 0.5,
      ),
    );
    tp.dispose();
  }

  static void _drawSnapPillIcon(
    Canvas canvas, {
    required Offset center,
    required double radius,
    required RoomSnapVisualState visualState,
    required Color fgColor,
  }) {
    switch (visualState) {
      case RoomSnapVisualState.doorwaySnap:
      case RoomSnapVisualState.wallFaceSnap:
        canvas.drawCircle(
          center,
          radius,
          Paint()..color = const Color(0xFF10B981),
        );
        final check = Path()
          ..moveTo(center.dx - radius * 0.48, center.dy + radius * 0.04)
          ..lineTo(center.dx - radius * 0.12, center.dy + radius * 0.40)
          ..lineTo(center.dx + radius * 0.50, center.dy - radius * 0.34);
        canvas.drawPath(
          check,
          Paint()
            ..color = fgColor
            ..style = PaintingStyle.stroke
            ..strokeWidth = 2.0
            ..strokeCap = StrokeCap.round
            ..strokeJoin = StrokeJoin.round,
        );
      case RoomSnapVisualState.free:
        canvas.drawCircle(
          center,
          radius * 0.62,
          Paint()
            ..color = const Color(0xFFD97706)
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.8,
        );
        canvas.drawCircle(
          center,
          radius * 0.24,
          Paint()..color = const Color(0xFFD97706),
        );
      case RoomSnapVisualState.freeWithWarning:
        final tri = Path()
          ..moveTo(center.dx, center.dy - radius * 0.85)
          ..lineTo(center.dx + radius * 0.88, center.dy + radius * 0.72)
          ..lineTo(center.dx - radius * 0.88, center.dy + radius * 0.72)
          ..close();
        canvas.drawPath(
          tri,
          Paint()
            ..color = const Color(0xFFFDE68A)
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.6
            ..strokeJoin = StrokeJoin.round,
        );
        canvas.drawLine(
          Offset(center.dx, center.dy - radius * 0.25),
          Offset(center.dx, center.dy + radius * 0.22),
          Paint()
            ..color = fgColor
            ..strokeWidth = 1.7
            ..strokeCap = StrokeCap.round,
        );
        canvas.drawCircle(
          Offset(center.dx, center.dy + radius * 0.46),
          1.0,
          Paint()..color = fgColor,
        );
      case RoomSnapVisualState.invalid:
        final r = radius * 0.48;
        final paint = Paint()
          ..color = fgColor
          ..strokeWidth = 2.0
          ..strokeCap = StrokeCap.round;
        canvas.drawLine(
          Offset(center.dx - r, center.dy - r),
          Offset(center.dx + r, center.dy + r),
          paint,
        );
        canvas.drawLine(
          Offset(center.dx + r, center.dy - r),
          Offset(center.dx - r, center.dy + r),
          paint,
        );
    }
  }

  static void _drawDashedPath(
    Canvas canvas,
    Path path,
    Paint paint, {
    double dash = 9.0,
    double gap = 6.0,
  }) {
    final step = dash + gap;
    if (step <= 0) {
      canvas.drawPath(path, paint);
      return;
    }
    for (final metric in path.computeMetrics()) {
      double distance = 0.0;
      while (distance < metric.length) {
        final end = math.min(distance + dash, metric.length);
        canvas.drawPath(metric.extractPath(distance, end), paint);
        distance += step;
      }
    }
  }

  static void _drawJambBracket(
    Canvas canvas, {
    required Offset point,
    required Offset inwardTangent,
    required Offset normal,
    required double halfDepth,
    required double hookLength,
    required Color color,
  }) {
    final p1 = point - normal * halfDepth + inwardTangent * hookLength;
    final p2 = point - normal * halfDepth;
    final p3 = point + normal * halfDepth;
    final p4 = point + normal * halfDepth + inwardTangent * hookLength;
    final bracket = Path()
      ..moveTo(p1.dx, p1.dy)
      ..lineTo(p2.dx, p2.dy)
      ..lineTo(p3.dx, p3.dy)
      ..lineTo(p4.dx, p4.dy);
    canvas.drawPath(
      bracket,
      Paint()
        ..color = const Color(0xF2FFFFFF)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 5.0
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round,
    );
    canvas.drawPath(
      bracket,
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.6
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round,
    );
  }

  static void _drawAlignmentChevron(
    Canvas canvas, {
    required Offset tip,
    required Offset direction,
    required Color color,
    double size = 6.5,
  }) {
    final perp = Offset(-direction.dy, direction.dx);
    final back = tip - direction * size;
    final leftWing = back + perp * (size * 0.85);
    final rightWing = back - perp * (size * 0.85);
    final chevron = Path()
      ..moveTo(leftWing.dx, leftWing.dy)
      ..lineTo(tip.dx, tip.dy)
      ..lineTo(rightWing.dx, rightWing.dy);
    canvas.drawPath(
      chevron,
      Paint()
        ..color = const Color(0xF2FFFFFF)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 4.8
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round,
    );
    canvas.drawPath(
      chevron,
      Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = 2.5
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round,
    );
  }

  void _paintPreviewPill(
    Canvas canvas,
    Offset center,
    String text, {
    bool isError = false,
  }) {
    final fg = isError ? const Color(0xFF9B1C1C) : const Color(0xFF11523E);
    final border = isError ? const Color(0x99C53030) : const Color(0x99176B52);
    final fill = isError ? const Color(0xF5FDECEC) : const Color(0xF0FFFFFF);
    final tp = TextPainter(
      text: TextSpan(
        text: text,
        style: TextStyle(
          fontFamily: editorFontFamily,
          fontFamilyFallback: editorFontFallback,
          color: fg,
          fontSize: 11.5,
          fontWeight: FontWeight.w600,
        ),
      ),
      textDirection: TextDirection.ltr,
    )..layout();
    final bg = RRect.fromRectAndRadius(
      Rect.fromCenter(
        center: center,
        width: tp.width + 12,
        height: tp.height + 6,
      ),
      const Radius.circular(6),
    );
    canvas.drawRRect(bg, Paint()..color = fill);
    canvas.drawRRect(
      bg,
      Paint()
        ..color = border
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.0,
    );
    tp.paint(canvas, center - Offset(tp.width / 2, tp.height / 2));
    tp.dispose();
  }

  void _paintOpeningPlacementPreview(
    Canvas canvas,
    OpeningPlacementPreview op,
  ) {
    final scale = view.zoom;
    final isDoor = op.kind == 'door';
    final accent = !op.fits
        ? const Color(0xFFC53030)
        : isDoor
        ? const Color(0xFFA65D12)
        : const Color(0xFF176B52);
    if (op.onWall) {
      final a = toScreen(op.startMm!);
      final b = toScreen(op.endMm!);
      final spanPx = (b - a).distance;
      final angle = math.atan2(b.dy - a.dy, b.dx - a.dx);
      final mid = (a + b) / 2;
      final thickPx = math.max(5.0, op.thicknessMm * scale);

      canvas.save();
      canvas.translate(mid.dx, mid.dy);
      canvas.rotate(angle);
      final half = spanPx / 2;
      if (!op.fits) {
        // Blocked candidate: show red span warning without clearing the wall.
        canvas.drawRect(
          Rect.fromLTRB(-half, -thickPx / 2 - 2, half, thickPx / 2 + 2),
          Paint()..color = accent.withValues(alpha: 0.25),
        );
        canvas.drawRect(
          Rect.fromLTRB(-half, -thickPx / 2 - 2, half, thickPx / 2 + 2),
          Paint()
            ..color = accent
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.8,
        );
        canvas.restore();
        _paintPreviewPill(
          canvas,
          mid - const Offset(0, 22),
          op.blockedReason ?? 'Opening does not fit here',
          isError: true,
        );
        return;
      }
      // Clear wall fill under the ghost opening.
      canvas.drawRect(
        Rect.fromLTRB(-half, -thickPx / 2 - 1, half, thickPx / 2 + 1),
        Paint()..color = const Color(0xEEFAF8F4),
      );
      if (isDoor) {
        if (op.mechanism == 'doorSliding') {
          canvas.drawLine(
            Offset(-half, -thickPx * 0.2),
            Offset(half * 0.15, -thickPx * 0.2),
            Paint()
              ..color = accent
              ..strokeWidth = 2.6
              ..strokeCap = StrokeCap.round,
          );
          canvas.drawLine(
            Offset(-half * 0.15, thickPx * 0.2),
            Offset(half, thickPx * 0.2),
            Paint()
              ..color = accent
              ..strokeWidth = 2.6
              ..strokeCap = StrokeCap.round,
          );
        } else if (op.mechanism == 'doorGarage') {
          final barHalf = math.max(3.0, thickPx * 0.24);
          final trackLen = math.max(8.0, math.min(spanPx * 0.14, 24.0));
          final barPaint = Paint()
            ..color = accent
            ..strokeWidth = 2.4
            ..strokeCap = StrokeCap.round;
          canvas.drawLine(
            Offset(-half, -barHalf),
            Offset(half, -barHalf),
            barPaint,
          );
          canvas.drawLine(
            Offset(-half, barHalf),
            Offset(half, barHalf),
            barPaint,
          );
          canvas.drawLine(
            Offset(-half, -barHalf),
            Offset(-half, barHalf),
            barPaint,
          );
          canvas.drawLine(
            Offset(half, -barHalf),
            Offset(half, barHalf),
            barPaint,
          );
          final trackPaint = Paint()
            ..color = accent.withValues(alpha: 0.65)
            ..strokeWidth = 1.6
            ..strokeCap = StrokeCap.round;
          canvas.drawLine(
            Offset(-half, 0),
            Offset(-half, trackLen),
            trackPaint,
          );
          canvas.drawLine(Offset(half, 0), Offset(half, trackLen), trackPaint);
        } else {
          // Hinged leaf + 90-degree swing arc.
          canvas.drawLine(
            Offset(-half, 0),
            Offset(-half, spanPx),
            Paint()
              ..color = accent
              ..strokeWidth = 2.6
              ..strokeCap = StrokeCap.round,
          );
          canvas.drawArc(
            Rect.fromCircle(center: Offset(-half, 0), radius: spanPx),
            0,
            math.pi / 2,
            false,
            Paint()
              ..color = accent.withValues(alpha: 0.55)
              ..style = PaintingStyle.stroke
              ..strokeWidth = 1.5,
          );
        }
      } else {
        // Window double glazing bar.
        canvas.drawRect(
          Rect.fromLTRB(-half, -thickPx * 0.35, half, thickPx * 0.35),
          Paint()..color = accent.withValues(alpha: 0.22),
        );
        canvas.drawRect(
          Rect.fromLTRB(-half, -thickPx * 0.35, half, thickPx * 0.35),
          Paint()
            ..color = accent
            ..style = PaintingStyle.stroke
            ..strokeWidth = 2.0,
        );
        canvas.drawLine(
          Offset(-half, 0),
          Offset(half, 0),
          Paint()
            ..color = accent
            ..strokeWidth = 1.2,
        );
      }
      canvas.restore();
      _paintPreviewPill(
        canvas,
        mid - const Offset(0, 22),
        '${isDoor ? 'Door' : 'Window'} · ${units.length(op.widthMm)}',
      );
    } else {
      // Off-wall hint ghost so the user always sees what opening tool is armed.
      final p = toScreen(op.cursorMm);
      final half = math.max(16.0, op.widthMm * scale * 0.5);
      canvas.drawRRect(
        RRect.fromRectAndRadius(
          Rect.fromCenter(center: p, width: half * 2, height: 10),
          const Radius.circular(3),
        ),
        Paint()..color = accent.withValues(alpha: 0.16),
      );
      canvas.drawRRect(
        RRect.fromRectAndRadius(
          Rect.fromCenter(center: p, width: half * 2, height: 10),
          const Radius.circular(3),
        ),
        Paint()
          ..color = accent.withValues(alpha: 0.7)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.4,
      );
      _paintPreviewPill(
        canvas,
        p - const Offset(0, 20),
        'Move onto a wall to place ${op.kind}',
      );
    }
  }

  void _paintAssetPlacementPreview(Canvas canvas, AssetPlacementPreview ap) {
    final scale = view.zoom;
    final center = toScreen(ap.centerMm);
    if (!ap.hasDimensions) {
      // Unmeasured custom/local model: show a clean placement reticle without
      // fabricating misleading footprint dimensions.
      canvas.drawCircle(center, 10, Paint()..color = const Color(0x2B176B52));
      canvas.drawCircle(
        center,
        10,
        Paint()
          ..color = const Color(0xFF176B52)
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.8,
      );
      canvas.drawLine(
        center - const Offset(14, 0),
        center + const Offset(14, 0),
        Paint()
          ..color = const Color(0xFF176B52)
          ..strokeWidth = 1.4,
      );
      canvas.drawLine(
        center - const Offset(0, 14),
        center + const Offset(0, 14),
        Paint()
          ..color = const Color(0xFF176B52)
          ..strokeWidth = 1.4,
      );
      _paintPreviewPill(canvas, center - const Offset(0, 24), ap.name);
      return;
    }

    final wPx = math.max(18.0, ap.widthMm! * scale);
    final dPx = math.max(14.0, ap.depthMm! * scale);
    final rect = Rect.fromCenter(center: center, width: wPx, height: dPx);
    final rrect = RRect.fromRectAndRadius(
      rect,
      Radius.circular(math.min(6.0, math.min(wPx, dPx) * 0.18)),
    );

    canvas.drawRRect(rrect, Paint()..color = const Color(0x2B176B52));

    final previewImg = ap.previewKey == null
        ? null
        : modelPreviews[ap.previewKey!];
    if (previewImg != null) {
      canvas.save();
      canvas.clipRRect(rrect);
      paintImage(
        canvas: canvas,
        rect: rect,
        image: previewImg,
        fit: BoxFit.contain,
        opacity: 0.8,
      );
      canvas.restore();
    }

    canvas.drawRRect(
      rrect,
      Paint()
        ..color = const Color(0xFF176B52)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.8,
    );
    // Front orientation indicator bar.
    final barW = math.min(20.0, wPx * 0.4);
    canvas.drawRect(
      Rect.fromLTWH(center.dx - barW / 2, rect.top, barW, 3),
      Paint()..color = const Color(0xFF176B52),
    );

    final dims = '${units.length(ap.widthMm!)} × ${units.length(ap.depthMm!)}';
    _paintPreviewPill(
      canvas,
      Offset(center.dx, rect.top - 16),
      '${ap.name} · $dims',
    );
  }

  @override
  bool shouldRepaint(PlanPainter old) =>
      old.constructionPreview != constructionPreview ||
      old.roomPreview != roomPreview ||
      old.roomCommitPulse != roomCommitPulse ||
      old.clearanceOverlay != clearanceOverlay ||
      old.resizingStairId != resizingStairId ||
      old.showStairResizeHandles != showStairResizeHandles ||
      old.furnitureResizePreview != furnitureResizePreview ||
      old.showFurnitureResizeHandles != showFurnitureResizeHandles ||
      old.units != units ||
      old.assets != assets ||
      old.assetPreview != assetPreview ||
      old.assetPlacementPreview != assetPlacementPreview ||
      old.openingPlacementPreview != openingPlacementPreview ||
      old.wallStartPreview != wallStartPreview ||
      old.openingPreview != openingPreview ||
      old.rotatingAssetId != rotatingAssetId ||
      old.groupPreview != groupPreview ||
      old.modelPreviews != modelPreviews ||
      old.walls != walls ||
      old.derived != derived ||
      old.selected != selected ||
      old.selectedJoin != selectedJoin ||
      old.selectedIds != selectedIds ||
      old.selectedJoins != selectedJoins ||
      old.draft != draft ||
      old.marqueeRect != marqueeRect ||
      old.snapPoint != snapPoint ||
      old.snapGuide != snapGuide ||
      old.view != view ||
      old.showGrid != showGrid ||
      old.viewConfig != viewConfig ||
      !setEquals(old.visibleLayers, visibleLayers) ||
      !listEquals(old.backgroundLevels, backgroundLevels);
}
