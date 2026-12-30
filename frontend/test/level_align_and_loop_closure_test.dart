import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:domowik_editor/core/ffi_core.dart';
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
  });
}
