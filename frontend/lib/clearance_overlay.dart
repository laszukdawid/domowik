// 2D spatial clearance overlay models, label formatting, and canvas painter.
//
// Consumes Rust-derived clearance witnesses from `domowik_plan_clearance`
// (ABI 28) without duplicating geometry in Dart. Respects the bundled font
// policy (vector checkmark + ASCII / Roboto Latin-1 glyphs only).

import 'dart:math' as math;

import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/material.dart';

import 'editor_fonts.dart';

/// Measurement provenance returned by the Rust core.
enum MeasurementProvenance {
  manual,
  calibratedScan,
  uncalibratedScan,
  catalogApprox,
  unknown;

  static MeasurementProvenance fromWire(String? raw) {
    switch (raw) {
      case 'manual':
        return MeasurementProvenance.manual;
      case 'calibrated-scan':
        return MeasurementProvenance.calibratedScan;
      case 'uncalibrated-scan':
        return MeasurementProvenance.uncalibratedScan;
      case 'catalog-approx':
        return MeasurementProvenance.catalogApprox;
      default:
        // Conservative default: absent or unrecognized provenance is never
        // promoted to verified `manual`.
        return MeasurementProvenance.unknown;
    }
  }

  String toWire() {
    switch (this) {
      case MeasurementProvenance.manual:
        return 'manual';
      case MeasurementProvenance.calibratedScan:
        return 'calibrated-scan';
      case MeasurementProvenance.uncalibratedScan:
        return 'uncalibrated-scan';
      case MeasurementProvenance.catalogApprox:
        return 'catalog-approx';
      case MeasurementProvenance.unknown:
        return 'unknown';
    }
  }

  /// Whether clearance dimensions are verified (safe to show an emerald Clear
  /// badge with a checkmark). Uncalibrated scans, approximate catalog bounds,
  /// and unknown provenance must never show a verified green Clear state.
  bool get isVerified =>
      this == MeasurementProvenance.manual ||
      this == MeasurementProvenance.calibratedScan;
}

/// Clearance classification for a witness or overall asset report.
enum ClearanceStatus {
  pass,
  tight,
  blocked;

  static ClearanceStatus fromWire(String? raw) {
    switch (raw) {
      case 'blocked':
        return ClearanceStatus.blocked;
      case 'tight':
        return ClearanceStatus.tight;
      case 'pass':
        return ClearanceStatus.pass;
      default:
        throw FormatException('Unsupported clearance status: $raw');
    }
  }
}

/// Kind of obstacle referenced by a clearance witness.
enum ClearanceObstacleKind {
  wallFace,
  asset,
  doorSwing;

  static ClearanceObstacleKind fromWire(String? raw) {
    switch (raw) {
      case 'door-swing':
        return ClearanceObstacleKind.doorSwing;
      case 'asset':
        return ClearanceObstacleKind.asset;
      case 'wall-face':
      default:
        return ClearanceObstacleKind.wallFace;
    }
  }
}

/// One Rust-computed clearance witness in plan millimetres.
@immutable
class ClearanceWitnessModel {
  const ClearanceWitnessModel({
    this.targetAssetId,
    required this.obstacleKind,
    this.obstacleId,
    this.obstacleLabel,
    required this.minDistanceMm,
    required this.targetPointMm,
    required this.obstaclePointMm,
    required this.thresholdMm,
    required this.status,
  });

  final String? targetAssetId;
  final ClearanceObstacleKind obstacleKind;
  final String? obstacleId;
  final String? obstacleLabel;
  final double minDistanceMm;
  final Offset targetPointMm;
  final Offset obstaclePointMm;
  final double thresholdMm;
  final ClearanceStatus status;

  static ClearanceWitnessModel fromJson(Map<String, Object?> j) {
    Offset pt(Object? v) {
      final list = (v as List<Object?>).cast<num>();
      return Offset(list[0].toDouble(), list[1].toDouble());
    }

    return ClearanceWitnessModel(
      targetAssetId: j['targetAssetId'] as String?,
      obstacleKind: ClearanceObstacleKind.fromWire(
        j['obstacleKind'] as String?,
      ),
      obstacleId: j['obstacleId'] as String?,
      obstacleLabel: j['obstacleLabel'] as String?,
      minDistanceMm: (j['minDistanceMm'] as num).toDouble(),
      targetPointMm: pt(j['targetPointMm']),
      obstaclePointMm: pt(j['obstaclePointMm']),
      thresholdMm: (j['thresholdMm'] as num).toDouble(),
      status: ClearanceStatus.fromWire(j['status'] as String?),
    );
  }

  @override
  bool operator ==(Object other) =>
      other is ClearanceWitnessModel &&
      other.targetAssetId == targetAssetId &&
      other.obstacleKind == obstacleKind &&
      other.obstacleId == obstacleId &&
      other.obstacleLabel == obstacleLabel &&
      other.minDistanceMm == minDistanceMm &&
      other.targetPointMm == targetPointMm &&
      other.obstaclePointMm == obstaclePointMm &&
      other.thresholdMm == thresholdMm &&
      other.status == status;

  @override
  int get hashCode => Object.hash(
    targetAssetId,
    obstacleKind,
    obstacleId,
    obstacleLabel,
    minDistanceMm,
    targetPointMm,
    obstaclePointMm,
    thresholdMm,
    status,
  );
}

/// Decoded response from `domowik_plan_clearance`.
@immutable
class AssetClearanceResult {
  const AssetClearanceResult({
    required this.levelId,
    this.assetId,
    this.assetLabel,
    required this.provenance,
    required this.thresholdMm,
    required this.status,
    this.nearestWitness,
    required this.witnesses,
    this.truncated = false,
  });

  final String levelId;
  final String? assetId;
  final String? assetLabel;
  final MeasurementProvenance provenance;
  final double thresholdMm;
  final ClearanceStatus status;
  final ClearanceWitnessModel? nearestWitness;
  final List<ClearanceWitnessModel> witnesses;
  final bool truncated;

  /// Witnesses rendered on the 2D canvas: all tight/blocked witnesses when any
  /// exist, otherwise the single nearest passing walkway witness.
  List<ClearanceWitnessModel> get activeWitnesses {
    if (witnesses.isNotEmpty) return witnesses;
    if (nearestWitness != null) return [nearestWitness!];
    return const [];
  }

  static AssetClearanceResult fromJson(Map<String, Object?> j) {
    final nearestRaw = j['nearestWitness'];
    final listRaw = (j['witnesses'] as List<Object?>?) ?? const [];
    return AssetClearanceResult(
      levelId: (j['levelId'] as String?) ?? '',
      assetId: j['assetId'] as String?,
      assetLabel: j['assetLabel'] as String?,
      provenance: MeasurementProvenance.fromWire(j['provenance'] as String?),
      thresholdMm: (j['thresholdMm'] as num?)?.toDouble() ?? 800.0,
      status: ClearanceStatus.fromWire(j['status'] as String?),
      nearestWitness: nearestRaw is Map<String, Object?>
          ? ClearanceWitnessModel.fromJson(nearestRaw)
          : null,
      witnesses: listRaw
          .whereType<Map<String, Object?>>()
          .map(ClearanceWitnessModel.fromJson)
          .toList(),
      truncated: j['truncated'] == true,
    );
  }

  @override
  bool operator ==(Object other) =>
      other is AssetClearanceResult &&
      other.levelId == levelId &&
      other.assetId == assetId &&
      other.assetLabel == assetLabel &&
      other.provenance == provenance &&
      other.thresholdMm == thresholdMm &&
      other.status == status &&
      other.nearestWitness == nearestWitness &&
      other.truncated == truncated &&
      listEquals(other.witnesses, witnesses);

  @override
  int get hashCode => Object.hash(
    levelId,
    assetId,
    assetLabel,
    provenance,
    thresholdMm,
    status,
    nearestWitness,
    truncated,
    Object.hashAll(witnesses),
  );
}

/// Visual styling for one clearance witness pill and segment.
@immutable
class ClearanceBadgeStyle {
  const ClearanceBadgeStyle({
    required this.lineColor,
    required this.pillBackground,
    required this.pillBorder,
    required this.textColor,
    required this.showClearCheckmark,
  });

  final Color lineColor;
  final Color pillBackground;
  final Color pillBorder;
  final Color textColor;

  /// True ONLY when status is `pass` AND provenance is verified (`manual` or
  /// `calibrated-scan`).
  final bool showClearCheckmark;
}

/// Formats the crisp pill label for [witness] under [provenance].
///
/// Uses ASCII and Roboto-covered middle dot (`·`, U+00B7) only.
/// When [truncated] is true, results are partial and never formatted as an
/// authoritative verified Clear badge.
String formatClearanceLabel(
  ClearanceWitnessModel witness,
  MeasurementProvenance provenance, {
  bool truncated = false,
}) {
  if (witness.status == ClearanceStatus.blocked) {
    final base = witness.obstacleKind == ClearanceObstacleKind.doorSwing
        ? 'Door swing blocked'
        : 'Overlap';
    return truncated ? '$base (partial)' : base;
  }
  final cm = math.max(0, (witness.minDistanceMm / 10.0).round());
  if (witness.status == ClearanceStatus.tight) {
    if (truncated) return '~$cm cm · Tight (partial)';
    return provenance.isVerified ? '$cm cm · Tight' : '~$cm cm · Tight (est.)';
  }
  // ClearanceStatus.pass
  if (truncated) return '~$cm cm (partial)';
  return provenance.isVerified ? '$cm cm · Clear' : '~$cm cm (est.)';
}

/// Resolves palette and checkmark eligibility for [witness] under [provenance].
///
/// When [truncated] is true, passing results use the neutral/amber unverified
/// palette without a green Clear checkmark.
ClearanceBadgeStyle resolveClearanceBadgeStyle(
  ClearanceWitnessModel witness,
  MeasurementProvenance provenance, {
  bool truncated = false,
}) {
  switch (witness.status) {
    case ClearanceStatus.blocked:
      return const ClearanceBadgeStyle(
        lineColor: Color(0xFFC82838),
        pillBackground: Color(0xFFFDECEF),
        pillBorder: Color(0xFFC82838),
        textColor: Color(0xFF9E1B28),
        showClearCheckmark: false,
      );
    case ClearanceStatus.tight:
      return const ClearanceBadgeStyle(
        lineColor: Color(0xFFD97706),
        pillBackground: Color(0xFFFEF7E6),
        pillBorder: Color(0xFFD97706),
        textColor: Color(0xFF92400E),
        showClearCheckmark: false,
      );
    case ClearanceStatus.pass:
      if (provenance.isVerified && !truncated) {
        return const ClearanceBadgeStyle(
          lineColor: Color(0xFF0D9468),
          pillBackground: Color(0xFFECFDF5),
          pillBorder: Color(0xFF0D9468),
          textColor: Color(0xFF065F46),
          showClearCheckmark: true,
        );
      }
      // Uncalibrated scan, approximate catalog dimensions, or truncated
      // partial evaluation: neutral/amber, never a verified emerald Clear checkmark.
      return const ClearanceBadgeStyle(
        lineColor: Color(0xFFB45309),
        pillBackground: Color(0xFFFAF6EE),
        pillBorder: Color(0xFFC28E3A),
        textColor: Color(0xFF78350F),
        showClearCheckmark: false,
      );
  }
}

/// Paints Rust-computed clearance witness segments, end ticks, and status pills
/// onto the 2D plan canvas.
void paintClearanceOverlay(
  Canvas canvas,
  Size size,
  AssetClearanceResult result,
  Offset Function(Offset planMm) toScreen,
) {
  final witnesses = result.activeWitnesses;
  if (witnesses.isEmpty) return;

  for (final witness in witnesses) {
    final a = toScreen(witness.targetPointMm);
    final b = toScreen(witness.obstaclePointMm);
    final style = resolveClearanceBadgeStyle(
      witness,
      result.provenance,
      truncated: result.truncated,
    );
    final label = formatClearanceLabel(
      witness,
      result.provenance,
      truncated: result.truncated,
    );

    final linePaint = Paint()
      ..color = style.lineColor
      ..strokeWidth = 2.0
      ..strokeCap = StrokeCap.round
      ..style = PaintingStyle.stroke;

    final delta = b - a;
    final len = delta.distance;
    if (len >= 4.0) {
      canvas.drawLine(a, b, linePaint);
      // Perpendicular end ticks (10 px total length).
      final nx = -delta.dy / len * 5.0;
      final ny = delta.dx / len * 5.0;
      final tick = Offset(nx, ny);
      canvas.drawLine(a - tick, a + tick, linePaint);
      canvas.drawLine(b - tick, b + tick, linePaint);
    } else {
      // Zero-length overlap witness: draw a crisp target marker ring.
      canvas.drawCircle(
        a,
        6.0,
        Paint()
          ..color = style.pillBackground
          ..style = PaintingStyle.fill,
      );
      canvas.drawCircle(a, 6.0, linePaint);
    }

    final anchor = len >= 4.0
        ? Offset((a.dx + b.dx) * 0.5, (a.dy + b.dy) * 0.5)
        : a + const Offset(0, -20);
    _paintPill(canvas, size, anchor, label, style);
  }
}

void _paintPill(
  Canvas canvas,
  Size size,
  Offset center,
  String label,
  ClearanceBadgeStyle style,
) {
  final painter = TextPainter(
    text: TextSpan(
      text: label,
      style: TextStyle(
        fontFamily: editorFontFamily,
        fontFamilyFallback: editorFontFallback,
        fontSize: 11.5,
        fontWeight: FontWeight.w600,
        color: style.textColor,
      ),
    ),
    textDirection: TextDirection.ltr,
    maxLines: 1,
  )..layout();

  const hPad = 8.0;
  const vPad = 4.0;
  final checkWidth = style.showClearCheckmark ? 13.0 : 0.0;
  final pillW = painter.width + checkWidth + hPad * 2;
  final pillH = painter.height + vPad * 2;

  final clampedX = center.dx
      .clamp(
        pillW * 0.5 + 4.0,
        math.max(pillW * 0.5 + 4.0, size.width - pillW * 0.5 - 4.0),
      )
      .toDouble();
  final clampedY = center.dy
      .clamp(
        pillH * 0.5 + 4.0,
        math.max(pillH * 0.5 + 4.0, size.height - pillH * 0.5 - 4.0),
      )
      .toDouble();

  final rect = Rect.fromCenter(
    center: Offset(clampedX, clampedY),
    width: pillW,
    height: pillH,
  );
  final rrect = RRect.fromRectAndRadius(rect, const Radius.circular(10));

  canvas.drawRRect(rrect, Paint()..color = style.pillBackground);
  canvas.drawRRect(
    rrect,
    Paint()
      ..color = style.pillBorder
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.25,
  );

  var textLeft = rect.left + hPad;
  if (style.showClearCheckmark) {
    // Vector checkmark drawn with Path (never a non-bundled Unicode glyph).
    final cx = rect.left + hPad + 4.5;
    final cy = rect.center.dy;
    final path = Path()
      ..moveTo(cx - 3.5, cy + 0.2)
      ..lineTo(cx - 1.0, cy + 2.8)
      ..lineTo(cx + 4.0, cy - 2.6);
    canvas.drawPath(
      path,
      Paint()
        ..color = style.textColor
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.6
        ..strokeCap = StrokeCap.round
        ..strokeJoin = StrokeJoin.round,
    );
    textLeft += checkWidth;
  }

  painter.paint(
    canvas,
    Offset(textLeft, rect.top + (pillH - painter.height) * 0.5),
  );
}
