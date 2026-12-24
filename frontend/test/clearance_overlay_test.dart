import 'dart:ui' as ui;

import 'package:domowik_editor/clearance_overlay.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

ClearanceWitnessModel _witness({
  required ClearanceStatus status,
  required double minDistanceMm,
  ClearanceObstacleKind obstacleKind = ClearanceObstacleKind.wallFace,
}) => ClearanceWitnessModel(
  targetAssetId: '00000000-0000-7000-8000-000000000001',
  obstacleKind: obstacleKind,
  obstacleLabel: obstacleKind == ClearanceObstacleKind.doorSwing
      ? 'Door swing'
      : 'Wall',
  minDistanceMm: minDistanceMm,
  targetPointMm: const Offset(1000, 1000),
  obstaclePointMm: const Offset(1000, 80),
  thresholdMm: 800,
  status: status,
);

void main() {
  group('clearance label and provenance formatting', () {
    test('verified manual and calibrated scans show emerald Clear label and checkmark', () {
      final w = _witness(status: ClearanceStatus.pass, minDistanceMm: 920);
      for (final prov in [
        MeasurementProvenance.manual,
        MeasurementProvenance.calibratedScan,
      ]) {
        expect(formatClearanceLabel(w, prov), '92 cm · Clear');
        final style = resolveClearanceBadgeStyle(w, prov);
        expect(style.showClearCheckmark, isTrue);
        expect(style.lineColor, const Color(0xFF0D9468));
      }
    });

    test('uncalibrated scan pass shows ~92 cm (est.) and NEVER a green Clear checkmark', () {
      final w = _witness(status: ClearanceStatus.pass, minDistanceMm: 920);
      expect(
        formatClearanceLabel(w, MeasurementProvenance.uncalibratedScan),
        '~92 cm (est.)',
      );
      final style = resolveClearanceBadgeStyle(
        w,
        MeasurementProvenance.uncalibratedScan,
      );
      expect(style.showClearCheckmark, isFalse);
      expect(style.lineColor, isNot(const Color(0xFF0D9468)));
    });

    test('tight clearance formats both verified and uncalibrated variants', () {
      final w = _witness(status: ClearanceStatus.tight, minDistanceMm: 610);
      expect(
        formatClearanceLabel(w, MeasurementProvenance.manual),
        '61 cm · Tight',
      );
      expect(
        formatClearanceLabel(w, MeasurementProvenance.uncalibratedScan),
        '~61 cm · Tight (est.)',
      );
      expect(
        resolveClearanceBadgeStyle(
          w,
          MeasurementProvenance.manual,
        ).showClearCheckmark,
        isFalse,
      );
    });

    test('blocked door swing and overlap show crimson labels', () {
      final door = _witness(
        status: ClearanceStatus.blocked,
        minDistanceMm: -180,
        obstacleKind: ClearanceObstacleKind.doorSwing,
      );
      expect(
        formatClearanceLabel(door, MeasurementProvenance.manual),
        'Door swing blocked',
      );
      expect(
        resolveClearanceBadgeStyle(
          door,
          MeasurementProvenance.manual,
        ).lineColor,
        const Color(0xFFC82838),
      );

      final overlap = _witness(
        status: ClearanceStatus.blocked,
        minDistanceMm: -120,
        obstacleKind: ClearanceObstacleKind.asset,
      );
      expect(
        formatClearanceLabel(overlap, MeasurementProvenance.manual),
        'Overlap',
      );
    });

    test('AssetClearanceResult.fromJson decodes Rust bridge payload', () {
      final parsed = AssetClearanceResult.fromJson({
        'levelId': 'lvl-1',
        'assetId': 'asset-1',
        'assetLabel': 'Sofa',
        'provenance': 'uncalibrated-scan',
        'thresholdMm': 800.0,
        'status': 'pass',
        'nearestWitness': {
          'targetAssetId': 'asset-1',
          'obstacleKind': 'wall-face',
          'obstacleLabel': 'Wall',
          'minDistanceMm': 920.0,
          'targetPointMm': [2000.0, 1020.0],
          'obstaclePointMm': [2000.0, 100.0],
          'thresholdMm': 800.0,
          'status': 'pass',
        },
        'witnesses': [
          {
            'targetAssetId': 'asset-1',
            'obstacleKind': 'wall-face',
            'obstacleLabel': 'Wall',
            'minDistanceMm': 920.0,
            'targetPointMm': [2000.0, 1020.0],
            'obstaclePointMm': [2000.0, 100.0],
            'thresholdMm': 800.0,
            'status': 'pass',
          },
        ],
      });
      expect(parsed.provenance, MeasurementProvenance.uncalibratedScan);
      expect(parsed.status, ClearanceStatus.pass);
      expect(parsed.truncated, isFalse);
      expect(parsed.activeWitnesses, hasLength(1));
      expect(
        formatClearanceLabel(parsed.activeWitnesses.first, parsed.provenance),
        '~92 cm (est.)',
      );
    });

    test('unknown or absent provenance defaults conservatively to unverified unknown, NEVER manual', () {
      for (final raw in [null, '', 'lidar', 'future-sensor']) {
        final prov = MeasurementProvenance.fromWire(raw);
        expect(prov, MeasurementProvenance.unknown);
        expect(prov.isVerified, isFalse);
        final w = _witness(status: ClearanceStatus.pass, minDistanceMm: 920);
        expect(formatClearanceLabel(w, prov), '~92 cm (est.)');
        expect(resolveClearanceBadgeStyle(w, prov).showClearCheckmark, isFalse);
      }
    });

    test('unknown or absent clearance status is rejected instead of defaulting to pass', () {
      for (final raw in [null, '', 'clear', 'ok', 'unknown']) {
        expect(
          () => ClearanceStatus.fromWire(raw),
          throwsA(isA<FormatException>()),
          reason: 'status $raw must be rejected',
        );
      }
      expect(
        () => AssetClearanceResult.fromJson({
          'levelId': 'lvl-1',
          'provenance': 'manual',
          'thresholdMm': 800.0,
          'status': 'bogus-status',
          'witnesses': const [],
        }),
        throwsA(isA<FormatException>()),
      );
    });

    test('truncated pass result NEVER shows a verified green Clear badge', () {
      final w = _witness(status: ClearanceStatus.pass, minDistanceMm: 920);
      expect(
        formatClearanceLabel(w, MeasurementProvenance.manual, truncated: true),
        '~92 cm (partial)',
      );
      final style = resolveClearanceBadgeStyle(
        w,
        MeasurementProvenance.manual,
        truncated: true,
      );
      expect(style.showClearCheckmark, isFalse);
      expect(style.lineColor, isNot(const Color(0xFF0D9468)));

      final tight = _witness(status: ClearanceStatus.tight, minDistanceMm: 610);
      expect(
        formatClearanceLabel(
          tight,
          MeasurementProvenance.manual,
          truncated: true,
        ),
        '~61 cm · Tight (partial)',
      );
    });
  });

  testWidgets('paintClearanceOverlay paints all statuses without throwing', (
    tester,
  ) async {
    for (final (status, prov, kind, dist) in [
      (
        ClearanceStatus.pass,
        MeasurementProvenance.manual,
        ClearanceObstacleKind.wallFace,
        920.0,
      ),
      (
        ClearanceStatus.pass,
        MeasurementProvenance.uncalibratedScan,
        ClearanceObstacleKind.wallFace,
        920.0,
      ),
      (
        ClearanceStatus.tight,
        MeasurementProvenance.calibratedScan,
        ClearanceObstacleKind.asset,
        610.0,
      ),
      (
        ClearanceStatus.blocked,
        MeasurementProvenance.manual,
        ClearanceObstacleKind.doorSwing,
        -150.0,
      ),
    ]) {
      final w = _witness(
        status: status,
        minDistanceMm: dist,
        obstacleKind: kind,
      );
      final result = AssetClearanceResult(
        levelId: 'lvl-1',
        assetId: w.targetAssetId,
        provenance: prov,
        thresholdMm: 800,
        status: status,
        nearestWitness: w,
        witnesses: [w],
      );
      final recorder = ui.PictureRecorder();
      final canvas = Canvas(recorder);
      paintClearanceOverlay(
        canvas,
        const Size(800, 600),
        result,
        (mm) => Offset(mm.dx * 0.1 + 100, 500 - mm.dy * 0.1),
      );
      final picture = recorder.endRecording();
      picture.dispose();
    }
  });
}
