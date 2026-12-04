import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';
import 'dart:typed_data';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/plan_painter.dart';
import 'package:domowik_editor/room_placement.dart';

Uint8List _encodeFragment(Map<String, Object?> frag) =>
    Uint8List.fromList(utf8.encode(jsonEncode(frag)));

Map<String, Object?> _rectFragment({
  required String name,
  required double widthMm,
  required double heightMm,
  double thicknessMm = 150.0,
  List<Map<String, Object?>> openings = const [],
}) => {
  'schemaVersion': 1,
  'name': name,
  'ceilingHeightMm': 2600.0,
  'verticesMm': [
    [0.0, 0.0],
    [widthMm, 0.0],
    [widthMm, heightMm],
    [0.0, heightMm],
  ],
  'walls': [
    {'thicknessMm': thicknessMm},
    {'thicknessMm': thicknessMm},
    {'thicknessMm': thicknessMm},
    {'thicknessMm': thicknessMm},
  ],
  'openings': openings,
};

void main() {
  group('RoomFragmentSource & RoomPreviewState', () {
    test('parses valid v1 fragment and enforces size and version limits', () {
      final bytes = _encodeFragment(
        _rectFragment(name: 'Living', widthMm: 4000, heightMm: 3500),
      );
      final src = RoomFragmentSource.parseBytes('living.domo-room.json', bytes);
      expect(src.name, 'Living');
      expect(src.vertexCount, 4);
      expect(src.openingCount, 0);

      final unnamed = _rectFragment(name: '   ', widthMm: 3000, heightMm: 3000);
      final srcStem = RoomFragmentSource.parseBytes(
        '/tmp/master_bath.domo-room.json',
        _encodeFragment(unnamed),
      );
      expect(srcStem.name, 'master_bath');

      expect(
        () => RoomFragmentSource.parseBytes('empty.domo-room.json', Uint8List(0)),
        throwsFormatException,
      );
      expect(
        () => RoomFragmentSource.parseBytes(
          'huge.domo-room.json',
          Uint8List(maxRoomFragmentBytes + 1),
        ),
        throwsFormatException,
      );
      expect(
        () => RoomFragmentSource.parseBytes(
          'v99.domo-room.json',
          _encodeFragment({'schemaVersion': 99}),
        ),
        throwsFormatException,
      );
    });

    test('normalizes rotation angles into [0, 360)', () {
      expect(normalizeRoomRotationDeg(0), 0);
      expect(normalizeRoomRotationDeg(90), 90);
      expect(normalizeRoomRotationDeg(-90), 270);
      expect(normalizeRoomRotationDeg(450), 90);
      expect(normalizeRoomRotationDeg(double.nan), 0);
    });

    test('parses RoomPreviewState valid and refused responses', () {
      final valid = RoomPreviewState.fromJson(
        {
          'valid': true,
          'snappedTo': 'opening',
          'resolvedPlacement': {
            'mode': 'attachOpening',
            'fragmentOpeningIndex': 0,
            'hostOpeningId': '00000000-0000-0000-0000-000000000001',
          },
          'clearRingMm': [
            [0, 0],
            [3000, 0],
            [3000, 3000],
            [0, 3000],
          ],
          'ghostOpenings': [
            {
              'fragmentOpeningIndex': 0,
              'kind': 'door',
              'startMm': [0, 1000],
              'endMm': [0, 1900],
              'matchedExisting': true,
            },
          ],
          'report': {
            'finalFace': {
              'outerMm': [
                [0, 0],
                [3000, 0],
                [3000, 3000],
                [0, 3000],
              ],
              'areaM2': 9.0,
            },
            'finalWalls': [
              {
                'id': 'w1',
                'startMm': [0, 0],
                'endMm': [3000, 0],
                'thicknessMm': 120.0,
                'isNew': true,
              },
            ],
            'reusedHostWallIds': ['host-1'],
            'openings': [
              {'status': 'matchedExisting'},
            ],
            'roomRecordId': 'room-1',
            'roomSeedMm': [1500, 1500],
            'enclosedAreaM2': 9.0,
          },
        },
        roomName: 'Study',
      );
      expect(valid.valid, isTrue);
      expect(valid.snappedTo, RoomSnapTarget.opening);
      expect(valid.snapLabel, 'Snapped to opening');
      expect(valid.matchedOpeningsCount, 1);
      expect(
        valid.commitStatusSummary,
        'Placed Study (9.00 m² · 1 shared wall · 1 matched opening)',
      );

      final refused = RoomPreviewState.fromJson(
        {
          'valid': false,
          'snappedTo': 'none',
          'resolvedPlacement': {
            'mode': 'free',
            'positionMm': [0, 0],
            'rotationDeg': 0,
            'anchor': 'bboxCenter',
          },
          'clearRingMm': [
            [0, 0],
            [3000, 0],
            [3000, 3000],
            [0, 3000],
          ],
          'error': 'space-already-enclosed: target region is already enclosed',
        },
        roomName: 'Overlap',
      );
      expect(refused.valid, isFalse);
      expect(refused.shortError, 'target region is already enclosed');
    });
  });

  group('PlanPage interactive room placement (real ABI 26 core)', () {
    late Bridge bridge;

    setUpAll(() {
      final suffix = Platform.isMacOS ? 'dylib' : 'so';
      bridge = Bridge.fromLibrary(
        DynamicLibrary.open(
          Platform.environment['DOMOWIK_TEST_LIBRARY'] ??
              File('target/release/libdomowik_bridge.$suffix').absolute.path,
        ),
      );
    });

    testWidgets('imports, previews, rotates, snaps, places, and undoes rooms via UI', (
      tester,
    ) async {
      await tester.binding.setSurfaceSize(const Size(1440, 960));
      addTearDown(() => tester.binding.setSurfaceSize(null));

      final livingBytes = _encodeFragment(
        _rectFragment(
          name: 'Living',
          widthMm: 4000,
          heightMm: 3500,
          thicknessMm: 200,
          openings: [
            {
              'kind': 'door',
              'wallIndex': 1,
              'nearJambMm': 1200.0,
              'widthMm': 900.0,
              'heightMm': 2050.0,
              'sillMm': 0.0,
            },
          ],
        ),
      );
      final bedroomBytes = _encodeFragment(
        _rectFragment(
          name: 'Bedroom',
          widthMm: 3200,
          heightMm: 3500,
          thicknessMm: 120,
          openings: [
            {
              'kind': 'door',
              'wallIndex': 3,
              'nearJambMm': 1400.0,
              'widthMm': 900.0,
              'heightMm': 2050.0,
              'sillMm': 0.0,
            },
          ],
        ),
      );

      final queue = <(String, Uint8List)>[
        ('living.domo-room.json', livingBytes),
        ('bedroom.domo-room.json', bedroomBytes),
        ('bedroom2.domo-room.json', bedroomBytes),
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

      // 1. Click "Import Room" -> enters interactive room-placement mode with HUD.
      final importBtn = find.byKey(const ValueKey('tool-import-room'));
      expect(importBtn, findsOneWidget);
      await tester.tap(importBtn);
      await tester.pumpAndSettle();

      expect(find.byKey(const ValueKey('room-placement-hud')), findsOneWidget);
      expect(find.textContaining('Living'), findsWidgets);

      // 2. Rotate via HUD buttons and click canvas center to commit Living.
      await tester.tap(find.byKey(const ValueKey('room-rotate-ccw')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('room-rotate-cw')));
      await tester.pumpAndSettle();

      final canvas = find.byKey(const ValueKey('plan-input'));
      final center = tester.getCenter(canvas);
      await tester.tapAt(center);
      await tester.pumpAndSettle();

      // HUD closes after commit and status reports placed area.
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(find.textContaining('Placed Living (14.00 m²)'), findsOneWidget);

      // Zoom out once so there is plenty of canvas space east of Living for dragging Bedroom.
      await tester.tap(find.byTooltip('Zoom out'));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Zoom out'));
      await tester.pumpAndSettle();

      // 3. Import Bedroom, move mouse to the east side of Living -> snaps to door, then click!
      await tester.tap(importBtn);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('room-placement-hud')), findsOneWidget);

      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: center);
      await tester.pump();
      // Compute Bedroom's exact door-adjacent target in world mm using the active PlanPainter viewport.
      final paintWidget = tester
          .widgetList<CustomPaint>(find.byType(CustomPaint))
          .firstWhere((cp) => cp.painter is PlanPainter);
      final painter = paintWidget.painter! as PlanPainter;
      final canvasRect = tester.getRect(canvas);
      // Living's derived room centroid is right at Living's centre!
      final livingCenterMm = painter.derived.rooms.first.labelAnchorMm!;
      // Living half-width 2000 + east wall 200 + Bedroom half-width 1600 = +3800 mm east (+40 mm offset to prove magnetic snap!).
      final bedroomTargetScreen =
          canvasRect.topLeft +
          painter.toScreen(livingCenterMm + const Offset(3840, 20));
      expect(canvasRect.contains(bedroomTargetScreen), isTrue);
      await mouse.moveTo(bedroomTargetScreen);
      await tester.pumpAndSettle();
      expect(
        find.textContaining('Snapped to opening'),
        findsOneWidget,
        reason: 'Dragging Bedroom east of Living should snap door-to-door',
      );
      await tester.tapAt(bedroomTargetScreen);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(
        find.textContaining(
          'Placed Bedroom (11.20 m² · 1 shared wall · 1 matched opening)',
        ),
        findsOneWidget,
      );

      // 4. Undo Bedroom in ONE single step via Undo button -> restores 1 room!
      await tester.tap(find.byTooltip('Undo'));
      await tester.pumpAndSettle();
      final afterUndoPainter = tester
          .widgetList<CustomPaint>(find.byType(CustomPaint))
          .firstWhere((cp) => cp.painter is PlanPainter)
          .painter! as PlanPainter;
      expect(afterUndoPainter.derived.rooms.length, 1);

      // 5. Import a 3rd room, toggle Snap OFF, and cancel cleanly via HUD Cancel.
      await tester.tap(importBtn);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('room-snap-toggle')));
      await tester.pumpAndSettle();
      expect(find.text('Snap: OFF'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('room-placement-cancel')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(find.textContaining('Cancelled room placement'), findsOneWidget);
    });
  });
}
