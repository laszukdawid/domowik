import 'dart:async';
import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';
import 'dart:typed_data';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/core/domowik_core.dart' show CoreReply;
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/room_placement.dart';
import 'package:domowik_editor/sha256.dart';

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

/// A one-triangle GLB, 0.8 x 0.9 x 0.5 m, with CC BY provenance.
Uint8List _glb() {
  final positions = Float32List.fromList([0, 0, 0, 0.8, 0, 0, 0, 0.9, 0.5]);
  final bin = positions.buffer.asUint8List();
  final json = jsonEncode({
    'asset': {
      'version': '2.0',
      'copyright': '2026 A. Maker',
      'extras': {'license': 'CC-BY-4.0', 'credit': 'Armchair by A. Maker'},
    },
    'buffers': [
      {'byteLength': bin.length},
    ],
    'bufferViews': [
      {'buffer': 0, 'byteLength': bin.length},
    ],
    'accessors': [
      {'bufferView': 0, 'componentType': 5126, 'count': 3, 'type': 'VEC3'},
    ],
    'meshes': [
      {
        'primitives': [
          {
            'attributes': {'POSITION': 0},
          },
        ],
      },
    ],
    'nodes': [
      {'mesh': 0},
    ],
    'scenes': [
      {
        'nodes': [0],
      },
    ],
    'scene': 0,
  });
  final text = utf8.encode(json);
  final jsonLength = (text.length + 3) & ~3;
  final total = 12 + 8 + jsonLength + 8 + bin.length;
  final out = ByteData(total);
  var at = 0;
  void u32(int v) {
    out.setUint32(at, v, Endian.little);
    at += 4;
  }

  u32(0x46546C67);
  u32(2);
  u32(total);
  u32(jsonLength);
  u32(0x4E4F534A);
  final bytes = out.buffer.asUint8List();
  bytes.setRange(at, at + text.length, text);
  bytes.fillRange(at + text.length, at + jsonLength, 0x20);
  at += jsonLength;
  u32(bin.length);
  u32(0x004E4942);
  bytes.setRange(at, at + bin.length, bin);
  return bytes;
}

String _digestOf(Uint8List bytes) =>
    'sha256:${sha256(bytes).map((b) => b.toRadixString(16).padLeft(2, '0')).join()}';

Map<String, Object?> _item(String name, String digest, double x) => {
  'name': name,
  'digest': digest,
  'dimensionsMm': [800.0, 500.0, 900.0],
  'placement': {
    'kind': 'floor',
    'positionMm': [x, 1500.0],
  },
};

/// The real core, remembering the plan it edits and every request.
class _RecordingCore extends FfiCore {
  _RecordingCore(super.bridge);
  int? handle;
  final List<Map> edits = [];

  @override
  CoreReply edit(int handle, String request) {
    this.handle = handle;
    edits.add(jsonDecode(request) as Map);
    return super.edit(handle, request);
  }

  Map library() => jsonDecode(assets(handle!, '{"kind":"list"}').text!) as Map;
}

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
        () =>
            RoomFragmentSource.parseBytes('empty.domo-room.json', Uint8List(0)),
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

      expect(
        () => RoomFragmentSource.parseBytes(
          'float_ver.domo-room.json',
          _encodeFragment({'schemaVersion': 2.0}),
        ),
        throwsFormatException,
      );

      final v2 = {
        ..._rectFragment(name: 'Studio', widthMm: 4000, heightMm: 3500),
        'schemaVersion': 2,
        'floorFinish': 'wood-oak',
        'items': [
          {
            'name': 'Rug',
            'role': 'rug',
            'dimensionsMm': [2400.0, 1700.0, 12.0],
            'placement': {
              'kind': 'floorSurface',
              'positionMm': [2000.0, 1750.0],
              'thicknessMm': 12.0,
            },
          },
        ],
      };
      final srcV2 = RoomFragmentSource.parseBytes(
        'studio.domo-room.json',
        _encodeFragment(v2),
      );
      expect(srcV2.name, 'Studio');
      expect(srcV2.itemCount, 1);

      final v3 = {
        ...v2,
        'schemaVersion': 3,
        'floorFinishZones': [
          {
            'verticesMm': [
              [0.0, 0.0],
              [2000.0, 0.0],
              [2000.0, 1500.0],
              [0.0, 1500.0],
            ],
            'finish': {'pattern': 'ceramic-tile', 'baseColor': '#DCD8CE'},
          },
        ],
      };
      final srcV3 = RoomFragmentSource.parseBytes(
        'kitchen_v3.domo-room.json',
        _encodeFragment(v3),
      );
      expect(srcV3.name, 'Studio');
      expect(srcV3.itemCount, 1);
    });

    test('normalizes rotation angles into [0, 360)', () {
      expect(normalizeRoomRotationDeg(0), 0);
      expect(normalizeRoomRotationDeg(90), 90);
      expect(normalizeRoomRotationDeg(-90), 270);
      expect(normalizeRoomRotationDeg(450), 90);
      expect(normalizeRoomRotationDeg(double.nan), 0);
    });

    test('parses RoomPreviewState valid and refused responses', () {
      final valid = RoomPreviewState.fromJson({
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
      }, roomName: 'Study');
      expect(valid.valid, isTrue);
      expect(valid.snappedTo, RoomSnapTarget.opening);
      expect(valid.snapLabel, 'Snapped to opening');
      expect(valid.matchedOpeningsCount, 1);
      expect(
        valid.commitStatusSummary,
        'Placed Study (9.00 m² · 1 shared wall · 1 matched opening)',
      );

      final refused = RoomPreviewState.fromJson({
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
      }, roomName: 'Overlap');
      expect(refused.valid, isFalse);
      expect(refused.shortError, 'target region is already enclosed');

      // Matched opening residuals + thickness-adoption warning + sameResolvedPlacement.
      final withResiduals = RoomPreviewState.fromJson({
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
            'startJambResidualMm': -10.0,
            'endJambResidualMm': 10.0,
            'widthDiffMm': -20.0,
          },
        ],
        'report': {
          'warnings': [
            'wall 3 adopted existing host wall thickness (200 mm vs 120 mm)',
          ],
        },
      }, roomName: 'Study');
      expect(
        withResiduals.apertureResidualsSummary,
        'Matched door (jamb 10 mm, width -20 mm)',
      );
      expect(
        withResiduals.primaryWarning,
        contains('adopted existing host wall thickness'),
      );
      expect(withResiduals.sameResolvedPlacement(valid), isTrue);
      expect(withResiduals.sameResolvedPlacement(refused), isFalse);
    });

    test(
      'validatedSameOriginRelativePath accepts only safe relative paths',
      () {
        expect(
          validatedSameOriginRelativePath('/room-source/'),
          '/room-source/',
        );
        expect(validatedSameOriginRelativePath('/a/b?x=1'), '/a/b?x=1');
        expect(
          validatedSameOriginRelativePath('https://evil.example/'),
          isNull,
        );
        expect(validatedSameOriginRelativePath('//evil.example/'), isNull);
        expect(validatedSameOriginRelativePath('/../etc/passwd'), isNull);
        expect(validatedSameOriginRelativePath('relative/path'), isNull);
        expect(validatedSameOriginRelativePath('/bad\\path'), isNull);
        expect(validatedSameOriginRelativePath(''), isNull);
      },
    );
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

    testWidgets(
      'imports, previews, rotates, snaps, places, and undoes rooms via UI',
      (tester) async {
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

        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsOneWidget,
        );
        expect(find.textContaining('Living'), findsWidgets);

        // 2. Rotate via HUD buttons and click canvas center to commit Living.
        await tester.tap(find.byKey(const ValueKey('room-rotate-ccw')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-rotate-cw')));
        await tester.pumpAndSettle();

        final canvas = find.byKey(const ValueKey('plan-input'));
        final initialPainter =
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;
        final ghostPos =
            tester.getTopLeft(canvas) + initialPainter.toScreen(Offset.zero);
        final center = tester.getCenter(canvas);
        await tester.tapAt(ghostPos);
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
        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsOneWidget,
        );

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
            painter.toScreen(livingCenterMm + const Offset(4000, 20));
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
        final afterUndoPainter =
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;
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
      },
    );

    testWidgets(
      'supports live Shift override, right-click rotation, touch preview-before-confirm, residuals HUD, and stale picker guard',
      (tester) async {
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
        // Bedroom has 880 mm door (20 mm narrower than Living's 900 mm door)
        // and 120 mm walls (vs Living's 200 mm) so HUD displays both jamb/width
        // residuals and host wall thickness adoption warning!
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
                'nearJambMm': 1410.0,
                'widthMm': 880.0,
                'heightMm': 2050.0,
                'sillMm': 0.0,
              },
            ],
          ),
        );
        final delayedPicker = Completer<(String, Uint8List)?>();
        var pickCall = 0;

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              bridgeLoader: () => FfiCore(bridge),
              roomFragmentPicker: () {
                pickCall++;
                if (pickCall == 1) {
                  return Future.value(('living.domo-room.json', livingBytes));
                }
                if (pickCall == 2) {
                  return Future.value(('bedroom.domo-room.json', bedroomBytes));
                }
                return delayedPicker.future;
              },
            ),
          ),
        );
        await tester.pumpAndSettle();

        final importBtn = find.byKey(const ValueKey('tool-import-room'));
        final canvas = find.byKey(const ValueKey('plan-input'));

        // 1. Place Living using touch preview-before-confirm + HUD Place button!
        await tester.tap(importBtn);
        await tester.pumpAndSettle();
        final canvasRect = tester.getRect(canvas);
        final offsetPoint = canvasRect.center + const Offset(120, 40);
        // First touch tap at a new point moves the ghost without blindly committing.
        await tester.tapAt(offsetPoint);
        await tester.pumpAndSettle();
        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsOneWidget,
          reason: 'First touch tap at a new position should preview before committing',
        );
        // Pressing R once on the focused canvas rotates +90° (NOT 180°!).
        await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
        await tester.pumpAndSettle();
        final rotatedPainter =
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;
        expect(
          rotatedPainter.roomPreview?.resolvedPlacement['rotationDeg'],
          90.0,
          reason:
              'Single R keypress must rotate once (+90°), not double-dispatch',
        );
        // Shift+R rotates -90° back to 0°.
        await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
        await tester.sendKeyEvent(LogicalKeyboardKey.keyR);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
        await tester.pumpAndSettle();
        final unrotatedPainter =
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;
        expect(
          unrotatedPainter.roomPreview?.resolvedPlacement['rotationDeg'],
          0.0,
        );

        // Right-click rotates +90° (4x returns to 0°) without opening context menu.
        final rClick = await tester.createGesture(
          kind: PointerDeviceKind.mouse,
          buttons: kSecondaryMouseButton,
        );
        for (var i = 0; i < 4; i++) {
          await rClick.down(offsetPoint);
          await rClick.up();
          await tester.pump();
        }
        await rClick.removePointer();
        await tester.pumpAndSettle();
        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsOneWidget,
        );

        // Confirm via HUD Place button.
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
        expect(find.textContaining('Placed Living (14.00 m²)'), findsOneWidget);

        // Zoom out twice so east of Living is visible.
        await tester.tap(find.byTooltip('Zoom out'));
        await tester.pumpAndSettle();
        await tester.tap(find.byTooltip('Zoom out'));
        await tester.pumpAndSettle();

        // 2. Import Bedroom, hover near Living's door -> snaps to opening & shows
        //    jamb/width residuals + thickness warning in HUD.
        await tester.tap(importBtn);
        await tester.pumpAndSettle();
        final painter =
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;
        final livingCenterMm = painter.derived.rooms.first.labelAnchorMm!;
        final bedroomTargetScreen =
            canvasRect.topLeft +
            painter.toScreen(livingCenterMm + const Offset(4000, 20));
        final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
        await mouse.addPointer(location: canvasRect.center);
        await mouse.moveTo(bedroomTargetScreen);
        await tester.pumpAndSettle();
        expect(find.textContaining('Snapped to opening'), findsOneWidget);
        expect(
          find.byKey(const ValueKey('room-placement-details')),
          findsOneWidget,
        );
        expect(find.textContaining('Matched door'), findsOneWidget);

        // Hold Shift -> immediately switches ghost to Free placement; release Shift -> back to Snapped to opening!
        await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
        await tester.pumpAndSettle();
        expect(find.textContaining('Free placement'), findsOneWidget);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
        await tester.pumpAndSettle();
        expect(find.textContaining('Snapped to opening'), findsOneWidget);

        // Press Shift and click BEFORE pumping a frame: the Shift pose has NOT
        // painted yet, so the click must update the ghost rather than committing!
        await tester.sendKeyDownEvent(LogicalKeyboardKey.shiftLeft);
        await mouse.down(bedroomTargetScreen);
        await mouse.up();
        await tester.sendKeyUpEvent(LogicalKeyboardKey.shiftLeft);
        await tester.pumpAndSettle();
        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsOneWidget,
          reason: 'Clicking before a Shift-changed ghost has painted must not commit',
        );

        // Cancel cleanly.
        await tester.tap(find.byKey(const ValueKey('room-placement-cancel')));
        await tester.pumpAndSettle();

        // 3. Delayed picker that resolves after starting New Plan is ignored (generation guard).
        await tester.tap(importBtn);
        await tester.pump();
        await tester.tap(find.byKey(const ValueKey('plan-file-menu')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('plan-menu-new')));
        await tester.pumpAndSettle();
        // Confirm discarding unsaved changes so the plan is actually replaced.
        final dontSaveBtn = find.text("Don't save");
        expect(dontSaveBtn, findsOneWidget);
        await tester.tap(dontSaveBtn);
        await tester.pumpAndSettle();
        delayedPicker.complete(('late.domo-room.json', livingBytes));
        await tester.pumpAndSettle();
        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsNothing,
          reason: 'Stale async picker must not enter room placement on a replaced plan',
        );
      },
    );

    testWidgets(
      'hosted room drafts dialog lists, refreshes, opens safe source, places onto live plan, and deletes',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1440, 960));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final client = _FakeRoomDraftClient({
          'd-1': (
            const HostedRoomDraftSummary(
              id: 'd-1',
              name: 'Hosted Kitchen',
              vertexCount: 4,
              openingCount: 1,
              clearAreaM2: 12.0,
              createdAt: '2026-12-04T00:00:00Z',
              expiresAt: '2026-12-11T00:00:00Z',
            ),
            _rectFragment(
              name: 'Hosted Kitchen',
              widthMm: 4000,
              heightMm: 3000,
              thicknessMm: 150,
              openings: [
                {
                  'kind': 'door',
                  'wallIndex': 0,
                  'nearJambMm': 1000.0,
                  'widthMm': 900.0,
                  'heightMm': 2050.0,
                  'sillMm': 0.0,
                },
              ],
            ),
          ),
        });

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              bridgeLoader: () => FfiCore(bridge),
              accountClient: client,
            ),
          ),
        );
        await tester.pumpAndSettle();

        // On session restore, Scan room + ready pill sit in Row 1 with the
        // live hosted draft count.
        expect(find.text('Scan room'), findsOneWidget);
        expect(find.text('1 ready'), findsOneWidget);
        expect(
          find.descendant(
            of: find.byKey(const ValueKey('header-top-row')),
            matching: find.byKey(const ValueKey('tool-scan-room')),
          ),
          findsOneWidget,
        );
        await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
        await tester.pumpAndSettle();
        expect(client.openedSources, hasLength(1));
        expect(
          client.openedSources.single,
          startsWith('/external-source/?launchToken='),
        );
        client.openedSources.clear();

        // Another same-origin tab publishing a draft updates the ready pill live.
        client.drafts['d-2'] = (
          const HostedRoomDraftSummary(
            id: 'd-2',
            name: 'Hosted Hallway',
            vertexCount: 4,
            openingCount: 1,
            clearAreaM2: 6.0,
            createdAt: '2026-12-05T00:00:00Z',
            expiresAt: '2026-12-12T00:00:00Z',
          ),
          _rectFragment(
            name: 'Hosted Hallway',
            widthMm: 3000,
            heightMm: 2000,
            thicknessMm: 120,
          ),
        );
        client.notifyChange();
        await tester.pumpAndSettle();
        expect(find.text('2 ready'), findsOneWidget);
        expect(find.textContaining('2 scanned rooms ready'), findsWidgets);

        // Click ready pill while signed in -> opens Scanned rooms dialog.
        await tester.tap(find.byKey(const ValueKey('tool-ready-rooms')));
        await tester.pumpAndSettle();
        expect(
          find.byKey(const ValueKey('room-drafts-dialog')),
          findsOneWidget,
        );
        expect(find.text('Hosted Kitchen'), findsOneWidget);
        expect(find.text('Hosted Hallway'), findsOneWidget);

        // Open same-origin room source button works and receives validated relative path with launchToken.
        await tester.tap(find.byKey(const ValueKey('room-draft-open-source')));
        await tester.pumpAndSettle();
        expect(client.openedSources, hasLength(1));
        expect(
          client.openedSources.single,
          startsWith('/external-source/?launchToken='),
        );

        // Click Place -> closes dialog and enters room placement on the live plan.
        await tester.tap(find.byKey(const ValueKey('room-draft-place-d-1')));
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('room-drafts-dialog')), findsNothing);
        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsOneWidget,
        );
        expect(find.textContaining('Hosted Kitchen'), findsWidgets);

        // Confirm placement via HUD Place button -> places room atomically.
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
        expect(find.textContaining('Placed Hosted Kitchen'), findsOneWidget);

        // Reopen dialog -> draft is still retained until explicitly deleted.
        await tester.tap(find.byKey(const ValueKey('tool-ready-rooms')));
        await tester.pumpAndSettle();
        expect(find.text('Hosted Kitchen'), findsOneWidget);
        await tester.tap(find.byKey(const ValueKey('room-draft-delete-d-1')));
        await tester.pumpAndSettle();
        expect(find.text('Hosted Kitchen'), findsNothing);
        expect(find.text('1 ready'), findsOneWidget);
      },
    );

    testWidgets(
      'a hosted draft embeds its item models on Place and stores nothing on Cancel',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1440, 960));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final chair = _glb();
        final chairDigest = _digestOf(chair);
        final lampDigest = 'sha256:${'ab' * 32}';
        final client = _FakeRoomDraftClient(
          {
            'd-1': (
              const HostedRoomDraftSummary(
                id: 'd-1',
                name: 'Hosted Den',
                vertexCount: 4,
                openingCount: 0,
                clearAreaM2: 12.0,
                createdAt: '2026-12-04T00:00:00Z',
                expiresAt: '2026-12-11T00:00:00Z',
              ),
              {
                ..._rectFragment(
                  name: 'Hosted Den',
                  widthMm: 4000,
                  heightMm: 3000,
                ),
                'schemaVersion': 2,
                'items': [
                  _item('Armchair', chairDigest, 1000),
                  _item('Lamp', lampDigest, 2000),
                  _item('Second armchair', chairDigest, 3000),
                ],
              },
            ),
          },
          models: {chairDigest.substring('sha256:'.length): chair},
        );
        final core = _RecordingCore(bridge);

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(bridgeLoader: () => core, accountClient: client),
          ),
        );
        await tester.pumpAndSettle();

        Future<void> startPlacing() async {
          await tester.tap(find.byKey(const ValueKey('tool-ready-rooms')));
          await tester.pumpAndSettle();
          await tester.tap(find.byKey(const ValueKey('room-draft-place-d-1')));
          await tester.pumpAndSettle();
          expect(
            find.byKey(const ValueKey('room-placement-hud')),
            findsOneWidget,
          );
        }

        // Each digest is asked for once, with the draft's id.
        await startPlacing();
        expect(client.assetRequests, [
          ('d-1', chairDigest.substring(7)),
          ('d-1', lampDigest.substring(7)),
        ]);
        await tester.tap(find.byKey(const ValueKey('room-placement-cancel')));
        await tester.pumpAndSettle();
        expect(core.edits.where((e) => e['kind'] == 'placeRoom'), isEmpty);

        await startPlacing();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();
        final placed = core.edits.singleWhere((e) => e['kind'] == 'placeRoom');
        expect((placed['assets'] as Map).keys, [chairDigest]);
        expect(find.textContaining('Placed Hosted Den'), findsOneWidget);
        expect(
          find.textContaining('1 item model unavailable, shown as boxes'),
          findsOneWidget,
        );

        final library = core.library();
        final model = (library['models'] as List).singleWhere(
          (m) => m['digest'] == chairDigest,
        );
        expect(model['name'], 'Armchair');
        final digests = [
          for (final i in library['instances'] as List) i['digest'] as String,
        ];
        expect(digests.where((d) => d == chairDigest), hasLength(2));
        expect(digests.where((d) => d == placeholderModelDigest), hasLength(1));
        expect(digests, isNot(contains(lampDigest)));

        // A hosted save writes the same package, models included.
        final encoded = core.encode(core.handle!);
        final reopened = core.openBytes(encoded.bytes!);
        expect(reopened.handle, isNonZero);
        final again = jsonDecode(
          core.assets(reopened.handle, '{"kind":"list"}').text!,
        ) as Map;
        expect(
          (again['models'] as List).map((m) => m['digest']),
          contains(chairDigest),
        );
        core.close(reopened.handle);
      },
    );

    testWidgets(
      'Room chip lazily restores a session signed in from another tab before falling back to local file picker',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1440, 960));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final client = _FakeRoomDraftClient({
          'd-1': (
            const HostedRoomDraftSummary(
              id: 'd-1',
              name: 'Late Sign-In Study',
              vertexCount: 4,
              openingCount: 2,
              clearAreaM2: 15.0,
              createdAt: '2026-12-05T00:00:00Z',
              expiresAt: '2026-12-12T00:00:00Z',
            ),
            _rectFragment(
              name: 'Late Sign-In Study',
              widthMm: 5000,
              heightMm: 3000,
              thicknessMm: 120,
            ),
          ),
        }, initiallySignedIn: false);

        var localPickerCalled = false;
        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              bridgeLoader: () => FfiCore(bridge),
              accountClient: client,
              roomFragmentPicker: () async {
                localPickerCalled = true;
                return null;
              },
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('tool-import-room')), findsOneWidget);

        // User signs in on another tab; clicking Room restores the session and
        // opens the Hosted Room Drafts dialog instead of the local file picker.
        client.signedIn = true;
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        expect(localPickerCalled, isFalse);
        expect(
          find.byKey(const ValueKey('room-drafts-dialog')),
          findsOneWidget,
        );
        expect(find.text('Late Sign-In Study'), findsOneWidget);
      },
    );

    test('guided doorway hint helpers pick open exterior door and align opposite face', () {
      const roomA = [
        Offset(0, 0),
        Offset(4000, 0),
        Offset(4000, 3000),
        Offset(0, 3000),
      ];
      const roomB = [
        Offset(4000, 0),
        Offset(8000, 0),
        Offset(8000, 3000),
        Offset(4000, 3000),
      ];
      const sharedDoor = DoorwayHintTarget(
        id: 'door-shared',
        hostWallStart: Offset(4000, 0),
        hostWallEnd: Offset(4000, 3000),
        hostWallThicknessMm: 150,
        midpointMm: Offset(4000, 1500),
        isNewlyCreated: true,
      );
      const exteriorDoor = DoorwayHintTarget(
        id: 'door-exterior',
        hostWallStart: Offset(0, 0),
        hostWallEnd: Offset(4000, 0),
        hostWallThicknessMm: 150,
        midpointMm: Offset(1450, 0),
        isNewlyCreated: true,
      );
      final picked = pickOpenDoorwayHint(
        doors: const [sharedDoor, exteriorDoor],
        existingRooms: const [
          RoomFootprintPolygon(outer: roomA),
          RoomFootprintPolygon(outer: roomB),
        ],
        placedRoomRing: roomA,
      );
      expect(picked, 'door-exterior');

      // Door bounded on both sides by mapped rooms is never recommended and
      // yields no initial poses.
      expect(
        pickOpenDoorwayHint(
          doors: const [sharedDoor],
          existingRooms: const [
            RoomFootprintPolygon(outer: roomA),
            RoomFootprintPolygon(outer: roomB),
          ],
          placedRoomRing: roomA,
        ),
        isNull,
      );

      final frag = RoomFragmentSource.parseBytes(
        'Hallway.domo-room.json',
        Uint8List.fromList(
          utf8.encode(
            jsonEncode(
              _rectFragment(
                name: 'Hallway',
                widthMm: 4000,
                heightMm: 2000,
                thicknessMm: 150,
                openings: const [
                  {
                    'kind': 'door',
                    'wallIndex': 0,
                    'nearJambMm': 1000.0,
                    'widthMm': 900.0,
                    'heightMm': 2050.0,
                    'sillMm': 0.0,
                  },
                ],
              ),
            ),
          ),
        ),
      );
      expect(
        computeDoorwayHintInitialPoses(
          fragment: frag,
          doorway: sharedDoor,
          existingRooms: const [
            RoomFootprintPolygon(outer: roomA),
            RoomFootprintPolygon(outer: roomB),
          ],
        ),
        isEmpty,
      );

      // Courtyard hole inside a wrapping room counts as unoccupied space.
      const wrappingOuter = [
        Offset(-2000, -2000),
        Offset(6000, -2000),
        Offset(6000, 5000),
        Offset(-2000, 5000),
      ];
      const courtyardHole = [
        Offset(0, -1500),
        Offset(4000, -1500),
        Offset(4000, 0),
        Offset(0, 0),
      ];
      final poses = computeDoorwayHintInitialPoses(
        fragment: frag,
        doorway: exteriorDoor,
        existingRooms: const [
          RoomFootprintPolygon(outer: wrappingOuter, holes: [courtyardHole]),
        ],
      );
      expect(poses, isNotEmpty);
      expect(poses.first.rotationDeg, closeTo(180.0, 0.5));
      expect(poses.first.cursorMm.dy, lessThan(0));
    });
  });
}

class _FakeRoomDraftClient
    implements
        AccountClient,
        HostedRoomDraftClient,
        HostedRoomDraftAssetClient,
        RoomDraftChangeSource {
  _FakeRoomDraftClient(
    this.drafts, {
    bool initiallySignedIn = true,
    this.models = const {},
  }) : signedIn = initiallySignedIn;

  final Map<String, (HostedRoomDraftSummary, Map<String, Object?>)> drafts;

  /// Item models the server holds, by 64-hex digest.
  final Map<String, Uint8List> models;
  final List<(String, String)> assetRequests = [];
  final List<String> openedSources = [];
  final List<void Function()> _listeners = [];
  bool signedIn;

  void notifyChange() {
    for (final listener in List<void Function()>.of(_listeners)) {
      listener();
    }
  }

  @override
  void Function() subscribeRoomDraftChanges(void Function() onChange) {
    _listeners.add(onChange);
    return () => _listeners.remove(onChange);
  }

  @override
  ServerEndpoint get server => ServerEndpoint('https://planner.example');

  @override
  bool get signInLeavesEditor => false;

  @override
  Future<AccountSession?> restore() async =>
      signedIn ? const AccountSession(token: 'csrf-1') : null;

  @override
  Future<AccountSession?> signIn() async =>
      const AccountSession(token: 'csrf-1');

  @override
  Future<void> signOut(AccountSession session) async {}

  @override
  Future<AccountProfile> profile(AccountSession session) async =>
      const AccountProfile(email: 'user@example.com', plans: []);

  @override
  Future<HostedRoomDraftList> listRoomDrafts(AccountSession session) async =>
      HostedRoomDraftList(
        drafts: [for (final entry in drafts.values) entry.$1],
        source: const HostedRoomDraftSource(
          enabled: true,
          launchPath: '/external-source/',
          label: 'Launch Room Source',
        ),
      );

  @override
  Future<HostedRoomDraftDetail> getRoomDraft(
    AccountSession session,
    String draftId,
  ) async {
    final found = drafts[draftId];
    if (found == null)
      throw const AccountException('not found', statusCode: 404);
    return HostedRoomDraftDetail(summary: found.$1, fragment: found.$2);
  }

  @override
  Future<Uint8List?> getRoomDraftAsset(
    AccountSession session,
    String draftId,
    String hex,
  ) async {
    assetRequests.add((draftId, hex));
    return models[hex];
  }

  @override
  Future<void> deleteRoomDraft(AccountSession session, String draftId) async {
    drafts.remove(draftId);
  }

  @override
  Future<bool> openSameOriginRoomSource(String relativePath) async {
    openedSources.add(relativePath);
    return true;
  }
}
