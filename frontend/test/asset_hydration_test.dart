import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:domowik_editor/asset_hydration.dart';
import 'package:domowik_editor/catalog.dart';
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/sha256.dart';
import 'package:domowik_editor/user_config.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

String _hexDigest(Uint8List bytes) =>
    [for (final b in sha256(bytes)) b.toRadixString(16).padLeft(2, '0')].join();

// Synthetic Apache-2.0 triangle GLB: 450 x 500 x 850 mm (no external artwork).
Uint8List _syntheticChairGlb() {
  final doc = {
    'asset': {'version': '2.0'},
    'buffers': [
      {'byteLength': 36},
    ],
    'bufferViews': [
      {'buffer': 0, 'byteLength': 36},
    ],
    'accessors': [
      {
        'bufferView': 0,
        'componentType': 5126,
        'count': 3,
        'type': 'VEC3',
        'min': [0, 0, 0],
        'max': [0.45, 0.85, 0.5],
      },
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
  };
  final text = utf8.encode(jsonEncode(doc));
  final padded = (text.length + 3) ~/ 4 * 4;
  final result = Uint8List(28 + padded + 36);
  result.setAll(0, ascii.encode('glTF'));
  final data = ByteData.sublistView(result);
  data
    ..setUint32(4, 2, Endian.little)
    ..setUint32(8, result.length, Endian.little)
    ..setUint32(12, padded, Endian.little)
    ..setUint32(16, 0x4e4f534a, Endian.little);
  result.fillRange(20, 20 + padded, 32);
  result.setAll(20, text);
  data
    ..setUint32(20 + padded, 36, Endian.little)
    ..setUint32(24 + padded, 0x004e4942, Endian.little);
  const coords = [0.0, 0.0, 0.0, 0.45, 0.0, 0.0, 0.0, 0.85, 0.5];
  for (var i = 0; i < coords.length; i++) {
    data.setFloat32(28 + padded + i * 4, coords[i], Endian.little);
  }
  return result;
}

class _ControllableCatalogTransport implements CatalogTransport {
  _ControllableCatalogTransport() {
    glb = _syntheticChairGlb();
    glbHash = _hexDigest(glb);
    png = base64Decode(
      'iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR4nGNImXbiPwgzwBgAXzALBcb8yfgAAAAASUVORK5CYII=',
    );
    pngHash = _hexDigest(png);
    manifestBytes = Uint8List.fromList(
      utf8.encode(
        jsonEncode({
          'catalogVersion': 1,
          'id': 'domowik-test-catalog-v1',
          'models': [
            {
              'id': 'test-chair',
              'name': 'Measured test chair',
              'category': 'Seating',
              'dimensionsMm': [450, 500, 850],
              'license': 'Apache-2.0',
              'model': {
                'path': 'models/test-chair.$glbHash.glb',
                'sha256': glbHash,
                'bytes': glb.length,
              },
              'thumbnail': {
                'path': 'thumbnails/test-chair.$pngHash.png',
                'sha256': pngHash,
                'bytes': png.length,
              },
            },
          ],
        }),
      ),
    );
  }

  late final Uint8List glb;
  late final String glbHash;
  late final Uint8List png;
  late final String pngHash;
  late final Uint8List manifestBytes;

  String get glbDigest => 'sha256:$glbHash';

  int glbFetchCount = 0;
  bool failNextGlb = false;
  Completer<Uint8List>? holdGlb;

  @override
  Future<Uint8List> fetch(String path, int maxBytes) async {
    if (path.endsWith('.json')) return manifestBytes;
    if (path.endsWith('.png')) return png;
    glbFetchCount++;
    if (failNextGlb) {
      failNextGlb = false;
      throw StateError('Simulated transient catalog outage');
    }
    final gate = holdGlb;
    if (gate != null) {
      return gate.future;
    }
    return glb;
  }

  @override
  Future<String> sha256(Uint8List bytes) async => _hexDigest(bytes);

  @override
  void close() {}
}

Bridge _openTestBridge() {
  final suffix = Platform.isMacOS ? 'dylib' : 'so';
  return Bridge(File('target/release/libdomowik_bridge.$suffix').absolute.path);
}

void main() {
  group('AssetHydrationQueue unit invariants', () {
    test('deduplicates concurrent requests for the same content key', () async {
      final queue = AssetHydrationQueue(maxConcurrent: 2, initialPlanHandle: 1);
      addTearDown(queue.dispose);

      var loaderCalls = 0;
      final gate = Completer<String>();
      Set<String>? hydratedInstances;

      final f1 = queue.enqueue<String>(
        key: 'sha256:chair',
        label: 'Chair',
        planHandle: 1,
        instanceId: 'inst-1',
        load: (_) {
          loaderCalls++;
          return gate.future;
        },
        onLoaded: (payload, instances, _) {
          hydratedInstances = instances;
          return VisualResourceState.interactive;
        },
      );
      final f2 = queue.enqueue<String>(
        key: 'sha256:chair',
        label: 'Chair',
        planHandle: 1,
        instanceId: 'inst-2',
        load: (_) {
          loaderCalls++;
          return Future<String>.value('should-not-run');
        },
      );

      expect(loaderCalls, 1);
      expect(queue.queued, 1);
      expect(queue.deduplicated, 1);
      expect(queue.stateForKey('sha256:chair'), VisualResourceState.proxy);
      expect(queue.entryForKey('sha256:chair')!.instanceIds, {
        'inst-1',
        'inst-2',
      });

      gate.complete('glb-bytes');
      final results = await Future.wait([f1, f2]);
      expect(results, [
        VisualResourceState.interactive,
        VisualResourceState.interactive,
      ]);
      expect(hydratedInstances, {'inst-1', 'inst-2'});
      expect(queue.completed, 1);
      expect(queue.failed, 0);
      expect(queue.hasPendingForSave, isFalse);

      // Promote interactive -> detailed cleanly.
      queue.markDetailed('sha256:chair');
      expect(queue.stateForKey('sha256:chair'), VisualResourceState.detailed);
    });

    test('enforces bounded concurrency across distinct asset keys', () async {
      final queue = AssetHydrationQueue(maxConcurrent: 2, initialPlanHandle: 7);
      addTearDown(queue.dispose);

      var active = 0;
      var peakActive = 0;
      final gates = <String, Completer<void>>{};

      Future<VisualResourceState> addKey(String key) {
        final c = Completer<void>();
        gates[key] = c;
        return queue.enqueue<void>(
          key: key,
          label: key,
          planHandle: 7,
          load: (_) async {
            active++;
            if (active > peakActive) peakActive = active;
            await c.future;
            active--;
          },
        );
      }

      final futures = [addKey('k1'), addKey('k2'), addKey('k3'), addKey('k4')];

      expect(queue.inFlightCount, 2);
      expect(peakActive, 2);
      expect(queue.queued, 4);

      gates['k1']!.complete();
      await Future<void>.delayed(Duration.zero);
      expect(queue.inFlightCount, 2);
      expect(peakActive, 2);

      gates['k2']!.complete();
      gates['k3']!.complete();
      gates['k4']!.complete();
      await Future.wait(futures);

      expect(peakActive, 2);
      expect(queue.completed, 4);
      expect(queue.inFlightCount, 0);
    });

    test('generation and handle-switch cancellation discards stale results cleanly', () async {
      final queue = AssetHydrationQueue(
        maxConcurrent: 2,
        initialPlanHandle: 10,
      );
      addTearDown(queue.dispose);

      final gate = Completer<String>();
      var commitCalls = 0;
      var tokenCancelledAtEnd = false;

      final pending = queue.enqueue<String>(
        key: 'sha256:sofa',
        label: 'Sofa',
        planHandle: 10,
        instanceId: 'proxy-sofa',
        load: (token) async {
          final value = await gate.future;
          tokenCancelledAtEnd = token.isCancelled;
          return value;
        },
        onLoaded: (_, _, _) {
          commitCalls++;
          return VisualResourceState.interactive;
        },
      );

      expect(queue.hasPendingForSave, isTrue);

      // Switch to a new plan handle before the previous fetch resolves.
      queue.beginPlan(20);
      expect(queue.activePlanHandle, 20);
      expect(queue.cancelled, 1);
      expect(queue.hasPendingForSave, isFalse);

      // Resolving the stale fetch must never run onLoaded or mutate plan 20.
      gate.complete('stale-bytes');
      await pending;
      await Future<void>.delayed(Duration.zero);
      expect(tokenCancelledAtEnd, isTrue);
      expect(commitCalls, 0);
      expect(queue.completed, 0);
      expect(queue.entries, isEmpty);

      // cancelAllForPlan also cancels queued and in-flight entries for that handle.
      final gate2 = Completer<String>();
      var commitCalls2 = 0;
      final pending2 = queue.enqueue<String>(
        key: 'sha256:lamp',
        label: 'Lamp',
        planHandle: 20,
        load: (_) => gate2.future,
        onLoaded: (_, _, _) {
          commitCalls2++;
          return VisualResourceState.interactive;
        },
      );
      queue.cancelAllForPlan(20);
      gate2.complete('stale-lamp');
      await pending2;
      await Future<void>.delayed(Duration.zero);
      expect(commitCalls2, 0);
      expect(queue.cancelled, 2);
    });

    test('retry after transient failure transitions proxy -> failed -> interactive', () async {
      final queue = AssetHydrationQueue(maxConcurrent: 2, initialPlanHandle: 3);
      addTearDown(queue.dispose);

      var attempts = 0;
      final statesSeen = <VisualResourceState>[];
      queue.addListener(() {
        final state = queue.stateForKey('sha256:table');
        if (state != null && (statesSeen.isEmpty || statesSeen.last != state)) {
          statesSeen.add(state);
        }
      });

      final first = await queue.enqueue<String>(
        key: 'sha256:table',
        label: 'Dining table',
        planHandle: 3,
        instanceId: 'proxy-table',
        load: (_) async {
          attempts++;
          if (attempts == 1) throw StateError('offline');
          return 'ok-glb';
        },
      );

      expect(first, VisualResourceState.failed);
      expect(queue.failed, 1);
      expect(queue.completed, 0);
      expect(queue.hasPendingForSave, isTrue);
      expect(queue.hasFailedForSave, isTrue);
      expect(queue.hasInFlightForSave, isFalse);
      expect(queue.entryForKey('sha256:table')!.instanceIds, {'proxy-table'});

      final retryFuture = queue.retry('sha256:table');
      expect(retryFuture, isNotNull);
      final second = await retryFuture!;
      expect(second, VisualResourceState.interactive);
      expect(attempts, 2);
      expect(queue.completed, 1);
      expect(queue.hasPendingForSave, isFalse);
      expect(statesSeen, [
        VisualResourceState.proxy,
        VisualResourceState.failed,
        VisualResourceState.proxy,
        VisualResourceState.interactive,
      ]);
    });

    test('save-before-hydration reporting distinguishes speculative prefetch from placed proxies', () async {
      final queue = AssetHydrationQueue(maxConcurrent: 2, initialPlanHandle: 5);
      addTearDown(queue.dispose);

      final gate = Completer<String>();
      final f1 = queue.enqueue<String>(
        key: 'sha256:rug',
        label: 'Rug',
        planHandle: 5,
        affectsSave: false,
        load: (_) => gate.future,
      );
      expect(
        queue.hasPendingForSave,
        isFalse,
        reason: 'Arm-time speculative prefetch has not placed anything in the plan yet',
      );

      // Placing a measured proxy promotes the deduplicated entry to save-relevant.
      final f2 = queue.enqueue<String>(
        key: 'sha256:rug',
        label: 'Rug',
        planHandle: 5,
        instanceId: 'proxy-rug-1',
        affectsSave: true,
        load: (_) => Future<String>.value('deduped'),
      );
      expect(queue.hasPendingForSave, isTrue);
      expect(queue.hasInFlightForSave, isTrue);
      expect(queue.isInstancePendingProxy('proxy-rug-1'), isTrue);

      gate.complete('rug-bytes');
      await Future.wait([f1, f2]);
      expect(queue.hasPendingForSave, isFalse);
      expect(queue.isInstancePendingProxy('proxy-rug-1'), isFalse);
    });

    test('dimension trustworthiness and oriented proxy hit geometry', () {
      expect(hasTrustworthyModelDimensions([450, 500, 850]), isTrue);
      expect(hasTrustworthyModelDimensions(null), isFalse);
      expect(hasTrustworthyModelDimensions([450, 500]), isFalse);
      expect(hasTrustworthyModelDimensions([0, 500, 850]), isFalse);
      expect(hasTrustworthyModelDimensions([450, -10, 850]), isFalse);
      expect(hasTrustworthyModelDimensions([double.nan, 500, 850]), isFalse);
      expect(hasTrustworthyModelDimensions([2000000, 500, 850]), isFalse);

      // Rotated 90 degrees: 1000 mm wide x 400 mm deep becomes 400 mm X by 1000 mm Y.
      final hitInside = hitTestOrientedProxy(
        pointMm: const Offset(1000, 1450),
        radiusMm: 10,
        centerMm: const Offset(1000, 1000),
        widthMm: 1000,
        depthMm: 400,
        rotationDeg: 90,
      );
      expect(hitInside, isNotNull);
      final missSide = hitTestOrientedProxy(
        pointMm: const Offset(1450, 1000),
        radiusMm: 10,
        centerMm: const Offset(1000, 1000),
        widthMm: 1000,
        depthMm: 400,
        rotationDeg: 90,
      );
      expect(missSide, isNull);
    });
  });

  group('Editor proxy placement, hydration & RoomFragment preview widgets', () {
    testWidgets(
      'editable measured proxy preserves move and rotation made before async hydration completes with zero extra undo entries',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1400, 900));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final bridge = _openTestBridge();
        final core = FfiCore(bridge);
        final transport = _ControllableCatalogTransport();
        final glbGate = Completer<Uint8List>();
        transport.holdGlb = glbGate;
        final catalogClient = CatalogClient(transport);

        final pageKey = GlobalKey<PlanPageState>();
        await tester.runAsync(() async {
          await tester.pumpWidget(
            MaterialApp(
              home: PlanPage(
                key: pageKey,
                bridgeLoader: () => core,
                configStore: UserConfigStore.inMemory(),
                catalogClient: catalogClient,
              ),
            ),
          );
          await Future<void>.delayed(const Duration(milliseconds: 120));
        });
        await tester.pumpAndSettle();
        addTearDown(() async {
          if (!glbGate.isCompleted) glbGate.complete(transport.glb);
          await tester.pumpWidget(const SizedBox.shrink());
          expect(bridge.openPlans(), 0);
          expect(bridge.outstandingBuffers(), 0);
        });

        Finder canvas() => find.byWidgetPredicate(
          (w) => w is CustomPaint && w.painter is PlanPainter,
        );
        PlanPainter scene() =>
            tester.widget<CustomPaint>(canvas()).painter! as PlanPainter;

        // Open Asset Library and choose the measured catalog chair while its GLB
        // download is held on `glbGate`. Arming must return immediately!
        await tester.tap(find.byKey(const ValueKey('asset-library')));
        await tester.pump();
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 120)),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Measured test chair'));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('choose-asset')));
        await tester.pumpAndSettle();

        expect(
          find.byType(Dialog),
          findsNothing,
          reason: 'Catalog arming must never block on GLB download',
        );
        expect(glbGate.isCompleted, isFalse);
        expect(transport.glbFetchCount, 1);

        // Place on canvas BEFORE the GLB finishes downloading.
        final top = tester.getTopLeft(canvas());
        final placePoint = top + const Offset(360, 360);
        final placeClick = await tester.startGesture(
          placePoint,
          kind: PointerDeviceKind.mouse,
        );
        await placeClick.up();
        await tester.pump();

        // Measured proxy appears immediately and reports pending-for-save!
        expect(scene().assets, hasLength(1));
        final proxy = scene().assets.single;
        expect(proxy.isPlaceholder, isTrue);
        expect(proxy.widthMm, closeTo(450, 0.01));
        expect(proxy.depthMm, closeTo(500, 0.01));
        expect(pageKey.currentState!.assetHydration.hasPendingForSave, isTrue);
        expect(
          pageKey.currentState!.assetHydration.deduplicated,
          greaterThanOrEqualTo(1),
          reason: 'Placing deduplicates onto the arm-time prefetch',
        );
        expect(
          find.byKey(const ValueKey('pending-proxy-status')),
          findsOneWidget,
        );

        // Drag the pending measured proxy to a new location (editable, NOT select-only!).
        final beforePos = proxy.position;
        final dragStart = top + scene().toScreen(beforePos);
        final dragEnd = dragStart + const Offset(90, -60);
        final drag = await tester.startGesture(
          dragStart,
          kind: PointerDeviceKind.mouse,
        );
        await drag.moveTo(dragStart + const Offset(30, -20));
        await tester.pump();
        await drag.moveTo(dragEnd);
        await tester.pump();
        await drag.up();
        await tester.pump();

        final movedProxy = scene().assets.single;
        expect(
          (movedProxy.position - beforePos).distance,
          greaterThan(200),
          reason: 'Measured pending proxy must be movable while hydrating',
        );
        final expectedPos = movedProxy.position;

        // Rotate the pending measured proxy to 90 degrees via Edit model properties.
        final editButton = find.byKey(const ValueKey('edit-asset'));
        await tester.ensureVisible(editButton);
        await tester.tap(editButton);
        await tester.pumpAndSettle();
        await tester.enterText(
          find.byKey(const ValueKey('asset-property-4')),
          '90',
        );
        await tester.pump();
        await tester.tap(find.byKey(const ValueKey('apply-asset-properties')));
        await tester.pumpAndSettle();
        expect(scene().assets.single.rotationDeg, closeTo(90, 0.01));

        // Now complete the async GLB download and let hydration settle.
        glbGate.complete(transport.glb);
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 120)),
        );
        await tester.pumpAndSettle();

        expect(transport.glbFetchCount, 1, reason: 'Single deduplicated fetch');
        expect(pageKey.currentState!.assetHydration.hasPendingForSave, isFalse);
        expect(scene().assets, hasLength(1));
        final hydrated = scene().assets.single;
        expect(hydrated.isPlaceholder, isFalse);
        expect(hydrated.digest, transport.glbDigest);
        expect(hydrated.position.dx, closeTo(expectedPos.dx, 0.5));
        expect(hydrated.position.dy, closeTo(expectedPos.dy, 0.5));
        expect(hydrated.rotationDeg, closeTo(90.0, 0.1));

        // A single Undo must remove the placed item completely (zero extra undo entries).
        await tester.tap(find.byTooltip('Undo'));
        await tester.pumpAndSettle();
        expect(
          scene().assets,
          isEmpty,
          reason: 'Hydration must add zero extra undo entries',
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'honest placement reticle is preserved when model dimensions are missing/untrusted',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1400, 900));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final bridge = _openTestBridge();
        final core = FfiCore(bridge);
        // Unmeasured custom OBJ uploaded via picker has no trusted catalog dimensions.
        const customObj = 'v 0 0 0\nv 1 0 0\nv 0 1 1\nf 1 2 3\n';
        await tester.runAsync(() async {
          await tester.pumpWidget(
            MaterialApp(
              home: PlanPage(
                bridgeLoader: () => core,
                configStore: UserConfigStore.inMemory(),
                modelUploads: true,
                modelPicker: () async =>
                    ('custom.obj', Uint8List.fromList(utf8.encode(customObj))),
              ),
            ),
          );
          await Future<void>.delayed(const Duration(milliseconds: 120));
        });
        await tester.pumpAndSettle();
        addTearDown(() async {
          await tester.pumpWidget(const SizedBox.shrink());
        });

        Finder canvas() => find.byWidgetPredicate(
          (w) => w is CustomPaint && w.painter is PlanPainter,
        );
        PlanPainter scene() =>
            tester.widget<CustomPaint>(canvas()).painter! as PlanPainter;

        await tester.tap(find.byKey(const ValueKey('asset-library')));
        await tester.pump();
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 120)),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('upload-asset-model')));
        await tester.pump();
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 120)),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('choose-asset')));
        await tester.pumpAndSettle();

        final hover = await tester.createGesture(kind: PointerDeviceKind.mouse);
        addTearDown(hover.removePointer);
        await hover.addPointer(
          location: tester.getTopLeft(canvas()) + const Offset(350, 350),
        );
        await tester.pump();
        await hover.moveTo(
          tester.getTopLeft(canvas()) + const Offset(370, 360),
        );
        await tester.pumpAndSettle();

        final preview = scene().assetPlacementPreview;
        expect(preview, isNotNull);
        expect(
          preview!.widthMm,
          isNull,
          reason: 'Unmeasured models must keep the honest reticle without synthetic width',
        );
        expect(
          preview.depthMm,
          isNull,
          reason: 'Unmeasured models must keep the honest reticle without synthetic depth',
        );
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'failed catalog hydration keeps proxy editable and recovers via Retry button',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1400, 900));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final bridge = _openTestBridge();
        final core = FfiCore(bridge);
        final transport = _ControllableCatalogTransport();
        final firstGate = Completer<Uint8List>();
        transport.holdGlb = firstGate;
        final catalogClient = CatalogClient(transport);
        final pageKey = GlobalKey<PlanPageState>();

        await tester.runAsync(() async {
          await tester.pumpWidget(
            MaterialApp(
              home: PlanPage(
                key: pageKey,
                bridgeLoader: () => core,
                configStore: UserConfigStore.inMemory(),
                catalogClient: catalogClient,
              ),
            ),
          );
          await Future<void>.delayed(const Duration(milliseconds: 120));
        });
        await tester.pumpAndSettle();
        addTearDown(() async {
          if (!firstGate.isCompleted) firstGate.complete(transport.glb);
          await tester.pumpWidget(const SizedBox.shrink());
        });

        Finder canvas() => find.byWidgetPredicate(
          (w) => w is CustomPaint && w.painter is PlanPainter,
        );
        PlanPainter scene() =>
            tester.widget<CustomPaint>(canvas()).painter! as PlanPainter;

        await tester.tap(find.byKey(const ValueKey('asset-library')));
        await tester.pump();
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 120)),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Measured test chair'));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('choose-asset')));
        await tester.pumpAndSettle();

        final click = await tester.startGesture(
          tester.getTopLeft(canvas()) + const Offset(360, 360),
          kind: PointerDeviceKind.mouse,
        );
        await click.up();
        await tester.pump();
        expect(scene().assets, hasLength(1));

        // Fail the in-flight download transiently.
        transport.holdGlb = null;
        firstGate.completeError(StateError('network dropped'));
        await tester.pumpAndSettle();

        expect(pageKey.currentState!.assetHydration.hasFailedForSave, isTrue);
        expect(scene().assets, hasLength(1));
        final retryButton = find.byKey(const ValueKey('retry-asset-hydration'));
        expect(retryButton, findsOneWidget);

        await tester.ensureVisible(retryButton);
        await tester.tap(retryButton);
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 120)),
        );
        await tester.pumpAndSettle();

        expect(pageKey.currentState!.assetHydration.hasPendingForSave, isFalse);
        expect(scene().assets.single.isPlaceholder, isFalse);
        expect(scene().assets.single.digest, transport.glbDigest);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'RoomFragment previews immediately without blocking on background model downloads',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1400, 900));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final bridge = _openTestBridge();
        final core = FfiCore(bridge);
        final transport = _ControllableCatalogTransport();
        final glbGate = Completer<Uint8List>();
        transport.holdGlb = glbGate;
        final catalogClient = CatalogClient(transport);

        final fragmentJson = {
          'schemaVersion': 2,
          'name': 'Quick Preview Lounge',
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
          'items': [
            {
              'name': 'Measured test chair',
              'digest': transport.glbDigest,
              'dimensionsMm': [450.0, 500.0, 850.0],
              'placement': {
                'kind': 'floor',
                'positionMm': [1500.0, 1500.0],
              },
            },
          ],
        };
        final fragmentBytes = Uint8List.fromList(
          utf8.encode(jsonEncode(fragmentJson)),
        );

        await tester.runAsync(() async {
          await tester.pumpWidget(
            MaterialApp(
              home: PlanPage(
                bridgeLoader: () => core,
                configStore: UserConfigStore.inMemory(),
                catalogClient: catalogClient,
                roomFragmentPicker: () async =>
                    ('lounge.domo-room.json', fragmentBytes),
              ),
            ),
          );
          await Future<void>.delayed(const Duration(milliseconds: 120));
        });
        await tester.pumpAndSettle();
        addTearDown(() async {
          if (!glbGate.isCompleted) glbGate.complete(transport.glb);
          await tester.pumpWidget(const SizedBox.shrink());
        });

        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pump();
        await tester.pump();

        // Preview HUD is live IMMEDIATELY while the catalog GLB fetch is still blocked!
        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsOneWidget,
          reason: 'RoomFragment preview must appear immediately before _withRoomModels finishes',
        );
        expect(glbGate.isCompleted, isFalse);

        // Complete the background model fetch and confirm placement.
        glbGate.complete(transport.glb);
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 120)),
        );
        await tester.pumpAndSettle();

        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        Finder canvas() => find.byWidgetPredicate(
          (w) => w is CustomPaint && w.painter is PlanPainter,
        );
        PlanPainter scene() =>
            tester.widget<CustomPaint>(canvas()).painter! as PlanPainter;
        expect(scene().assets, hasLength(1));
        expect(scene().assets.single.isPlaceholder, isFalse);
        expect(scene().assets.single.digest, transport.glbDigest);
        expect(tester.takeException(), isNull);
      },
    );

    testWidgets(
      'early RoomFragment confirm creates editable measured placeholder that hydrates in-place after move',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1400, 900));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final bridge = _openTestBridge();
        final core = FfiCore(bridge);
        final transport = _ControllableCatalogTransport();
        final glbGate = Completer<Uint8List>();
        transport.holdGlb = glbGate;
        final catalogClient = CatalogClient(transport);
        final pageKey = GlobalKey<PlanPageState>();

        final fragmentJson = {
          'schemaVersion': 2,
          'name': 'Early Confirm Study',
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
          'items': [
            {
              'name': 'Measured test chair',
              'digest': transport.glbDigest,
              'dimensionsMm': [450.0, 500.0, 850.0],
              'placement': {
                'kind': 'floor',
                'positionMm': [1500.0, 1500.0],
              },
            },
          ],
        };
        final fragmentBytes = Uint8List.fromList(
          utf8.encode(jsonEncode(fragmentJson)),
        );

        await tester.runAsync(() async {
          await tester.pumpWidget(
            MaterialApp(
              home: PlanPage(
                key: pageKey,
                bridgeLoader: () => core,
                configStore: UserConfigStore.inMemory(),
                catalogClient: catalogClient,
                roomFragmentPicker: () async =>
                    ('study.domo-room.json', fragmentBytes),
              ),
            ),
          );
          await Future<void>.delayed(const Duration(milliseconds: 120));
        });
        await tester.pumpAndSettle();
        addTearDown(() async {
          if (!glbGate.isCompleted) glbGate.complete(transport.glb);
          await tester.pumpWidget(const SizedBox.shrink());
        });

        Finder canvas() => find.byWidgetPredicate(
          (w) => w is CustomPaint && w.painter is PlanPainter,
        );
        PlanPainter scene() =>
            tester.widget<CustomPaint>(canvas()).painter! as PlanPainter;

        await tester.tap(find.byKey(const ValueKey('tool-import-room')));
        await tester.pump();
        await tester.pump();
        expect(
          find.byKey(const ValueKey('room-placement-hud')),
          findsOneWidget,
        );

        // Confirm placement BEFORE the background GLB download finishes!
        await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
        await tester.pumpAndSettle();

        expect(scene().assets, hasLength(1));
        final placeholder = scene().assets.single;
        expect(placeholder.isPlaceholder, isTrue);
        expect(pageKey.currentState!.assetHydration.hasPendingForSave, isTrue);

        // Drag the Rust-backed pending placeholder box (proving main.dart:12190
        // makes pending room placeholders editable rather than select-only!).
        final top = tester.getTopLeft(canvas());
        final beforePos = placeholder.position;
        final dragStart = top + scene().toScreen(beforePos);
        final drag = await tester.startGesture(
          dragStart,
          kind: PointerDeviceKind.mouse,
        );
        await drag.moveTo(dragStart + const Offset(30, 15));
        await tester.pump();
        await drag.moveTo(dragStart + const Offset(80, 40));
        await tester.pump();
        await drag.up();
        await tester.pumpAndSettle();

        final movedPos = scene().assets.single.position;
        expect(
          (movedPos - beforePos).distance,
          greaterThan(150),
          reason: 'Pending room placeholder must be movable before hydration finishes',
        );

        // Complete the GLB download -> placeholder hydrates in-place at movedPos!
        glbGate.complete(transport.glb);
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 120)),
        );
        await tester.pumpAndSettle();

        expect(pageKey.currentState!.assetHydration.hasPendingForSave, isFalse);
        final hydrated = scene().assets.single;
        expect(hydrated.isPlaceholder, isFalse);
        expect(hydrated.digest, transport.glbDigest);
        expect(hydrated.position.dx, closeTo(movedPos.dx, 0.5));
        expect(hydrated.position.dy, closeTo(movedPos.dy, 0.5));
        expect(tester.takeException(), isNull);
      },
    );
  });
}
