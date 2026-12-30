import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/level_align_dialog.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/room_placement.dart';

Uint8List _encodeFragment(Map<String, Object?> frag) =>
    Uint8List.fromList(utf8.encode(jsonEncode(frag)));

Map<String, Object?> _rectFragment({
  required String name,
  required double widthMm,
  required double heightMm,
  double thicknessMm = 150.0,
  bool? calibrated,
}) => {
  'schemaVersion': 1,
  'name': name,
  'ceilingHeightMm': 2600.0,
  if (calibrated != null) 'calibrated': calibrated,
  'verticesMm': [
    [0.0, 0.0],
    [widthMm, 0.0],
    [widthMm, heightMm],
    [0.0, heightMm],
  ],
  'walls': [
    {
      'thicknessMm': thicknessMm,
      if (calibrated != null) 'calibrated': calibrated,
    },
    {
      'thicknessMm': thicknessMm,
      if (calibrated != null) 'calibrated': calibrated,
    },
    {
      'thicknessMm': thicknessMm,
      if (calibrated != null) 'calibrated': calibrated,
    },
    {
      'thicknessMm': thicknessMm,
      if (calibrated != null) 'calibrated': calibrated,
    },
  ],
  'openings': const [],
};

Bridge _openBridge() {
  final suffix = Platform.isMacOS ? 'dylib' : 'so';
  return Bridge.fromLibrary(
    DynamicLibrary.open(
      Platform.environment['DOMOWIK_TEST_LIBRARY'] ??
          File('target/release/libdomowik_bridge.$suffix').absolute.path,
    ),
  );
}

void main() {
  group('LoopClosureDiscrepancyView & RoomPreviewState', () {
    test('parses loopClosureDiscrepancies cleanly from preview JSON', () {
      final state = RoomPreviewState.fromJson({
        'valid': true,
        'snappedTo': 'none',
        'resolvedPlacement': const {'kind': 'free'},
        'clearRingMm': const [
          [0, 0],
          [3000, 0],
          [3000, 3000],
          [0, 3000],
        ],
        'loopClosureDiscrepancies': const [
          {
            'fragmentWallIndex': 3,
            'hostWallId': 'w-host-1',
            'hostRoomName': 'Living Room',
            'gapMm': 45.0,
            'angleDeltaDeg': 0.8,
            'fragmentCalibration': 'uncalibrated',
            'hostCalibration': 'calibrated',
            'summary': '45 mm gap (0.8° skew) near Living Room — wall lengths kept unwarped; verify with a tape measure.',
          },
        ],
      }, roomName: 'Hallway');

      expect(state.loopClosureDiscrepancies, hasLength(1));
      final lead = state.leadLoopClosureDiscrepancy!;
      expect(lead.fragmentWallIndex, 3);
      expect(lead.hostWallId, 'w-host-1');
      expect(lead.hostRoomName, 'Living Room');
      expect(lead.gapMm, 45.0);
      expect(lead.angleDeltaDeg, 0.8);
      expect(lead.fragmentCalibration, 'uncalibrated');
      expect(lead.hostCalibration, 'calibrated');
      expect(lead.summary, contains('45 mm gap'));
    });
  });

  group('AlignFloorDialog & Loop-Closure HUD widget flows', () {
    late Bridge bridge;

    setUpAll(() {
      bridge = _openBridge();
    });

    testWidgets(
      'Align floor ghosts reference storey, cancels cleanly, applies rigidly, and undoes',
      (tester) async {
        tester.view.physicalSize = const Size(1440, 960);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);

        final groundBytes = _encodeFragment(
          _rectFragment(name: 'Ground Room', widthMm: 5000, heightMm: 4000),
        );
        final upperBytes = _encodeFragment(
          _rectFragment(name: 'Upper Room', widthMm: 5000, heightMm: 4000),
        );
        final queue = <(String, Uint8List)>[
          ('ground.domo-room.json', groundBytes),
          ('upper.domo-room.json', upperBytes),
        ];

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              bridgeLoader: () => FfiCore(bridge),
              roomFragmentPicker: () async =>
                  queue.isEmpty ? null : queue.removeAt(0),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // 1. Place Ground Room on Ground floor.
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();
        expect(find.textContaining('Placed Ground Room'), findsOneWidget);

        // 2. Open Floor inspector tab, add a storey above, and place Upper Room rotated 90° on Level 2.
        if (find
            .byKey(const ValueKey('inspector-floor-tab'))
            .evaluate()
            .isEmpty) {
          await tester.tap(find.byKey(const ValueKey('inspector-toggle')));
          await tester.pumpAndSettle();
        }
        await tester.tap(find.byKey(const ValueKey('inspector-floor-tab')));
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip('Add a storey above'));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-rotate-ccw')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        PlanPainter currentPainter() =>
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;

        final wallsBefore = currentPainter().walls;
        expect(wallsBefore, hasLength(4));
        final lengthsBefore = [for (final w in wallsBefore) w.lengthMm];

        // 3. Open Align Floor dialog -> reference floor is ghosted while open, preview card appears.
        await tester.tap(
          find.byKey(const ValueKey('align-active-level-button')),
        );
        await tester.pumpAndSettle();
        expect(
          find.byKey(const ValueKey('align-floor-dialog')),
          findsOneWidget,
        );
        expect(
          find.byKey(const ValueKey('align-floor-preview-card')),
          findsOneWidget,
        );
        expect(
          currentPainter().backgroundLevels.any((l) => l.ghosted),
          isTrue,
          reason: 'Reference floor must render ghosted while AlignFloorDialog is open',
        );

        // 4. Cancel -> restores visibility and leaves walls unchanged.
        await tester.tap(find.byKey(const ValueKey('align-floor-cancel')));
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('align-floor-dialog')), findsNothing);
        expect(currentPainter().walls.first.start, wallsBefore.first.start);

        // 5. Re-open Align Floor dialog and Apply -> moves walls rigidly, lengths preserved.
        await tester.tap(
          find.byKey(const ValueKey('align-active-level-button')),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('align-floor-apply')));
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('align-floor-dialog')), findsNothing);

        final wallsAfter = currentPainter().walls;
        expect(wallsAfter, hasLength(4));
        for (var i = 0; i < 4; i++) {
          expect(
            wallsAfter[i].lengthMm,
            closeTo(lengthsBefore[i], 0.05),
            reason:
                'Rigid alignment must never stretch or distort wall lengths',
          );
        }

        // 6. Undo (Ctrl+Z) restores Upper Room walls back to pre-alignment coordinates.
        await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyZ);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
        await tester.pumpAndSettle();
        expect(
          currentPainter().walls.first.start.dx,
          closeTo(wallsBefore.first.start.dx, 0.05),
        );
        expect(
          currentPainter().walls.first.start.dy,
          closeTo(wallsBefore.first.start.dy, 0.05),
        );
      },
    );

    testWidgets(
      'Room placement HUD surfaces near-miss loop-closure discrepancy without warping walls',
      (tester) async {
        tester.view.physicalSize = const Size(1440, 960);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);

        final livingBytes = _encodeFragment(
          _rectFragment(
            name: 'Living Room',
            widthMm: 4000,
            heightMm: 3000,
            thicknessMm: 150,
            calibrated: true,
          ),
        );
        final hallBytes = _encodeFragment(
          _rectFragment(
            name: 'Hallway',
            widthMm: 2000,
            heightMm: 3000,
            thicknessMm: 150,
            calibrated: false,
          ),
        );
        final queue = <(String, Uint8List)>[
          ('living.domo-room.json', livingBytes),
          ('hall.domo-room.json', hallBytes),
        ];

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              bridgeLoader: () => FfiCore(bridge),
              roomFragmentPicker: () async =>
                  queue.isEmpty ? null : queue.removeAt(0),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // Place Living Room at origin.
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        // Zoom out so Hallway target sits cleanly inside canvas.
        await tester.tap(find.byTooltip('Zoom out'));
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip('Zoom out'));
        await tester.pumpAndSettle();

        // Import Hallway and disable snap so it lands 45 mm east of Living Room's outer face.
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-snap-toggle')));
        await tester.pumpAndSettle();

        final canvas = find.byKey(const ValueKey('plan-input'));
        final painter =
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;
        final canvasRect = tester.getRect(canvas);
        final livingCenter = painter.derived.rooms.first.labelAnchorMm!;
        // Living half-width 2000 + 150 wall + 45 mm gap + Hallway half-width 1000 + 150 wall = 3345 mm east.
        final targetScreen =
            canvasRect.topLeft +
            painter.toScreen(livingCenter + const Offset(3345, 0));
        final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
        await mouse.addPointer(location: targetScreen);
        await mouse.moveTo(targetScreen);
        await tester.pumpAndSettle();

        expect(
          find.byKey(const ValueKey('room-placement-loop-closure')),
          findsOneWidget,
          reason: 'HUD must surface structured loop-closure discrepancy for 45 mm near-miss gap',
        );
      },
    );

    testWidgets(
      'AlignFloorDialog resets wall picker across reference floors with different wall counts and rejects NaN/Infinity elevation',
      (tester) async {
        Wall makeWall(String id, Offset a, Offset b) =>
            Wall(id, a, b, 150, 2500);

        final moving = AlignFloorLevelOption(
          id: 'lvl-3',
          name: 'Level 3',
          elevationMm: 5400,
          walls: [
            makeWall('m0', const Offset(0, 0), const Offset(5000, 0)),
            makeWall('m1', const Offset(5000, 0), const Offset(5000, 4000)),
          ],
        );
        final refFourWalls = AlignFloorLevelOption(
          id: 'lvl-2',
          name: 'Level 2',
          elevationMm: 2700,
          walls: [
            makeWall('r2-0', const Offset(0, 0), const Offset(5000, 0)),
            makeWall('r2-1', const Offset(5000, 0), const Offset(5000, 4000)),
            makeWall('r2-2', const Offset(5000, 4000), const Offset(0, 4000)),
            makeWall('r2-3', const Offset(0, 4000), const Offset(0, 0)),
          ],
        );
        final refTwoWalls = AlignFloorLevelOption(
          id: 'lvl-1',
          name: 'Ground',
          elevationMm: 0,
          walls: [
            makeWall('r1-0', const Offset(0, 0), const Offset(6000, 0)),
            makeWall('r1-1', const Offset(6000, 0), const Offset(6000, 4000)),
          ],
        );

        final recordedRequests = <Map<String, Object?>>[];
        Map<String, Object?>? appliedResult;

        await tester.pumpWidget(
          MaterialApp(
            home: Builder(
              builder: (ctx) => Scaffold(
                body: ElevatedButton(
                  onPressed: () async {
                    appliedResult = await showDialog<Map<String, Object?>>(
                      context: ctx,
                      builder: (_) => AlignFloorDialog(
                        movingLevel: moving,
                        referenceLevels: [refFourWalls, refTwoWalls],
                        initialReferenceId: refFourWalls.id,
                        onReferenceChanged: (_) {},
                        previewBuilder: (req) {
                          recordedRequests.add(req);
                          final refId = req['referenceLevelId'] as String;
                          final suggested = refId == 'lvl-1' ? 5400.0 : 2700.0;
                          final delta = req['elevationDeltaMm'] as double?;
                          return AlignLevelPreviewModel(
                            valid: true,
                            movingLevelId: moving.id,
                            referenceLevelId: refId,
                            dxMm: 0,
                            dyMm: 0,
                            rotationDeg: 0,
                            anchorAResidualMm: 0,
                            anchorBResidualMm: 0,
                            maxAnchorResidualMm: 0,
                            movingSpanMm: 5000,
                            referenceSpanMm: 5000,
                            spanDiffMm: 0,
                            spanDiffPct: 0,
                            currentElevationMm: 5400,
                            referenceElevationMm: refId == 'lvl-1' ? 0 : 2700,
                            suggestedElevationDeltaMm: suggested,
                            appliedElevationMm: delta == null
                                ? 5400
                                : (refId == 'lvl-1' ? 0 : 2700) + delta,
                            affectedWalls: 2,
                            affectedAssets: 0,
                          );
                        },
                      ),
                    );
                  },
                  child: const Text('Open'),
                ),
              ),
            ),
          ),
        );

        await tester.tap(find.text('Open'));
        await tester.pumpAndSettle();

        // Select Wall 4 (index 3) on Level 2 (4 walls).
        await tester.tap(
          find.byKey(const ValueKey('align-floor-ref-wall-lvl-2')),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Wall 4 (4.00 m)').last);
        await tester.pumpAndSettle();

        // Enable vertical rise, then enter NaN and Infinity -> Apply must stay disabled!
        await tester.tap(
          find.byKey(const ValueKey('align-floor-update-elevation')),
        );
        await tester.pumpAndSettle();

        for (final invalid in ['NaN', 'Infinity', '-Infinity', 'abc']) {
          await tester.enterText(
            find.byKey(const ValueKey('align-floor-elevation-input')),
            invalid,
          );
          await tester.pumpAndSettle();
          final applyBtn = tester.widget<FilledButton>(
            find.byKey(const ValueKey('align-floor-apply')),
          );
          expect(
            applyBtn.onPressed,
            isNull,
            reason: 'Apply must be disabled for non-finite rise "$invalid"',
          );
          expect(find.byKey(const ValueKey('align-floor-error')), findsOneWidget);
        }

        // Switch reference floor from Level 2 (4 walls) -> Ground (2 walls):
        // Dropdown key changes cleanly, wall index resets to Wall 1, and rise
        // reseeds to 5400 BEFORE recomputing the displayed preview!
        await tester.tap(
          find.byKey(const ValueKey('align-floor-reference-dropdown')),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Ground').last);
        await tester.pumpAndSettle();

        expect(
          find.byKey(const ValueKey('align-floor-ref-wall-lvl-1')),
          findsOneWidget,
        );
        expect(
          recordedRequests.last['referenceLevelId'],
          'lvl-1',
        );
        expect(
          recordedRequests.last['elevationDeltaMm'],
          5400.0,
          reason:
              'Switching reference floor must reseed elevation before previewing',
        );

        await tester.tap(find.byKey(const ValueKey('align-floor-apply')));
        await tester.pumpAndSettle();
        expect(appliedResult, isNotNull);
        expect(appliedResult!['referenceLevelId'], 'lvl-1');
        expect(appliedResult!['elevationDeltaMm'], 5400.0);
      },
    );

    testWidgets(
      'Align floor restores each reference floor original visibility when switching floors and cancelling',
      (tester) async {
        tester.view.physicalSize = const Size(1440, 960);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);

        // 3 storeys: Ground (4 walls), Level 2 (6-wall L-shape), Level 3 (4 walls).
        final lShapeFrag = <String, Object?>{
          'schemaVersion': 1,
          'name': 'L Room',
          'ceilingHeightMm': 2600.0,
          'verticesMm': [
            [0.0, 0.0],
            [5000.0, 0.0],
            [5000.0, 2000.0],
            [2500.0, 2000.0],
            [2500.0, 4000.0],
            [0.0, 4000.0],
          ],
          'walls': [
            for (var i = 0; i < 6; i++) {'thicknessMm': 150.0},
          ],
          'openings': const [],
        };
        final queue = <(String, Uint8List)>[
          (
            'ground.domo-room.json',
            _encodeFragment(
              _rectFragment(name: 'Ground Room', widthMm: 5000, heightMm: 4000),
            ),
          ),
          ('level2.domo-room.json', _encodeFragment(lShapeFrag)),
          (
            'level3.domo-room.json',
            _encodeFragment(
              _rectFragment(name: 'Top Room', widthMm: 5000, heightMm: 4000),
            ),
          ),
        ];

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              bridgeLoader: () => FfiCore(bridge),
              roomFragmentPicker: () async =>
                  queue.isEmpty ? null : queue.removeAt(0),
            ),
          ),
        );
        await tester.pumpAndSettle();

        PlanPainter currentPainter() =>
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;

        // Place Ground Room (4 walls).
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        // Open Floor tab, add Level 2, place 6-wall L-room.
        if (find
            .byKey(const ValueKey('inspector-floor-tab'))
            .evaluate()
            .isEmpty) {
          await tester.tap(find.byKey(const ValueKey('inspector-toggle')));
          await tester.pumpAndSettle();
        }
        await tester.tap(find.byKey(const ValueKey('inspector-floor-tab')));
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip('Add a storey above'));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        // Add Level 3 and place Top Room (4 walls).
        await tester.tap(find.byTooltip('Add a storey above'));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        // Set Level 1 explicitly to Visible while keeping Level 2 Hidden.
        await tester.tap(find.byTooltip('Visibility: Level 1'));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Visible').last);
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip('Visibility: Level 2'));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Hidden').last);
        await tester.pumpAndSettle();

        final beforeLayers = currentPainter().backgroundLevels;
        expect(beforeLayers, hasLength(1));
        expect(beforeLayers.single.ghosted, isFalse);
        final groundId = beforeLayers.single.levelId;

        // Open Align Floor dialog -> Level 2 (nearest below) becomes ghosted; Ground stays visible.
        await tester.tap(
          find.byKey(const ValueKey('align-active-level-button')),
        );
        await tester.pumpAndSettle();
        expect(
          currentPainter().backgroundLevels.any(
            (l) => l.levelId != groundId && l.ghosted,
          ),
          isTrue,
        );

        // Switch reference floor from Level 2 (6 walls) to Level 1 (4 walls).
        await tester.tap(
          find.byKey(const ValueKey('align-floor-reference-dropdown')),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Level 1').last);
        await tester.pumpAndSettle();

        // Level 2 must be restored to hidden; Ground must now be ghosted.
        final duringGround = currentPainter().backgroundLevels;
        expect(duringGround, hasLength(1));
        expect(duringGround.single.levelId, groundId);
        expect(duringGround.single.ghosted, isTrue);

        // Cancel -> Ground restored to Visible (non-ghosted) and Level 2 remains Hidden.
        await tester.tap(find.byKey(const ValueKey('align-floor-cancel')));
        await tester.pumpAndSettle();
        final restoredLayers = currentPainter().backgroundLevels;
        expect(restoredLayers, hasLength(1));
        expect(restoredLayers.single.levelId, groundId);
        expect(
          restoredLayers.single.ghosted,
          isFalse,
          reason: 'Ground must return to Visible (non-ghosted) after cancel',
        );
      },
    );

    testWidgets(
      'Room placement HUD surfaces loop-closure discrepancy even when placement is rejected',
      (tester) async {
        tester.view.physicalSize = const Size(1440, 960);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);

        // Kitchen with a door on its east wall (wallIndex 1, nearJambMm 1000, width 900).
        final kitchenFrag = _rectFragment(
          name: 'Kitchen',
          widthMm: 4000,
          heightMm: 3000,
          thicknessMm: 150,
          calibrated: true,
        );
        kitchenFrag['openings'] = [
          {
            'kind': 'door',
            'wallIndex': 1,
            'nearJambMm': 1000.0,
            'widthMm': 900.0,
            'heightMm': 2050.0,
            'sillMm': 0.0,
          },
        ];
        // Hallway with a door on its west wall (wallIndex 3) shifted by 180 mm
        // (> 150 mm admission tolerance -> valid == false, <= 250 mm loop-closure diagnostic!).
        // On a 4000x3000 CCW rect, east wall runs (4000,0)->(4000,3000) so door spans y in [1000, 1900].
        // West wall runs (0,3000)->(0,0), so nearJambMm = 920 puts door at y in [1180, 2080] (+180 mm shift!).
        final hallFrag = _rectFragment(
          name: 'Hallway',
          widthMm: 2000,
          heightMm: 3000,
          thicknessMm: 150,
          calibrated: false,
        );
        hallFrag['openings'] = [
          {
            'kind': 'door',
            'wallIndex': 3,
            'nearJambMm': 920.0,
            'widthMm': 900.0,
            'heightMm': 2050.0,
            'sillMm': 0.0,
          },
        ];
        final queue = <(String, Uint8List)>[
          ('kitchen.domo-room.json', _encodeFragment(kitchenFrag)),
          ('hall.domo-room.json', _encodeFragment(hallFrag)),
        ];

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              bridgeLoader: () => FfiCore(bridge),
              roomFragmentPicker: () async =>
                  queue.isEmpty ? null : queue.removeAt(0),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // Place Kitchen.
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        await tester.tap(find.byTooltip('Zoom out'));
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip('Zoom out'));
        await tester.pumpAndSettle();

        // Import Hallway with snap OFF and hover flush against Kitchen's east wall
        // (Kitchen clear x=[0..4000], wall outer x=4150; Hallway flush clear starts at x=4150 -> center 5150 -> dx +3150 from Kitchen center 2000).
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-snap-toggle')));
        await tester.pumpAndSettle();

        final canvas = find.byKey(const ValueKey('plan-input'));
        final painter =
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;
        final canvasRect = tester.getRect(canvas);
        final kitchenCenter = painter.derived.rooms.first.labelAnchorMm!;
        final targetScreen =
            canvasRect.topLeft +
            painter.toScreen(kitchenCenter + const Offset(3150, 0));
        final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
        await mouse.addPointer(location: targetScreen);
        await mouse.moveTo(targetScreen);
        await tester.pumpAndSettle();

        expect(
          find.byKey(const ValueKey('room-placement-loop-closure')),
          findsOneWidget,
          reason:
              'Rejected room placement must still display loop-closure doorway diagnostic',
        );
        final confirmBtn = tester.widget<FilledButton>(
          find.byKey(const ValueKey('room-placement-confirm')),
        );
        expect(
          confirmBtn.onPressed,
          isNull,
          reason: 'Confirm button must remain disabled when placement is rejected',
        );
      },
    );
  });
}
