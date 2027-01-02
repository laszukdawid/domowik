import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' show Size;

import 'package:flutter/foundation.dart' show ChangeNotifier;

/// Minimum renderable edge in pixels accepted by the 3D presenters.
const int minRenderEdgePx = 32;

/// Maximum renderable edge in pixels accepted by the 3D presenters.
const int maxRenderEdgePx = 4096;

/// Procedural material/finish detail level for a [RenderQualityBudget].
enum ProceduralFinishDetail { simplified, filtered, enhanced }

/// User-selectable 3D graphics quality tiers.
///
/// Stored only in client/device preferences (never inside `.domo` documents)
/// and never permitted to override browser Safe 2D policies.
enum RenderQualityMode {
  fast,
  standard,
  realistic;

  static const RenderQualityMode defaultMode = RenderQualityMode.standard;

  String get label => switch (this) {
    RenderQualityMode.fast => 'Fast',
    RenderQualityMode.standard => 'Standard',
    RenderQualityMode.realistic => 'Realistic',
  };

  String get description => switch (this) {
    RenderQualityMode.fast =>
      'Smoothest navigation (up to 1.0x DPR, 1.0M pixels)',
    RenderQualityMode.standard =>
      'Balanced clarity and smoothness (up to 1.5x DPR, 2.1M pixels)',
    RenderQualityMode.realistic =>
      'Highest 3D clarity and shadows (up to 2.0x DPR, 4.0M pixels)',
  };

  RenderQualityBudget get budget => RenderQualityBudget.forMode(this);

  /// Steps down by [steps] quality tiers, clamped at [RenderQualityMode.fast].
  RenderQualityMode stepDown([int steps = 1]) {
    if (steps <= 0) return this;
    final nextIndex = (index - steps).clamp(0, values.length - 1);
    return values[nextIndex];
  }

  /// Steps up by [steps] quality tiers, clamped at [RenderQualityMode.realistic].
  RenderQualityMode stepUp([int steps = 1]) {
    if (steps <= 0) return this;
    final nextIndex = (index + steps).clamp(0, values.length - 1);
    return values[nextIndex];
  }

  static RenderQualityMode? tryParse(Object? raw) => switch (raw) {
    'fast' => RenderQualityMode.fast,
    'standard' => RenderQualityMode.standard,
    'realistic' => RenderQualityMode.realistic,
    _ => null,
  };

  static RenderQualityMode fromNameOrDefault(Object? raw) =>
      tryParse(raw) ?? defaultMode;
}

/// Resource, resolution, and shading caps for a 3D quality tier.
class RenderQualityBudget {
  const RenderQualityBudget({
    required this.maxDpr,
    required this.maxRenderPixels,
    required this.ordinaryLodTriangles,
    required this.heroLodTriangles,
    required this.maxTextureEdgePx,
    required this.textureBudgetMiB,
    required this.specularEnabled,
    required this.directionalShadowsEnabled,
    required this.proceduralFinishDetail,
  });

  static const RenderQualityBudget fast = RenderQualityBudget(
    maxDpr: 1.0,
    maxRenderPixels: 1000000,
    ordinaryLodTriangles: 2000,
    heroLodTriangles: 5000,
    maxTextureEdgePx: 512,
    textureBudgetMiB: 32,
    specularEnabled: false,
    directionalShadowsEnabled: false,
    proceduralFinishDetail: ProceduralFinishDetail.simplified,
  );

  static const RenderQualityBudget standard = RenderQualityBudget(
    maxDpr: 1.5,
    maxRenderPixels: 2100000,
    ordinaryLodTriangles: 5000,
    heroLodTriangles: 10000,
    maxTextureEdgePx: 1024,
    textureBudgetMiB: 64,
    specularEnabled: true,
    directionalShadowsEnabled: false,
    proceduralFinishDetail: ProceduralFinishDetail.filtered,
  );

  static const RenderQualityBudget realistic = RenderQualityBudget(
    maxDpr: 2.0,
    maxRenderPixels: 4000000,
    ordinaryLodTriangles: 10000,
    heroLodTriangles: 20000,
    maxTextureEdgePx: 2048,
    textureBudgetMiB: 96,
    specularEnabled: true,
    directionalShadowsEnabled: true,
    proceduralFinishDetail: ProceduralFinishDetail.enhanced,
  );

  static RenderQualityBudget forMode(RenderQualityMode mode) => switch (mode) {
    RenderQualityMode.fast => fast,
    RenderQualityMode.standard => standard,
    RenderQualityMode.realistic => realistic,
  };

  final double maxDpr;
  final int maxRenderPixels;
  final int ordinaryLodTriangles;
  final int heroLodTriangles;
  final int maxTextureEdgePx;
  final int textureBudgetMiB;
  final bool specularEnabled;
  final bool directionalShadowsEnabled;
  final ProceduralFinishDetail proceduralFinishDetail;

  RenderQualityBudget copyWith({
    double? maxDpr,
    int? maxRenderPixels,
    int? ordinaryLodTriangles,
    int? heroLodTriangles,
    int? maxTextureEdgePx,
    int? textureBudgetMiB,
    bool? specularEnabled,
    bool? directionalShadowsEnabled,
    ProceduralFinishDetail? proceduralFinishDetail,
  }) => RenderQualityBudget(
    maxDpr: maxDpr ?? this.maxDpr,
    maxRenderPixels: maxRenderPixels ?? this.maxRenderPixels,
    ordinaryLodTriangles: ordinaryLodTriangles ?? this.ordinaryLodTriangles,
    heroLodTriangles: heroLodTriangles ?? this.heroLodTriangles,
    maxTextureEdgePx: maxTextureEdgePx ?? this.maxTextureEdgePx,
    textureBudgetMiB: textureBudgetMiB ?? this.textureBudgetMiB,
    specularEnabled: specularEnabled ?? this.specularEnabled,
    directionalShadowsEnabled:
        directionalShadowsEnabled ?? this.directionalShadowsEnabled,
    proceduralFinishDetail:
        proceduralFinishDetail ?? this.proceduralFinishDetail,
  );

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    return other is RenderQualityBudget &&
        other.maxDpr == maxDpr &&
        other.maxRenderPixels == maxRenderPixels &&
        other.ordinaryLodTriangles == ordinaryLodTriangles &&
        other.heroLodTriangles == heroLodTriangles &&
        other.maxTextureEdgePx == maxTextureEdgePx &&
        other.textureBudgetMiB == textureBudgetMiB &&
        other.specularEnabled == specularEnabled &&
        other.directionalShadowsEnabled == directionalShadowsEnabled &&
        other.proceduralFinishDetail == proceduralFinishDetail;
  }

  @override
  int get hashCode => Object.hash(
    maxDpr,
    maxRenderPixels,
    ordinaryLodTriangles,
    heroLodTriangles,
    maxTextureEdgePx,
    textureBudgetMiB,
    specularEnabled,
    directionalShadowsEnabled,
    proceduralFinishDetail,
  );

  @override
  String toString() =>
      'RenderQualityBudget(maxDpr: $maxDpr, maxRenderPixels: $maxRenderPixels, '
      'lod: $ordinaryLodTriangles/$heroLodTriangles, tex: ${maxTextureEdgePx}px/'
      '${textureBudgetMiB}MiB, specular: $specularEnabled, '
      'shadows: $directionalShadowsEnabled, finish: ${proceduralFinishDetail.name})';
}

/// Bounded integer pixel dimensions for a 3D GPU render target.
class RenderSurfaceSize {
  const RenderSurfaceSize(this.width, this.height);

  final int width;
  final int height;

  int get pixelCount => width * height;
  double get aspectRatio => width / height;

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      (other is RenderSurfaceSize &&
          other.width == width &&
          other.height == height);

  @override
  int get hashCode => Object.hash(width, height);

  @override
  String toString() => 'RenderSurfaceSize(${width}x$height)';
}

/// Computes bounded integer pixel dimensions for a 3D surface from [logicalSize]
/// and [devicePixelRatio] under [budget].
///
/// Enforces:
/// 1. `effectiveDpr <= budget.maxDpr` (never supersampling above the display's
///    actual DPR),
/// 2. per-axis presenter clamp `[minRenderEdgePx, maxRenderEdgePx]` (32..4096)
///    applied uniformly when clamping down so aspect ratio stays preserved,
/// 3. total fragment count `width * height <= budget.maxRenderPixels` (when
///    `budget.maxRenderPixels >= minRenderEdgePx * minRenderEdgePx`), scaling
///    both axes uniformly to preserve aspect ratio.
RenderSurfaceSize computeBoundedRenderSize(
  Size logicalSize,
  double devicePixelRatio,
  RenderQualityBudget budget,
) {
  if (!logicalSize.width.isFinite ||
      !logicalSize.height.isFinite ||
      logicalSize.width <= 0 ||
      logicalSize.height <= 0) {
    return const RenderSurfaceSize(minRenderEdgePx, minRenderEdgePx);
  }
  final safeDpr = devicePixelRatio.isFinite && devicePixelRatio > 0
      ? devicePixelRatio
      : 1.0;
  final safeMaxDpr = budget.maxDpr.isFinite && budget.maxDpr > 0
      ? budget.maxDpr
      : 1.0;
  final cappedDpr = math.min(safeDpr, safeMaxDpr);

  var width = logicalSize.width * cappedDpr;
  var height = logicalSize.height * cappedDpr;

  // Enforce the 4096 per-axis cap uniformly so large viewports never stretch.
  final maxEdge = math.max(width, height);
  if (maxEdge > maxRenderEdgePx) {
    final axisScale = maxRenderEdgePx / maxEdge;
    width *= axisScale;
    height *= axisScale;
  }

  // Enforce the total pixel cap uniformly to preserve aspect ratio.
  final maxPixels = math.max(
    minRenderEdgePx * minRenderEdgePx,
    budget.maxRenderPixels,
  );
  final totalPixels = width * height;
  if (totalPixels > maxPixels) {
    final pixelScale = math.sqrt(maxPixels / totalPixels);
    width *= pixelScale;
    height *= pixelScale;
  }

  var intWidth = width.round().clamp(minRenderEdgePx, maxRenderEdgePx);
  var intHeight = height.round().clamp(minRenderEdgePx, maxRenderEdgePx);

  // Rounding both axes up can slightly overshoot the total pixel budget.
  if (intWidth * intHeight > maxPixels) {
    intWidth = width.floor().clamp(minRenderEdgePx, maxRenderEdgePx);
    intHeight = height.floor().clamp(minRenderEdgePx, maxRenderEdgePx);
  }

  // Defense-in-depth for extreme aspect ratios where raising the short axis to
  // minRenderEdgePx causes the product to exceed a tight maxPixels cap.
  if (intWidth * intHeight > maxPixels) {
    if (intWidth >= intHeight) {
      intWidth = (maxPixels ~/ intHeight).clamp(
        minRenderEdgePx,
        maxRenderEdgePx,
      );
    } else {
      intHeight = (maxPixels ~/ intWidth).clamp(
        minRenderEdgePx,
        maxRenderEdgePx,
      );
    }
  }

  return RenderSurfaceSize(intWidth, intHeight);
}

/// Interaction lifecycle state driving automatic 3D quality adaptation.
enum InteractionRenderState { interactive, settling, settled }

/// Coordinates user-requested 3D quality mode, interaction-time adaptation
/// (`interactive -> settling -> settled`), and hysteresis-based frame-time
/// stepping so 3D navigation stays responsive without thrashing canvas buffers.
class RenderQualityController extends ChangeNotifier {
  RenderQualityController({
    RenderQualityMode requestedMode = RenderQualityMode.standard,
    bool adaptiveRendering = true,
  }) : _requestedMode = requestedMode,
       _adaptiveRendering = adaptiveRendering;

  /// Idle time after the latest camera movement before entering [settling].
  static const Duration settlingDelay = Duration(milliseconds: 150);

  /// Idle time after the latest camera movement before entering [settled].
  static const Duration settledDelay = Duration(milliseconds: 350);

  /// Frames strictly slower than this threshold count toward adaptive step-down.
  static const Duration stepDownFrameThreshold = Duration(milliseconds: 20);

  /// Frames at or below this threshold count toward adaptive recovery.
  /// Leaves a deadband `(12ms, 20ms]` where neither step-down nor step-up fires.
  static const Duration stepUpFrameThreshold = Duration(milliseconds: 12);

  /// Consecutive slow frames required before stepping down one quality tier.
  static const int stepDownConsecutiveFrames = 4;

  /// Consecutive headroom frames required before stepping up one quality tier.
  static const int stepUpConsecutiveFrames = 12;

  RenderQualityMode _requestedMode;
  bool _adaptiveRendering;
  InteractionRenderState _interactionState = InteractionRenderState.settled;
  int _adaptiveStepDown = 0;
  int _consecutiveSlowFrames = 0;
  int _consecutiveHeadroomFrames = 0;
  bool _settledOverride = false;
  Timer? _settlingTimer;
  Timer? _settledTimer;
  bool _disposed = false;

  RenderQualityMode get requestedMode => _requestedMode;
  bool get adaptiveRendering => _adaptiveRendering;
  InteractionRenderState get interactionState => _interactionState;

  /// Number of quality tiers currently stepped down below [requestedMode]
  /// during interaction due to sustained slow frames.
  int get adaptiveStepDown => _adaptiveRendering ? _adaptiveStepDown : 0;

  /// Active quality mode after applying [adaptiveRendering] and hysteresis.
  RenderQualityMode get effectiveMode {
    if (!_adaptiveRendering || _settledOverride) return _requestedMode;
    return _requestedMode.stepDown(_adaptiveStepDown);
  }

  /// Active quality budget for the current [effectiveMode] and
  /// [interactionState].
  ///
  /// While [adaptiveRendering] is enabled and the viewport is [interactive] or
  /// [settling], expensive non-resolution effects (directional shadows and
  /// enhanced procedural finish detail) are simplified without changing the
  /// pixel tier unless frame-time hysteresis stepped [effectiveMode] down.
  RenderQualityBudget get effectiveBudget {
    final base = effectiveMode.budget;
    if (!_adaptiveRendering ||
        _interactionState == InteractionRenderState.settled) {
      return base;
    }
    if (!base.directionalShadowsEnabled &&
        base.proceduralFinishDetail != ProceduralFinishDetail.enhanced) {
      return base;
    }
    return base.copyWith(
      directionalShadowsEnabled: false,
      proceduralFinishDetail:
          base.proceduralFinishDetail == ProceduralFinishDetail.enhanced
          ? ProceduralFinishDetail.filtered
          : base.proceduralFinishDetail,
    );
  }

  /// Updates the user-requested quality mode and clears prior adaptive steps.
  void setRequestedMode(RenderQualityMode mode) {
    if (_disposed) return;
    if (_requestedMode == mode && _adaptiveStepDown == 0 && !_settledOverride) {
      return;
    }
    _requestedMode = mode;
    _adaptiveStepDown = 0;
    _consecutiveSlowFrames = 0;
    _consecutiveHeadroomFrames = 0;
    _settledOverride = false;
    notifyListeners();
  }

  /// Enables or disables automatic simplification while moving.
  void setAdaptiveRendering(bool enabled) {
    if (_disposed || _adaptiveRendering == enabled) return;
    _adaptiveRendering = enabled;
    if (!enabled) {
      _adaptiveStepDown = 0;
      _consecutiveSlowFrames = 0;
      _consecutiveHeadroomFrames = 0;
      _settledOverride = false;
    }
    notifyListeners();
  }

  /// Signals active camera navigation (orbit, pan, zoom, drag, or walk).
  ///
  /// Immediately enters [InteractionRenderState.interactive] and schedules
  /// [InteractionRenderState.settling] after [settlingDelay] (150 ms) and
  /// [InteractionRenderState.settled] after [settledDelay] (350 ms) of idle.
  void notifyInteraction() {
    if (_disposed) return;
    final previousState = _interactionState;
    final previousMode = effectiveMode;
    final previousBudget = effectiveBudget;

    _settlingTimer?.cancel();
    _settledTimer?.cancel();

    _interactionState = InteractionRenderState.interactive;
    if (_settledOverride) {
      _settledOverride = false;
      _consecutiveSlowFrames = 0;
    }

    _settlingTimer = Timer(settlingDelay, _onSettlingElapsed);
    _settledTimer = Timer(settledDelay, _onSettledElapsed);

    if (previousState != _interactionState ||
        previousMode != effectiveMode ||
        previousBudget != effectiveBudget) {
      notifyListeners();
    }
  }

  void _onSettlingElapsed() {
    _settlingTimer = null;
    if (_disposed || _interactionState != InteractionRenderState.interactive) {
      return;
    }
    _interactionState = InteractionRenderState.settling;
    notifyListeners();
  }

  void _onSettledElapsed() {
    _settlingTimer?.cancel();
    _settlingTimer = null;
    _settledTimer = null;
    if (_disposed || _interactionState == InteractionRenderState.settled) {
      return;
    }
    _interactionState = InteractionRenderState.settled;
    if (_adaptiveRendering && _adaptiveStepDown > 0) {
      _settledOverride = true;
      _consecutiveSlowFrames = 0;
    }
    notifyListeners();
  }

  /// Records a measured frame interval for hysteresis-based quality stepping.
  ///
  /// Steps down one tier only after [stepDownConsecutiveFrames] consecutive
  /// frames slower than [stepDownFrameThreshold] (>20 ms), and steps back up
  /// only after [stepUpConsecutiveFrames] consecutive frames within
  /// [stepUpFrameThreshold] (<=12 ms). Single outlier frames and deadband
  /// intervals `(12ms, 20ms]` never thrash the active quality tier.
  void recordFrameInterval(Duration interval) {
    if (_disposed || !_adaptiveRendering || interval.isNegative) return;

    final previousMode = effectiveMode;
    final previousBudget = effectiveBudget;

    if (interval > stepDownFrameThreshold) {
      _consecutiveHeadroomFrames = 0;
      _consecutiveSlowFrames++;
      if (_consecutiveSlowFrames >= stepDownConsecutiveFrames) {
        _consecutiveSlowFrames = 0;
        if (_settledOverride) {
          _settledOverride = false;
        } else if (_adaptiveStepDown < _requestedMode.index) {
          _adaptiveStepDown++;
        }
      }
    } else if (interval <= stepUpFrameThreshold) {
      _consecutiveSlowFrames = 0;
      if (_adaptiveStepDown > 0) {
        _consecutiveHeadroomFrames++;
        if (_consecutiveHeadroomFrames >= stepUpConsecutiveFrames) {
          _consecutiveHeadroomFrames = 0;
          _adaptiveStepDown--;
          if (_adaptiveStepDown == 0) {
            _settledOverride = false;
          }
        }
      } else {
        _consecutiveHeadroomFrames = 0;
      }
    } else {
      // Deadband (12ms, 20ms]: hold current tier steady without stepping.
      _consecutiveSlowFrames = 0;
      _consecutiveHeadroomFrames = 0;
    }

    if (previousMode != effectiveMode || previousBudget != effectiveBudget) {
      notifyListeners();
    }
  }

  @override
  void dispose() {
    _disposed = true;
    _settlingTimer?.cancel();
    _settlingTimer = null;
    _settledTimer?.cancel();
    _settledTimer = null;
    super.dispose();
  }
}
