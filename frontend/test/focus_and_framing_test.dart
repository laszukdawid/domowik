import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/three_d_view.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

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
  late Bridge bridge;

  setUpAll(() {
    bridge = _openBridge();
  });

  group('WP-2.4 deterministic 2D focus & occlusion-scored 3D framing', () {
    testWidgets(
      'ThreeDView frames a corner appliance from an unobstructed interior viewpoint, supports reduced-motion snap, and interrupts on drag',
      (tester) async {
        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          (call) async =>
              call.method == 'create' ? {'textureId': 88, 'session': 8} : null,
        );
        addTearDown(
          () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            ThreeDViewState.channel,
            null,
          ),
        );

        final core = FfiCore(bridge);
        final opened = core.createDefault();
        final handle = opened.handle;
        addTearDown(() => core.close(handle));

        final snap = jsonDecode(core.snapshot(handle).text!) as Map;
        final levelId = (snap['levels'] as List).single['id'] as String;
        const nWallId = '01950101-0000-7000-8000-000000000101';
        const wWallId = '01950102-0000-7000-8000-000000000102';
        const fridgeId = '01950103-0000-7000-8000-000000000103';

        // Corner room walls at y=4000 (North) and x=0 (West), with fridge tucked in
        // NW corner (x=550, y=3450) facing south (rotationDeg=180 -> local -Z -> plan -Y / world +Z).
        final setup = core.execute(
          handle,
          jsonEncode({
            'operations': [
              {
                'operationId': '01950111-0000-7000-8000-000000000111',
                'entityId': nWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': nWallId,
                  'levelId': levelId,
                  'startMm': [0.0, 4000.0],
                  'endMm': [5000.0, 4000.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2600.0,
                },
              },
              {
                'operationId': '01950112-0000-7000-8000-000000000112',
                'entityId': wWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': wWallId,
                  'levelId': levelId,
                  'startMm': [0.0, 0.0],
                  'endMm': [0.0, 4000.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2600.0,
                },
              },
              {
                'operationId': '01950113-0000-7000-8000-000000000113',
                'entityId': fridgeId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'assetInstance',
                  'id': fridgeId,
                  'levelId': levelId,
                  'digest':
                      'sha256:0000000000000000000000000000000000000000000000000000000000000000',
                  'transform': {
                    'translationMm': [550.0, 3450.0],
                    'scaleUniform': 1.0,
                    'rotationDeg': 180.0,
                  },
                  'editorFootprintMm': [800.0, 700.0],
                  'editorHeightMm': 1800.0,
                },
              },
            ],
          }),
        );
        expect(setup.succeeded, isTrue, reason: core.lastError(handle));

        final viewKey = GlobalKey<ThreeDViewState>();
        var occludedCalls = 0;

        Future<void> pumpView({bool disableAnimations = false}) async {
          await tester.runAsync(() async {
            await tester.pumpWidget(
              MaterialApp(
                home: MediaQuery(
                  data: MediaQueryData(
                    size: const Size(800, 600),
                    disableAnimations: disableAnimations,
                  ),
                  child: Scaffold(
                    body: SizedBox(
                      width: 800,
                      height: 600,
                      child: ThreeDView(
                        key: viewKey,
                        core: core,
                        handle: handle,
                        revision: 1,
                        levelIds: [levelId],
                        ghostedIds: const [],
                        floorElevationMm: 0,
                        active: true,
                        selectedIds: const [fridgeId],
                        onFrameOccluded: () => occludedCalls++,
                      ),
                    ),
                  ),
                ),
              ),
            );
            await Future<void>.delayed(const Duration(milliseconds: 200));
          });
          await tester.pumpAndSettle();
        }

        await pumpView();
        final state = viewKey.currentState!;
        // Point camera initially behind the NW corner walls (staring at wall backs).
        state.camera.yaw = -2.4;
        state.camera.pitch = 0.85;
        state.camera.distance = 8.0;

        // Frame selection -> smoothly interpolates yaw, pitch, target, distance to unobstructed interior pose!
        state.frameSelection();
        await tester.pump(const Duration(milliseconds: 16));
        await tester.pump(const Duration(milliseconds: 100));
        final midYaw = state.camera.yaw;
        expect(midYaw, isNot(closeTo(-2.4, 1e-3)));
        await tester.pumpAndSettle();

        expect(occludedCalls, 0);
        // Verify ray from chosen camera eye through screen center hits the fridge, never a wall!
        final hit = state.pickAt(const Offset(400, 300))?['hit'] as Map?;
        expect(
          hit?['entityId'],
          fridgeId,
          reason: 'Chosen 3D framing viewpoint must see the corner fridge directly without wall occlusion',
        );

        // User drag interrupts an active flight immediately.
        state.camera.yaw = -2.4;
        state.camera.distance = 9.0;
        state.frameSelection();
        await tester.pump(const Duration(milliseconds: 16));
        await tester.pump(const Duration(milliseconds: 50));
        final beforeDragYaw = state.camera.yaw;
        await tester.dragFrom(
          const Offset(400, 300),
          const Offset(80, 20),
          kind: PointerDeviceKind.mouse,
        );
        final afterDragYaw = state.camera.yaw;
        expect(afterDragYaw, isNot(closeTo(beforeDragYaw, 1e-3)));
        await tester.pump(const Duration(milliseconds: 300));
        expect(
          state.camera.yaw,
          closeTo(afterDragYaw, 1e-6),
          reason: 'Dragging must cancel an in-flight camera animation',
        );

        // Reduced-motion mode snaps immediately in 1 frame without running the flight ticker.
        await pumpView(disableAnimations: true);
        state.camera.yaw = -2.4;
        state.camera.distance = 9.0;
        state.frameSelection();
        final snappedHit = state.pickAt(const Offset(400, 300))?['hit'] as Map?;
        expect(snappedHit?['entityId'], fridgeId);
      },
    );

    testWidgets(
      'ThreeDView triggers onFrameOccluded fallback when no unobstructed 3D viewpoint exists',
      (tester) async {
        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          (call) async =>
              call.method == 'create' ? {'textureId': 89, 'session': 9} : null,
        );
        addTearDown(
          () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            ThreeDViewState.channel,
            null,
          ),
        );

        final core = FfiCore(bridge);
        final opened = core.createDefault();
        final handle = opened.handle;
        addTearDown(() => core.close(handle));

        final snap = jsonDecode(core.snapshot(handle).text!) as Map;
        final levelId = (snap['levels'] as List).single['id'] as String;
        const upperId = '01950200-0000-7000-8000-000000000200';
        const w1 = '01950201-0000-7000-8000-000000000201';
        const w2 = '01950202-0000-7000-8000-000000000202';
        const w3 = '01950203-0000-7000-8000-000000000203';
        const w4 = '01950204-0000-7000-8000-000000000204';
        const uw1 = '01950205-0000-7000-8000-000000000205';
        const uw2 = '01950206-0000-7000-8000-000000000206';
        const uw3 = '01950207-0000-7000-8000-000000000207';
        const uw4 = '01950208-0000-7000-8000-000000000208';
        const closetItemId = '01950209-0000-7000-8000-000000000209';

        // Tight 900x900 mm enclosed closet capped by an opaque upper-floor slab directly above!
        final setup = core.execute(
          handle,
          jsonEncode({
            'operations': [
              {
                'operationId': '01950210-0000-7000-8000-000000000210',
                'entityId': upperId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'level',
                  'id': upperId,
                  'name': 'Upper',
                  'elevationMm': 2200.0,
                  'floorThicknessMm': 200.0,
                  'defaultWallHeightMm': 2400.0,
                  'defaultCeilingHeightMm': 2400.0,
                },
              },
              for (final (op, id, lvl, s, e) in [
                ('01950211-0000-7000-8000-000000000211', w1, levelId, [0.0, 0.0], [900.0, 0.0]),
                ('01950212-0000-7000-8000-000000000212', w2, levelId, [900.0, 0.0], [900.0, 900.0]),
                ('01950213-0000-7000-8000-000000000213', w3, levelId, [900.0, 900.0], [0.0, 900.0]),
                ('01950214-0000-7000-8000-000000000214', w4, levelId, [0.0, 900.0], [0.0, 0.0]),
                ('01950215-0000-7000-8000-000000000215', uw1, upperId, [-500.0, -500.0], [1400.0, -500.0]),
                ('01950216-0000-7000-8000-000000000216', uw2, upperId, [1400.0, -500.0], [1400.0, 1400.0]),
                ('01950217-0000-7000-8000-000000000217', uw3, upperId, [1400.0, 1400.0], [-500.0, 1400.0]),
                ('01950218-0000-7000-8000-000000000218', uw4, upperId, [-500.0, 1400.0], [-500.0, -500.0]),
              ])
                {
                  'operationId': op,
                  'entityId': id,
                  'kind': 'createEntity',
                  'entity': {
                    'type': 'wall',
                    'id': id,
                    'levelId': lvl,
                    'startMm': s,
                    'endMm': e,
                    'thicknessMm': 150.0,
                    'heightMm': 2200.0,
                  },
                },
              {
                'operationId': '01950219-0000-7000-8000-000000000219',
                'entityId': closetItemId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'assetInstance',
                  'id': closetItemId,
                  'levelId': levelId,
                  'digest':
                      'sha256:0000000000000000000000000000000000000000000000000000000000000000',
                  'transform': {
                    'translationMm': [450.0, 450.0],
                    'scaleUniform': 1.0,
                    'rotationDeg': 0.0,
                  },
                  'editorFootprintMm': [500.0, 500.0],
                  'editorHeightMm': 800.0,
                },
              },
            ],
          }),
        );
        expect(setup.succeeded, isTrue, reason: core.lastError(handle));

        final viewKey = GlobalKey<ThreeDViewState>();
        var occludedCalls = 0;
        await tester.runAsync(() async {
          await tester.pumpWidget(
            MaterialApp(
              home: Scaffold(
                body: SizedBox(
                  width: 800,
                  height: 600,
                  child: ThreeDView(
                    key: viewKey,
                    core: core,
                    handle: handle,
                    revision: 1,
                    levelIds: [levelId, upperId],
                    ghostedIds: const [],
                    floorElevationMm: 0,
                    active: true,
                    selectedIds: const [closetItemId],
                    onFrameOccluded: () => occludedCalls++,
                  ),
                ),
              ),
            ),
          );
          await Future<void>.delayed(const Duration(milliseconds: 200));
        });
        await tester.pumpAndSettle();

        final framed = viewKey.currentState!.frameEntities([closetItemId]);
        expect(framed, isFalse);
        expect(
          occludedCalls,
          1,
          reason: 'Tight sealed closet capped by upper floor slab must trigger 2D fallback',
        );
      },
    );

    testWidgets(
      'PlanPageState.focusEntityIn2d switches to target floor, selects target entity, and centers 2D viewport on it',
      (tester) async {
        tester.view.physicalSize = const Size(1440, 960);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);

        final pageKey = GlobalKey<PlanPageState>();
        final roomBytes = Uint8List.fromList(
          utf8.encode(
            jsonEncode({
              'schemaVersion': 1,
              'name': 'Kitchen',
              'ceilingHeightMm': 2600.0,
              'verticesMm': [
                [0.0, 0.0],
                [4000.0, 0.0],
                [4000.0, 3000.0],
                [0.0, 3000.0],
              ],
              'walls': [
                {'thicknessMm': 150.0},
                {'thicknessMm': 150.0},
                {'thicknessMm': 150.0},
                {'thicknessMm': 150.0},
              ],
              'openings': const [],
            }),
          ),
        );
        var picked = false;
        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              key: pageKey,
              bridgeLoader: () => FfiCore(bridge),
              roomFragmentPicker: () async {
                if (picked) return null;
                picked = true;
                return ('kitchen.domo-room.json', roomBytes);
              },
            ),
          ),
        );
        await tester.pumpAndSettle();

        // Place Kitchen on Level 1.
        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        PlanPainter currentPainter() =>
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;

        final level1WallId = currentPainter().walls.first.id;
        final level1Center = currentPainter().derived.rooms.first.labelAnchorMm!;

        // Open Floor tab and add Level 2 so active floor switches away from Level 1!
        if (find
            .byKey(const ValueKey('inspector-floor-tab'))
            .evaluate()
            .isEmpty) {
          await tester.tap(find.byKey(const ValueKey('inspector-toggle')));
          await tester.pumpAndSettle();
        }
        await tester.tap(find.byKey(const ValueKey('inspector-floor-tab')));
        await tester.pumpAndSettle();

        // Capture Level 1's ID before adding Level 2, and verify room focus button renders cleanly.
        expect(find.byKey(const ValueKey('focus-room-0')), findsOneWidget);
        final level1Drag = tester
            .widgetList<ReorderableDragStartListener>(
              find.byType(ReorderableDragStartListener),
            )
            .firstWhere(
              (w) =>
                  w.key is ValueKey<String> &&
                  (w.key! as ValueKey<String>).value.startsWith('level-drag-'),
            );
        final level1Id = (level1Drag.key! as ValueKey<String>).value.substring(
          'level-drag-'.length,
        );

        await tester.tap(find.byTooltip('Add a storey above'));
        await tester.pumpAndSettle();
        expect(currentPainter().walls, isEmpty, reason: 'Now on empty Level 2');

        // Call focusEntityIn2d(level1Id, level1WallId) from Level 2 -> switches back to Level 1,
        // selects level1WallId, and centers the 2D viewport cleanly on that wall!
        final focused = pageKey.currentState!.focusEntityIn2d(
          level1Id,
          level1WallId,
        );
        expect(focused, isTrue);
        await tester.pumpAndSettle();

        final painterAfter = currentPainter();
        expect(painterAfter.walls, hasLength(4));
        expect(painterAfter.selected, level1WallId);
        // The wall's midpoint must now project near the center of the 2D viewport.
        final wall = painterAfter.walls.firstWhere((w) => w.id == level1WallId);
        final wallMid = (wall.start + wall.end) * 0.5;
        final canvasRect = tester.getRect(
          find.byKey(const ValueKey('plan-input')),
        );
        final projected = painterAfter.toScreen(wallMid);
        expect(projected.dx, closeTo(canvasRect.width / 2, 2.0));
        expect(projected.dy, closeTo(canvasRect.height / 2, 2.0));
        expect(level1Center, isNotNull);

        // Unknown level/entity returns false safely without throwing.
        expect(
          pageKey.currentState!.focusEntityIn2d('nonexistent', level1WallId),
          isFalse,
        );
        expect(
          pageKey.currentState!.focusEntityIn2d(level1Id, 'nonexistent'),
          isFalse,
        );
      },
    );
  });
}
