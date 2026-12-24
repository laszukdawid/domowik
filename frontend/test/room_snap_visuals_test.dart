import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/plan_viewport.dart';
import 'package:domowik_editor/room_placement.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

RoomPreviewState _doorwaySnapPreview() => RoomPreviewState.fromJson({
  'valid': true,
  'snappedTo': 'opening',
  'resolvedPlacement': {
    'mode': 'attachOpening',
    'fragmentOpeningIndex': 0,
    'hostOpeningId': '00000000-0000-0000-0000-000000000010',
  },
  'clearRingMm': [
    [4200, 0],
    [7400, 0],
    [7400, 3500],
    [4200, 3500],
  ],
  'ghostOpenings': [
    {
      'fragmentOpeningIndex': 0,
      'kind': 'door',
      'startMm': [4200, 1200],
      'endMm': [4200, 2100],
      'matchedExisting': true,
    },
  ],
  'report': {
    'finalFace': {
      'outerMm': [
        [4200, 0],
        [7400, 0],
        [7400, 3500],
        [4200, 3500],
      ],
      'areaM2': 11.2,
    },
    'finalWalls': [
      {
        'id': 'host-east',
        'originWallId': 'host-east',
        'startMm': [4100, 0],
        'endMm': [4100, 3500],
        'thicknessMm': 200.0,
        'isNew': false,
      },
      {
        'id': 'new-south',
        'startMm': [4100, -60],
        'endMm': [7460, -60],
        'thicknessMm': 120.0,
        'isNew': true,
      },
    ],
    'reusedHostWallIds': ['host-east'],
    'openings': [
      {'status': 'matchedExisting'},
    ],
    'roomSeedMm': [5800, 1750],
    'enclosedAreaM2': 11.2,
  },
}, roomName: 'Bedroom');

RoomPreviewState _wallFaceSnapPreview() => RoomPreviewState.fromJson({
  'valid': true,
  'snappedTo': 'wall',
  'resolvedPlacement': {
    'mode': 'attachWall',
    'fragmentWallIndex': 3,
    'hostWallId': 'host-corridor',
    'align': 'center',
    'slideMm': 0.0,
  },
  'clearRingMm': [
    [4200, 2000],
    [7200, 2000],
    [7200, 5000],
    [4200, 5000],
  ],
  'report': {
    'finalFace': {
      'outerMm': [
        [4200, 2000],
        [7200, 2000],
        [7200, 5000],
        [4200, 5000],
      ],
      'areaM2': 9.0,
    },
    'finalWalls': [
      // Long 10 m corridor wall that should clip down to the 3 m overlap [2000, 5000].
      {
        'id': 'host-seg-1',
        'originWallId': 'host-corridor',
        'startMm': [4100, 0],
        'endMm': [4100, 10000],
        'thicknessMm': 200.0,
        'isNew': false,
      },
      {
        'id': 'new-north',
        'startMm': [4100, 5060],
        'endMm': [7260, 5060],
        'thicknessMm': 120.0,
        'isNew': true,
      },
    ],
    'reusedHostWallIds': ['host-corridor'],
    'roomSeedMm': [5700, 3500],
    'enclosedAreaM2': 9.0,
  },
}, roomName: 'Bath');

RoomPreviewState _freePreview({String? snapWarning}) =>
    RoomPreviewState.fromJson({
      'valid': true,
      'snappedTo': 'none',
      'resolvedPlacement': {
        'mode': 'free',
        'positionMm': [2000, 2000],
        'rotationDeg': 0.0,
        'anchor': 'bboxCenter',
      },
      'clearRingMm': [
        [500, 500],
        [3500, 500],
        [3500, 3500],
        [500, 3500],
      ],
      'report': {
        'finalFace': {
          'outerMm': [
            [500, 500],
            [3500, 500],
            [3500, 3500],
            [500, 3500],
          ],
          'areaM2': 9.0,
        },
        'roomSeedMm': [2000, 2000],
        'enclosedAreaM2': 9.0,
      },
      if (snapWarning != null) 'snapWarning': snapWarning,
    }, roomName: 'Office');

RoomPreviewState _invalidPreview() => RoomPreviewState.fromJson({
  'valid': false,
  'snappedTo': 'none',
  'resolvedPlacement': {
    'mode': 'free',
    'positionMm': [2000, 2000],
    'rotationDeg': 0.0,
    'anchor': 'bboxCenter',
  },
  'clearRingMm': [
    [500, 500],
    [3500, 500],
    [3500, 3500],
    [500, 3500],
  ],
  'error': 'space-already-enclosed: target region is already enclosed',
}, roomName: 'Overlap');

Future<ByteData> _rasterize(
  PlanPainter painter, {
  Size size = const Size(500, 360),
}) async {
  final recorder = ui.PictureRecorder();
  final canvas = Canvas(recorder)..drawColor(Colors.white, BlendMode.src);
  painter.paint(canvas, size);
  final picture = recorder.endRecording();
  final image = await picture.toImage(size.width.round(), size.height.round());
  final bytes = await image.toByteData();
  image.dispose();
  picture.dispose();
  return bytes!;
}

bool _hasEmeraldPixel(ByteData bytes) {
  for (var i = 0; i < bytes.lengthInBytes; i += 4) {
    final r = bytes.getUint8(i);
    final g = bytes.getUint8(i + 1);
    final b = bytes.getUint8(i + 2);
    // Distinct emerald/green dominance (g well above r and clearly green).
    if (g >= 110 && g - r >= 45 && g >= b) {
      return true;
    }
  }
  return false;
}

bool _hasAmberPixel(ByteData bytes) {
  for (var i = 0; i < bytes.lengthInBytes; i += 4) {
    final r = bytes.getUint8(i);
    final g = bytes.getUint8(i + 1);
    final b = bytes.getUint8(i + 2);
    // Warm amber dominance (high r, mid g, low b).
    if (r >= 170 && g >= 95 && g <= 190 && b <= 65 && r - b >= 120) {
      return true;
    }
  }
  return false;
}

bool _isAllWhite(ByteData bytes) {
  for (var i = 0; i < bytes.lengthInBytes; i += 4) {
    if (bytes.getUint8(i) != 255 ||
        bytes.getUint8(i + 1) != 255 ||
        bytes.getUint8(i + 2) != 255) {
      return false;
    }
  }
  return true;
}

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
  group('Room snap classification, badges & join geometry', () {
    test('classifies doorway snap and projects doorway onto shared wall centerline', () {
      final preview = _doorwaySnapPreview();
      expect(preview.isSnapped, isTrue);
      expect(preview.snapVisualState, RoomSnapVisualState.doorwaySnap);
      expect(preview.canvasSnapBadgeLabel, 'Doorways aligned');

      final join = preview.resolveSnapJoinVisual();
      expect(join, isNotNull);
      expect(join!.kind, RoomFusionKind.doorway);
      // Projected from clear face x=4200 onto host-east centerline x=4100.
      expect(join.primarySegment.startMm.dx, closeTo(4100, 1e-3));
      expect(join.primarySegment.endMm.dx, closeTo(4100, 1e-3));
      expect(join.primarySegment.midpointMm, const Offset(4100, 1650));
      expect(join.primarySegment.thicknessMm, 200.0);
      // Inward normal points +X into Bedroom (roomSeed x=5800).
      expect(join.primarySegment.inwardNormalMm!.dx, greaterThan(0.99));

      final pulse = RoomCommitPulse.fromCommittedPreview(preview);
      expect(pulse, isNotNull);
      expect(pulse!.kind, RoomFusionKind.doorway);
      expect(pulse.progress, 0.0);
      expect(pulse.copyWithProgress(0.5).progress, 0.5);
    });

    test(
      'uses window-accurate badge when all matched openings are windows',
      () {
        final windowSnap = RoomPreviewState.fromJson({
          'valid': true,
          'snappedTo': 'opening',
          'resolvedPlacement': {
            'mode': 'attachOpening',
            'fragmentOpeningIndex': 0,
            'hostOpeningId': '00000000-0000-0000-0000-000000000099',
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
              'kind': 'window',
              'startMm': [0, 800],
              'endMm': [0, 1800],
              'matchedExisting': true,
            },
          ],
        }, roomName: 'Sunroom');
        expect(windowSnap.snapVisualState, RoomSnapVisualState.doorwaySnap);
        expect(windowSnap.canvasSnapBadgeLabel, 'Openings aligned');
      },
    );

    test(
      'classifies wall-face snap and clips shared wall span to room overlap',
      () {
        final preview = _wallFaceSnapPreview();
        expect(preview.isSnapped, isTrue);
        expect(preview.snapVisualState, RoomSnapVisualState.wallFaceSnap);
        expect(preview.canvasSnapBadgeLabel, 'Shared wall aligned');

        final join = preview.resolveSnapJoinVisual();
        expect(join, isNotNull);
        expect(join!.kind, RoomFusionKind.sharedWall);
        // Host wall [0, 10000] clipped to incoming edge [2000, 5000].
        expect(join.primarySegment.startMm, const Offset(4100, 2000));
        expect(join.primarySegment.endMm, const Offset(4100, 5000));
        expect(join.primarySegment.inwardNormalMm!.dx, greaterThan(0.99));

        final pulse = RoomCommitPulse.fromCommittedPreview(preview);
        expect(pulse, isNotNull);
        expect(pulse!.kind, RoomFusionKind.sharedWall);
      },
    );

    test('keeps disjoint shared-wall spans [0, 1000] and [2000, 3000] separate and merges only touching intervals', () {
      final disjoint = RoomPreviewState.fromJson({
        'valid': true,
        'snappedTo': 'wall',
        'resolvedPlacement': {
          'mode': 'attachWall',
          'fragmentWallIndex': 3,
          'hostWallId': 'host-split',
        },
        'clearRingMm': [
          [4200, 0],
          [7200, 0],
          [7200, 3000],
          [4200, 3000],
        ],
        'report': {
          'finalWalls': [
            {
              'id': 'host-part-1',
              'originWallId': 'host-split',
              'startMm': [4100, 0],
              'endMm': [4100, 1000],
              'thicknessMm': 200.0,
              'isNew': false,
            },
            {
              'id': 'host-part-2',
              'originWallId': 'host-split',
              'startMm': [4100, 2000],
              'endMm': [4100, 3000],
              'thicknessMm': 200.0,
              'isNew': false,
            },
          ],
          'reusedHostWallIds': ['host-split'],
          'roomSeedMm': [5700, 1500],
        },
      }, roomName: 'SplitRoom');

      final join = disjoint.resolveSnapJoinVisual();
      expect(join, isNotNull);
      expect(join!.kind, RoomFusionKind.sharedWall);
      expect(join.sharedWallSegments, hasLength(2));
      expect(join.sharedWallSegments[0].startMm, const Offset(4100, 0));
      expect(join.sharedWallSegments[0].endMm, const Offset(4100, 1000));
      expect(join.sharedWallSegments[1].startMm, const Offset(4100, 2000));
      expect(join.sharedWallSegments[1].endMm, const Offset(4100, 3000));
      expect(join.primarySegment.lengthMm, closeTo(1000, 1e-3));

      // Touching intervals within the 2 mm tolerance merge into one span.
      final touching = RoomPreviewState.fromJson({
        'valid': true,
        'snappedTo': 'wall',
        'resolvedPlacement': {
          'mode': 'attachWall',
          'fragmentWallIndex': 3,
          'hostWallId': 'host-touching',
        },
        'clearRingMm': [
          [4200, 0],
          [7200, 0],
          [7200, 3000],
          [4200, 3000],
        ],
        'report': {
          'finalWalls': [
            {
              'id': 'touch-1',
              'originWallId': 'host-touching',
              'startMm': [4100, 0],
              'endMm': [4100, 1000],
              'thicknessMm': 200.0,
              'isNew': false,
            },
            {
              'id': 'touch-2',
              'originWallId': 'host-touching',
              'startMm': [4100, 1001.5],
              'endMm': [4100, 2500],
              'thicknessMm': 200.0,
              'isNew': false,
            },
          ],
          'reusedHostWallIds': ['host-touching'],
          'roomSeedMm': [5700, 1500],
        },
      }, roomName: 'TouchingRoom');

      final touchingJoin = touching.resolveSnapJoinVisual();
      expect(touchingJoin, isNotNull);
      expect(touchingJoin!.sharedWallSegments, hasLength(1));
      expect(touchingJoin.primarySegment.startMm, const Offset(4100, 0));
      expect(touchingJoin.primarySegment.endMm, const Offset(4100, 2500));

      // When no reused host wall survives clipping, do not fabricate a
      // full-edge exact attachment highlight.
      final unclipped = RoomPreviewState.fromJson({
        'valid': true,
        'snappedTo': 'wall',
        'resolvedPlacement': {
          'mode': 'attachWall',
          'fragmentWallIndex': 3,
          'hostWallId': 'host-far',
        },
        'clearRingMm': [
          [4200, 0],
          [7200, 0],
          [7200, 3000],
          [4200, 3000],
        ],
        'report': {
          'finalWalls': [
            {
              'id': 'far-wall',
              'originWallId': 'host-far',
              'startMm': [0, 0],
              'endMm': [0, 3000],
              'thicknessMm': 200.0,
              'isNew': false,
            },
          ],
          'reusedHostWallIds': ['host-far'],
          'roomSeedMm': [5700, 1500],
        },
      }, roomName: 'UnclippedRoom');
      expect(unclipped.resolveSnapJoinVisual(), isNull);
    });

    test('classifies free placement, snapWarning badge formatting, and invalid states', () {
      final free = _freePreview();
      expect(free.isSnapped, isFalse);
      expect(free.snapVisualState, RoomSnapVisualState.free);
      expect(free.canvasSnapBadgeLabel, 'Free placement');
      expect(free.resolveSnapJoinVisual(), isNull);
      expect(RoomCommitPulse.fromCommittedPreview(free), isNull);

      final warned = _freePreview(
        snapWarning: 'opening-width-mismatch: doorway width differs by 180 mm',
      );
      expect(warned.snapVisualState, RoomSnapVisualState.freeWithWarning);
      expect(warned.conciseSnapWarning, 'Doorway width differs by 180 mm');
      expect(warned.canvasSnapBadgeLabel, 'Doorway width differs by 180 mm');
      expect(warned.resolveSnapJoinVisual(), isNull);

      final longWarned = _freePreview(
        snapWarning: 'snap-code: this is a very long diagnostic explanation that should truncate cleanly for a canvas pill',
      );
      expect(longWarned.conciseSnapWarning!.length, lessThanOrEqualTo(44));
      expect(longWarned.conciseSnapWarning, endsWith('…'));

      final invalid = _invalidPreview();
      expect(invalid.snapVisualState, RoomSnapVisualState.invalid);
      expect(invalid.canvasSnapBadgeLabel, 'target region is already enclosed');
      expect(invalid.resolveSnapJoinVisual(), isNull);
      expect(RoomCommitPulse.fromCommittedPreview(invalid), isNull);
    });
  });

  group('PlanPainter room snap visuals & commit pulse rendering', () {
    final view = PlanViewport(zoom: 0.05, origin: const Offset(40, 300));

    testWidgets(
      'paints doorway snap, wall-face snap, free, warning, and invalid previews cleanly',
      (tester) async {
        final doorBytes = await tester.runAsync(
          () => _rasterize(
            PlanPainter(
              const [],
              Derived.empty,
              null,
              null,
              view: view,
              showGrid: false,
              roomPreview: _doorwaySnapPreview(),
            ),
          ),
        );
        expect(_hasEmeraldPixel(doorBytes!), isTrue);

        final wallBytes = await tester.runAsync(
          () => _rasterize(
            PlanPainter(
              const [],
              Derived.empty,
              null,
              null,
              view: view,
              showGrid: false,
              roomPreview: _wallFaceSnapPreview(),
            ),
          ),
        );
        expect(_hasEmeraldPixel(wallBytes!), isTrue);

        // Disjoint shared-wall spans [0, 1000] and [2000, 3000] must paint
        // two separate attachment bars without bridging the [1000, 2000] gap.
        final disjointPreview = RoomPreviewState.fromJson({
          'valid': true,
          'snappedTo': 'wall',
          'resolvedPlacement': {
            'mode': 'attachWall',
            'fragmentWallIndex': 3,
            'hostWallId': 'host-split',
          },
          'clearRingMm': [
            [4200, 0],
            [7200, 0],
            [7200, 3000],
            [4200, 3000],
          ],
          'report': {
            'finalWalls': [
              {
                'id': 'host-part-1',
                'originWallId': 'host-split',
                'startMm': [4100, 0],
                'endMm': [4100, 1000],
                'thicknessMm': 200.0,
                'isNew': false,
              },
              {
                'id': 'host-part-2',
                'originWallId': 'host-split',
                'startMm': [4100, 2000],
                'endMm': [4100, 3000],
                'thicknessMm': 200.0,
                'isNew': false,
              },
            ],
            'reusedHostWallIds': ['host-split'],
            'roomSeedMm': [5700, 1500],
          },
        }, roomName: 'SplitRoom');
        final disjointView = PlanViewport(
          zoom: 0.08,
          origin: const Offset(20, 320),
        );
        final disjointPainter = PlanPainter(
          const [],
          Derived.empty,
          null,
          null,
          view: disjointView,
          showGrid: false,
          roomPreview: disjointPreview,
        );
        final disjointBytes = await tester.runAsync(
          () => _rasterize(disjointPainter, size: const Size(700, 400)),
        );
        bool emeraldAtMm(Offset mm) {
          final pt = disjointPainter.toScreen(mm);
          final px = pt.dx.round().clamp(0, 699);
          final py = pt.dy.round().clamp(0, 399);
          final off = (py * 700 + px) * 4;
          final r = disjointBytes!.getUint8(off);
          final g = disjointBytes.getUint8(off + 1);
          final b = disjointBytes.getUint8(off + 2);
          return g >= 110 && g - r >= 45 && g >= b;
        }

        // Sample slightly outside the room clear face (x=4050) so only the
        // host-wall attachment bars (centered at x=4100) paint there.
        expect(emeraldAtMm(const Offset(4050, 500)), isTrue);
        expect(emeraldAtMm(const Offset(4050, 2500)), isTrue);
        expect(
          emeraldAtMm(const Offset(4050, 1500)),
          isFalse,
          reason:
              'missing [1000, 2000] gap must not be bridged by attachment bar',
        );

        final freeBytes = await tester.runAsync(
          () => _rasterize(
            PlanPainter(
              const [],
              Derived.empty,
              null,
              null,
              view: view,
              showGrid: false,
              roomPreview: _freePreview(),
            ),
          ),
        );
        expect(_hasAmberPixel(freeBytes!), isTrue);
        expect(_hasEmeraldPixel(freeBytes), isFalse);

        // Free placement with snapWarning and invalid placement render cleanly.
        await tester.runAsync(
          () => _rasterize(
            PlanPainter(
              const [],
              Derived.empty,
              null,
              null,
              view: view,
              showGrid: false,
              roomPreview: _freePreview(
                snapWarning: 'jamb-mismatch: doorway offset too large',
              ),
            ),
          ),
        );
        await tester.runAsync(
          () => _rasterize(
            PlanPainter(
              const [],
              Derived.empty,
              null,
              null,
              view: view,
              showGrid: false,
              roomPreview: _invalidPreview(),
            ),
          ),
        );

        // Extreme zoom-out and zoom-in remain exception-free.
        for (final z in [0.008, 0.35]) {
          await tester.runAsync(
            () => _rasterize(
              PlanPainter(
                const [],
                Derived.empty,
                null,
                null,
                view: PlanViewport(zoom: z, origin: const Offset(200, 180)),
                showGrid: false,
                roomPreview: _doorwaySnapPreview(),
              ),
            ),
          );
        }
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'paints doorway and shared-wall commit pulses and decays cleanly to transparent',
      (tester) async {
        final doorPulse = RoomCommitPulse.fromCommittedPreview(
          _doorwaySnapPreview(),
          progress: 0.2,
        )!;
        final wallPulse = RoomCommitPulse.fromCommittedPreview(
          _wallFaceSnapPreview(),
          progress: 0.25,
        )!;

        final doorActive = await tester.runAsync(
          () => _rasterize(
            PlanPainter(
              const [],
              Derived.empty,
              null,
              null,
              view: view,
              showGrid: false,
              roomCommitPulse: doorPulse,
            ),
          ),
        );
        expect(_hasEmeraldPixel(doorActive!), isTrue);

        final wallActive = await tester.runAsync(
          () => _rasterize(
            PlanPainter(
              const [],
              Derived.empty,
              null,
              null,
              view: view,
              showGrid: false,
              roomCommitPulse: wallPulse,
            ),
          ),
        );
        expect(_hasEmeraldPixel(wallActive!), isTrue);

        // At progress == 1.0 the pulse draws nothing (clean canvas, no artifacts).
        final finished = await tester.runAsync(
          () => _rasterize(
            PlanPainter(
              const [],
              Derived.empty,
              null,
              null,
              view: view,
              showGrid: false,
              roomCommitPulse: doorPulse.copyWithProgress(1.0),
            ),
          ),
        );
        expect(_isAllWhite(finished!), isTrue);

        // shouldRepaint reacts to pulse progress changes and clearing.
        final p1 = PlanPainter(
          const [],
          Derived.empty,
          null,
          null,
          view: view,
          roomCommitPulse: doorPulse,
        );
        final p2 = PlanPainter(
          const [],
          Derived.empty,
          null,
          null,
          view: view,
          roomCommitPulse: doorPulse.copyWithProgress(0.6),
        );
        final pSame = PlanPainter(
          const [],
          Derived.empty,
          null,
          null,
          view: view,
          roomCommitPulse: doorPulse,
        );
        expect(p2.shouldRepaint(p1), isTrue);
        expect(pSame.shouldRepaint(p1), isFalse);
        expect(tester.takeException(), isNull);
      },
    );
  });

  group('PlanPage commit-time fusion pulse integration (real ABI 26 core)', () {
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

    PlanPainter currentPainter(WidgetTester tester) =>
        tester
                .widgetList<CustomPaint>(find.byType(CustomPaint))
                .firstWhere((cp) => cp.painter is PlanPainter)
                .painter!
            as PlanPainter;

    testWidgets(
      'triggers and decays commit fusion pulse on snapped room commit, skips on free commit and reduced motion',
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

        Future<void> runScenario({required bool disableAnimations}) async {
          final queue = <(String, Uint8List)>[
            ('living.domo-room.json', livingBytes),
            ('bedroom.domo-room.json', bedroomBytes),
          ];

          await tester.pumpWidget(
            MaterialApp(
              builder: (context, child) => MediaQuery(
                data: MediaQuery.of(context)
                    .copyWith(disableAnimations: disableAnimations),
                child: child!,
              ),
              home: PlanPage(
                key: ValueKey('pulse-scenario-$disableAnimations'),
                bridgeLoader: () => FfiCore(bridge),
                roomFragmentPicker: () async =>
                    queue.isEmpty ? null : queue.removeAt(0),
              ),
            ),
          );
          await tester.pumpAndSettle();

          final importBtn = find.byKey(const ValueKey('tool-import-room'));
          final canvas = find.byKey(const ValueKey('plan-input'));

          // 1. Place Living freely -> must NOT trigger a commit pulse.
          await tester.tap(importBtn);
          await tester.pumpAndSettle();
          final p0 = currentPainter(tester);
          final ghostPos = tester.getTopLeft(canvas) + p0.toScreen(Offset.zero);
          await tester.tapAt(ghostPos);
          await tester.pump();
          expect(currentPainter(tester).roomCommitPulse, isNull);
          await tester.pumpAndSettle();

          await tester.tap(find.byTooltip('Zoom out'));
          await tester.pumpAndSettle();
          await tester.tap(find.byTooltip('Zoom out'));
          await tester.pumpAndSettle();

          // 2. Import Bedroom and snap door-to-door east of Living.
          await tester.tap(importBtn);
          await tester.pumpAndSettle();
          final mouse = await tester.createGesture(
            kind: PointerDeviceKind.mouse,
          );
          final canvasRect = tester.getRect(canvas);
          await mouse.addPointer(location: canvasRect.center);
          await tester.pump();
          final p1 = currentPainter(tester);
          final livingCenterMm = p1.derived.rooms.first.labelAnchorMm!;
          final targetScreen =
              canvasRect.topLeft +
              p1.toScreen(livingCenterMm + const Offset(4000, 20));
          await mouse.moveTo(targetScreen);
          await tester.pumpAndSettle();
          expect(
            currentPainter(tester).roomPreview?.snapVisualState,
            RoomSnapVisualState.doorwaySnap,
          );

          // Click to commit the snapped room.
          await tester.tapAt(targetScreen);
          await tester.pump();

          if (disableAnimations) {
            expect(currentPainter(tester).roomCommitPulse, isNull);
          } else {
            final started = currentPainter(tester).roomCommitPulse;
            expect(started, isNotNull);
            expect(started!.kind, RoomFusionKind.doorway);
            expect(started.progress, 0.0);

            // Advance partway through the 650 ms decay.
            await tester.pump(const Duration(milliseconds: 250));
            final mid = currentPainter(tester).roomCommitPulse;
            expect(mid, isNotNull);
            expect(mid!.progress, greaterThan(0.1));
            expect(mid.progress, lessThan(1.0));

            // Advance past completion -> pulse clears cleanly with no artifacts.
            await tester.pump(const Duration(milliseconds: 500));
            await tester.pump();
            expect(currentPainter(tester).roomCommitPulse, isNull);
          }
          await mouse.removePointer();
        }

        await runScenario(disableAnimations: false);
        await runScenario(disableAnimations: true);
        expect(tester.takeException(), isNull);
      },
    );
  });
}
