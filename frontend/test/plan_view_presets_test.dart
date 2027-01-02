import 'dart:ui' as ui;

import 'package:domowik_editor/asset_library.dart';
import 'package:domowik_editor/plan_painter.dart';
import 'package:domowik_editor/plan_view_presets.dart';
import 'package:domowik_editor/plan_viewport.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

AssetFootprint _asset({
  required String id,
  required String name,
  required Offset pos,
  required double widthMm,
  required double depthMm,
  double heightMm = 800.0,
  double elevationMm = 0.0,
  String? role = 'furniture',
  String layer = 'furniture',
  Map<String, Object?>? attachment,
  bool isFloorSurface = false,
}) {
  final hw = widthMm * 0.5;
  final hd = depthMm * 0.5;
  return AssetFootprint.fromJson({
    'id': id,
    'levelId': 'level-1',
    'sourceKind': 'placeholder',
    'renderKey': id,
    'name': name,
    'positionMm': [pos.dx, pos.dy],
    'dimensionsMm': [widthMm, depthMm],
    'scaleUniform': 1.0,
    'heightMm': heightMm,
    'rotationDeg': 0.0,
    'pose3d': [elevationMm, 0.0, 0.0],
    'attachment': attachment,
    'role': role,
    'layer': layer,
    'isFloorSurface': isFloorSurface,
    'cornersMm': [
      [pos.dx - hw, pos.dy - hd],
      [pos.dx + hw, pos.dy - hd],
      [pos.dx + hw, pos.dy + hd],
      [pos.dx - hw, pos.dy + hd],
    ],
  });
}

List<AssetFootprint> _denseKitchenAssets() => [
  _asset(
    id: '01-rug',
    name: 'Kitchen Runner Rug',
    pos: const Offset(2000, 1400),
    widthMm: 2200,
    depthMm: 700,
    heightMm: 8,
    elevationMm: 0,
    role: 'rug',
    attachment: const {'kind': 'floorSurface', 'thicknessMm': 8.0},
    isFloorSurface: true,
  ),
  _asset(
    id: '02-fridge',
    name: 'Refrigerator',
    pos: const Offset(500, 2600),
    widthMm: 700,
    depthMm: 700,
    heightMm: 2050,
    elevationMm: 0,
  ),
  _asset(
    id: '03-base-1',
    name: 'Base Cabinet 1',
    pos: const Offset(1200, 2650),
    widthMm: 600,
    depthMm: 600,
    heightMm: 860,
    elevationMm: 0,
  ),
  _asset(
    id: '04-base-2',
    name: 'Base Cabinet 2',
    pos: const Offset(1800, 2650),
    widthMm: 600,
    depthMm: 600,
    heightMm: 860,
    elevationMm: 0,
  ),
  _asset(
    id: '05-base-3',
    name: 'Base Cabinet 3',
    pos: const Offset(2400, 2650),
    widthMm: 600,
    depthMm: 600,
    heightMm: 860,
    elevationMm: 0,
  ),
  _asset(
    id: '06-countertop',
    name: 'Quartz Countertop',
    pos: const Offset(1800, 2650),
    widthMm: 1800,
    depthMm: 620,
    heightMm: 40,
    elevationMm: 860,
  ),
  _asset(
    id: '07-sink',
    name: 'Kitchen Sink',
    pos: const Offset(1800, 2650),
    widthMm: 760,
    depthMm: 520,
    heightMm: 200,
    elevationMm: 700,
  ),
  _asset(
    id: '08-coffee-maker',
    name: 'Coffee Maker',
    pos: const Offset(1200, 2650),
    widthMm: 280,
    depthMm: 340,
    heightMm: 280,
    elevationMm: 900,
  ),
  _asset(
    id: '09-upper-1',
    name: 'Upper Wall Cabinet 1',
    pos: const Offset(1200, 2775),
    widthMm: 600,
    depthMm: 350,
    heightMm: 720,
    elevationMm: 1450,
    attachment: const {
      'kind': 'wall',
      'hostWallId': 'wall-n',
      'side': 'Left',
      'u': 0.3,
      'elevationMm': 1450.0,
      'insetMm': 0.0,
    },
  ),
  _asset(
    id: '10-upper-2',
    name: 'Upper Wall Cabinet 2',
    pos: const Offset(2400, 2775),
    widthMm: 600,
    depthMm: 350,
    heightMm: 720,
    elevationMm: 1450,
    attachment: const {
      'kind': 'wall',
      'hostWallId': 'wall-n',
      'side': 'Left',
      'u': 0.6,
      'elevationMm': 1450.0,
      'insetMm': 0.0,
    },
  ),
  _asset(
    id: '11-ceiling-lamp',
    name: 'Ceiling Pendant',
    pos: const Offset(2000, 1850),
    widthMm: 380,
    depthMm: 380,
    heightMm: 250,
    elevationMm: 2200,
    role: 'lampCeiling',
    layer: 'lighting',
    attachment: const {'kind': 'ceiling', 'dropMm': 150.0},
  ),
  _asset(
    id: '12-sofa',
    name: 'Lounge Sofa',
    pos: const Offset(3400, 800),
    widthMm: 1800,
    depthMm: 850,
    heightMm: 820,
    elevationMm: 0,
  ),
  _asset(
    id: '13-mug',
    name: 'Coffee Mug',
    pos: const Offset(1350, 2600),
    widthMm: 95,
    depthMm: 95,
    heightMm: 110,
    elevationMm: 900,
    role: 'decor',
  ),
  _asset(
    id: '14-bowl',
    name: 'Fruit Bowl',
    pos: const Offset(2300, 2600),
    widthMm: 220,
    depthMm: 220,
    heightMm: 120,
    elevationMm: 900,
    role: 'decor',
  ),
];

const Set<String> _allLayers = {'furniture', 'lighting', 'electrical'};

void main() {
  group('PlanViewPreset classification and filtering across all 6 presets', () {
    final assets = _denseKitchenAssets();

    test(
      'architecture omits all furniture, appliances, fixtures and props',
      () {
        final prepared = preparePlanAssets(
          assets,
          const PlanViewConfig(preset: PlanViewPreset.architecture),
          _allLayers,
        );
        expect(prepared, isEmpty);
      },
    );

    test('furnished draws floor->cabinet->countertop->appliance->dashed overhead and suppresses tiny clutter', () {
      final prepared = preparePlanAssets(
        assets,
        const PlanViewConfig(preset: PlanViewPreset.furnished),
        _allLayers,
      );
      final byId = {for (final item in prepared) item.asset.id: item};

      // Tiny props suppressed.
      expect(byId.containsKey('13-mug'), isFalse);
      expect(byId.containsKey('14-bowl'), isFalse);

      // Overhead items classified as dashedOverhead (not solid fills).
      expect(byId['09-upper-1']!.style, PlanItemVisualStyle.dashedOverhead);
      expect(byId['10-upper-2']!.style, PlanItemVisualStyle.dashedOverhead);
      expect(
        byId['11-ceiling-lamp']!.style,
        PlanItemVisualStyle.dashedOverhead,
      );
      expect(byId['09-upper-1']!.elevationBand, ElevationBand.elevated);
      expect(byId['11-ceiling-lamp']!.elevationBand, ElevationBand.ceiling);

      // Competing countertop label suppressed over base cabinets, and base
      // cabinet buried under sink suppressed in favor of sink.
      expect(byId['06-countertop']!.suppressLabel, isTrue);
      expect(byId['04-base-2']!.suppressLabel, isTrue);
      expect(byId['07-sink']!.suppressLabel, isFalse);
      expect(byId['03-base-1']!.suppressLabel, isFalse);

      // Verify strict draw priority order:
      // rug -> base cabinets -> countertop -> major appliances -> small appliance -> upper -> ceiling.
      final ids = prepared.map((e) => e.asset.id).toList();
      expect(ids.indexOf('01-rug'), lessThan(ids.indexOf('03-base-1')));
      expect(ids.indexOf('03-base-1'), lessThan(ids.indexOf('06-countertop')));
      expect(ids.indexOf('06-countertop'), lessThan(ids.indexOf('07-sink')));
      expect(ids.indexOf('07-sink'), lessThan(ids.indexOf('09-upper-1')));
      expect(
        ids.indexOf('09-upper-1'),
        lessThan(ids.indexOf('11-ceiling-lamp')),
      );
    });

    test('kitchen keeps cabinetry/countertops/appliances/fixtures and drops sofa, rug, and staging props', () {
      final prepared = preparePlanAssets(
        assets,
        const PlanViewConfig(preset: PlanViewPreset.kitchen),
        _allLayers,
      );
      final byId = {for (final item in prepared) item.asset.id: item};

      expect(byId.containsKey('02-fridge'), isTrue);
      expect(byId.containsKey('03-base-1'), isTrue);
      expect(byId.containsKey('06-countertop'), isTrue);
      expect(byId.containsKey('07-sink'), isTrue);
      expect(byId.containsKey('08-coffee-maker'), isTrue);
      expect(byId.containsKey('09-upper-1'), isTrue);
      expect(byId.containsKey('11-ceiling-lamp'), isTrue);
      expect(byId['06-countertop']!.suppressLabel, isTrue);
      expect(byId['09-upper-1']!.style, PlanItemVisualStyle.dashedOverhead);

      expect(byId.containsKey('01-rug'), isFalse);
      expect(byId.containsKey('12-sofa'), isFalse);
      expect(byId.containsKey('13-mug'), isFalse);
      expect(byId.containsKey('14-bowl'), isFalse);
    });

    test('overhead emphasizes elevated (1200-2100) and ceiling (2100+) items and dims floor objects', () {
      final prepared = preparePlanAssets(
        assets,
        const PlanViewConfig(preset: PlanViewPreset.overhead),
        _allLayers,
      );
      final byId = {for (final item in prepared) item.asset.id: item};

      expect(byId['09-upper-1']!.style, PlanItemVisualStyle.emphasizedElevated);
      expect(
        byId['11-ceiling-lamp']!.style,
        PlanItemVisualStyle.emphasizedCeiling,
      );
      expect(byId['02-fridge']!.style, PlanItemVisualStyle.dimmedReference);
      expect(byId['02-fridge']!.suppressLabel, isTrue);
      expect(byId.containsKey('01-rug'), isFalse);
      expect(byId.containsKey('13-mug'), isFalse);

      // Bulkhead construction body is emphasized in overhead and dashed in furnished.
      final bulkhead = PlanConstruction.fromJson({
        'id': 'bulkhead-1',
        'kind': 'body',
        'name': 'North Bulkhead',
        'outlineMm': const [
          [0, 2600],
          [3000, 2600],
          [3000, 3000],
          [0, 3000],
        ],
        'holesMm': const <Object?>[],
        'segmentsMm': const <Object?>[],
        'labelMm': const [1500, 2800],
        'direction': '',
      });
      expect(
        classifyConstructionVisual(
          bulkhead,
          const PlanViewConfig(preset: PlanViewPreset.furnished),
        ).style,
        PlanItemVisualStyle.dashedOverhead,
      );
      expect(
        classifyConstructionVisual(
          bulkhead,
          const PlanViewConfig(preset: PlanViewPreset.overhead),
        ).style,
        PlanItemVisualStyle.emphasizedCeiling,
      );
    });

    test('detailed includes all objects including small props and staging', () {
      final prepared = preparePlanAssets(
        assets,
        const PlanViewConfig(preset: PlanViewPreset.detailed),
        _allLayers,
      );
      final ids = prepared.map((e) => e.asset.id).toSet();
      expect(ids.length, assets.length);
      expect(ids.contains('13-mug'), isTrue);
      expect(ids.contains('14-bowl'), isTrue);
    });

    test('custom cut-plane filters cleanly across 0-1200, 1200-2100, and 2100+ bands without mutating assets', () {
      final beforePositions = [for (final a in assets) a.position];
      final beforeElevations = [for (final a in assets) a.elevationMm];

      final floorOnly = preparePlanAssets(
        assets,
        const PlanViewConfig(
          preset: PlanViewPreset.custom,
          customRange: ElevationRange.floorBand,
        ),
        _allLayers,
      ).map((e) => e.asset.id).toSet();
      expect(floorOnly.contains('03-base-1'), isTrue);
      expect(floorOnly.contains('06-countertop'), isTrue);
      expect(floorOnly.contains('09-upper-1'), isFalse);
      expect(floorOnly.contains('11-ceiling-lamp'), isFalse);

      final elevatedOnly = preparePlanAssets(
        assets,
        const PlanViewConfig(
          preset: PlanViewPreset.custom,
          customRange: ElevationRange.elevatedBand,
        ),
        _allLayers,
      );
      final elevatedById = {for (final e in elevatedOnly) e.asset.id: e};
      expect(elevatedById.containsKey('09-upper-1'), isTrue);
      expect(
        elevatedById['09-upper-1']!.style,
        PlanItemVisualStyle.emphasizedElevated,
      );
      expect(elevatedById.containsKey('03-base-1'), isFalse);
      expect(elevatedById.containsKey('06-countertop'), isFalse);
      expect(elevatedById.containsKey('11-ceiling-lamp'), isFalse);

      final ceilingOnly = preparePlanAssets(
        assets,
        const PlanViewConfig(
          preset: PlanViewPreset.custom,
          customRange: ElevationRange.ceilingBand,
        ),
        _allLayers,
      ).map((e) => e.asset.id).toSet();
      expect(ceilingOnly.contains('11-ceiling-lamp'), isTrue);
      expect(ceilingOnly.contains('03-base-1'), isFalse);
      expect(ceilingOnly.contains('02-fridge'), isFalse);

      // Exact single-height horizontal slice plane at z = 1500 mm.
      final exactSlice = preparePlanAssets(
        assets,
        const PlanViewConfig(
          preset: PlanViewPreset.custom,
          customRange: ElevationRange(minMm: 1500, maxMm: 1500),
        ),
        _allLayers,
      ).map((e) => e.asset.id).toSet();
      expect(exactSlice.contains('09-upper-1'), isTrue);
      expect(exactSlice.contains('02-fridge'), isTrue);
      expect(exactSlice.contains('03-base-1'), isFalse);
      expect(exactSlice.contains('11-ceiling-lamp'), isFalse);

      // Verify zero document/asset mutation.
      expect([for (final a in assets) a.position], beforePositions);
      expect([for (final a in assets) a.elevationMm], beforeElevations);
    });
  });

  group('LabelCollisionPlacer deterministic collision rejection', () {
    test('reserves room labels first, shifts colliding candidates, and rejects crowded overlaps', () {
      final placer = LabelCollisionPlacer(
        bounds: const Rect.fromLTWH(0, 0, 800, 600),
        padding: 4.0,
      );
      placer.reserve(
        const PlacedPlanLabel(
          kind: 'room',
          entityId: 'room-kitchen',
          text: 'Kitchen',
          rect: Rect.fromLTWH(340, 270, 120, 40),
        ),
      );

      final fpRect = const Rect.fromLTWH(360, 265, 80, 50);
      final candidates = LabelCollisionPlacer.candidateCentersForRect(
        fpRect,
        const Size(90, 18),
      );
      final placed = placer.tryPlace(
        kind: 'asset',
        entityId: 'island',
        text: 'Kitchen Island',
        labelSize: const Size(90, 18),
        candidates: candidates,
      );
      expect(placed, isNotNull);
      // Shifted off the room label rather than overlapping it.
      expect(
        placed!.rect.overlaps(const Rect.fromLTWH(340, 270, 120, 40)),
        isFalse,
      );
      expect(LabelCollisionPlacer.hasAnyOverlap(placer.placed), isFalse);

      // Single colliding candidate is rejected cleanly.
      final rejected = placer.tryPlace(
        kind: 'asset',
        entityId: 'clutter',
        text: 'Clutter',
        labelSize: const Size(80, 18),
        candidates: const [Offset(400, 290)],
      );
      expect(rejected, isNull);
      expect(LabelCollisionPlacer.hasAnyOverlap(placer.placed), isFalse);
    });

    test('zoom threshold suppresses minor props at distant zoom', () {
      final prepared = preparePlanAssets(
        _denseKitchenAssets(),
        const PlanViewConfig(preset: PlanViewPreset.detailed),
        _allLayers,
      );
      final mug = prepared.firstWhere((e) => e.asset.id == '13-mug');
      final coffee = prepared.firstWhere(
        (e) => e.asset.id == '08-coffee-maker',
      );
      final fridge = prepared.firstWhere((e) => e.asset.id == '02-fridge');

      // Distant zoom (0.04 px/mm): tiny mug & coffee maker suppressed, fridge kept.
      expect(passesAutoLabelThreshold(mug, 0.04), isFalse);
      expect(passesAutoLabelThreshold(coffee, 0.04), isFalse);
      expect(passesAutoLabelThreshold(fridge, 0.04), isTrue);

      // Selected item always passes even when zoomed out.
      expect(passesAutoLabelThreshold(mug, 0.04, isSelected: true), isTrue);
    });
  });

  group('PlanPainter integration and PlanViewPresetControls widget', () {
    testWidgets(
      'PlanPainter renders dense kitchen with zero overlapping labels and updates on preset change',
      (tester) async {
        final room = const Ring(
          [Offset(0, 0), Offset(4200, 0), Offset(4200, 3200), Offset(0, 3200)],
          [],
          13440000,
          recordId: 'room-1',
          label: 'Kitchen',
          displayAreaM2: '13.44',
          labelAnchorMm: Offset(2000, 1800),
        );
        final derived = Derived(const [], [room], const [], 13440000);
        final assets = _denseKitchenAssets();
        final view = PlanViewport(zoom: 0.14, origin: const Offset(60, 520));
        const size = Size(720, 560);

        Future<List<int>> paintAndCapture(PlanViewConfig cfg) async {
          final recorder = ui.PictureRecorder();
          final canvas = Canvas(recorder)
            ..drawRect(
              Offset.zero & size,
              Paint()..color = const Color(0xFFFFFFFF),
            );
          PlanPainter(
            const [],
            derived,
            null,
            null,
            view: view,
            showGrid: false,
            assets: assets,
            viewConfig: cfg,
          ).paint(canvas, size);
          final picture = recorder.endRecording();
          final image = await picture.toImage(
            size.width.toInt(),
            size.height.toInt(),
          );
          final bytes = (await image.toByteData())!.buffer
              .asUint8List()
              .toList();
          image.dispose();
          picture.dispose();
          return bytes;
        }

        await tester.runAsync(() async {
          final furnishedPixels = await paintAndCapture(
            const PlanViewConfig(
              preset: PlanViewPreset.furnished,
              labelMode: PlanLabelMode.auto,
            ),
          );
          final furnishedLabels = List<PlacedPlanLabel>.of(
            PlanPainter.lastPlacedLabels,
          );
          expect(
            LabelCollisionPlacer.hasAnyOverlap(furnishedLabels),
            isFalse,
            reason: 'furnished/auto must never emit overlapping label rects',
          );
          expect(
            furnishedLabels.any((l) => l.kind == 'room' && l.text == 'Kitchen'),
            isTrue,
          );
          expect(
            furnishedLabels.any((l) => l.entityId == '06-countertop'),
            isFalse,
            reason: 'competing countertop label must be suppressed',
          );
          expect(
            furnishedLabels.any((l) => l.entityId == '13-mug'),
            isFalse,
            reason: 'tiny staging clutter must be suppressed in furnished view',
          );

          final archPixels = await paintAndCapture(
            const PlanViewConfig(
              preset: PlanViewPreset.architecture,
              labelMode: PlanLabelMode.auto,
            ),
          );
          expect(
            PlanPainter.lastPlacedLabels.every((l) => l.kind != 'asset'),
            isTrue,
          );
          expect(archPixels, isNot(equals(furnishedPixels)));

          final overheadPixels = await paintAndCapture(
            const PlanViewConfig(
              preset: PlanViewPreset.overhead,
              labelMode: PlanLabelMode.auto,
            ),
          );
          expect(
            LabelCollisionPlacer.hasAnyOverlap(PlanPainter.lastPlacedLabels),
            isFalse,
          );
          expect(overheadPixels, isNot(equals(furnishedPixels)));

          await paintAndCapture(
            const PlanViewConfig(
              preset: PlanViewPreset.furnished,
              labelMode: PlanLabelMode.none,
            ),
          );
          expect(PlanPainter.lastPlacedLabels, isEmpty);
        });

        // Verify shouldRepaint reacts to viewConfig changes.
        final p1 = PlanPainter(
          const [],
          derived,
          null,
          null,
          view: view,
          assets: assets,
          viewConfig: const PlanViewConfig(preset: PlanViewPreset.furnished),
        );
        final p2 = PlanPainter(
          const [],
          derived,
          null,
          null,
          view: view,
          assets: assets,
          viewConfig: const PlanViewConfig(preset: PlanViewPreset.overhead),
        );
        expect(p2.shouldRepaint(p1), isTrue);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'PlanViewPresetControls switches presets, label modes, and custom elevation bands',
      (tester) async {
        var config = const PlanViewConfig();
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: SingleChildScrollView(
                child: StatefulBuilder(
                  builder: (context, setState) => PlanViewPresetControls(
                    config: config,
                    onChanged: (next) => setState(() => config = next),
                  ),
                ),
              ),
            ),
          ),
        );

        expect(config.preset, PlanViewPreset.furnished);
        expect(
          find.byKey(const ValueKey('custom-elevation-slider')),
          findsNothing,
        );

        await tester.tap(find.byKey(const ValueKey('view-preset-overhead')));
        await tester.pump();
        expect(config.preset, PlanViewPreset.overhead);

        await tester.tap(find.byKey(const ValueKey('view-preset-custom')));
        await tester.pump();
        expect(config.preset, PlanViewPreset.custom);
        expect(
          find.byKey(const ValueKey('custom-elevation-slider')),
          findsOneWidget,
        );

        await tester.tap(find.byKey(const ValueKey('elevation-band-elevated')));
        await tester.pump();
        expect(config.customRange, ElevationRange.elevatedBand);

        await tester.tap(find.byKey(const ValueKey('elevation-band-ceiling')));
        await tester.pump();
        expect(config.customRange, ElevationRange.ceilingBand);

        await tester.tap(find.byKey(const ValueKey('label-mode-none')));
        await tester.pump();
        expect(config.labelMode, PlanLabelMode.none);
      },
    );

    testWidgets(
      'PlanViewPresetSection starts collapsed on a single header row and expands preset controls on tap',
      (tester) async {
        var config = const PlanViewConfig();
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: SizedBox(
                width: 280,
                child: StatefulBuilder(
                  builder: (context, setState) => PlanViewPresetSection(
                    header: const Text('2D Layers'),
                    config: config,
                    onChanged: (next) => setState(() => config = next),
                  ),
                ),
              ),
            ),
          ),
        );

        // Collapsed by default: chips hidden, compact header row stays <= 36 px.
        expect(find.byKey(const ValueKey('view-preset-kitchen')), findsNothing);
        expect(find.text('Furnished'), findsOneWidget);
        final collapsedHeight = tester
            .getSize(find.byType(PlanViewPresetSection))
            .height;
        expect(collapsedHeight, lessThanOrEqualTo(36.0));

        // Expanding reveals full preset and label controls.
        await tester.tap(find.byKey(const ValueKey('view-preset-toggle')));
        await tester.pump();
        expect(
          find.byKey(const ValueKey('view-preset-kitchen')),
          findsOneWidget,
        );
        await tester.tap(find.byKey(const ValueKey('view-preset-kitchen')));
        await tester.pump();
        expect(config.preset, PlanViewPreset.kitchen);
        expect(find.text('Kitchen'), findsWidgets);
      },
    );
  });
}
