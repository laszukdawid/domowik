import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/file_workflows.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/plan_session.dart';
import 'package:domowik_editor/three_d_view.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

class _StaticOpenDialog implements FileDialogs {
  _StaticOpenDialog(this._source);
  final PlanSource _source;

  @override
  Future<PlanSource?> openPlan() async => _source;

  @override
  Future<PlanTarget?> savePlan(String suggestedName) async => null;

  @override
  void setCloseHandler(Future<bool> Function()? handler) {}
}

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
                        onFrameOccluded: (_) {
                          occludedCalls++;
                          return true;
                        },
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

        // Holding F (KeyRepeatEvent) must not restart an active camera flight.
        await tester.tap(find.byType(ThreeDView));
        await tester.pump();
        state.camera.yaw = -2.4;
        state.camera.distance = 9.0;
        await tester.sendKeyDownEvent(LogicalKeyboardKey.keyF);
        await tester.pump(const Duration(milliseconds: 16));
        await tester.pump(const Duration(milliseconds: 120));
        final midRepeatYaw = state.camera.yaw;
        expect(midRepeatYaw, isNot(closeTo(-2.4, 1e-3)));
        await tester.sendKeyRepeatEvent(LogicalKeyboardKey.keyF);
        await tester.pump(const Duration(milliseconds: 140));
        final afterRepeatHit =
            state.pickAt(const Offset(400, 300))?['hit'] as Map?;
        expect(afterRepeatHit?['entityId'], fridgeId);
        await tester.sendKeyUpEvent(LogicalKeyboardKey.keyF);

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
        List<String>? occludedIds;
        var hostHandlesOccluded = true;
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
                    onFrameOccluded: (ids) {
                      occludedCalls++;
                      occludedIds = ids;
                      return hostHandlesOccluded;
                    },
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
        expect(occludedIds, [closetItemId]);

        // When host declines 2D fallback (returns false), 3D retains a fallback pose fit.
        hostHandlesOccluded = false;
        final retained = viewKey.currentState!.frameEntities([closetItemId]);
        expect(retained, isTrue);
        expect(occludedCalls, 2);
      },
    );

    testWidgets(
      'ThreeDView queues cross-floor frameEntities until the matching scene installs and cancels on handle switch',
      (tester) async {
        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          (call) async =>
              call.method == 'create' ? {'textureId': 90, 'session': 10} : null,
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
        final otherHandle = core.createDefault().handle;
        addTearDown(() {
          core.close(handle);
          core.close(otherHandle);
        });

        final snap = jsonDecode(core.snapshot(handle).text!) as Map;
        final level1 = (snap['levels'] as List).single['id'] as String;
        final otherSnap = jsonDecode(core.snapshot(otherHandle).text!) as Map;
        final otherLevel = (otherSnap['levels'] as List).single['id'] as String;
        const level2 = '01950300-0000-7000-8000-000000000300';
        const l1Wall = '01950301-0000-7000-8000-000000000301';
        const l1Fridge = '01950302-0000-7000-8000-000000000302';
        const l2Wall = '01950303-0000-7000-8000-000000000303';
        // Give otherHandle the same l1Fridge ID near (500, 500) plus a faraway wall
        // at x=12000 so default fit stays far from l1Fridge. If a stale queued frame
        // leaked across the handle switch, it would jump to l1Fridge!
        final otherSetup = core.execute(
          otherHandle,
          jsonEncode({
            'operations': [
              {
                'operationId': '01950320-0000-7000-8000-000000000320',
                'entityId': '01950321-0000-7000-8000-000000000321',
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': '01950321-0000-7000-8000-000000000321',
                  'levelId': otherLevel,
                  'startMm': [12000.0, 0.0],
                  'endMm': [16000.0, 0.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
              {
                'operationId': '01950322-0000-7000-8000-000000000322',
                'entityId': l1Fridge,
                'kind': 'createEntity',
                'entity': {
                  'type': 'assetInstance',
                  'id': l1Fridge,
                  'levelId': otherLevel,
                  'digest':
                      'sha256:0000000000000000000000000000000000000000000000000000000000000000',
                  'transform': {
                    'translationMm': [500.0, 500.0],
                    'scaleUniform': 1.0,
                    'rotationDeg': 0.0,
                  },
                  'editorFootprintMm': [800.0, 700.0],
                  'editorHeightMm': 1800.0,
                },
              },
            ],
          }),
        );
        expect(otherSetup.succeeded, isTrue, reason: core.lastError(otherHandle));
        final setup = core.execute(
          handle,
          jsonEncode({
            'operations': [
              {
                'operationId': '01950310-0000-7000-8000-000000000310',
                'entityId': level2,
                'kind': 'createEntity',
                'entity': {
                  'type': 'level',
                  'id': level2,
                  'name': 'Upper',
                  'elevationMm': 2700.0,
                  'floorThicknessMm': 200.0,
                  'defaultWallHeightMm': 2500.0,
                  'defaultCeilingHeightMm': 2500.0,
                },
              },
              {
                'operationId': '01950311-0000-7000-8000-000000000311',
                'entityId': l1Wall,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': l1Wall,
                  'levelId': level1,
                  'startMm': [0.0, 0.0],
                  'endMm': [4000.0, 0.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
              {
                'operationId': '01950312-0000-7000-8000-000000000312',
                'entityId': l1Fridge,
                'kind': 'createEntity',
                'entity': {
                  'type': 'assetInstance',
                  'id': l1Fridge,
                  'levelId': level1,
                  'digest':
                      'sha256:0000000000000000000000000000000000000000000000000000000000000000',
                  'transform': {
                    'translationMm': [2000.0, 1500.0],
                    'scaleUniform': 1.0,
                    'rotationDeg': 0.0,
                  },
                  'editorFootprintMm': [800.0, 700.0],
                  'editorHeightMm': 1800.0,
                },
              },
              {
                'operationId': '01950313-0000-7000-8000-000000000313',
                'entityId': l2Wall,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': l2Wall,
                  'levelId': level2,
                  'startMm': [8000.0, 8000.0],
                  'endMm': [12000.0, 8000.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
            ],
          }),
        );
        expect(setup.succeeded, isTrue, reason: core.lastError(handle));

        final viewKey = GlobalKey<ThreeDViewState>();
        Widget buildView(
          int planHandle,
          List<String> levels, {
          List<String> selected = const [l1Fridge],
        }) => MaterialApp(
          home: MediaQuery(
            data: const MediaQueryData(
              size: Size(800, 600),
              disableAnimations: true,
            ),
            child: Scaffold(
              body: SizedBox(
                width: 800,
                height: 600,
                child: ThreeDView(
                  key: viewKey,
                  core: core,
                  handle: planHandle,
                  revision: 1,
                  levelIds: levels,
                  ghostedIds: const [],
                  floorElevationMm: 0,
                  active: true,
                  selectedIds: selected,
                ),
              ),
            ),
          ),
        );

        // Start on Level 2 only.
        await tester.runAsync(() async {
          await tester.pumpWidget(buildView(handle, const [level2]));
          await Future<void>.delayed(const Duration(milliseconds: 200));
        });
        await tester.pumpAndSettle();

        // Switch to Level 1 and immediately request framing BEFORE the async Level 1 scene finishes installing!
        await tester.pumpWidget(buildView(handle, [level1]));
        final queued = viewKey.currentState!.frameEntities(const [l1Fridge]);
        expect(queued, isTrue);

        // Let the async Level 1 scene install and execute the queued frame request.
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 250)),
        );
        await tester.pumpAndSettle();

        final hit =
            viewKey.currentState!.pickAt(const Offset(400, 300))?['hit']
                as Map?;
        expect(
          hit?['entityId'],
          l1Fridge,
          reason:
              'Queued cross-floor frameEntities must run once the Level 1 scene installs',
        );

        // Selecting a different target while a focus request is queued cancels the stale queued focus.
        await tester.runAsync(() async {
          await tester.pumpWidget(buildView(handle, const [level2], selected: const [l1Fridge]));
          await Future<void>.delayed(const Duration(milliseconds: 200));
        });
        await tester.pumpAndSettle();
        // Aim camera far away from l1Fridge so only an executed frameEntities([l1Fridge]) would hit it.
        viewKey.currentState!.camera.target = [15.0, 1.0, 15.0];
        viewKey.currentState!.camera.yaw = -2.4;
        viewKey.currentState!.camera.distance = 12.0;
        await tester.pumpWidget(buildView(handle, [level1], selected: const [l1Fridge]));
        expect(viewKey.currentState!.frameEntities(const [l1Fridge]), isTrue);
        // Immediately change selection to l1Wall while l1Fridge focus is still queued!
        await tester.pumpWidget(buildView(handle, [level1], selected: const [l1Wall]));
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 250)),
        );
        await tester.pumpAndSettle();
        final afterSelectionChangeHit =
            viewKey.currentState!.pickAt(const Offset(400, 300))?['hit']
                as Map?;
        expect(
          afterSelectionChangeHit?['entityId'],
          isNot(l1Fridge),
          reason: 'Changing selection while queued must drop the stale queued focus target',
        );

        // Switching plan handles WHILE a focus request is queued — with selectedIds
        // held identical — must cancel the old plan's queued framing so the new plan
        // stays at its default fit instead of framing l1Fridge.
        await tester.pumpWidget(
          buildView(handle, const [level2], selected: const [l1Fridge]),
        );
        expect(viewKey.currentState!.frameEntities(const [l1Fridge]), isTrue);
        await tester.pumpWidget(
          buildView(otherHandle, [otherLevel], selected: const [l1Fridge]),
        );
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 250)),
        );
        await tester.pumpAndSettle();
        final afterHandleSwitchHit =
            viewKey.currentState!.pickAt(const Offset(400, 300))?['hit']
                as Map?;
        expect(
          afterHandleSwitchHit?['entityId'],
          isNot(l1Fridge),
          reason:
              'Switching plan handle with unchanged selection must drop queued focus from the previous plan',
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

    testWidgets(
      'PlanPage occluded 3D fallback switches to 2D and preserves target focus over automatic mode-change fit',
      (tester) async {
        tester.view.physicalSize = const Size(1440, 960);
        tester.view.devicePixelRatio = 1.0;
        addTearDown(tester.view.resetPhysicalSize);

        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          (call) async =>
              call.method == 'create' ? {'textureId': 91, 'session': 11} : null,
        );
        addTearDown(
          () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            ThreeDViewState.channel,
            null,
          ),
        );

        final core = FfiCore(bridge);
        final opened = core.createDefault();
        final h = opened.handle;
        final snap = jsonDecode(core.snapshot(h).text!) as Map;
        final levelId = (snap['levels'] as List).single['id'] as String;
        const slabId = '01950400-0000-7000-8000-000000000400';
        const farWallId = '01950401-0000-7000-8000-000000000401';
        const closetItemId = '01950409-0000-7000-8000-000000000409';
        // Tight sealed 900x900 mm closet at (0..900, 0..900) capped by an opaque
        // slab bulkhead on Level 1, PLUS a faraway wall at x=15000..20000 mm so
        // whole-plan fit is far from the closet!
        final setup = core.execute(
          h,
          jsonEncode({
            'operations': [
              {
                'operationId': '01950410-0000-7000-8000-000000000410',
                'entityId': slabId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'constructionBody',
                  'id': slabId,
                  'levelId': levelId,
                  'name': 'Closet Bulkhead',
                  'role': 'slab',
                  'footprint': {
                    'startMm': [-300.0, 450.0],
                    'endMm': [1200.0, 450.0],
                    'widthMm': 1500.0,
                  },
                  'bottomOffsetsMm': [2000.0, 2000.0],
                  'thicknessMm': 200.0,
                },
              },
              for (final (op, id, lvl, s, e) in [
                ('01950411-0000-7000-8000-000000000411', '01950402-0000-7000-8000-000000000402', levelId, [0.0, 0.0], [900.0, 0.0]),
                ('01950412-0000-7000-8000-000000000412', '01950403-0000-7000-8000-000000000403', levelId, [900.0, 0.0], [900.0, 900.0]),
                ('01950413-0000-7000-8000-000000000413', '01950404-0000-7000-8000-000000000404', levelId, [900.0, 900.0], [0.0, 900.0]),
                ('01950414-0000-7000-8000-000000000414', '01950405-0000-7000-8000-000000000405', levelId, [0.0, 900.0], [0.0, 0.0]),
                ('01950419-0000-7000-8000-000000000419', farWallId, levelId, [15000.0, 0.0], [20000.0, 0.0]),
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
                'operationId': '0195041a-0000-7000-8000-00000000041a',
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
        expect(setup.succeeded, isTrue, reason: core.lastError(h));
        final encoded = core.encode(h);
        expect(encoded.code, 0, reason: core.lastError(h));
        final domoBytes = encoded.bytes!;
        core.close(h);

        final pageKey = GlobalKey<PlanPageState>();
        await tester.runAsync(() async {
          await tester.pumpWidget(
            MaterialApp(
              home: PlanPage(
                key: pageKey,
                bridgeLoader: () => FfiCore(bridge),
                fileDialogs: _StaticOpenDialog(
                  PlanBytes('closet.domo', domoBytes),
                ),
              ),
            ),
          );
          await Future<void>.delayed(const Duration(milliseconds: 100));
        });
        await tester.pumpAndSettle();

        await tester.tap(find.byKey(const ValueKey('plan-file-menu')));
        await tester.pumpAndSettle();
        await tester.runAsync(() async {
          await tester.tap(find.byKey(const ValueKey('plan-menu-open')));
          await tester.pump();
          await Future<void>.delayed(const Duration(milliseconds: 250));
        });
        await tester.pumpAndSettle();

        // Switch PlanPage into 3D-only mode.
        await tester.tap(find.byKey(const ValueKey('view-mode-menu')));
        await tester.pumpAndSettle();
        await tester.runAsync(() async {
          await tester.tap(find.text('3D view'));
          await tester.pump();
          await Future<void>.delayed(const Duration(milliseconds: 250));
        });
        await tester.pumpAndSettle();

        // Focus the sealed closet item while in 3D mode -> triggers occluded 3D -> 2D fallback!
        expect(
          pageKey.currentState!.focusEntity(levelId, closetItemId),
          isTrue,
        );
        await tester.pump();
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 300)),
        );
        await tester.pumpAndSettle();

        // PlanPage must have switched back to 2D AND centered directly on (450, 450),
        // NOT reset to whole-plan fit centered around x=10000!
        final painter =
            tester
                    .widgetList<CustomPaint>(find.byType(CustomPaint))
                    .firstWhere((cp) => cp.painter is PlanPainter)
                    .painter!
                as PlanPainter;
        final canvasRect = tester.getRect(
          find.byKey(const ValueKey('plan-input')),
        );
        final projected = painter.toScreen(const Offset(450.0, 450.0));
        expect(
          projected.dx,
          closeTo(canvasRect.width / 2, 2.0),
          reason:
              'Occluded 3D->2D fallback must preserve target focus instead of whole-plan fit',
        );
        expect(projected.dy, closeTo(canvasRect.height / 2, 2.0));
      },
    );
  });
}
