import 'package:flutter/painting.dart';

import 'asset_library.dart';
import 'plan_viewport.dart';

/// A screen-space 2D edge resize handle for a selected parametric furniture item.
///
/// Display-only affordance; Rust owns all bounds, snapping, wall anchoring, and
/// dimension updates.
class FurnitureResizeHandle {
  const FurnitureResizeHandle(this.edge, this.position, this.direction);

  /// `'left'`, `'right'`, `'front'`, or `'back'`.
  final String edge;
  final Offset position;
  final Offset direction;
}

/// Live preview state during a 2D parametric edge-resize drag.
class FurnitureResizePreview {
  const FurnitureResizePreview({
    required this.instanceId,
    required this.edge,
    required this.cornersMm,
    required this.widthMm,
    required this.depthMm,
    required this.clamped,
    this.outlineNormalized,
  });

  final String instanceId;
  final String edge;
  final List<Offset> cornersMm;
  final double widthMm;
  final double depthMm;
  final bool clamped;

  /// Optional non-rectangular CCW perimeter polygon in normalized `[-0.5, 0.5]^2`
  /// local coordinates (for L-sectionals, L-return desks, and round furniture).
  final List<Offset>? outlineNormalized;
}

/// Places handles at edge midpoints of a parametric asset's Rust-supplied
/// footprint corners (`0=back-left`, `1=back-right`, `2=front-right`,
/// `3=front-left`). Wall-attached items omit `'back'` so their back stays flush
/// against the host wall while `'front'`, `'left'`, and `'right'` resize cleanly.
List<FurnitureResizeHandle> furnitureResizeHandles(
  AssetFootprint asset,
  PlanViewport view, {
  List<Offset>? overrideCornersMm,
}) {
  if (!asset.isParametric) return const [];
  if (asset.role == 'switch' || asset.role == 'receptacle') return const [];
  if (asset.rotationXDeg.abs() > 1e-3 || asset.rotationYDeg.abs() > 1e-3) {
    return const [];
  }
  final corners = overrideCornersMm ?? asset.corners;
  if (corners.length != 4) return const [];
  final isWallAttached = asset.attachment?['kind'] == 'wall';
  final center = view.toScreen((corners[0] + corners[2]) / 2);
  final edges = <(String, int, int)>[
    ('left', 0, 3),
    ('right', 1, 2),
    ('front', 2, 3),
    if (!isWallAttached) ('back', 0, 1),
  ];
  final handles = <FurnitureResizeHandle>[];
  for (final edge in edges) {
    final position = view.toScreen((corners[edge.$2] + corners[edge.$3]) / 2);
    handles.add(FurnitureResizeHandle(edge.$1, position, position - center));
  }
  return handles;
}
