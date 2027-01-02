// Height-aware 2D visibility presets, elevation-band filtering, draw-priority
// ordering, and deterministic collision-free label placement for the Flutter
// 2D plan canvas.
//
// View-local presentation state only: never mutates document geometry or
// persists into `.domo` files. Mirrors `crates/domowik-cli/src/view_preset.rs`
// so interactive 2D views and SVG/PNG CLI exports share identical semantics.

import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'asset_library.dart';
import 'plan_painter.dart' show PlanConstruction;

/// Upper bound of the default floor / working elevation band, in mm.
const double floorBandMaxMm = 1200.0;

/// Lower bound at which wall-mounted items are classified as overhead, in mm.
const double overheadElevationMm = 1200.0;

/// Lower bound of the ceiling elevation band, in mm.
const double ceilingElevationMm = 2100.0;

/// Maximum footprint area (mm²) for untagged non-parametric items treated as
/// minor staging clutter (~245 × 245 mm).
const double minorPropMaxAreaMm2 = 60000.0;

/// Maximum footprint area (mm²) for `decor` floor items treated as staging
/// clutter (500 × 500 mm).
const double decorPropMaxAreaMm2 = 250000.0;

/// Maximum footprint area (mm²) for staging-named floor props (~400 × 400 mm).
const double stagingNameMaxAreaMm2 = 160000.0;

/// Minimum plan-space footprint area (mm²) before auto-labeling minor / small
/// items (~300 × 300 mm).
const double minMinorLabelAreaMm2 = 90000.0;

/// Minimum plan-space footprint area (mm²) before auto-labeling main items
/// (200 × 200 mm).
const double minMainLabelAreaMm2 = 40000.0;

/// Minimum screen-space footprint area (px²) before auto-labeling minor items.
const double minMinorLabelAreaPx2 = 900.0;

/// Minimum screen-space footprint area (px²) before auto-labeling main items.
const double minMainLabelAreaPx2 = 360.0;

/// Minimum overlap ratio (intersection / smaller area) to suppress a competing
/// countertop label over base cabinets.
const double countertopOverlapRatio = 0.35;

/// Minimum overlap ratio to suppress a base cabinet label buried under a major
/// inset/countertop appliance (e.g. sink or cooktop).
const double applianceCabinetOverlapRatio = 0.45;

/// Height-aware 2D display preset (view-local; never modifies document data).
enum PlanViewPreset {
  architecture('architecture', 'Architecture'),
  furnished('furnished', 'Furnished'),
  kitchen('kitchen', 'Kitchen'),
  overhead('overhead', 'Overhead'),
  detailed('detailed', 'Detailed'),
  custom('custom', 'Custom');

  const PlanViewPreset(this.id, this.label);
  final String id;
  final String label;
}

/// Label placement policy for the 2D canvas.
enum PlanLabelMode {
  auto('auto', 'Auto'),
  all('all', 'All'),
  none('none', 'Off');

  const PlanLabelMode(this.id, this.label);
  final String id;
  final String label;
}

/// Vertical height band relative to host level's finished floor.
enum ElevationBand {
  floor,
  elevated,
  ceiling;

  bool get isOverhead => this != ElevationBand.floor;
}

/// Configurable horizontal cut-plane elevation range in millimetres.
///
/// Uses half-open `[minMm, maxMm)` semantics for positive-height spans so
/// adjacent bands (`0–1200`, `1200–2100`, `2100+ mm`) partition cleanly.
/// When `maxMm == minMm`, represents an exact horizontal slice plane at `minMm`.
@immutable
class ElevationRange {
  const ElevationRange({required this.minMm, this.maxMm});

  final double minMm;
  final double? maxMm;

  static const floorBand = ElevationRange(minMm: 0, maxMm: floorBandMaxMm);
  static const elevatedBand = ElevationRange(
    minMm: overheadElevationMm,
    maxMm: ceilingElevationMm,
  );
  static const ceilingBand = ElevationRange(
    minMm: ceilingElevationMm,
    maxMm: null,
  );
  static const all = ElevationRange(minMm: 0, maxMm: null);

  bool containsSpan(double bottomMm, double topMm) {
    if (!bottomMm.isFinite || !topMm.isFinite) return false;
    final b = math.min(bottomMm, topMm);
    final t = math.max(bottomMm, topMm);
    final max = maxMm;
    if (max != null) {
      if ((max - minMm).abs() < 1e-9) {
        return b <= minMm && t >= minMm;
      }
      if (t > b) {
        return t > minMm && b < max;
      }
      return b >= minMm && b < max;
    }
    if (t > b) {
      return t > minMm;
    }
    return b >= minMm;
  }

  String get formattedLabel {
    final lo = minMm.round();
    final hi = maxMm?.round();
    return hi == null ? '$lo+ mm' : '$lo–$hi mm';
  }

  @override
  bool operator ==(Object other) =>
      other is ElevationRange && other.minMm == minMm && other.maxMm == maxMm;

  @override
  int get hashCode => Object.hash(minMm, maxMm);
}

/// Immutable view-local configuration for 2D plan visibility and labels.
@immutable
class PlanViewConfig {
  const PlanViewConfig({
    this.preset = PlanViewPreset.furnished,
    this.labelMode = PlanLabelMode.auto,
    this.customRange = ElevationRange.floorBand,
  });

  final PlanViewPreset preset;
  final PlanLabelMode labelMode;
  final ElevationRange customRange;

  PlanViewConfig copyWith({
    PlanViewPreset? preset,
    PlanLabelMode? labelMode,
    ElevationRange? customRange,
  }) => PlanViewConfig(
    preset: preset ?? this.preset,
    labelMode: labelMode ?? this.labelMode,
    customRange: customRange ?? this.customRange,
  );

  @override
  bool operator ==(Object other) =>
      other is PlanViewConfig &&
      other.preset == preset &&
      other.labelMode == labelMode &&
      other.customRange == customRange;

  @override
  int get hashCode => Object.hash(preset, labelMode, customRange);
}

/// Semantic category for view filtering, draw ordering, and label priorities.
enum PlanItemCategory {
  floorFinish,
  technicalFixture,
  countertop,
  cabinetry,
  majorAppliance,
  smallAppliance,
  minorProp,
  mainFurniture,
}

/// Visual presentation style for an asset or construction body.
enum PlanItemVisualStyle {
  hidden,
  solid,
  countertop,
  appliance,
  dashedOverhead,
  emphasizedElevated,
  emphasizedCeiling,
  dimmedReference;

  bool get isVisible => this != PlanItemVisualStyle.hidden;
  bool get isDashed => this == PlanItemVisualStyle.dashedOverhead;
}

/// One placed asset resolved, classified, styled, and ordered for 2D painting.
class ClassifiedPlanAsset {
  const ClassifiedPlanAsset({
    required this.asset,
    required this.scaledWidthMm,
    required this.scaledDepthMm,
    required this.bottomMm,
    required this.topMm,
    required this.aabbMm,
    required this.elevationBand,
    required this.category,
    required this.style,
    required this.drawPriority,
    required this.labelPriority,
    required this.suppressLabel,
  });

  final AssetFootprint asset;
  final double scaledWidthMm;
  final double scaledDepthMm;
  final double bottomMm;
  final double topMm;
  final Rect aabbMm;
  final ElevationBand elevationBand;
  final PlanItemCategory category;
  final PlanItemVisualStyle style;
  final int drawPriority;
  final int labelPriority;
  final bool suppressLabel;

  double get footprintAreaMm2 => scaledWidthMm * scaledDepthMm;

  ClassifiedPlanAsset withSuppressedLabel() => ClassifiedPlanAsset(
    asset: asset,
    scaledWidthMm: scaledWidthMm,
    scaledDepthMm: scaledDepthMm,
    bottomMm: bottomMm,
    topMm: topMm,
    aabbMm: aabbMm,
    elevationBand: elevationBand,
    category: category,
    style: style,
    drawPriority: drawPriority,
    labelPriority: labelPriority,
    suppressLabel: true,
  );
}

const List<String> _countertopKeywords = [
  'countertop',
  'counter top',
  'worktop',
  'work top',
  'benchtop',
  'island top',
  'butcher block',
];

const List<String> _majorApplianceKeywords = [
  'fridge',
  'refrigerator',
  'freezer',
  'oven',
  'range',
  'stove',
  'cooktop',
  'hob',
  'dishwasher',
  'washer',
  'washing machine',
  'dryer',
  'microwave',
  'range hood',
  'extractor',
  'hood',
  'vent hood',
  'sink',
  'basin',
  'bathtub',
  'shower',
  'toilet',
  'boiler',
  'water heater',
  'wine cooler',
];

const List<String> _cabinetryKeywords = [
  'cabinet',
  'cupboard',
  'pantry',
  'drawer unit',
  'base unit',
  'wall unit',
  'upper unit',
  'tall unit',
  'vanity',
  'kitchen island',
  'island base',
  'hutch',
  'credenza',
];

const List<String> _smallApplianceKeywords = [
  'coffee maker',
  'coffee machine',
  'espresso',
  'kettle',
  'toaster',
  'blender',
  'stand mixer',
  'hand mixer',
  'air fryer',
  'food processor',
  'juicer',
  'rice cooker',
  'slow cooker',
];

const List<String> _stagingPropKeywords = [
  'vase',
  'bowl',
  'mug',
  'cup',
  'plate',
  'dish',
  'glass',
  'bottle',
  'jar',
  'spice',
  'candle',
  'book',
  'books',
  'magazine',
  'cutting board',
  'chopping board',
  'utensil',
  'knife',
  'fruit',
  'napkin',
  'soap',
  'towel',
  'ornament',
  'trinket',
  'coaster',
  'tray',
  'prop',
  'decor',
  'decoration',
  'plant pot',
  'potted plant',
  'succulent',
  'flower',
  'figurine',
  'basket',
];

bool _isAsciiAlnum(int codeUnit) =>
    (codeUnit >= 48 && codeUnit <= 57) ||
    (codeUnit >= 65 && codeUnit <= 90) ||
    (codeUnit >= 97 && codeUnit <= 122);

bool _containsWordPhrase(String haystackLower, String phrase) {
  if (phrase.isEmpty || phrase.length > haystackLower.length) return false;
  var start = 0;
  while (true) {
    final idx = haystackLower.indexOf(phrase, start);
    if (idx < 0) return false;
    final beforeOk =
        idx == 0 || !_isAsciiAlnum(haystackLower.codeUnitAt(idx - 1));
    final afterIdx = idx + phrase.length;
    final afterOk =
        afterIdx == haystackLower.length ||
        !_isAsciiAlnum(haystackLower.codeUnitAt(afterIdx));
    if (beforeOk && afterOk) return true;
    start = idx + 1;
  }
}

bool _containsAnyKeyword(String haystackLower, List<String> keywords) {
  for (final kw in keywords) {
    if (_containsWordPhrase(haystackLower, kw)) return true;
  }
  return false;
}

/// Classifies the elevation band of `asset` from its attachment, role, and
/// level-relative bottom elevation.
ElevationBand classifyAssetElevationBand(AssetFootprint asset) {
  final attachmentKind = asset.attachment?['kind'] as String?;
  if (attachmentKind == 'ceiling' ||
      asset.role == 'lampCeiling' ||
      asset.elevationMm >= ceilingElevationMm) {
    return ElevationBand.ceiling;
  }
  if (asset.elevationMm >= overheadElevationMm) {
    return ElevationBand.elevated;
  }
  return ElevationBand.floor;
}

/// Classifies `asset` into a semantic category deterministically.
PlanItemCategory classifyAssetCategory(
  AssetFootprint asset, {
  required double scaledWidthMm,
  required double scaledDepthMm,
  required double heightMm,
  required double bottomMm,
}) {
  final areaMm2 = scaledWidthMm * scaledDepthMm;
  final nameLower = asset.name.toLowerCase();
  final attachmentKind = asset.attachment?['kind'] as String?;
  final archetype = asset.parametric?['archetype'] as String?;

  if (asset.isFloorSurface ||
      attachmentKind == 'floorSurface' ||
      asset.role == 'rug' ||
      archetype == 'rug') {
    return PlanItemCategory.floorFinish;
  }

  const fixtureRoles = {
    'switch',
    'receptacle',
    'lampCeiling',
    'lampWall',
    'lampFloor',
    'lampTable',
    'radiator',
    'thermostat',
  };
  if (fixtureRoles.contains(asset.role) ||
      archetype == 'light-switch' ||
      archetype == 'receptacle' ||
      attachmentKind == 'ceiling') {
    return PlanItemCategory.technicalFixture;
  }

  if (_containsAnyKeyword(nameLower, _countertopKeywords) ||
      (bottomMm >= 700.0 &&
          bottomMm <= 1050.0 &&
          heightMm <= 120.0 &&
          areaMm2 >= 200000.0 &&
          _containsAnyKeyword(nameLower, const ['counter', 'top', 'slab']))) {
    return PlanItemCategory.countertop;
  }

  if (_containsAnyKeyword(nameLower, _majorApplianceKeywords)) {
    return PlanItemCategory.majorAppliance;
  }

  if (_containsAnyKeyword(nameLower, _cabinetryKeywords)) {
    return PlanItemCategory.cabinetry;
  }

  final isDecorRole = asset.role == 'decor';
  final isParametricFurniture = asset.isParametric && archetype != 'wall-decor';
  final isSmallApplianceName = _containsAnyKeyword(
    nameLower,
    _smallApplianceKeywords,
  );

  if (!isParametricFurniture && bottomMm < overheadElevationMm) {
    if ((isDecorRole && areaMm2 < decorPropMaxAreaMm2) ||
        (!asset.isParametric &&
            !isSmallApplianceName &&
            areaMm2 <= minorPropMaxAreaMm2) ||
        (areaMm2 < stagingNameMaxAreaMm2 &&
            _containsAnyKeyword(nameLower, _stagingPropKeywords))) {
      return PlanItemCategory.minorProp;
    }
  }

  if (isSmallApplianceName) {
    return PlanItemCategory.smallAppliance;
  }

  return PlanItemCategory.mainFurniture;
}

/// Resolves visual style, draw priority, and label priority for a classified
/// asset under `config`.
(PlanItemVisualStyle, int, int) resolveAssetPresentation({
  required PlanViewPreset preset,
  required ElevationRange customRange,
  required ElevationBand band,
  required PlanItemCategory category,
  required double bottomMm,
  required double topMm,
}) {
  switch (preset) {
    case PlanViewPreset.architecture:
      return (PlanItemVisualStyle.hidden, 0, 255);
    case PlanViewPreset.furnished:
      if (category == PlanItemCategory.minorProp) {
        return (PlanItemVisualStyle.hidden, 0, 255);
      }
      if (band.isOverhead) {
        return (
          PlanItemVisualStyle.dashedOverhead,
          band == ElevationBand.ceiling ? 80 : 70,
          50,
        );
      }
      switch (category) {
        case PlanItemCategory.floorFinish:
          return (PlanItemVisualStyle.solid, 10, 40);
        case PlanItemCategory.cabinetry:
        case PlanItemCategory.mainFurniture:
          return (PlanItemVisualStyle.solid, 30, 20);
        case PlanItemCategory.countertop:
          return (PlanItemVisualStyle.countertop, 40, 30);
        case PlanItemCategory.majorAppliance:
          return (PlanItemVisualStyle.appliance, 50, 10);
        case PlanItemCategory.smallAppliance:
          return (PlanItemVisualStyle.appliance, 60, 45);
        case PlanItemCategory.technicalFixture:
          return (PlanItemVisualStyle.appliance, 60, 60);
        case PlanItemCategory.minorProp:
          return (PlanItemVisualStyle.hidden, 0, 255);
      }
    case PlanViewPreset.kitchen:
      switch (category) {
        case PlanItemCategory.cabinetry:
          return band.isOverhead
              ? (PlanItemVisualStyle.dashedOverhead, 70, 50)
              : (PlanItemVisualStyle.solid, 30, 20);
        case PlanItemCategory.countertop:
          return (PlanItemVisualStyle.countertop, 40, 30);
        case PlanItemCategory.majorAppliance:
          return band.isOverhead
              ? (PlanItemVisualStyle.dashedOverhead, 70, 45)
              : (PlanItemVisualStyle.appliance, 50, 10);
        case PlanItemCategory.smallAppliance:
          return (PlanItemVisualStyle.appliance, 60, 45);
        case PlanItemCategory.technicalFixture:
          return band.isOverhead
              ? (
                  PlanItemVisualStyle.dashedOverhead,
                  band == ElevationBand.ceiling ? 80 : 70,
                  55,
                )
              : (PlanItemVisualStyle.appliance, 60, 60);
        case PlanItemCategory.floorFinish:
        case PlanItemCategory.minorProp:
        case PlanItemCategory.mainFurniture:
          return (PlanItemVisualStyle.hidden, 0, 255);
      }
    case PlanViewPreset.overhead:
      if (band == ElevationBand.ceiling) {
        return (PlanItemVisualStyle.emphasizedCeiling, 80, 10);
      }
      if (band == ElevationBand.elevated) {
        return (PlanItemVisualStyle.emphasizedElevated, 70, 20);
      }
      switch (category) {
        case PlanItemCategory.minorProp:
        case PlanItemCategory.smallAppliance:
        case PlanItemCategory.floorFinish:
          return (PlanItemVisualStyle.hidden, 0, 255);
        case PlanItemCategory.technicalFixture:
        case PlanItemCategory.countertop:
        case PlanItemCategory.cabinetry:
        case PlanItemCategory.majorAppliance:
        case PlanItemCategory.mainFurniture:
          return (PlanItemVisualStyle.dimmedReference, 20, 255);
      }
    case PlanViewPreset.detailed:
      if (band.isOverhead) {
        return (
          PlanItemVisualStyle.dashedOverhead,
          band == ElevationBand.ceiling ? 80 : 70,
          50,
        );
      }
      switch (category) {
        case PlanItemCategory.floorFinish:
          return (PlanItemVisualStyle.solid, 10, 40);
        case PlanItemCategory.cabinetry:
        case PlanItemCategory.mainFurniture:
          return (PlanItemVisualStyle.solid, 30, 20);
        case PlanItemCategory.countertop:
          return (PlanItemVisualStyle.countertop, 40, 30);
        case PlanItemCategory.majorAppliance:
          return (PlanItemVisualStyle.appliance, 50, 10);
        case PlanItemCategory.smallAppliance:
          return (PlanItemVisualStyle.appliance, 60, 45);
        case PlanItemCategory.technicalFixture:
          return (PlanItemVisualStyle.appliance, 60, 60);
        case PlanItemCategory.minorProp:
          return (PlanItemVisualStyle.solid, 65, 70);
      }
    case PlanViewPreset.custom:
      if (!customRange.containsSpan(bottomMm, topMm)) {
        return (PlanItemVisualStyle.hidden, 0, 255);
      }
      if (band == ElevationBand.ceiling) {
        final style = customRange.minMm >= overheadElevationMm
            ? PlanItemVisualStyle.emphasizedCeiling
            : PlanItemVisualStyle.dashedOverhead;
        return (style, 80, 20);
      }
      if (band == ElevationBand.elevated) {
        final style = customRange.minMm >= overheadElevationMm
            ? PlanItemVisualStyle.emphasizedElevated
            : PlanItemVisualStyle.dashedOverhead;
        return (style, 70, 25);
      }
      switch (category) {
        case PlanItemCategory.floorFinish:
          return (PlanItemVisualStyle.solid, 10, 40);
        case PlanItemCategory.cabinetry:
        case PlanItemCategory.mainFurniture:
          return (PlanItemVisualStyle.solid, 30, 20);
        case PlanItemCategory.countertop:
          return (PlanItemVisualStyle.countertop, 40, 30);
        case PlanItemCategory.majorAppliance:
          return (PlanItemVisualStyle.appliance, 50, 10);
        case PlanItemCategory.smallAppliance:
          return (PlanItemVisualStyle.appliance, 60, 45);
        case PlanItemCategory.technicalFixture:
          return (PlanItemVisualStyle.appliance, 60, 60);
        case PlanItemCategory.minorProp:
          return (PlanItemVisualStyle.solid, 65, 70);
      }
  }
}

Rect _aabbOfCorners(
  List<Offset> corners,
  Offset fallbackCenter,
  double w,
  double d,
) {
  if (corners.length >= 3 &&
      corners.every((p) => p.dx.isFinite && p.dy.isFinite)) {
    var minX = double.infinity;
    var minY = double.infinity;
    var maxX = -double.infinity;
    var maxY = -double.infinity;
    for (final p in corners) {
      minX = math.min(minX, p.dx);
      minY = math.min(minY, p.dy);
      maxX = math.max(maxX, p.dx);
      maxY = math.max(maxY, p.dy);
    }
    return Rect.fromLTRB(minX, minY, maxX, maxY);
  }
  return Rect.fromCenter(center: fallbackCenter, width: w, height: d);
}

double rectOverlapRatio(Rect a, Rect b) {
  final denom = math.min(a.width * a.height, b.width * b.height);
  if (denom <= 1e-6) return 0.0;
  final inter = a.intersect(b);
  if (inter.width <= 0 || inter.height <= 0) return 0.0;
  return (inter.width * inter.height) / denom;
}

int _quantizeMm(double v) => v.isFinite ? (v * 10.0).round() : 0;

/// Filters, classifies, deduplicates competing labels, and sorts all visible
/// assets in deterministic draw priority order.
List<ClassifiedPlanAsset> preparePlanAssets(
  List<AssetFootprint> assets,
  PlanViewConfig config,
  Set<String> visibleLayers,
) {
  final out = <ClassifiedPlanAsset>[];
  for (final asset in assets) {
    if (!visibleLayers.contains(asset.layer)) continue;
    final scale = asset.scaleUniform.isFinite && asset.scaleUniform > 0
        ? asset.scaleUniform
        : 1.0;
    final scaledW = asset.isParametric ? asset.widthMm : asset.widthMm * scale;
    final scaledD = asset.isParametric ? asset.depthMm : asset.depthMm * scale;
    if (!scaledW.isFinite ||
        !scaledD.isFinite ||
        scaledW <= 0 ||
        scaledD <= 0) {
      continue;
    }
    final defaultH = asset.isFloorSurface ? 10.0 : 800.0;
    final rawH = asset.heightMm ?? defaultH;
    final scaledH = (asset.isParametric ? rawH : rawH * scale).clamp(
      0.0,
      1000000.0,
    );
    final bottomMm = asset.elevationMm;
    final topMm = bottomMm + scaledH;
    final band = classifyAssetElevationBand(asset);
    final category = classifyAssetCategory(
      asset,
      scaledWidthMm: scaledW,
      scaledDepthMm: scaledD,
      heightMm: scaledH,
      bottomMm: bottomMm,
    );
    final (style, drawP, labelP) = resolveAssetPresentation(
      preset: config.preset,
      customRange: config.customRange,
      band: band,
      category: category,
      bottomMm: bottomMm,
      topMm: topMm,
    );
    if (!style.isVisible) continue;
    final aabb = _aabbOfCorners(
      asset.corners,
      asset.position,
      scaledW,
      scaledD,
    );
    out.add(
      ClassifiedPlanAsset(
        asset: asset,
        scaledWidthMm: scaledW,
        scaledDepthMm: scaledD,
        bottomMm: bottomMm,
        topMm: topMm,
        aabbMm: aabb,
        elevationBand: band,
        category: category,
        style: style,
        drawPriority: drawP,
        labelPriority: labelP,
        suppressLabel: style == PlanItemVisualStyle.dimmedReference,
      ),
    );
  }

  // Suppress redundant competing countertop and buried base-cabinet labels.
  for (var i = 0; i < out.length; i++) {
    final item = out[i];
    if (item.suppressLabel) continue;
    if (item.category == PlanItemCategory.countertop) {
      final overlapsBaseCabinet = [
        for (var j = 0; j < out.length; j++)
          if (j != i &&
              out[j].category == PlanItemCategory.cabinetry &&
              out[j].elevationBand == ElevationBand.floor &&
              rectOverlapRatio(item.aabbMm, out[j].aabbMm) >=
                  countertopOverlapRatio)
            j,
      ].isNotEmpty;
      if (overlapsBaseCabinet) {
        out[i] = item.withSuppressedLabel();
      }
    } else if (item.category == PlanItemCategory.cabinetry &&
        item.elevationBand == ElevationBand.floor) {
      final buriedUnderAppliance = [
        for (var j = 0; j < out.length; j++)
          if (j != i &&
              out[j].category == PlanItemCategory.majorAppliance &&
              out[j].elevationBand == ElevationBand.floor &&
              rectOverlapRatio(item.aabbMm, out[j].aabbMm) >=
                  applianceCabinetOverlapRatio)
            j,
      ].isNotEmpty;
      if (buriedUnderAppliance) {
        out[i] = item.withSuppressedLabel();
      }
    }
  }

  // Deterministic draw order: priority ascending, elevation ascending, larger
  // footprint first, entity id ascending.
  out.sort((a, b) {
    final p = a.drawPriority.compareTo(b.drawPriority);
    if (p != 0) return p;
    final e = _quantizeMm(a.bottomMm).compareTo(_quantizeMm(b.bottomMm));
    if (e != 0) return e;
    final area = _quantizeMm(b.footprintAreaMm2)
        .compareTo(_quantizeMm(a.footprintAreaMm2));
    if (area != 0) return area;
    return a.asset.id.compareTo(b.asset.id);
  });
  return out;
}

/// Classifies an architectural construction graphic (staircase or body) for
/// view-preset styling without modifying the core FFI schema.
({PlanItemVisualStyle style, bool isOverhead}) classifyConstructionVisual(
  PlanConstruction item,
  PlanViewConfig config,
) {
  if (item.kind != 'body') {
    return (
      style: config.preset == PlanViewPreset.overhead
          ? PlanItemVisualStyle.dimmedReference
          : PlanItemVisualStyle.solid,
      isOverhead: false,
    );
  }
  final nameLower = item.name.toLowerCase();
  final isCeilingBulkhead = _containsAnyKeyword(nameLower, const [
    'bulkhead',
    'soffit',
    'ceiling beam',
    'beam',
    'drop ceiling',
  ]);
  final bottomMm = isCeilingBulkhead ? ceilingElevationMm : 0.0;
  final topMm = isCeilingBulkhead ? 2500.0 : 200.0;
  if (config.preset == PlanViewPreset.custom) {
    if (!config.customRange.containsSpan(bottomMm, topMm)) {
      return (style: PlanItemVisualStyle.hidden, isOverhead: isCeilingBulkhead);
    }
    if (isCeilingBulkhead) {
      return (
        style: config.customRange.minMm >= overheadElevationMm
            ? PlanItemVisualStyle.emphasizedCeiling
            : PlanItemVisualStyle.dashedOverhead,
        isOverhead: true,
      );
    }
    return (style: PlanItemVisualStyle.solid, isOverhead: false);
  }
  if (config.preset == PlanViewPreset.overhead) {
    return isCeilingBulkhead
        ? (style: PlanItemVisualStyle.emphasizedCeiling, isOverhead: true)
        : (style: PlanItemVisualStyle.dimmedReference, isOverhead: false);
  }
  return isCeilingBulkhead
      ? (style: PlanItemVisualStyle.dashedOverhead, isOverhead: true)
      : (style: PlanItemVisualStyle.solid, isOverhead: false);
}

/// Returns `true` when `item` meets plan-space and screen-space minimum area
/// requirements for `PlanLabelMode.auto`.
bool passesAutoLabelThreshold(
  ClassifiedPlanAsset item,
  double zoomPxPerMm, {
  bool isSelected = false,
}) {
  if (isSelected && item.style.isVisible) return true;
  if (item.suppressLabel || item.labelPriority >= 255) return false;
  final role = item.asset.role;
  if (role == 'switch' || role == 'receptacle' || role == 'thermostat') {
    return false;
  }
  final areaMm2 = item.footprintAreaMm2;
  final maxSideMm = math.max(item.scaledWidthMm, item.scaledDepthMm);
  final screenAreaPx2 = areaMm2 * zoomPxPerMm * zoomPxPerMm;
  final screenMaxPx = maxSideMm * zoomPxPerMm;
  if (item.category == PlanItemCategory.minorProp ||
      item.category == PlanItemCategory.smallAppliance) {
    return areaMm2 >= minMinorLabelAreaMm2 &&
        maxSideMm >= 250.0 &&
        screenAreaPx2 >= minMinorLabelAreaPx2 &&
        screenMaxPx >= 24.0;
  }
  return areaMm2 >= minMainLabelAreaMm2 &&
      maxSideMm >= 180.0 &&
      screenAreaPx2 >= minMainLabelAreaPx2 &&
      screenMaxPx >= 18.0;
}

/// Deterministic label placement order for visible assets (selected first,
/// then label priority, then larger footprint, then entity id).
List<ClassifiedPlanAsset> sortForLabelPlacement(
  List<ClassifiedPlanAsset> prepared, {
  String? selectedId,
  Set<String> selectedIds = const {},
}) {
  final ordered = List<ClassifiedPlanAsset>.of(prepared);
  int effectivePriority(ClassifiedPlanAsset a) =>
      (a.asset.id == selectedId || selectedIds.contains(a.asset.id))
      ? 0
      : a.labelPriority;
  ordered.sort((a, b) {
    final p = effectivePriority(a).compareTo(effectivePriority(b));
    if (p != 0) return p;
    final area = _quantizeMm(b.footprintAreaMm2)
        .compareTo(_quantizeMm(a.footprintAreaMm2));
    if (area != 0) return area;
    return a.asset.id.compareTo(b.asset.id);
  });
  return ordered;
}

/// One placed label and its screen-space bounding box.
@immutable
class PlacedPlanLabel {
  const PlacedPlanLabel({
    required this.kind,
    this.entityId,
    required this.text,
    required this.rect,
  });

  final String kind;
  final String? entityId;
  final String text;
  final Rect rect;

  Offset get center => rect.center;
}

/// Deterministic collision-free label placer using strict `Rect` overlap checks.
class LabelCollisionPlacer {
  LabelCollisionPlacer({this.bounds, this.padding = 3.0});

  final Rect? bounds;
  final double padding;
  final List<PlacedPlanLabel> _placed = [];

  List<PlacedPlanLabel> get placed => List.unmodifiable(_placed);

  /// Reserves a high-priority label (room label or stair direction) first so
  /// subsequent item labels never collide with it.
  void reserve(PlacedPlanLabel label) {
    if (label.rect.isFinite) {
      _placed.add(label);
    }
  }

  /// Strict open-interior overlap check with `padding` clearance.
  bool collides(Rect rect) {
    final padded = rect.inflate(padding);
    for (final existing in _placed) {
      if (_strictIntersects(padded, existing.rect)) {
        return true;
      }
    }
    return false;
  }

  /// Tries candidate centers in order and accepts the first non-colliding box
  /// inside `bounds`. When `force` is `true` (`PlanLabelMode.all`), places at
  /// the first finite candidate without collision rejection.
  PlacedPlanLabel? tryPlace({
    required String kind,
    String? entityId,
    required String text,
    required Size labelSize,
    required List<Offset> candidates,
    bool force = false,
  }) {
    if (!labelSize.width.isFinite ||
        !labelSize.height.isFinite ||
        labelSize.width <= 0 ||
        labelSize.height <= 0) {
      return null;
    }
    for (final center in candidates) {
      if (!center.dx.isFinite || !center.dy.isFinite) continue;
      final rect = Rect.fromCenter(
        center: center,
        width: labelSize.width,
        height: labelSize.height,
      );
      if (!rect.isFinite) continue;
      if (!force) {
        final b = bounds;
        if (b != null && !_containedIn(rect, b)) {
          continue;
        }
        if (collides(rect)) {
          continue;
        }
      }
      final entry = PlacedPlanLabel(
        kind: kind,
        entityId: entityId,
        text: text,
        rect: rect,
      );
      _placed.add(entry);
      return entry;
    }
    return null;
  }

  /// Deterministic candidate centers around and inside a screen-space footprint
  /// bounding box (+Y down).
  static List<Offset> candidateCentersForRect(
    Rect footprintRect,
    Size labelSize, {
    double gap = 6.0,
    bool preferBelowFirst = false,
  }) {
    final cx = footprintRect.center.dx;
    final cy = footprintRect.center.dy;
    final hw = labelSize.width * 0.5;
    final hh = labelSize.height * 0.5;
    final insetY = math.min(footprintRect.height * 0.25, hh * 0.9);
    final below = Offset(cx, footprintRect.bottom + gap + hh);
    final above = Offset(cx, footprintRect.top - gap - hh);
    final right = Offset(footprintRect.right + gap + hw, cy);
    final left = Offset(footprintRect.left - gap - hw, cy);
    final upperInside = Offset(cx, cy - insetY);
    final lowerInside = Offset(cx, cy + insetY);
    final upperRight = Offset(
      footprintRect.right + gap + hw,
      footprintRect.top + hh,
    );
    final lowerLeft = Offset(
      footprintRect.left - gap - hw,
      footprintRect.bottom - hh,
    );
    if (preferBelowFirst) {
      return [
        Offset(cx, footprintRect.bottom + 10.0),
        Offset(cx, cy),
        above,
        right,
        left,
        upperInside,
        lowerInside,
        upperRight,
        lowerLeft,
      ];
    }
    return [
      Offset(cx, cy),
      above,
      below,
      right,
      left,
      upperInside,
      lowerInside,
      upperRight,
      lowerLeft,
    ];
  }

  /// Returns `true` if any two placed labels strictly overlap.
  static bool hasAnyOverlap(List<PlacedPlanLabel> labels) {
    for (var i = 0; i < labels.length; i++) {
      for (var j = i + 1; j < labels.length; j++) {
        if (_strictIntersects(labels[i].rect, labels[j].rect)) {
          return true;
        }
      }
    }
    return false;
  }

  static bool _strictIntersects(Rect a, Rect b) =>
      a.left < b.right &&
      a.right > b.left &&
      a.top < b.bottom &&
      a.bottom > b.top;

  static bool _containedIn(Rect inner, Rect outer) =>
      inner.left >= outer.left &&
      inner.right <= outer.right &&
      inner.top >= outer.top &&
      inner.bottom <= outer.bottom;
}

/// Compact view-local header row that mounts inline beside the `2D Layers`
/// title with virtually zero extra vertical height, expanding
/// [PlanViewPresetControls] on demand so sidebar lists and previews never get
/// pushed below the fold.
class PlanViewPresetSection extends StatefulWidget {
  const PlanViewPresetSection({
    super.key,
    required this.header,
    required this.config,
    required this.onChanged,
    this.initiallyExpanded = false,
  });

  final Widget header;
  final PlanViewConfig config;
  final ValueChanged<PlanViewConfig> onChanged;
  final bool initiallyExpanded;

  @override
  State<PlanViewPresetSection> createState() => _PlanViewPresetSectionState();
}

class _PlanViewPresetSectionState extends State<PlanViewPresetSection> {
  late bool _expanded = widget.initiallyExpanded;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final presetLabel = widget.config.preset.label;
    final labelSuffix = widget.config.labelMode == PlanLabelMode.auto
        ? ''
        : ' · ${widget.config.labelMode.label}';
    final summary = '$presetLabel$labelSuffix';
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Expanded(child: widget.header),
            const SizedBox(width: 6),
            Tooltip(
              message:
                  '2D view preset: $presetLabel (labels: ${widget.config.labelMode.label})',
              child: InkWell(
                key: const ValueKey('view-preset-toggle'),
                borderRadius: BorderRadius.circular(12),
                onTap: () => setState(() => _expanded = !_expanded),
                child: Container(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 8,
                    vertical: 2,
                  ),
                  decoration: BoxDecoration(
                    color: theme.colorScheme.surfaceContainerHighest.withValues(
                      alpha: 0.65,
                    ),
                    borderRadius: BorderRadius.circular(12),
                    border: Border.all(
                      color: theme.colorScheme.outlineVariant,
                      width: 0.8,
                    ),
                  ),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(
                        summary,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.labelSmall,
                      ),
                      const SizedBox(width: 2),
                      Icon(
                        _expanded ? Icons.expand_less : Icons.expand_more,
                        size: 14,
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ],
        ),
        if (_expanded) ...[
          const SizedBox(height: 8),
          PlanViewPresetControls(
            config: widget.config,
            onChanged: widget.onChanged,
          ),
        ],
      ],
    );
  }
}

/// Compact view-local controls for switching 2D view presets, label modes, and
/// custom elevation cut-plane bands inside the Layers panel.
class PlanViewPresetControls extends StatelessWidget {
  const PlanViewPresetControls({
    super.key,
    required this.config,
    required this.onChanged,
  });

  final PlanViewConfig config;
  final ValueChanged<PlanViewConfig> onChanged;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final range = config.customRange;
    final sliderEnd = (range.maxMm ?? 3000.0).clamp(0.0, 3000.0);
    final sliderStart = range.minMm.clamp(0.0, sliderEnd);

    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text('2D View Preset', style: theme.textTheme.titleSmall),
        const SizedBox(height: 6),
        Wrap(
          spacing: 6,
          runSpacing: 6,
          children: [
            for (final preset in PlanViewPreset.values)
              ChoiceChip(
                key: ValueKey('view-preset-${preset.id}'),
                label: Text(preset.label),
                selected: config.preset == preset,
                onSelected: (_) => onChanged(config.copyWith(preset: preset)),
              ),
          ],
        ),
        if (config.preset == PlanViewPreset.custom) ...[
          const SizedBox(height: 8),
          Text(
            'Cut-Plane Elevation (${range.formattedLabel})',
            style: theme.textTheme.bodySmall,
          ),
          const SizedBox(height: 4),
          Wrap(
            spacing: 6,
            runSpacing: 4,
            children: [
              for (final (key, label, band) in const [
                ('floor', '0–1200 mm', ElevationRange.floorBand),
                ('elevated', '1200–2100 mm', ElevationRange.elevatedBand),
                ('ceiling', '2100+ mm', ElevationRange.ceilingBand),
              ])
                ChoiceChip(
                  key: ValueKey('elevation-band-$key'),
                  label: Text(label),
                  selected: config.customRange == band,
                  onSelected: (_) => onChanged(
                    config.copyWith(
                      preset: PlanViewPreset.custom,
                      customRange: band,
                    ),
                  ),
                ),
            ],
          ),
          RangeSlider(
            key: const ValueKey('custom-elevation-slider'),
            min: 0,
            max: 3000,
            divisions: 30,
            values: RangeValues(sliderStart, sliderEnd),
            labels: RangeLabels(
              '${sliderStart.round()} mm',
              range.maxMm == null ? '3000+ mm' : '${sliderEnd.round()} mm',
            ),
            onChanged: (values) {
              final nextMax = values.end >= 3000.0 ? null : values.end;
              onChanged(
                config.copyWith(
                  preset: PlanViewPreset.custom,
                  customRange: ElevationRange(
                    minMm: values.start,
                    maxMm: nextMax,
                  ),
                ),
              );
            },
          ),
        ],
        const SizedBox(height: 8),
        Text('2D Labels', style: theme.textTheme.titleSmall),
        const SizedBox(height: 6),
        Wrap(
          spacing: 6,
          runSpacing: 6,
          children: [
            for (final mode in PlanLabelMode.values)
              ChoiceChip(
                key: ValueKey('label-mode-${mode.id}'),
                label: Text(mode.label),
                selected: config.labelMode == mode,
                onSelected: (_) => onChanged(config.copyWith(labelMode: mode)),
              ),
          ],
        ),
        const SizedBox(height: 10),
      ],
    );
  }
}
