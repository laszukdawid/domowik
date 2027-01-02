import 'dart:math' as math;
import 'dart:ui' show FramePhase, FrameTiming;

/// Order statistics over one metric's samples.
///
/// Percentiles are nearest-rank, as in docs/BENCHMARK-INTERACTION.md: samples
/// sorted ascending, the p-th percentile is the sample at index
/// `ceil(p/100 × n) − 1`. No interpolation and no outlier rejection.
class DistributionStats {
  const DistributionStats({
    required this.count,
    required this.min,
    required this.mean,
    required this.stdev,
    required this.p50,
    required this.p90,
    required this.p95,
    required this.p99,
    required this.max,
  });

  final int count;
  final double min;
  final double mean;
  final double stdev;
  final double p50;
  final double p90;
  final double p95;
  final double p99;
  final double max;

  /// Summarises [samples] using nearest-rank percentiles, or returns null when
  /// [samples] is empty. Throws [ArgumentError] on any non-finite sample.
  static DistributionStats? of(Iterable<num> samples) {
    final sorted = <double>[];
    for (final sample in samples) {
      final value = sample.toDouble();
      if (!value.isFinite) {
        throw ArgumentError.value(sample, 'samples', 'must be finite');
      }
      sorted.add(value);
    }
    if (sorted.isEmpty) return null;
    sorted.sort();
    double rank(double p) =>
        sorted[math.max(0, (p / 100 * sorted.length).ceil() - 1)];
    final mean = sorted.reduce((a, b) => a + b) / sorted.length;
    final variance =
        sorted.fold<double>(0, (s, v) => s + (v - mean) * (v - mean)) /
        sorted.length;
    return DistributionStats(
      count: sorted.length,
      min: sorted.first,
      mean: mean,
      stdev: math.sqrt(variance),
      p50: rank(50),
      p90: rank(90),
      p95: rank(95),
      p99: rank(99),
      max: sorted.last,
    );
  }

  factory DistributionStats.fromJson(Map<String, Object?> json) {
    double reqDouble(String key) {
      final raw = json[key];
      if (raw is! num || !raw.toDouble().isFinite) {
        throw FormatException('DistributionStats.$key must be a finite number');
      }
      return raw.toDouble();
    }

    final countRaw = json['count'];
    if (countRaw is! int || countRaw <= 0) {
      throw const FormatException(
        'DistributionStats.count must be a positive int',
      );
    }
    return DistributionStats(
      count: countRaw,
      min: reqDouble('min'),
      mean: reqDouble('mean'),
      stdev: reqDouble('stdev'),
      p50: reqDouble('p50'),
      p90: reqDouble('p90'),
      p95: reqDouble('p95'),
      p99: reqDouble('p99'),
      max: reqDouble('max'),
    );
  }

  Map<String, Object> toJson() => {
    'count': count,
    'min': min,
    'mean': mean,
    'stdev': stdev,
    'p50': p50,
    'p90': p90,
    'p95': p95,
    'p99': p99,
    'max': max,
  };

  @override
  bool operator ==(Object other) =>
      other is DistributionStats &&
      count == other.count &&
      min == other.min &&
      mean == other.mean &&
      stdev == other.stdev &&
      p50 == other.p50 &&
      p90 == other.p90 &&
      p95 == other.p95 &&
      p99 == other.p99 &&
      max == other.max;

  @override
  int get hashCode =>
      Object.hash(count, min, mean, stdev, p50, p90, p95, p99, max);

  @override
  String toString() =>
      'DistributionStats(count: $count, p50: $p50, p95: $p95, p99: $p99, max: $max)';
}

/// Backward-compatible alias for [DistributionStats].
typedef Summary = DistributionStats;

/// Monotonic microsecond timestamps across one user interaction pipeline:
/// `inputReceivedUs` -> `previewCommandUs` -> `sceneDerivedUs` ->
/// `dswEncodedUs` -> `dswDecodedUs` -> `gpuSubmittedUs` ->
/// `firstFramePresentedUs` -> `detailedAssetPresentedUs`.
///
/// Stages not applicable to a platform or path (for example DSW wire transport
/// on native desktop, or [detailedAssetPresentedUs] when geometry is already
/// resident) remain null rather than being fabricated as zero.
class InteractionTimingSample {
  const InteractionTimingSample({
    required this.inputReceivedUs,
    this.previewCommandUs,
    this.sceneDerivedUs,
    this.dswEncodedUs,
    this.dswDecodedUs,
    this.gpuSubmittedUs,
    this.firstFramePresentedUs,
    this.detailedAssetPresentedUs,
  });

  final int inputReceivedUs;
  final int? previewCommandUs;
  final int? sceneDerivedUs;
  final int? dswEncodedUs;
  final int? dswDecodedUs;
  final int? gpuSubmittedUs;
  final int? firstFramePresentedUs;
  final int? detailedAssetPresentedUs;

  static int? _delta(int? start, int? end) =>
      (start == null || end == null) ? null : end - start;

  // Adjacent per-stage durations in microseconds (null if either stage absent).
  int? get inputToPreviewCommandUs => _delta(inputReceivedUs, previewCommandUs);
  int? get previewCommandToSceneDerivedUs =>
      _delta(previewCommandUs, sceneDerivedUs);
  int? get sceneDerivedToDswEncodedUs => _delta(sceneDerivedUs, dswEncodedUs);
  int? get dswEncodedToDswDecodedUs => _delta(dswEncodedUs, dswDecodedUs);
  int? get dswDecodedToGpuSubmittedUs => _delta(dswDecodedUs, gpuSubmittedUs);
  int? get gpuSubmittedToFirstFrameUs =>
      _delta(gpuSubmittedUs, firstFramePresentedUs);
  int? get firstFrameToDetailedAssetUs =>
      _delta(firstFramePresentedUs, detailedAssetPresentedUs);

  // Cumulative latencies from inputReceivedUs.
  int? get inputToSceneDerivedUs => _delta(inputReceivedUs, sceneDerivedUs);
  int? get inputToDswEncodedUs => _delta(inputReceivedUs, dswEncodedUs);
  int? get inputToDswDecodedUs => _delta(inputReceivedUs, dswDecodedUs);
  int? get inputToGpuSubmittedUs => _delta(inputReceivedUs, gpuSubmittedUs);

  /// Time from user input to first presented feedback frame (µs / ms).
  int? get firstFeedbackUs => _delta(inputReceivedUs, firstFramePresentedUs);
  double? get firstFeedbackMs =>
      firstFeedbackUs == null ? null : firstFeedbackUs! / 1000;

  /// Time from user input to detailed asset presentation (µs / ms).
  int? get detailedAssetLatencyUs =>
      _delta(inputReceivedUs, detailedAssetPresentedUs);
  double? get detailedAssetLatencyMs =>
      detailedAssetLatencyUs == null ? null : detailedAssetLatencyUs! / 1000;

  /// Checks that every present timestamp is non-decreasing in pipeline order.
  bool get isMonotonic => validateMonotonicity().isEmpty;

  /// Returns descriptions of every backwards timestamp transition among
  /// present stages in pipeline order.
  List<String> validateMonotonicity() {
    final stages = <(String, int?)>[
      ('inputReceivedUs', inputReceivedUs),
      ('previewCommandUs', previewCommandUs),
      ('sceneDerivedUs', sceneDerivedUs),
      ('dswEncodedUs', dswEncodedUs),
      ('dswDecodedUs', dswDecodedUs),
      ('gpuSubmittedUs', gpuSubmittedUs),
      ('firstFramePresentedUs', firstFramePresentedUs),
      ('detailedAssetPresentedUs', detailedAssetPresentedUs),
    ];
    final violations = <String>[];
    String? prevName;
    int? prevValue;
    for (final (name, value) in stages) {
      if (value == null) continue;
      if (prevValue != null && value < prevValue) {
        violations.add('$name ($value) < $prevName ($prevValue)');
      }
      prevName = name;
      prevValue = value;
    }
    return violations;
  }

  factory InteractionTimingSample.fromJson(Map<String, Object?> json) {
    int reqInt(String key) {
      final raw = json[key];
      if (raw is! int) {
        throw FormatException('InteractionTimingSample.$key must be an int');
      }
      return raw;
    }

    int? optInt(String key) {
      final raw = json[key];
      if (raw == null) return null;
      if (raw is! int) {
        throw FormatException(
          'InteractionTimingSample.$key must be an int or null',
        );
      }
      return raw;
    }

    return InteractionTimingSample(
      inputReceivedUs: reqInt('inputReceivedUs'),
      previewCommandUs: optInt('previewCommandUs'),
      sceneDerivedUs: optInt('sceneDerivedUs'),
      dswEncodedUs: optInt('dswEncodedUs'),
      dswDecodedUs: optInt('dswDecodedUs'),
      gpuSubmittedUs: optInt('gpuSubmittedUs'),
      firstFramePresentedUs: optInt('firstFramePresentedUs'),
      detailedAssetPresentedUs: optInt('detailedAssetPresentedUs'),
    );
  }

  Map<String, Object?> toJson() => {
    'inputReceivedUs': inputReceivedUs,
    'previewCommandUs': previewCommandUs,
    'sceneDerivedUs': sceneDerivedUs,
    'dswEncodedUs': dswEncodedUs,
    'dswDecodedUs': dswDecodedUs,
    'gpuSubmittedUs': gpuSubmittedUs,
    'firstFramePresentedUs': firstFramePresentedUs,
    'detailedAssetPresentedUs': detailedAssetPresentedUs,
  };

  @override
  bool operator ==(Object other) =>
      other is InteractionTimingSample &&
      inputReceivedUs == other.inputReceivedUs &&
      previewCommandUs == other.previewCommandUs &&
      sceneDerivedUs == other.sceneDerivedUs &&
      dswEncodedUs == other.dswEncodedUs &&
      dswDecodedUs == other.dswDecodedUs &&
      gpuSubmittedUs == other.gpuSubmittedUs &&
      firstFramePresentedUs == other.firstFramePresentedUs &&
      detailedAssetPresentedUs == other.detailedAssetPresentedUs;

  @override
  int get hashCode => Object.hash(
    inputReceivedUs,
    previewCommandUs,
    sceneDerivedUs,
    dswEncodedUs,
    dswDecodedUs,
    gpuSubmittedUs,
    firstFramePresentedUs,
    detailedAssetPresentedUs,
  );

  @override
  String toString() => 'InteractionTimingSample(${toJson()})';
}

/// Aggregated nearest-rank distribution statistics for a series of
/// [InteractionTimingSample] measurements.
class InteractionTimingBreakdown {
  const InteractionTimingBreakdown({
    required this.count,
    required this.missing,
    required this.nonMonotonicCount,
    this.inputToPreviewCommandUs,
    this.previewCommandToSceneDerivedUs,
    this.sceneDerivedToDswEncodedUs,
    this.dswEncodedToDswDecodedUs,
    this.dswDecodedToGpuSubmittedUs,
    this.gpuSubmittedToFirstFrameUs,
    this.firstFrameToDetailedAssetUs,
    this.firstFeedbackUs,
    this.detailedAssetLatencyUs,
    this.firstFeedbackMs,
    this.detailedAssetLatencyMs,
  });

  final int count;
  final int missing;
  final int nonMonotonicCount;

  // Per-stage microsecond distributions.
  final DistributionStats? inputToPreviewCommandUs;
  final DistributionStats? previewCommandToSceneDerivedUs;
  final DistributionStats? sceneDerivedToDswEncodedUs;
  final DistributionStats? dswEncodedToDswDecodedUs;
  final DistributionStats? dswDecodedToGpuSubmittedUs;
  final DistributionStats? gpuSubmittedToFirstFrameUs;
  final DistributionStats? firstFrameToDetailedAssetUs;

  // End-to-end distributions from inputReceivedUs.
  final DistributionStats? firstFeedbackUs;
  final DistributionStats? detailedAssetLatencyUs;
  final DistributionStats? firstFeedbackMs;
  final DistributionStats? detailedAssetLatencyMs;

  factory InteractionTimingBreakdown.of(
    Iterable<InteractionTimingSample> samples, {
    int missing = 0,
  }) {
    if (missing < 0) {
      throw ArgumentError.value(missing, 'missing', 'must be non-negative');
    }
    final list = samples.toList();
    DistributionStats? statsOf(int? Function(InteractionTimingSample) pick) =>
        DistributionStats.of([
          for (final s in list)
            if (pick(s) case final v?) v,
        ]);
    DistributionStats? statsMsOf(
      double? Function(InteractionTimingSample) pick,
    ) => DistributionStats.of([
      for (final s in list)
        if (pick(s) case final v?) v,
    ]);
    return InteractionTimingBreakdown(
      count: list.length,
      missing: missing,
      nonMonotonicCount: list.where((s) => !s.isMonotonic).length,
      inputToPreviewCommandUs: statsOf((s) => s.inputToPreviewCommandUs),
      previewCommandToSceneDerivedUs: statsOf(
        (s) => s.previewCommandToSceneDerivedUs,
      ),
      sceneDerivedToDswEncodedUs: statsOf((s) => s.sceneDerivedToDswEncodedUs),
      dswEncodedToDswDecodedUs: statsOf((s) => s.dswEncodedToDswDecodedUs),
      dswDecodedToGpuSubmittedUs: statsOf((s) => s.dswDecodedToGpuSubmittedUs),
      gpuSubmittedToFirstFrameUs: statsOf((s) => s.gpuSubmittedToFirstFrameUs),
      firstFrameToDetailedAssetUs: statsOf(
        (s) => s.firstFrameToDetailedAssetUs,
      ),
      firstFeedbackUs: statsOf((s) => s.firstFeedbackUs),
      detailedAssetLatencyUs: statsOf((s) => s.detailedAssetLatencyUs),
      firstFeedbackMs: statsMsOf((s) => s.firstFeedbackMs),
      detailedAssetLatencyMs: statsMsOf((s) => s.detailedAssetLatencyMs),
    );
  }

  factory InteractionTimingBreakdown.fromJson(Map<String, Object?> json) {
    int reqNonNegInt(String key, {String? fallbackKey}) {
      final raw = json.containsKey(key)
          ? json[key]
          : (fallbackKey == null ? null : json[fallbackKey]);
      if (raw is! int || raw < 0) {
        throw FormatException(
          'InteractionTimingBreakdown.$key must be a non-negative int',
        );
      }
      return raw;
    }

    DistributionStats? optStats(Map<String, Object?> parent, String key) {
      final raw = parent[key];
      if (raw == null) return null;
      if (raw is! Map<String, Object?>) {
        throw FormatException('$key must be a JSON object or null');
      }
      return DistributionStats.fromJson(raw);
    }

    final stagesRaw = json['stagesUs'];
    final stages = stagesRaw is Map<String, Object?>
        ? stagesRaw
        : const <String, Object?>{};
    return InteractionTimingBreakdown(
      count: reqNonNegInt('count'),
      missing: reqNonNegInt('missingSamples', fallbackKey: 'missing'),
      nonMonotonicCount: reqNonNegInt('nonMonotonicCount'),
      inputToPreviewCommandUs: optStats(stages, 'inputToPreviewCommandUs'),
      previewCommandToSceneDerivedUs: optStats(
        stages,
        'previewCommandToSceneDerivedUs',
      ),
      sceneDerivedToDswEncodedUs: optStats(
        stages,
        'sceneDerivedToDswEncodedUs',
      ),
      dswEncodedToDswDecodedUs: optStats(stages, 'dswEncodedToDswDecodedUs'),
      dswDecodedToGpuSubmittedUs: optStats(
        stages,
        'dswDecodedToGpuSubmittedUs',
      ),
      gpuSubmittedToFirstFrameUs: optStats(
        stages,
        'gpuSubmittedToFirstFrameUs',
      ),
      firstFrameToDetailedAssetUs: optStats(
        stages,
        'firstFrameToDetailedAssetUs',
      ),
      firstFeedbackUs: optStats(json, 'firstFeedbackUs'),
      detailedAssetLatencyUs: optStats(json, 'detailedAssetLatencyUs'),
      firstFeedbackMs: optStats(json, 'firstFeedbackMs'),
      detailedAssetLatencyMs: optStats(json, 'detailedAssetLatencyMs'),
    );
  }

  /// Note: uses `missingSamples` (not `missing`) so report tools scanning
  /// top-level scenario dicts for latency `missing` counts do not double-count
  /// the same incomplete interactions.
  Map<String, Object?> toJson() => {
    'count': count,
    'missingSamples': missing,
    'nonMonotonicCount': nonMonotonicCount,
    'stagesUs': {
      'inputToPreviewCommandUs': inputToPreviewCommandUs?.toJson(),
      'previewCommandToSceneDerivedUs': previewCommandToSceneDerivedUs
          ?.toJson(),
      'sceneDerivedToDswEncodedUs': sceneDerivedToDswEncodedUs?.toJson(),
      'dswEncodedToDswDecodedUs': dswEncodedToDswDecodedUs?.toJson(),
      'dswDecodedToGpuSubmittedUs': dswDecodedToGpuSubmittedUs?.toJson(),
      'gpuSubmittedToFirstFrameUs': gpuSubmittedToFirstFrameUs?.toJson(),
      'firstFrameToDetailedAssetUs': firstFrameToDetailedAssetUs?.toJson(),
    },
    'firstFeedbackUs': firstFeedbackUs?.toJson(),
    'detailedAssetLatencyUs': detailedAssetLatencyUs?.toJson(),
    'firstFeedbackMs': firstFeedbackMs?.toJson(),
    'detailedAssetLatencyMs': detailedAssetLatencyMs?.toJson(),
  };

  @override
  bool operator ==(Object other) =>
      other is InteractionTimingBreakdown &&
      count == other.count &&
      missing == other.missing &&
      nonMonotonicCount == other.nonMonotonicCount &&
      inputToPreviewCommandUs == other.inputToPreviewCommandUs &&
      previewCommandToSceneDerivedUs == other.previewCommandToSceneDerivedUs &&
      sceneDerivedToDswEncodedUs == other.sceneDerivedToDswEncodedUs &&
      dswEncodedToDswDecodedUs == other.dswEncodedToDswDecodedUs &&
      dswDecodedToGpuSubmittedUs == other.dswDecodedToGpuSubmittedUs &&
      gpuSubmittedToFirstFrameUs == other.gpuSubmittedToFirstFrameUs &&
      firstFrameToDetailedAssetUs == other.firstFrameToDetailedAssetUs &&
      firstFeedbackUs == other.firstFeedbackUs &&
      detailedAssetLatencyUs == other.detailedAssetLatencyUs &&
      firstFeedbackMs == other.firstFeedbackMs &&
      detailedAssetLatencyMs == other.detailedAssetLatencyMs;

  @override
  int get hashCode => Object.hash(
    count,
    missing,
    nonMonotonicCount,
    inputToPreviewCommandUs,
    previewCommandToSceneDerivedUs,
    sceneDerivedToDswEncodedUs,
    dswEncodedToDswDecodedUs,
    dswDecodedToGpuSubmittedUs,
    gpuSubmittedToFirstFrameUs,
    firstFrameToDetailedAssetUs,
    firstFeedbackUs,
    detailedAssetLatencyUs,
    firstFeedbackMs,
    detailedAssetLatencyMs,
  );
}

/// Deterministic work counters suitable for CI invariants on headless runners
/// where wall-clock timings are noisy and host-dependent.
///
/// The first ten counters are cumulative monotonic counts;
/// [pendingAssetQueueDepth] is an instantaneous gauge at snapshot time.
class WorkCounters {
  const WorkCounters({
    this.fullSceneBuilds = 0,
    this.poseOnlyUpdates = 0,
    this.modelDecodes = 0,
    this.parametricMeshesGenerated = 0,
    this.meshUploadBytes = 0,
    this.textureUploadBytes = 0,
    this.instanceUploadBytes = 0,
    this.shadowMapDraws = 0,
    this.cacheHits = 0,
    this.cacheEvictions = 0,
    this.pendingAssetQueueDepth = 0,
  });

  static const WorkCounters zero = WorkCounters();

  final int fullSceneBuilds;
  final int poseOnlyUpdates;
  final int modelDecodes;
  final int parametricMeshesGenerated;
  final int meshUploadBytes;
  final int textureUploadBytes;
  final int instanceUploadBytes;
  final int shadowMapDraws;
  final int cacheHits;
  final int cacheEvictions;
  final int pendingAssetQueueDepth;

  /// True when every counter and gauge is non-negative.
  bool get isNonNegative =>
      fullSceneBuilds >= 0 &&
      poseOnlyUpdates >= 0 &&
      modelDecodes >= 0 &&
      parametricMeshesGenerated >= 0 &&
      meshUploadBytes >= 0 &&
      textureUploadBytes >= 0 &&
      instanceUploadBytes >= 0 &&
      shadowMapDraws >= 0 &&
      cacheHits >= 0 &&
      cacheEvictions >= 0 &&
      pendingAssetQueueDepth >= 0;

  /// Computes work performed since [baseline].
  ///
  /// Cumulative counters are subtracted (`this - baseline`).
  /// [pendingAssetQueueDepth] is an instantaneous gauge and is preserved from
  /// `this` (the end-of-window snapshot).
  WorkCounters deltaFrom(WorkCounters baseline) => WorkCounters(
    fullSceneBuilds: fullSceneBuilds - baseline.fullSceneBuilds,
    poseOnlyUpdates: poseOnlyUpdates - baseline.poseOnlyUpdates,
    modelDecodes: modelDecodes - baseline.modelDecodes,
    parametricMeshesGenerated:
        parametricMeshesGenerated - baseline.parametricMeshesGenerated,
    meshUploadBytes: meshUploadBytes - baseline.meshUploadBytes,
    textureUploadBytes: textureUploadBytes - baseline.textureUploadBytes,
    instanceUploadBytes: instanceUploadBytes - baseline.instanceUploadBytes,
    shadowMapDraws: shadowMapDraws - baseline.shadowMapDraws,
    cacheHits: cacheHits - baseline.cacheHits,
    cacheEvictions: cacheEvictions - baseline.cacheEvictions,
    pendingAssetQueueDepth: pendingAssetQueueDepth,
  );

  WorkCounters copyWith({
    int? fullSceneBuilds,
    int? poseOnlyUpdates,
    int? modelDecodes,
    int? parametricMeshesGenerated,
    int? meshUploadBytes,
    int? textureUploadBytes,
    int? instanceUploadBytes,
    int? shadowMapDraws,
    int? cacheHits,
    int? cacheEvictions,
    int? pendingAssetQueueDepth,
  }) => WorkCounters(
    fullSceneBuilds: fullSceneBuilds ?? this.fullSceneBuilds,
    poseOnlyUpdates: poseOnlyUpdates ?? this.poseOnlyUpdates,
    modelDecodes: modelDecodes ?? this.modelDecodes,
    parametricMeshesGenerated:
        parametricMeshesGenerated ?? this.parametricMeshesGenerated,
    meshUploadBytes: meshUploadBytes ?? this.meshUploadBytes,
    textureUploadBytes: textureUploadBytes ?? this.textureUploadBytes,
    instanceUploadBytes: instanceUploadBytes ?? this.instanceUploadBytes,
    shadowMapDraws: shadowMapDraws ?? this.shadowMapDraws,
    cacheHits: cacheHits ?? this.cacheHits,
    cacheEvictions: cacheEvictions ?? this.cacheEvictions,
    pendingAssetQueueDepth:
        pendingAssetQueueDepth ?? this.pendingAssetQueueDepth,
  );

  /// Parses [WorkCounters] from a JSON map, defaulting absent counters to 0.
  factory WorkCounters.fromJson(Map<String, Object?> json) {
    int readInt(String key) {
      final raw = json[key];
      if (raw == null) return 0;
      if (raw is! int) {
        throw FormatException('WorkCounters.$key must be an int');
      }
      return raw;
    }

    return WorkCounters(
      fullSceneBuilds: readInt('fullSceneBuilds'),
      poseOnlyUpdates: readInt('poseOnlyUpdates'),
      modelDecodes: readInt('modelDecodes'),
      parametricMeshesGenerated: readInt('parametricMeshesGenerated'),
      meshUploadBytes: readInt('meshUploadBytes'),
      textureUploadBytes: readInt('textureUploadBytes'),
      instanceUploadBytes: readInt('instanceUploadBytes'),
      shadowMapDraws: readInt('shadowMapDraws'),
      cacheHits: readInt('cacheHits'),
      cacheEvictions: readInt('cacheEvictions'),
      pendingAssetQueueDepth: readInt('pendingAssetQueueDepth'),
    );
  }

  Map<String, int> toJson() => {
    'fullSceneBuilds': fullSceneBuilds,
    'poseOnlyUpdates': poseOnlyUpdates,
    'modelDecodes': modelDecodes,
    'parametricMeshesGenerated': parametricMeshesGenerated,
    'meshUploadBytes': meshUploadBytes,
    'textureUploadBytes': textureUploadBytes,
    'instanceUploadBytes': instanceUploadBytes,
    'shadowMapDraws': shadowMapDraws,
    'cacheHits': cacheHits,
    'cacheEvictions': cacheEvictions,
    'pendingAssetQueueDepth': pendingAssetQueueDepth,
  };

  @override
  bool operator ==(Object other) =>
      other is WorkCounters &&
      fullSceneBuilds == other.fullSceneBuilds &&
      poseOnlyUpdates == other.poseOnlyUpdates &&
      modelDecodes == other.modelDecodes &&
      parametricMeshesGenerated == other.parametricMeshesGenerated &&
      meshUploadBytes == other.meshUploadBytes &&
      textureUploadBytes == other.textureUploadBytes &&
      instanceUploadBytes == other.instanceUploadBytes &&
      shadowMapDraws == other.shadowMapDraws &&
      cacheHits == other.cacheHits &&
      cacheEvictions == other.cacheEvictions &&
      pendingAssetQueueDepth == other.pendingAssetQueueDepth;

  @override
  int get hashCode => Object.hash(
    fullSceneBuilds,
    poseOnlyUpdates,
    modelDecodes,
    parametricMeshesGenerated,
    meshUploadBytes,
    textureUploadBytes,
    instanceUploadBytes,
    shadowMapDraws,
    cacheHits,
    cacheEvictions,
    pendingAssetQueueDepth,
  );

  @override
  String toString() => 'WorkCounters(${toJson()})';
}

/// Inclusive `[min, max]` bound for one deterministic work counter.
class CounterBound {
  const CounterBound({this.min, this.max})
    : assert(min == null || max == null || min <= max);

  const CounterBound.exact(int value) : min = value, max = value;
  const CounterBound.atLeast(int value) : min = value, max = null;
  const CounterBound.atMost(int value) : min = null, max = value;

  final int? min;
  final int? max;

  bool contains(int value) =>
      (min == null || value >= min!) && (max == null || value <= max!);

  factory CounterBound.fromJson(Map<String, Object?> json) {
    int? optInt(String key) {
      final raw = json[key];
      if (raw == null) return null;
      if (raw is! int) {
        throw FormatException('CounterBound.$key must be an int or null');
      }
      return raw;
    }

    final min = optInt('min');
    final max = optInt('max');
    if (min != null && max != null && min > max) {
      throw const FormatException('CounterBound.min cannot exceed max');
    }
    return CounterBound(min: min, max: max);
  }

  Map<String, Object?> toJson() => {'min': min, 'max': max};

  @override
  bool operator ==(Object other) =>
      other is CounterBound && min == other.min && max == other.max;

  @override
  int get hashCode => Object.hash(min, max);

  @override
  String toString() {
    if (min != null && max != null && min == max) return '== $min';
    if (min != null && max != null) return 'in [$min, $max]';
    if (min != null) return '>= $min';
    if (max != null) return '<= $max';
    return 'unbounded';
  }
}

/// One violated [WorkCounterInvariant] bound.
class WorkCounterViolation {
  const WorkCounterViolation({
    required this.invariantName,
    required this.counter,
    required this.actual,
    this.min,
    this.max,
  });

  final String invariantName;
  final String counter;
  final int actual;
  final int? min;
  final int? max;

  Map<String, Object?> toJson() => {
    'invariant': invariantName,
    'counter': counter,
    'actual': actual,
    'min': min,
    'max': max,
  };

  @override
  bool operator ==(Object other) =>
      other is WorkCounterViolation &&
      invariantName == other.invariantName &&
      counter == other.counter &&
      actual == other.actual &&
      min == other.min &&
      max == other.max;

  @override
  int get hashCode => Object.hash(invariantName, counter, actual, min, max);

  @override
  String toString() =>
      '$invariantName: $counter=$actual violated bound '
      '${CounterBound(min: min, max: max)}';
}

/// Deterministic CI invariant check over [WorkCounters].
class WorkCounterInvariant {
  const WorkCounterInvariant({
    required this.name,
    this.fullSceneBuilds,
    this.poseOnlyUpdates,
    this.modelDecodes,
    this.parametricMeshesGenerated,
    this.meshUploadBytes,
    this.textureUploadBytes,
    this.instanceUploadBytes,
    this.shadowMapDraws,
    this.cacheHits,
    this.cacheEvictions,
    this.pendingAssetQueueDepth,
  });

  /// Camera orbit/pan/zoom/pick: must never rebuild scenes, decode models,
  /// synthesise parametric geometry, or upload GPU buffers.
  factory WorkCounterInvariant.cameraNavigation({
    String name = 'camera-navigation',
    int? maxShadowMapDraws,
  }) => WorkCounterInvariant(
    name: name,
    fullSceneBuilds: const CounterBound.exact(0),
    poseOnlyUpdates: const CounterBound.exact(0),
    modelDecodes: const CounterBound.exact(0),
    parametricMeshesGenerated: const CounterBound.exact(0),
    meshUploadBytes: const CounterBound.exact(0),
    textureUploadBytes: const CounterBound.exact(0),
    instanceUploadBytes: const CounterBound.exact(0),
    shadowMapDraws: maxShadowMapDraws == null
        ? null
        : CounterBound.atMost(maxShadowMapDraws),
  );

  /// Warm selection/tint or live drag preview: must stay on the pose-only path
  /// with zero full scene builds, model decodes, or mesh/texture uploads.
  factory WorkCounterInvariant.poseOnlyInteraction({
    String name = 'pose-only-interaction',
    int minPoseOnlyUpdates = 1,
    int? maxInstanceUploadBytes,
  }) => WorkCounterInvariant(
    name: name,
    fullSceneBuilds: const CounterBound.exact(0),
    poseOnlyUpdates: CounterBound.atLeast(minPoseOnlyUpdates),
    modelDecodes: const CounterBound.exact(0),
    parametricMeshesGenerated: const CounterBound.exact(0),
    meshUploadBytes: const CounterBound.exact(0),
    textureUploadBytes: const CounterBound.exact(0),
    instanceUploadBytes: maxInstanceUploadBytes == null
        ? null
        : CounterBound.atMost(maxInstanceUploadBytes),
  );

  /// Post-scenario settled state: pending async asset queue must drain.
  factory WorkCounterInvariant.settledQueue({
    String name = 'settled-queue',
    int maxPendingAssetQueueDepth = 0,
  }) => WorkCounterInvariant(
    name: name,
    pendingAssetQueueDepth: CounterBound.atMost(maxPendingAssetQueueDepth),
  );

  final String name;
  final CounterBound? fullSceneBuilds;
  final CounterBound? poseOnlyUpdates;
  final CounterBound? modelDecodes;
  final CounterBound? parametricMeshesGenerated;
  final CounterBound? meshUploadBytes;
  final CounterBound? textureUploadBytes;
  final CounterBound? instanceUploadBytes;
  final CounterBound? shadowMapDraws;
  final CounterBound? cacheHits;
  final CounterBound? cacheEvictions;
  final CounterBound? pendingAssetQueueDepth;

  /// Returns every bound violated by [counters] (empty when satisfied).
  List<WorkCounterViolation> check(WorkCounters counters) {
    final violations = <WorkCounterViolation>[];
    void verify(String field, int actual, CounterBound? bound) {
      if (bound != null && !bound.contains(actual)) {
        violations.add(
          WorkCounterViolation(
            invariantName: name,
            counter: field,
            actual: actual,
            min: bound.min,
            max: bound.max,
          ),
        );
      }
    }

    verify('fullSceneBuilds', counters.fullSceneBuilds, fullSceneBuilds);
    verify('poseOnlyUpdates', counters.poseOnlyUpdates, poseOnlyUpdates);
    verify('modelDecodes', counters.modelDecodes, modelDecodes);
    verify(
      'parametricMeshesGenerated',
      counters.parametricMeshesGenerated,
      parametricMeshesGenerated,
    );
    verify('meshUploadBytes', counters.meshUploadBytes, meshUploadBytes);
    verify(
      'textureUploadBytes',
      counters.textureUploadBytes,
      textureUploadBytes,
    );
    verify(
      'instanceUploadBytes',
      counters.instanceUploadBytes,
      instanceUploadBytes,
    );
    verify('shadowMapDraws', counters.shadowMapDraws, shadowMapDraws);
    verify('cacheHits', counters.cacheHits, cacheHits);
    verify('cacheEvictions', counters.cacheEvictions, cacheEvictions);
    verify(
      'pendingAssetQueueDepth',
      counters.pendingAssetQueueDepth,
      pendingAssetQueueDepth,
    );
    return violations;
  }

  bool isSatisfiedBy(WorkCounters counters) => check(counters).isEmpty;

  Map<String, Object?> toJson() => {
    'name': name,
    if (fullSceneBuilds != null) 'fullSceneBuilds': fullSceneBuilds!.toJson(),
    if (poseOnlyUpdates != null) 'poseOnlyUpdates': poseOnlyUpdates!.toJson(),
    if (modelDecodes != null) 'modelDecodes': modelDecodes!.toJson(),
    if (parametricMeshesGenerated != null)
      'parametricMeshesGenerated': parametricMeshesGenerated!.toJson(),
    if (meshUploadBytes != null) 'meshUploadBytes': meshUploadBytes!.toJson(),
    if (textureUploadBytes != null)
      'textureUploadBytes': textureUploadBytes!.toJson(),
    if (instanceUploadBytes != null)
      'instanceUploadBytes': instanceUploadBytes!.toJson(),
    if (shadowMapDraws != null) 'shadowMapDraws': shadowMapDraws!.toJson(),
    if (cacheHits != null) 'cacheHits': cacheHits!.toJson(),
    if (cacheEvictions != null) 'cacheEvictions': cacheEvictions!.toJson(),
    if (pendingAssetQueueDepth != null)
      'pendingAssetQueueDepth': pendingAssetQueueDepth!.toJson(),
  };
}

/// Canonical deterministic work-counter invariant for named benchmark
/// scenarios, or null when a scenario has no fixed upload/build ceiling.
WorkCounterInvariant? scenarioWorkCounterInvariant(String scenarioName) =>
    switch (scenarioName) {
      'orbit' || 'pick' => WorkCounterInvariant.cameraNavigation(
        name: '$scenarioName-no-uploads',
      ),
      'selection' => WorkCounterInvariant.poseOnlyInteraction(
        name: 'selection-pose-only',
      ),
      _ => null,
    };

/// One Flutter frame's phases in microseconds, keyed by its vsync start on
/// the engine clock (the clock `SchedulerBinding.currentSystemFrameTimeStamp`
/// reports), so frames can be attributed to the window that produced them.
class FrameSample {
  const FrameSample(
    this.vsyncMicros,
    this.buildMicros,
    this.rasterMicros,
    this.totalMicros,
  );

  factory FrameSample.of(FrameTiming t) => FrameSample(
    t.timestampInMicroseconds(FramePhase.vsyncStart),
    t.buildDuration.inMicroseconds,
    t.rasterDuration.inMicroseconds,
    t.totalSpan.inMicroseconds,
  );

  final int vsyncMicros, buildMicros, rasterMicros, totalMicros;

  List<int> toJson() => [vsyncMicros, buildMicros, rasterMicros, totalMicros];
}

/// Frames whose vsync falls in `[fromMicros, toMicros]`, summarised. Times
/// are milliseconds; `over16` and `over33` count frames whose total span
/// missed a 60 Hz or 30 Hz deadline.
Map<String, Object?> summariseFrames(
  List<FrameSample> frames,
  int fromMicros,
  int toMicros,
) {
  final inWindow = [
    for (final f in frames)
      if (f.vsyncMicros >= fromMicros && f.vsyncMicros <= toMicros) f,
  ];
  double ms(int micros) => micros / 1000;
  final seconds = (toMicros - fromMicros) / 1e6;
  return {
    'count': inWindow.length,
    'windowSeconds': seconds,
    'fps': seconds > 0 ? inWindow.length / seconds : null,
    'buildMs': Summary.of(inWindow.map((f) => ms(f.buildMicros)))?.toJson(),
    'rasterMs': Summary.of(inWindow.map((f) => ms(f.rasterMicros)))?.toJson(),
    'totalMs': Summary.of(inWindow.map((f) => ms(f.totalMicros)))?.toJson(),
    'over16': inWindow.where((f) => f.totalMicros > 16667).length,
    'over33': inWindow.where((f) => f.totalMicros > 33333).length,
    'raw': [for (final f in inWindow) f.toJson()],
  };
}

/// Input -> displayed-scene latencies in milliseconds for pointer [moves], or
/// null where no installed scene ever showed the move.
///
/// A move is `(sentMicros, revision)`: when it was dispatched, and the pose
/// revision of the first preview that carried it. A scene load is
/// `(startMicros, endMicros, revision)`, its revision being the one current
/// when it started. A move is shown by the first load, in start order, whose
/// revision includes the move's; a load that started later but still showed
/// an older preview is never credited with it.
List<double?> inputLatencies(
  List<(int, int)> moves,
  List<(int, int, int)> loads,
) {
  final ordered = [...loads]..sort((a, b) => a.$1.compareTo(b.$1));
  return [
    for (final (sent, revision) in moves)
      ordered
          .where((l) => l.$3 >= revision && l.$1 >= sent)
          .map((l) => (l.$2 - sent) / 1000)
          .firstOrNull,
  ];
}

/// Builds structured [InteractionTimingSample] records for drag pointer
/// [moves] matched against installed preview [loads] using the same revision
/// attribution contract as [inputLatencies].
///
/// Each move is `(inputReceivedUs, previewCommandUs, revision)` and each load
/// is `(startMicros, endMicros, revision)`. Moves with no matching installed
/// load increment `missing`.
({List<InteractionTimingSample> samples, int missing}) interactionDragTimings(
  List<(int, int, int)> moves,
  List<(int, int, int)> loads,
) {
  final ordered = [...loads]..sort((a, b) => a.$1.compareTo(b.$1));
  final samples = <InteractionTimingSample>[];
  var missing = 0;
  for (final (sent, previewCommand, revision) in moves) {
    final match = ordered
        .where((l) => l.$3 >= revision && l.$1 >= sent)
        .firstOrNull;
    if (match == null) {
      missing++;
    } else {
      samples.add(
        InteractionTimingSample(
          inputReceivedUs: sent,
          previewCommandUs: previewCommand,
          firstFramePresentedUs: match.$2,
        ),
      );
    }
  }
  return (samples: samples, missing: missing);
}
