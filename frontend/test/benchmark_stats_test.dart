import 'dart:convert';

import 'package:domowik_editor/benchmark_stats.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('DistributionStats and Summary percentiles', () {
    test('percentiles are nearest-rank without interpolation', () {
      final s = Summary.of([for (var i = 1; i <= 100; i++) i])!;
      expect(s, isA<DistributionStats>());
      expect(s.count, 100);
      expect(s.min, 1);
      expect(s.p50, 50);
      expect(s.p90, 90);
      expect(s.p95, 95);
      expect(s.p99, 99);
      expect(s.max, 100);
      expect(s.mean, 50.5);
      final small = Summary.of([30, 10, 20])!;
      expect(small.p50, 20);
      expect(small.p99, 30);
      expect(Summary.of(const []), isNull);
    });

    test('handles single-sample, unsorted, and duplicate distributions', () {
      final single = DistributionStats.of([42.5])!;
      expect(single.count, 1);
      expect(single.min, 42.5);
      expect(single.mean, 42.5);
      expect(single.stdev, 0);
      expect(single.p50, 42.5);
      expect(single.p90, 42.5);
      expect(single.p95, 42.5);
      expect(single.p99, 42.5);
      expect(single.max, 42.5);

      // 20 unsorted samples: nearest-rank indices (0-based):
      // p50 -> 9, p90 -> 17, p95 -> 18, p99 -> 19.
      final unsorted = DistributionStats.of([
        19,
        1,
        15,
        15,
        3,
        2,
        10,
        20,
        4,
        18,
        5,
        6,
        7,
        8,
        9,
        11,
        12,
        13,
        14,
        16,
      ])!;
      expect(unsorted.count, 20);
      expect(unsorted.min, 1);
      expect(unsorted.p50, 10);
      expect(unsorted.p90, 18);
      expect(unsorted.p95, 19);
      expect(unsorted.p99, 20);
      expect(unsorted.max, 20);
    });

    test('rejects non-finite samples and round-trips JSON cleanly', () {
      expect(
        () => DistributionStats.of([1.0, double.nan]),
        throwsArgumentError,
      );
      expect(
        () => DistributionStats.of([1.0, double.infinity]),
        throwsArgumentError,
      );
      expect(
        () => DistributionStats.of([double.negativeInfinity]),
        throwsArgumentError,
      );

      final stats = DistributionStats.of([4, 8, 12, 16, 20])!;
      final encoded =
          jsonDecode(jsonEncode(stats.toJson())) as Map<String, Object?>;
      expect(DistributionStats.fromJson(encoded), stats);
      expect(
        () => DistributionStats.fromJson({...encoded, 'count': 0}),
        throwsFormatException,
      );
    });
  });

  group('FrameSample and inputLatencies', () {
    test('frames are attributed to their vsync window', () {
      const frames = [
        FrameSample(1000, 2000, 3000, 6000),
        FrameSample(2000, 1000, 1000, 20000),
        FrameSample(3000, 1000, 1000, 40000),
        FrameSample(9000, 1000, 1000, 1000),
      ];
      final s = summariseFrames(frames, 1000, 3000);
      expect(s['count'], 3);
      expect(s['over16'], 2);
      expect(s['over33'], 1);
      expect((s['totalMs'] as Map)['max'], 40);
    });

    test('a load that started after a move but showed an older preview '
        'is not credited with it', () {
      // Move B (revision 1) is previewed by load A2. Move C is dispatched at
      // 3000 and carried by revision 2, but load A2 starts at 3500, before
      // C's preview reaches the core, so it still shows revision 1. Only
      // load A3 (revision 2) shows C.
      const moves = [(1000, 1), (3000, 2)];
      const loads = [(3500, 4500, 1), (6000, 7000, 2)];
      expect(inputLatencies(moves, loads), [3.5, 4.0]);
    });

    test('a move no installed scene showed has no latency', () {
      expect(inputLatencies(const [(1000, 3)], const [(2000, 2500, 2)]), [
        null,
      ]);
    });
  });

  group('InteractionTimingSample and InteractionTimingBreakdown', () {
    test(
      'computes per-stage deltas, end-to-end latencies, and JSON round-trip',
      () {
        const sample = InteractionTimingSample(
          inputReceivedUs: 1000,
          previewCommandUs: 1250,
          sceneDerivedUs: 2750,
          dswEncodedUs: 3100,
          dswDecodedUs: 3500,
          gpuSubmittedUs: 4200,
          firstFramePresentedUs: 5800,
          detailedAssetPresentedUs: 18800,
        );
        expect(sample.isMonotonic, isTrue);
        expect(sample.validateMonotonicity(), isEmpty);
        expect(sample.inputToPreviewCommandUs, 250);
        expect(sample.previewCommandToSceneDerivedUs, 1500);
        expect(sample.sceneDerivedToDswEncodedUs, 350);
        expect(sample.dswEncodedToDswDecodedUs, 400);
        expect(sample.dswDecodedToGpuSubmittedUs, 700);
        expect(sample.gpuSubmittedToFirstFrameUs, 1600);
        expect(sample.firstFrameToDetailedAssetUs, 13000);
        expect(sample.inputToSceneDerivedUs, 1750);
        expect(sample.inputToDswEncodedUs, 2100);
        expect(sample.inputToDswDecodedUs, 2500);
        expect(sample.inputToGpuSubmittedUs, 3200);
        expect(sample.firstFeedbackUs, 4800);
        expect(sample.firstFeedbackMs, 4.8);
        expect(sample.detailedAssetLatencyUs, 17800);
        expect(sample.detailedAssetLatencyMs, 17.8);

        final roundTripped = InteractionTimingSample.fromJson(
          jsonDecode(jsonEncode(sample.toJson())) as Map<String, Object?>,
        );
        expect(roundTripped, sample);
      },
    );

    test('validates monotonicity across skipped optional stages', () {
      // Desktop native path omits DSW encode/decode, yet gpuSubmittedUs
      // preceding sceneDerivedUs must still be caught.
      const nativeOk = InteractionTimingSample(
        inputReceivedUs: 1000,
        previewCommandUs: 1200,
        sceneDerivedUs: 2000,
        gpuSubmittedUs: 2500,
        firstFramePresentedUs: 4000,
      );
      expect(nativeOk.isMonotonic, isTrue);
      expect(nativeOk.sceneDerivedToDswEncodedUs, isNull);
      expect(nativeOk.dswEncodedToDswDecodedUs, isNull);
      expect(nativeOk.dswDecodedToGpuSubmittedUs, isNull);
      expect(nativeOk.firstFeedbackUs, 3000);

      const nonMonotonic = InteractionTimingSample(
        inputReceivedUs: 1000,
        previewCommandUs: 1200,
        sceneDerivedUs: 2500,
        gpuSubmittedUs: 2100,
        firstFramePresentedUs: 2000,
      );
      expect(nonMonotonic.isMonotonic, isFalse);
      final violations = nonMonotonic.validateMonotonicity();
      expect(violations, hasLength(2));
      expect(violations[0], contains('gpuSubmittedUs'));
      expect(violations[1], contains('firstFramePresentedUs'));
    });

    test('aggregates stage distributions and serializes without colliding '
        'on legacy missing key', () {
      final samples = [
        for (var i = 1; i <= 20; i++)
          InteractionTimingSample(
            inputReceivedUs: 10000,
            previewCommandUs: 10000 + i * 10,
            sceneDerivedUs: 10000 + i * 10 + i * 100,
            dswEncodedUs: 10000 + i * 110 + i * 20,
            dswDecodedUs: 10000 + i * 130 + i * 30,
            gpuSubmittedUs: 10000 + i * 160 + i * 40,
            firstFramePresentedUs: 10000 + i * 200 + i * 50,
            detailedAssetPresentedUs: i.isEven
                ? 10000 + i * 250 + i * 500
                : null,
          ),
      ];
      final breakdown = InteractionTimingBreakdown.of(samples, missing: 2);
      expect(breakdown.count, 20);
      expect(breakdown.missing, 2);
      expect(breakdown.nonMonotonicCount, 0);
      expect(breakdown.inputToPreviewCommandUs!.p50, 100);
      expect(breakdown.inputToPreviewCommandUs!.p95, 190);
      expect(breakdown.inputToPreviewCommandUs!.p99, 200);
      expect(breakdown.inputToPreviewCommandUs!.max, 200);
      expect(breakdown.previewCommandToSceneDerivedUs!.p50, 1000);
      expect(breakdown.sceneDerivedToDswEncodedUs!.p95, 380);
      expect(breakdown.dswEncodedToDswDecodedUs!.p95, 570);
      expect(breakdown.dswDecodedToGpuSubmittedUs!.p95, 760);
      expect(breakdown.gpuSubmittedToFirstFrameUs!.p95, 950);
      expect(breakdown.firstFrameToDetailedAssetUs!.count, 10);
      expect(breakdown.firstFeedbackUs!.p50, 2500);
      expect(breakdown.firstFeedbackMs!.p50, 2.5);
      expect(breakdown.detailedAssetLatencyUs!.count, 10);
      expect(breakdown.detailedAssetLatencyMs!.max, 15.0);

      final encoded =
          jsonDecode(jsonEncode(breakdown.toJson())) as Map<String, Object?>;
      expect(encoded.containsKey('missing'), isFalse);
      expect(encoded['missingSamples'], 2);
      expect(InteractionTimingBreakdown.fromJson(encoded), breakdown);
    });

    test(
      'interactionDragTimings attributes preview loads by pose revision',
      () {
        const moves = [(1000, 1150, 1), (3000, 3120, 2), (5000, 5100, 3)];
        const loads = [(3500, 4500, 1), (6000, 7000, 2)];
        final result = interactionDragTimings(moves, loads);
        expect(result.missing, 1);
        expect(result.samples, hasLength(2));
        expect(result.samples[0].firstFeedbackUs, 3500);
        expect(result.samples[0].inputToPreviewCommandUs, 150);
        expect(result.samples[1].firstFeedbackUs, 4000);
        expect(result.samples[1].inputToPreviewCommandUs, 120);
        expect(result.samples.every((s) => s.isMonotonic), isTrue);
      },
    );
  });

  group('WorkCounters and deterministic CI invariants', () {
    test(
      'deltaFrom subtracts cumulative counters and preserves queue gauge',
      () {
        const before = WorkCounters(
          fullSceneBuilds: 2,
          poseOnlyUpdates: 10,
          modelDecodes: 4,
          parametricMeshesGenerated: 6,
          meshUploadBytes: 120000,
          textureUploadBytes: 65536,
          instanceUploadBytes: 8192,
          shadowMapDraws: 20,
          cacheHits: 15,
          cacheEvictions: 1,
          pendingAssetQueueDepth: 3,
        );
        const after = WorkCounters(
          fullSceneBuilds: 2,
          poseOnlyUpdates: 25,
          modelDecodes: 4,
          parametricMeshesGenerated: 6,
          meshUploadBytes: 120000,
          textureUploadBytes: 65536,
          instanceUploadBytes: 12288,
          shadowMapDraws: 20,
          cacheHits: 30,
          cacheEvictions: 1,
          pendingAssetQueueDepth: 0,
        );
        final delta = after.deltaFrom(before);
        expect(delta.isNonNegative, isTrue);
        expect(delta.fullSceneBuilds, 0);
        expect(delta.poseOnlyUpdates, 15);
        expect(delta.modelDecodes, 0);
        expect(delta.parametricMeshesGenerated, 0);
        expect(delta.meshUploadBytes, 0);
        expect(delta.textureUploadBytes, 0);
        expect(delta.instanceUploadBytes, 4096);
        expect(delta.shadowMapDraws, 0);
        expect(delta.cacheHits, 15);
        expect(delta.cacheEvictions, 0);
        // Instantaneous gauge reflects end-of-window depth, never 0 - 3 = -3.
        expect(delta.pendingAssetQueueDepth, 0);
      },
    );

    test(
      'WorkCounters serializes all 11 fields and defaults absent JSON keys',
      () {
        const counters = WorkCounters(
          fullSceneBuilds: 1,
          poseOnlyUpdates: 12,
          modelDecodes: 4,
          parametricMeshesGenerated: 6,
          meshUploadBytes: 245760,
          textureUploadBytes: 131072,
          instanceUploadBytes: 14848,
          shadowMapDraws: 50,
          cacheHits: 44,
          cacheEvictions: 2,
          pendingAssetQueueDepth: 1,
        );
        final jsonMap =
            jsonDecode(jsonEncode(counters.toJson())) as Map<String, Object?>;
        expect(
          jsonMap.keys,
          unorderedEquals([
            'fullSceneBuilds',
            'poseOnlyUpdates',
            'modelDecodes',
            'parametricMeshesGenerated',
            'meshUploadBytes',
            'textureUploadBytes',
            'instanceUploadBytes',
            'shadowMapDraws',
            'cacheHits',
            'cacheEvictions',
            'pendingAssetQueueDepth',
          ]),
        );
        expect(WorkCounters.fromJson(jsonMap), counters);
        expect(WorkCounters.fromJson(const {}), WorkCounters.zero);
        expect(
          WorkCounters.fromJson(const {'modelDecodes': 3, 'unrelated': 'ok'}),
          const WorkCounters(modelDecodes: 3),
        );
      },
    );

    test(
      'cameraNavigation invariant enforces zero scene builds and uploads',
      () {
        final invariant = scenarioWorkCounterInvariant('orbit')!;
        expect(invariant.isSatisfiedBy(WorkCounters.zero), isTrue);

        const cleanOrbit = WorkCounters(shadowMapDraws: 120, cacheHits: 240);
        expect(invariant.check(cleanOrbit), isEmpty);

        const regressedOrbit = WorkCounters(
          fullSceneBuilds: 1,
          meshUploadBytes: 4096,
          textureUploadBytes: 1024,
          instanceUploadBytes: 512,
        );
        final violations = invariant.check(regressedOrbit);
        expect(
          violations.map((v) => v.counter),
          unorderedEquals([
            'fullSceneBuilds',
            'meshUploadBytes',
            'textureUploadBytes',
            'instanceUploadBytes',
          ]),
        );
        expect(violations.first.toJson()['invariant'], 'orbit-no-uploads');
      },
    );

    test(
      'poseOnlyInteraction and settledQueue invariants detect regressions',
      () {
        final dragInvariant = WorkCounterInvariant.poseOnlyInteraction(
          name: 'drag-preview',
          minPoseOnlyUpdates: 10,
          maxInstanceUploadBytes: 65536,
        );
        const healthyDrag = WorkCounters(
          poseOnlyUpdates: 48,
          instanceUploadBytes: 32768,
          cacheHits: 48,
        );
        expect(dragInvariant.isSatisfiedBy(healthyDrag), isTrue);

        const brokenDrag = WorkCounters(
          fullSceneBuilds: 2,
          poseOnlyUpdates: 4,
          modelDecodes: 1,
          parametricMeshesGenerated: 3,
          meshUploadBytes: 16384,
          instanceUploadBytes: 100000,
        );
        final dragViolations = dragInvariant.check(brokenDrag);
        expect(
          dragViolations.map((v) => v.counter),
          unorderedEquals([
            'fullSceneBuilds',
            'poseOnlyUpdates',
            'modelDecodes',
            'parametricMeshesGenerated',
            'meshUploadBytes',
            'instanceUploadBytes',
          ]),
        );

        final settled = WorkCounterInvariant.settledQueue();
        expect(settled.isSatisfiedBy(WorkCounters.zero), isTrue);
        expect(
          settled.check(const WorkCounters(pendingAssetQueueDepth: 2)),
          hasLength(1),
        );

        final custom = const WorkCounterInvariant(
          name: 'cache-budget',
          cacheHits: CounterBound.atLeast(30),
          cacheEvictions: CounterBound.atMost(2),
          shadowMapDraws: CounterBound(min: 0, max: 64),
        );
        expect(
          custom.isSatisfiedBy(
            const WorkCounters(
              cacheHits: 35,
              cacheEvictions: 1,
              shadowMapDraws: 50,
            ),
          ),
          isTrue,
        );
        expect(
          custom.check(
            const WorkCounters(
              cacheHits: 10,
              cacheEvictions: 5,
              shadowMapDraws: 90,
            ),
          ),
          hasLength(3),
        );
        expect(
          CounterBound.fromJson(const CounterBound(min: 1, max: 5).toJson()),
          const CounterBound(min: 1, max: 5),
        );
      },
    );
  });
}
