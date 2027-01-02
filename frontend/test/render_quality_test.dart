import 'dart:convert';
import 'dart:io';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart' show Bridge;
import 'package:domowik_editor/core/domowik_core.dart';
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/measurement_units.dart';
import 'package:domowik_editor/platform/config_storage_native.dart';
import 'package:domowik_editor/preferences_dialog.dart';
import 'package:domowik_editor/render_quality.dart';
import 'package:domowik_editor/three_d_view.dart';
import 'package:domowik_editor/user_config.dart';
import 'package:domowik_editor/web_graphics_policy.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

class _SceneCore implements DomowikCore {
  const _SceneCore();

  @override
  Future<Object?> assetsInBackground(
    int handle,
    Map<String, Object?> request,
  ) async => {
    'originMm': [0, 0],
    'center': [0, 1, 0],
    'radius': 5,
    'meshes': <String, Object?>{},
    'requiredModels': <String>[],
    'nodes': <Object?>[],
    'diagnostics': <String>[],
    'sceneToken': 1,
    'poseVersion': 1,
  };

  @override
  CoreReply assets(int handle, String requestJson) =>
      const CoreReply(ok, text: '{"hit":null,"sceneToken":1,"poseVersion":1}');

  @override
  dynamic noSuchMethod(Invocation invocation) =>
      throw StateError('Unexpected core call: ${invocation.memberName}');
}

class _MemoryStorage implements ConfigStorage {
  _MemoryStorage([String? initial])
    : bytes = initial == null ? null : utf8.encode(initial);

  List<int>? bytes;

  @override
  Future<List<int>?> read(int limit) async => bytes;

  @override
  Future<void> write(String text) async => bytes = utf8.encode(text);
}

void main() {
  group('RenderQualityBudget caps', () {
    test('default mode is standard and all three tiers match exact specs', () {
      expect(RenderQualityMode.defaultMode, RenderQualityMode.standard);

      const fast = RenderQualityBudget.fast;
      expect(fast.maxDpr, 1.0);
      expect(fast.maxRenderPixels, 1000000);
      expect(fast.ordinaryLodTriangles, 2000);
      expect(fast.heroLodTriangles, 5000);
      expect(fast.maxTextureEdgePx, 512);
      expect(fast.textureBudgetMiB, 32);
      expect(fast.specularEnabled, isFalse);
      expect(fast.directionalShadowsEnabled, isFalse);
      expect(fast.proceduralFinishDetail, ProceduralFinishDetail.simplified);

      const standard = RenderQualityBudget.standard;
      expect(standard.maxDpr, 1.5);
      expect(standard.maxRenderPixels, 2100000);
      expect(standard.ordinaryLodTriangles, 5000);
      expect(standard.heroLodTriangles, 10000);
      expect(standard.maxTextureEdgePx, 1024);
      expect(standard.textureBudgetMiB, 64);
      expect(standard.specularEnabled, isTrue);
      expect(standard.directionalShadowsEnabled, isFalse);
      expect(standard.proceduralFinishDetail, ProceduralFinishDetail.filtered);

      const realistic = RenderQualityBudget.realistic;
      expect(realistic.maxDpr, 2.0);
      expect(realistic.maxRenderPixels, 4000000);
      expect(realistic.ordinaryLodTriangles, 10000);
      expect(realistic.heroLodTriangles, 20000);
      expect(realistic.maxTextureEdgePx, 2048);
      expect(realistic.textureBudgetMiB, 96);
      expect(realistic.specularEnabled, isTrue);
      expect(realistic.directionalShadowsEnabled, isTrue);
      expect(realistic.proceduralFinishDetail, ProceduralFinishDetail.enhanced);
    });
  });

  group('computeBoundedRenderSize', () {
    test('caps DPR and total pixel count across 1.0/1.5/2.0/3.0 DPR while preserving aspect ratio', () {
      const viewports = [
        Size(390, 844), // Mobile portrait (3x Retina phone)
        Size(800, 600), // Compact desktop / split pane
        Size(1440, 900), // Retina laptop
        Size(1920, 1080), // Full HD
        Size(2560, 1440), // QHD / HiDPI 5K scaled
        Size(3840, 2160), // 4K logical viewport
      ];
      const dprs = [1.0, 1.5, 2.0, 3.0];

      for (final mode in RenderQualityMode.values) {
        final budget = mode.budget;
        for (final logical in viewports) {
          final expectedAspect = logical.width / logical.height;
          for (final dpr in dprs) {
            final result = computeBoundedRenderSize(logical, dpr, budget);
            expect(
              result.width,
              inInclusiveRange(minRenderEdgePx, maxRenderEdgePx),
              reason: '$mode $logical @$dpr',
            );
            expect(
              result.height,
              inInclusiveRange(minRenderEdgePx, maxRenderEdgePx),
              reason: '$mode $logical @$dpr',
            );
            expect(
              result.pixelCount,
              lessThanOrEqualTo(budget.maxRenderPixels),
              reason: '$mode $logical @$dpr exceeded pixel cap: $result',
            );
            // Effective per-axis scale must never exceed min(dpr, maxDpr).
            final maxAllowedW =
                (logical.width * (dpr < budget.maxDpr ? dpr : budget.maxDpr))
                    .ceil();
            final maxAllowedH =
                (logical.height * (dpr < budget.maxDpr ? dpr : budget.maxDpr))
                    .ceil();
            expect(
              result.width,
              lessThanOrEqualTo(maxAllowedW),
              reason: '$mode $logical @$dpr exceeded DPR cap width',
            );
            expect(
              result.height,
              lessThanOrEqualTo(maxAllowedH),
              reason: '$mode $logical @$dpr exceeded DPR cap height',
            );
            expect(
              result.aspectRatio,
              closeTo(expectedAspect, 0.01),
              reason: '$mode $logical @$dpr distorted aspect ratio: $result',
            );
          }
        }
      }
    });

    test('fixes raw 3x mobile HiDPI 9x fragment explosion', () {
      const mobile = Size(390, 844);
      final raw3xPixels =
          (mobile.width * 3.0).round() * (mobile.height * 3.0).round();
      expect(raw3xPixels, 2962440);

      final fast = computeBoundedRenderSize(
        mobile,
        3.0,
        RenderQualityBudget.fast,
      );
      expect(fast, const RenderSurfaceSize(390, 844));
      expect(fast.pixelCount, 329160); // 9x fewer fragments than raw 3x

      final standard = computeBoundedRenderSize(
        mobile,
        3.0,
        RenderQualityBudget.standard,
      );
      expect(standard, const RenderSurfaceSize(585, 1266));
      expect(standard.pixelCount, 740610); // 4x fewer fragments than raw 3x

      final realistic = computeBoundedRenderSize(
        mobile,
        3.0,
        RenderQualityBudget.realistic,
      );
      expect(realistic, const RenderSurfaceSize(780, 1688));
      expect(
        realistic.pixelCount,
        1316640,
      ); // 2.25x fewer fragments than raw 3x
    });

    test('enforces 4096 per-axis clamp without distorting aspect ratio', () {
      // Very wide viewport where width would exceed 4096 at 2x DPR.
      const wide = Size(3000, 600);
      final result = computeBoundedRenderSize(
        wide,
        2.0,
        RenderQualityBudget.realistic,
      );
      expect(result.width, lessThanOrEqualTo(maxRenderEdgePx));
      expect(result.height, lessThanOrEqualTo(maxRenderEdgePx));
      expect(
        result.pixelCount,
        lessThanOrEqualTo(RenderQualityBudget.realistic.maxRenderPixels),
      );
      expect(result.aspectRatio, closeTo(5.0, 0.01));
    });

    test('handles degenerate, tiny, and non-finite inputs safely', () {
      for (final bad in const [
        Size.zero,
        Size(-100, 200),
        Size(double.nan, 600),
        Size(double.infinity, 600),
      ]) {
        expect(
          computeBoundedRenderSize(bad, 2.0, RenderQualityBudget.standard),
          const RenderSurfaceSize(minRenderEdgePx, minRenderEdgePx),
        );
      }

      // Non-positive or NaN DPR falls back to 1.0.
      expect(
        computeBoundedRenderSize(
          const Size(800, 600),
          0,
          RenderQualityBudget.standard,
        ),
        const RenderSurfaceSize(800, 600),
      );
      expect(
        computeBoundedRenderSize(
          const Size(800, 600),
          double.nan,
          RenderQualityBudget.standard,
        ),
        const RenderSurfaceSize(800, 600),
      );

      // Tiny logical size clamps up to minimum presenter edge (32).
      expect(
        computeBoundedRenderSize(
          const Size(10, 12),
          1.0,
          RenderQualityBudget.fast,
        ),
        const RenderSurfaceSize(minRenderEdgePx, minRenderEdgePx),
      );
    });
  });

  group('RenderQualityController', () {
    testWidgets(
      'transitions interactive -> settling (150ms) -> settled (350ms) and resets on repeat input',
      (tester) async {
        final controller = RenderQualityController(
          requestedMode: RenderQualityMode.realistic,
        );
        addTearDown(controller.dispose);

        expect(controller.interactionState, InteractionRenderState.settled);
        expect(controller.effectiveMode, RenderQualityMode.realistic);
        expect(controller.effectiveBudget.directionalShadowsEnabled, isTrue);

        var notifications = 0;
        controller.addListener(() => notifications++);

        controller.notifyInteraction();
        expect(controller.interactionState, InteractionRenderState.interactive);
        expect(controller.effectiveBudget.directionalShadowsEnabled, isFalse);
        expect(
          controller.effectiveBudget.proceduralFinishDetail,
          ProceduralFinishDetail.filtered,
        );
        expect(notifications, 1);

        // Repeated interaction during drag resets timers without spamming listeners.
        await tester.pump(const Duration(milliseconds: 100));
        expect(controller.interactionState, InteractionRenderState.interactive);
        controller.notifyInteraction();
        expect(notifications, 1);

        // 100ms after reset: still interactive (200ms total, 100ms idle).
        await tester.pump(const Duration(milliseconds: 100));
        expect(controller.interactionState, InteractionRenderState.interactive);

        // 150ms idle -> settling.
        await tester.pump(const Duration(milliseconds: 50));
        expect(controller.interactionState, InteractionRenderState.settling);
        expect(controller.effectiveBudget.directionalShadowsEnabled, isFalse);
        expect(notifications, 2);

        // 300ms idle -> still settling.
        await tester.pump(const Duration(milliseconds: 150));
        expect(controller.interactionState, InteractionRenderState.settling);

        // 350ms idle -> settled; full budget restored.
        await tester.pump(const Duration(milliseconds: 50));
        expect(controller.interactionState, InteractionRenderState.settled);
        expect(controller.effectiveBudget.directionalShadowsEnabled, isTrue);
        expect(
          controller.effectiveBudget.proceduralFinishDetail,
          ProceduralFinishDetail.enhanced,
        );
        expect(notifications, 3);
      },
    );

    testWidgets(
      'dispose cancels pending timers cleanly with no late notifications',
      (tester) async {
        final controller = RenderQualityController();
        var notifications = 0;
        controller.addListener(() => notifications++);

        controller.notifyInteraction();
        expect(controller.interactionState, InteractionRenderState.interactive);
        expect(notifications, 1);

        controller.dispose();
        // Advancing past both 150ms and 350ms must not throw or notify.
        await tester.pump(const Duration(milliseconds: 500));
        expect(notifications, 1);
        // Calling methods after dispose is a safe no-op.
        controller.notifyInteraction();
        controller.recordFrameInterval(const Duration(milliseconds: 40));
      },
    );

    test('frame-time hysteresis steps down only on sustained >20ms and recovers only on sustained headroom', () {
      final controller = RenderQualityController(
        requestedMode: RenderQualityMode.realistic,
      );
      addTearDown(controller.dispose);

      // Single outlier slow frame must NOT step down.
      controller.recordFrameInterval(const Duration(milliseconds: 45));
      expect(controller.effectiveMode, RenderQualityMode.realistic);

      // Alternating slow/fast frames must NOT thrash.
      for (var i = 0; i < 20; i++) {
        controller.recordFrameInterval(
          Duration(milliseconds: i.isEven ? 28 : 14),
        );
        expect(controller.effectiveMode, RenderQualityMode.realistic);
      }

      // Deadband frames (13..20ms) hold steady.
      for (var i = 0; i < 20; i++) {
        controller.recordFrameInterval(const Duration(milliseconds: 20));
        expect(controller.effectiveMode, RenderQualityMode.realistic);
      }

      // 3 consecutive slow frames (< 4) still hold steady.
      for (var i = 0; i < 3; i++) {
        controller.recordFrameInterval(const Duration(milliseconds: 24));
      }
      expect(controller.effectiveMode, RenderQualityMode.realistic);

      // 4th consecutive >20ms frame steps down realistic -> standard.
      controller.recordFrameInterval(const Duration(milliseconds: 24));
      expect(controller.effectiveMode, RenderQualityMode.standard);

      // Another 4 consecutive >20ms frames step down standard -> fast.
      for (var i = 0; i < 4; i++) {
        controller.recordFrameInterval(const Duration(milliseconds: 25));
      }
      expect(controller.effectiveMode, RenderQualityMode.fast);

      // Additional slow frames stay clamped at fast.
      for (var i = 0; i < 8; i++) {
        controller.recordFrameInterval(const Duration(milliseconds: 30));
      }
      expect(controller.effectiveMode, RenderQualityMode.fast);

      // A few fast frames must NOT immediately step back up.
      for (
        var i = 0;
        i < RenderQualityController.stepUpConsecutiveFrames - 1;
        i++
      ) {
        controller.recordFrameInterval(const Duration(milliseconds: 10));
      }
      expect(controller.effectiveMode, RenderQualityMode.fast);

      // Interrupted by a deadband frame resets headroom streak.
      controller.recordFrameInterval(const Duration(milliseconds: 16));
      controller.recordFrameInterval(const Duration(milliseconds: 10));
      expect(controller.effectiveMode, RenderQualityMode.fast);

      // Sustained headroom steps up fast -> standard (one tier at a time).
      for (
        var i = 0;
        i < RenderQualityController.stepUpConsecutiveFrames;
        i++
      ) {
        controller.recordFrameInterval(const Duration(milliseconds: 10));
      }
      expect(controller.effectiveMode, RenderQualityMode.standard);

      // Sustained headroom again steps up standard -> realistic.
      for (
        var i = 0;
        i < RenderQualityController.stepUpConsecutiveFrames;
        i++
      ) {
        controller.recordFrameInterval(const Duration(milliseconds: 9));
      }
      expect(controller.effectiveMode, RenderQualityMode.realistic);
    });

    testWidgets(
      'restores crisp requested mode when settled after interactive step-down',
      (tester) async {
        final controller = RenderQualityController(
          requestedMode: RenderQualityMode.standard,
        );
        addTearDown(controller.dispose);

        controller.notifyInteraction();
        for (
          var i = 0;
          i < RenderQualityController.stepDownConsecutiveFrames;
          i++
        ) {
          controller.recordFrameInterval(const Duration(milliseconds: 26));
        }
        expect(controller.effectiveMode, RenderQualityMode.fast);

        // At 150ms (settling), stay at fast to avoid reallocating on brief pause.
        await tester.pump(const Duration(milliseconds: 150));
        expect(controller.interactionState, InteractionRenderState.settling);
        expect(controller.effectiveMode, RenderQualityMode.fast);

        // At 350ms (settled), restore requested standard quality for still view.
        await tester.pump(const Duration(milliseconds: 200));
        expect(controller.interactionState, InteractionRenderState.settled);
        expect(controller.effectiveMode, RenderQualityMode.standard);

        // Starting another drag reuses the learned step-down immediately.
        controller.notifyInteraction();
        expect(controller.effectiveMode, RenderQualityMode.fast);
      },
    );

    test('adaptiveRendering=false locks effectiveMode to requestedMode', () {
      final controller = RenderQualityController(
        requestedMode: RenderQualityMode.realistic,
        adaptiveRendering: false,
      );
      addTearDown(controller.dispose);

      for (var i = 0; i < 10; i++) {
        controller.recordFrameInterval(const Duration(milliseconds: 35));
      }
      expect(controller.effectiveMode, RenderQualityMode.realistic);
      expect(controller.effectiveBudget, RenderQualityBudget.realistic);

      // Re-enabling adaptive rendering works, and turning it off clears step-down.
      controller.setAdaptiveRendering(true);
      for (var i = 0; i < 4; i++) {
        controller.recordFrameInterval(const Duration(milliseconds: 35));
      }
      expect(controller.effectiveMode, RenderQualityMode.standard);
      controller.setAdaptiveRendering(false);
      expect(controller.effectiveMode, RenderQualityMode.realistic);
    });
  });

  group('UserConfigStore 3D graphics persistence', () {
    test(
      'round-trips renderQualityMode and adaptiveRendering cleanly',
      () async {
        final root = await Directory.systemTemp.createTemp('domowik-quality-');
        addTearDown(() => root.delete(recursive: true));
        final file = File('${root.path}/config.json');

        final store = UserConfigStore(FileConfigStorage(file));
        expect(store.renderQualityMode, RenderQualityMode.standard);
        expect(store.adaptiveRendering, isTrue);

        await store.savePreferences(
          splitOrientation: SplitOrientation.vertical,
          unitSystem: UnitSystem.metric,
          renderQualityMode: RenderQualityMode.realistic,
          adaptiveRendering: false,
        );
        expect(store.renderQualityMode, RenderQualityMode.realistic);
        expect(store.adaptiveRendering, isFalse);

        final raw =
            jsonDecode(await file.readAsString()) as Map<String, Object?>;
        expect(raw['renderQualityMode'], 'realistic');
        expect(raw['adaptiveRendering'], isFalse);

        final restarted = UserConfigStore(FileConfigStorage(file));
        await restarted.load();
        expect(restarted.renderQualityMode, RenderQualityMode.realistic);
        expect(restarted.adaptiveRendering, isFalse);

        await restarted.saveRenderQualityMode(RenderQualityMode.fast);
        await restarted.saveAdaptiveRendering(true);
        final restartedAgain = UserConfigStore(FileConfigStorage(file));
        await restartedAgain.load();
        expect(restartedAgain.renderQualityMode, RenderQualityMode.fast);
        expect(restartedAgain.adaptiveRendering, isTrue);
      },
    );

    test('backward compatible with older configs missing new keys or having unknown values', () async {
      final legacyStorage = _MemoryStorage(
        jsonEncode({
          'version': 1,
          'assetDirectories': ['/library'],
          'splitOrientation': 'horizontal',
          'unitSystem': 'imperial',
          'futureKey': 'keep-me',
        }),
      );
      final legacyStore = UserConfigStore(legacyStorage);
      await legacyStore.load();
      expect(legacyStore.renderQualityMode, RenderQualityMode.standard);
      expect(legacyStore.adaptiveRendering, isTrue);

      // Unknown / future renderQualityMode and non-bool adaptiveRendering
      // must default safely without poisoning the config.
      final futureStorage = _MemoryStorage(
        jsonEncode({
          'version': 1,
          'assetDirectories': <String>[],
          'renderQualityMode': 'raytraced-ultra',
          'adaptiveRendering': 'invalid-type',
        }),
      );
      final futureStore = UserConfigStore(futureStorage);
      await futureStore.load();
      expect(futureStore.renderQualityMode, RenderQualityMode.standard);
      expect(futureStore.adaptiveRendering, isTrue);

      // Store stays writable and can save clean preferences afterward.
      await futureStore.saveRenderQualityMode(RenderQualityMode.fast);
      expect(futureStore.renderQualityMode, RenderQualityMode.fast);
    });
  });

  group('PreferencesDialog 3D Graphics section', () {
    testWidgets(
      'toggles quality mode and adaptive rendering and persists on Save',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(900, 900));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final storage = _MemoryStorage();
        final store = UserConfigStore(storage);
        await tester.pumpWidget(
          MaterialApp(
            home: Builder(
              builder: (context) => TextButton(
                onPressed: () => showDialog<bool>(
                  context: context,
                  builder: (_) => PreferencesDialog(store: store),
                ),
                child: const Text('Open preferences'),
              ),
            ),
          ),
        );

        await tester.tap(find.text('Open preferences'));
        await tester.pumpAndSettle();

        expect(find.text('3D Graphics'), findsOneWidget);
        expect(
          find.text('Automatically simplify rendering while moving'),
          findsOneWidget,
        );

        // Select Fast and turn off adaptive rendering, then Cancel -> unchanged.
        await tester.ensureVisible(
          find.byKey(const ValueKey('render-quality-mode')),
        );
        await tester.tap(find.byKey(const ValueKey('render-quality-mode')));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Fast').last);
        await tester.pumpAndSettle();

        await tester.ensureVisible(
          find.byKey(const ValueKey('adaptive-rendering')),
        );
        await tester.tap(find.byKey(const ValueKey('adaptive-rendering')));
        await tester.pumpAndSettle();

        await tester.tap(find.text('Cancel'));
        await tester.pumpAndSettle();
        expect(store.renderQualityMode, RenderQualityMode.standard);
        expect(store.adaptiveRendering, isTrue);

        // Reopen, select Realistic and disable adaptive rendering, then Save.
        await tester.tap(find.text('Open preferences'));
        await tester.pumpAndSettle();

        await tester.ensureVisible(
          find.byKey(const ValueKey('render-quality-mode')),
        );
        await tester.tap(find.byKey(const ValueKey('render-quality-mode')));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Realistic').last);
        await tester.pumpAndSettle();

        await tester.ensureVisible(
          find.byKey(const ValueKey('adaptive-rendering')),
        );
        await tester.tap(find.byKey(const ValueKey('adaptive-rendering')));
        await tester.pumpAndSettle();

        await tester.tap(find.widgetWithText(FilledButton, 'Save'));
        await tester.pumpAndSettle();

        expect(find.byType(PreferencesDialog), findsNothing);
        expect(store.renderQualityMode, RenderQualityMode.realistic);
        expect(store.adaptiveRendering, isFalse);

        // Survives restart from storage.
        final reloaded = UserConfigStore(storage);
        await reloaded.load();
        expect(reloaded.renderQualityMode, RenderQualityMode.realistic);
        expect(reloaded.adaptiveRendering, isFalse);
      },
    );
  });

  group('ThreeDView DPR budgeting, quick-switch, and interaction adaptation', () {
    testWidgets(
      'applies bounded render dimensions at 3x DPR and switches via toolbar chip without resizing on bare pointer-down',
      (tester) async {
        tester.view.devicePixelRatio = 3.0;
        tester.view.physicalSize = const Size(1200, 1800); // 400x600 logical
        addTearDown(() {
          tester.view.resetDevicePixelRatio();
          tester.view.resetPhysicalSize();
        });

        final cameraSizes = <RenderSurfaceSize>[];
        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          (call) async {
            if (call.method == 'create') {
              return {'textureId': 88, 'session': 3};
            }
            if (call.method == 'camera' || call.method == 'scene') {
              final args = call.arguments as Map;
              cameraSizes.add(
                RenderSurfaceSize(args['width'] as int, args['height'] as int),
              );
            }
            return null;
          },
        );
        addTearDown(
          () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            ThreeDViewState.channel,
            null,
          ),
        );

        final key = GlobalKey<ThreeDViewState>();
        final controller = RenderQualityController(
          requestedMode: RenderQualityMode.standard,
        );
        addTearDown(controller.dispose);
        final modeChanges = <RenderQualityMode>[];

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: ThreeDView(
                key: key,
                core: const _SceneCore(),
                handle: 1,
                revision: 1,
                levelIds: const ['level'],
                ghostedIds: const [],
                floorElevationMm: 0,
                active: true,
                qualityController: controller,
                onRenderQualityModeChanged: modeChanges.add,
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        final logicalViewport = key.currentState!.viewportSize;
        final expectedStandard = computeBoundedRenderSize(
          logicalViewport,
          3.0,
          RenderQualityBudget.standard,
        );
        expect(cameraSizes, isNotEmpty);
        expect(cameraSizes.last, expectedStandard);
        // Must stay well below raw 3.0x DPR dimensions.
        expect(
          cameraSizes.last.width,
          lessThan((logicalViewport.width * 3.0).round()),
        );

        // Bare pointer-down + up (a click) must NOT enter interactive or resize.
        final sizesBeforeClick = cameraSizes.length;
        await tester.tap(find.byType(Texture));
        await tester.pump();
        expect(controller.interactionState, InteractionRenderState.settled);
        expect(cameraSizes.length, sizesBeforeClick);

        // Dragging enters interactive without resizing when GPU frames are fast.
        await tester.drag(find.byType(Texture), const Offset(60, 20));
        await tester.pump();
        expect(controller.interactionState, InteractionRenderState.interactive);
        expect(cameraSizes.last, expectedStandard);

        // Sustained >20ms frames during interaction step down Standard -> Fast
        // and resize the render target ONCE to Fast's pixel tier.
        for (
          var i = 0;
          i < RenderQualityController.stepDownConsecutiveFrames;
          i++
        ) {
          controller.recordFrameInterval(const Duration(milliseconds: 28));
        }
        await tester.pump();
        final expectedFast = computeBoundedRenderSize(
          logicalViewport,
          3.0,
          RenderQualityBudget.fast,
        );
        expect(controller.effectiveMode, RenderQualityMode.fast);
        expect(cameraSizes.last, expectedFast);

        // At 150ms idle (settling), keep Fast size (no mid-pause reallocation).
        final countAtStepDown = cameraSizes.length;
        await tester.pump(const Duration(milliseconds: 150));
        expect(controller.interactionState, InteractionRenderState.settling);
        expect(cameraSizes.length, countAtStepDown);

        // At 350ms idle (settled), restore Standard size once for crisp view.
        await tester.pump(const Duration(milliseconds: 200));
        expect(controller.interactionState, InteractionRenderState.settled);
        expect(controller.effectiveMode, RenderQualityMode.standard);
        expect(cameraSizes.last, expectedStandard);

        // Quick-switch chip changes to Realistic and invokes host callback.
        final qualitySelector = find.byKey(
          const ValueKey('3d-quality-selector'),
        );
        expect(qualitySelector, findsOneWidget);
        await tester.ensureVisible(qualitySelector);
        await tester.pumpAndSettle();
        await tester.tap(qualitySelector);
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('3d-quality-realistic')));
        await tester.pumpAndSettle();

        final expectedRealistic = computeBoundedRenderSize(
          logicalViewport,
          3.0,
          RenderQualityBudget.realistic,
        );
        expect(modeChanges, [RenderQualityMode.realistic]);
        expect(controller.requestedMode, RenderQualityMode.realistic);
        expect(cameraSizes.last, expectedRealistic);

        // Clean view hides the quick-switch chip alongside other toolbar chrome.
        final cleanView = find.byKey(const ValueKey('3d-clean-view'));
        await tester.ensureVisible(cleanView);
        await tester.pumpAndSettle();
        await tester.tap(cleanView);
        await tester.pumpAndSettle();
        expect(find.byKey(const ValueKey('3d-quality-selector')), findsNothing);

        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pumpAndSettle();
      },
    );

    testWidgets(
      'ThreeDView forwards shadowsEnabled, finishDetail, and specularEnabled across modes and settle',
      (tester) async {
        final cameraPackets = <Map<Object?, Object?>>[];
        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          (call) async {
            if (call.method == 'create') {
              return {'textureId': 91, 'session': 4};
            }
            if (call.method == 'camera' || call.method == 'scene') {
              cameraPackets.add(
                Map<Object?, Object?>.from(call.arguments as Map),
              );
            }
            return null;
          },
        );
        addTearDown(
          () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            ThreeDViewState.channel,
            null,
          ),
        );

        final controller = RenderQualityController(
          requestedMode: RenderQualityMode.standard,
        );
        addTearDown(controller.dispose);

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: ThreeDView(
                core: const _SceneCore(),
                handle: 1,
                revision: 1,
                levelIds: const ['level'],
                ghostedIds: const [],
                floorElevationMm: 0,
                active: true,
                qualityController: controller,
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // Standard mode: shadows OFF, filtered finish detail (1), specular ON.
        expect(cameraPackets, isNotEmpty);
        expect(cameraPackets.last['shadowsEnabled'], isFalse);
        expect(cameraPackets.last['finishDetail'], 1);
        expect(cameraPackets.last['specularEnabled'], isTrue);

        // Switch to Fast: shadows OFF, simplified finish (0), specular OFF.
        controller.setRequestedMode(RenderQualityMode.fast);
        await tester.pump();
        expect(cameraPackets.last['shadowsEnabled'], isFalse);
        expect(cameraPackets.last['finishDetail'], 0);
        expect(cameraPackets.last['specularEnabled'], isFalse);

        // Switch to Realistic (settled): shadows ON, enhanced finish (2), specular ON.
        controller.setRequestedMode(RenderQualityMode.realistic);
        await tester.pump();
        expect(cameraPackets.last['shadowsEnabled'], isTrue);
        expect(cameraPackets.last['finishDetail'], 2);
        expect(cameraPackets.last['specularEnabled'], isTrue);

        // Orbit drag in Realistic disables shadows immediately during interaction.
        await tester.drag(find.byType(Texture), const Offset(50, 10));
        await tester.pump();
        expect(cameraPackets.last['shadowsEnabled'], isFalse);
        expect(cameraPackets.last['finishDetail'], 1);

        // Settling after 350ms re-enables shadows automatically without needing a resize.
        await tester.pump(const Duration(milliseconds: 360));
        expect(cameraPackets.last['shadowsEnabled'], isTrue);
        expect(cameraPackets.last['finishDetail'], 2);

        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pumpAndSettle();
      },
    );
  });

  group('Safe 2D enforcement and .domo isolation', () {
    testWidgets(
      'quality preferences can never override Safe 2D and never dirty the .domo plan',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1200, 900));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final suffix = Platform.isMacOS ? 'dylib' : 'so';
        final bridge = Bridge(
          File('target/release/libdomowik_bridge.$suffix').absolute.path,
        );
        final core = FfiCore(bridge);
        final storage = _MemoryStorage();
        final store = UserConfigStore(storage);
        var surfaceCreates = 0;

        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          (call) async {
            if (call.method == 'create') {
              surfaceCreates++;
              return {'textureId': 99, 'session': 1};
            }
            return null;
          },
        );
        addTearDown(() {
          tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            ThreeDViewState.channel,
            null,
          );
        });

        await store.savePreferences(
          splitOrientation: SplitOrientation.vertical,
          unitSystem: UnitSystem.metric,
          defaultViewMode: '3d',
          renderQualityMode: RenderQualityMode.realistic,
          adaptiveRendering: false,
        );

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(
              bridgeLoader: () => core,
              configStore: store,
              graphicsPolicy: WebGraphicsPolicy.forBrowser(
                userAgent: 'Mozilla/5.0 (X11; Linux x86_64) Firefox/159.0',
                page: Uri.parse('https://editor.invalid/'),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();

        // Safe 2D strictly refuses to mount ThreeDView even when quality is Realistic.
        expect(find.byKey(const ValueKey('safe-2d-banner')), findsOneWidget);
        expect(find.byType(ThreeDView), findsNothing);
        expect(surfaceCreates, 0);

        // Changing 3D graphics preferences in PreferencesDialog still respects Safe 2D
        // and never marks the .domo plan as unsaved.
        await tester.tap(find.byTooltip('Preferences'));
        await tester.pumpAndSettle();
        await tester.ensureVisible(
          find.byKey(const ValueKey('render-quality-mode')),
        );
        await tester.tap(find.byKey(const ValueKey('render-quality-mode')));
        await tester.pumpAndSettle();
        await tester.tap(find.text('Fast').last);
        await tester.pumpAndSettle();
        await tester.tap(find.widgetWithText(FilledButton, 'Save').last);
        await tester.pumpAndSettle();

        expect(store.renderQualityMode, RenderQualityMode.fast);
        expect(find.byType(ThreeDView), findsNothing);
        expect(surfaceCreates, 0);
        expect(find.textContaining('• Unsaved'), findsNothing);

        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pumpAndSettle();
        expect(bridge.openPlans(), 0);
        expect(bridge.outstandingBuffers(), 0);
      },
    );

    testWidgets(
      'quick-switch in PlanPage 3D view persists to client config without dirtying .domo',
      (tester) async {
        await tester.binding.setSurfaceSize(const Size(1200, 900));
        addTearDown(() => tester.binding.setSurfaceSize(null));

        final suffix = Platform.isMacOS ? 'dylib' : 'so';
        final bridge = Bridge(
          File('target/release/libdomowik_bridge.$suffix').absolute.path,
        );
        final core = FfiCore(bridge);
        final storage = _MemoryStorage();
        final store = UserConfigStore(storage);

        tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          (call) async =>
              call.method == 'create' ? {'textureId': 75, 'session': 2} : null,
        );
        addTearDown(() {
          tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
            ThreeDViewState.channel,
            null,
          );
        });

        await tester.pumpWidget(
          MaterialApp(
            home: PlanPage(bridgeLoader: () => core, configStore: store),
          ),
        );
        await tester.pumpAndSettle();

        await tester.tap(find.byKey(const ValueKey('view-mode-menu')));
        await tester.pumpAndSettle();
        await tester.tap(find.text('3D view').last);
        await tester.pumpAndSettle();

        final qualitySelector = find.byKey(
          const ValueKey('3d-quality-selector'),
        );
        expect(qualitySelector, findsOneWidget);
        await tester.tap(qualitySelector);
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey('3d-quality-fast')));
        await tester.pumpAndSettle();

        expect(store.renderQualityMode, RenderQualityMode.fast);
        expect(find.textContaining('• Unsaved'), findsNothing);
        final persisted =
            jsonDecode(utf8.decode(storage.bytes!)) as Map<String, Object?>;
        expect(persisted['renderQualityMode'], 'fast');

        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pumpAndSettle();
        expect(bridge.openPlans(), 0);
        expect(bridge.outstandingBuffers(), 0);
      },
    );
  });
}
