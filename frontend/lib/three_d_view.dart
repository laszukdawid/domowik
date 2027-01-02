import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';

import 'camera_3d.dart';
import 'core/domowik_core.dart';
import 'editor_workflows.dart';
import 'measurement_units.dart';
import 'planner_theme.dart';
import 'platform/scene_presenter_host.dart';
import 'render_quality.dart';
import 'scene_presenter.dart';
import 'scene_packet.dart';

/// Monotonic clock for scene-load instrumentation; benchmarks share it.
final Stopwatch sceneClock = Stopwatch()..start();

/// One scene load: whether it was transform-only, when it started and ended
/// on [sceneClock] (µs), whether it installed a scene, and the widget's
/// `poseRevision` when it started. A load includes at least every pose
/// preview up to that revision; it may include a later one.
class SceneLoadSample {
  const SceneLoadSample(
    this.poseOnly,
    this.startMicros,
    this.endMicros,
    this.ok,
    this.poseRevision,
  );
  final bool poseOnly, ok;
  final int startMicros, endMicros, poseRevision;
  int get micros => endMicros - startMicros;
}

/// What a click in the 3D view landed on. [entityId] is null for floors,
/// join patches and empty space; [planMm] is the hit in plan millimetres.
class ScenePick {
  const ScenePick({
    this.entityId,
    this.levelId,
    this.planMm,
    required this.position,
    this.open = false,
  });
  final String? entityId, levelId;
  final Offset? planMm;

  /// The click in the 3D view's logical pixels.
  final Offset position;

  /// A double click: callers reveal the hit, not only select it.
  final bool open;
}

/// Armed asset placement parameters passed to [ThreeDView] while the user
/// is placing an item in 3D or Split view.
class ThreeDPlacementSpec {
  const ThreeDPlacementSpec({
    required this.name,
    required this.activeLevelId,
    this.digest,
    this.parametricSpec,
    this.defaultAttachment,
    this.defaultElevationMm,
    this.wallMount = false,
    this.rotationDeg = 0.0,
    this.dimensionsMm,
    this.canToggleWallMount = false,
  });

  final String name;
  final String activeLevelId;
  final String? digest;
  final Map<String, Object?>? parametricSpec;
  final String? defaultAttachment;
  final double? defaultElevationMm;
  final bool wallMount;
  final double rotationDeg;
  final List<double>? dimensionsMm;
  final bool canToggleWallMount;

  bool get isWallOnly => defaultAttachment == 'wall' || wallMount;
  bool get isCeiling => defaultAttachment == 'ceiling';

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! ThreeDPlacementSpec) return false;
    final a = dimensionsMm, b = other.dimensionsMm;
    final sameDims =
        identical(a, b) ||
        (a != null &&
            b != null &&
            a.length == b.length &&
            [for (var i = 0; i < a.length; i++) a[i] == b[i]].every((v) => v));
    final sameParametric =
        identical(parametricSpec, other.parametricSpec) ||
        (parametricSpec != null &&
            other.parametricSpec != null &&
            jsonEncode(parametricSpec) == jsonEncode(other.parametricSpec));
    return name == other.name &&
        activeLevelId == other.activeLevelId &&
        digest == other.digest &&
        sameParametric &&
        defaultAttachment == other.defaultAttachment &&
        defaultElevationMm == other.defaultElevationMm &&
        wallMount == other.wallMount &&
        rotationDeg == other.rotationDeg &&
        canToggleWallMount == other.canToggleWallMount &&
        sameDims;
  }

  @override
  int get hashCode => Object.hash(
    name,
    activeLevelId,
    digest,
    parametricSpec == null ? null : jsonEncode(parametricSpec),
    defaultAttachment,
    defaultElevationMm,
    wallMount,
    rotationDeg,
    canToggleWallMount,
    dimensionsMm == null ? null : Object.hashAll(dimensionsMm!),
  );
}

/// One 3D ray-based placement request produced when the user clicks/taps in
/// [ThreeDView] while [ThreeDPlacementSpec] is active.
class ThreeDPlacementRequest {
  const ThreeDPlacementRequest({
    required this.placement3d,
    this.previewTarget,
    this.rejectReason,
  });

  /// Authoritative `placement3d` payload for the core `place` request.
  final Map<String, Object?> placement3d;

  /// The synchronous `placement3d` target resolved at click time, or null.
  final Map<String, Object?>? previewTarget;

  /// User-facing explanation when [previewTarget] is null.
  final String? rejectReason;
}

/// GPU texture client. Document revisions trigger asynchronous scene work;
/// pointer/keyboard navigation sends only one coalesced camera matrix per frame.
class ThreeDView extends StatefulWidget {
  const ThreeDView({
    super.key,
    required this.core,
    required this.handle,
    this.handleReloadRevision = 0,
    required this.revision,
    this.assetRevision = 0,
    this.poseRevision = 0,
    required this.levelIds,
    required this.ghostedIds,
    required this.floorElevationMm,
    required this.active,
    this.selectedIds = const [],
    this.floatingOverlay,
    this.placement,
    this.units = UnitSystem.metric,
    this.renderQualityMode = RenderQualityMode.standard,
    this.adaptiveRendering = true,
    this.qualityController,
    this.onRenderQualityModeChanged,
    this.onPick,
    this.onPlace,
    this.onCancelPlacement,
    this.onToggleWallMount,
    this.onRotatePlacement,
    this.onUndo,
    this.onRedo,
    this.onUnavailable,
    this.onFrameOccluded,
  });
  final DomowikCore core;
  final int handle, revision;

  /// Incremented alongside a [handle] replacement during a live hot-reload of
  /// the same plan so the scene reloads from the new handle while preserving
  /// the current [Camera3D] pose and origin rebase.
  final int handleReloadRevision;

  /// The core's embedded-content revision; a change (an uploaded model
  /// restoring missing bytes) reloads the scene like a document change.
  final int assetRevision;
  final int poseRevision;
  final List<String> levelIds, ghostedIds;
  final double floorElevationMm;
  final bool active;

  /// Entities tinted in 3D. A change re-sends transforms only, never meshes.
  final List<String> selectedIds;

  /// Optional floating overlay shown in 3D view and automatically hidden while
  /// Clean View is active.
  final Widget? floatingOverlay;

  /// Active 3D item placement parameters; when non-null, clicking places onto
  /// the hovered 3D surface instead of selecting.
  final ThreeDPlacementSpec? placement;

  /// Display unit system for surface elevation badges during 3D placement.
  final UnitSystem units;

  /// User-selected 3D graphics quality tier (device preference, never `.domo`).
  final RenderQualityMode renderQualityMode;

  /// Whether 3D rendering automatically simplifies during camera motion.
  final bool adaptiveRendering;

  /// Optional externally owned quality controller (used in tests/benchmarks).
  final RenderQualityController? qualityController;

  /// Called when the user switches 3D quality from the viewport quick-switch.
  final ValueChanged<RenderQualityMode>? onRenderQualityModeChanged;

  final ValueChanged<ScenePick>? onPick;
  final ValueChanged<ThreeDPlacementRequest>? onPlace;
  final VoidCallback? onCancelPlacement;
  final VoidCallback? onToggleWallMount;
  final ValueChanged<double>? onRotatePlacement;
  final VoidCallback? onUndo, onRedo;

  /// Reports a recoverable WebGPU startup refusal after the current frame.
  /// Hosts can keep editing in 2D; native browser crashes cannot be reported here.
  final ValueChanged<String>? onUnavailable;

  /// Invoked when occlusion-scored 3D framing finds no unobstructed viewpoint
  /// for the requested [entityIds]. Returns `true` when the host framed those
  /// entities in 2D; returning `false` lets 3D retain a bounds/pose fit.
  final bool Function(List<String> entityIds)? onFrameOccluded;
  @override
  State<ThreeDView> createState() => ThreeDViewState();
}

class ThreeDViewState extends State<ThreeDView> with TickerProviderStateMixin {
  static const channel = MethodChannel('invalid.domowik-spike/three-d');

  /// This host's presenter: the native one on [channel], or the browser's.
  late final ScenePresenter _presenter = hostScenePresenter(
    channel,
    widget.core,
  );
  final Camera3D camera = Camera3D();
  final FocusNode _focus = FocusNode();
  final Set<LogicalKeyboardKey> _held = {};
  final Set<String> _uploadedModels = {};
  // Created in initState: a lazy ticker would first be created by dispose()
  // for a view that never navigated, which Flutter forbids.
  late final Ticker _ticker;
  Duration? _lastTick;
  int? textureId, session;
  int _generation = 0;
  // Presenters that derive scenes inside Rust (macOS, issue 0101) say so at
  // `create`; they receive the plan handle instead of pushed geometry, and a
  // monotonic load number that lets them refuse a stale load finishing late.
  bool _presenterLoadsScene = false;
  bool _hasScene = false, _poseOnly = false;
  int? _sceneToken, _poseVersion;
  bool _installingScene = false;
  final GlobalKey _textureBoundary = GlobalKey();
  int _loadNumber = 0;
  bool _creating = false,
      _loading = false,
      _loadingPoseOnly = false,
      _sceneDirty = true,
      _fitNext = true,
      _cameraScheduled = false,
      _cameraInFlight = false;
  bool _resetSurface = true;
  bool _surfaceUnavailable = false;
  bool _cleanView = false;
  bool _mouseDragging = false, _pan = false;
  // Click detection and the orbit pivot picked under the press.
  Offset? _pressAt;
  bool _pressMoved = false, _pressPrimary = false;
  final Set<int> _down = {};
  Duration? _lastClickTime;
  Offset? _lastClickAt;
  List<double>? _pivot;
  // Animated framing: interpolates target, distance, yaw (shortest arc), and pitch.
  late final Ticker _flight;
  Duration? _flightStart;
  List<double> _flightFrom = const [], _flightTo = const [];
  double _flightFromDistance = 0, _flightToDistance = 0;
  double _flightFromYaw = 0, _flightYawDelta = 0;
  double _flightFromPitch = 0, _flightToPitch = 0;
  List<String>? _pendingFrameEntityIds;
  bool _pendingFrameFallbackToScene = false;
  double _lastScale = 1;
  Size _size = const Size(800, 600);
  List<double> _center = [0, 1, 0], _origin = [0, 0];
  double _radius = 5;
  String? _error;
  // Errors that clear themselves: the presenter's frame health (pushed as a
  // `health` call) and the last camera update. Kept apart from `_error` so a
  // recovery never hides an unrelated scene or surface error.
  String? _renderError, _cameraError;
  String? get _shownError => _error ?? _renderError ?? _cameraError;
  List<String> _diagnostics = [];
  Map<String, Object?>? _pendingCamera;
  int sceneRequests = 0, meshRequests = 0;

  RenderQualityController? _ownedQualityController;
  late RenderQualityController _qualityController;
  RenderSurfaceSize? _lastSentRenderSize;
  RenderQualityMode? _lastRequestedMode;
  RenderQualityMode? _lastEffectiveMode;
  RenderQualityBudget? _lastEffectiveBudget;
  int _pendingCameraSubmitMicros = 0;

  /// Active 3D graphics quality and interaction-adaptation controller.
  RenderQualityController get qualityController => _qualityController;

  // Live 3D placement hover state (frame-coalesced, never mutates the plan).
  // `_lastHoverAt` tracks the latest cursor position independently of query
  // staleness so `_finishScene` retries it once a new scene installs.
  Offset? _hoverAt, _lastHoverAt, _pendingHoverAt;
  bool _hoverProbeScheduled = false;
  int? _nativePlacementGhostSeq;
  bool get _hasNativePlacementGhost => _nativePlacementGhostSeq != null;
  _ThreeDPlacementPreview? _placementPreview;
  final ValueNotifier<int> _cameraTick = ValueNotifier<int>(0);

  /// Scene-load samples, recorded only while non-null (benchmarks).
  List<SceneLoadSample>? loadSamples;

  /// Moves keyboard focus into the 3D viewport (e.g. when arming an item in 3D).
  void requestFocus() => _focus.requestFocus();

  /// Whether the 3D viewport's own [Focus] node currently receives key events.
  bool get hasViewportFocus => _focus.hasFocus;

  /// Whether the pointer is currently hovering inside the 3D viewport during placement.
  bool get isPlacementHoverActive => _lastHoverAt != null;

  /// The 3D viewport's logical size, as picks address it.
  Size get viewportSize => _size;
  double get _viewportAspect => _size.width / math.max(1, _size.height);
  String? get diagnosticError => _shownError;
  bool get loading => _loading;

  /// Whether secondary 3D overlays and toolbar chrome are hidden for clean viewing.
  bool get cleanView => _cleanView;

  @override
  void initState() {
    super.initState();
    _qualityController =
        widget.qualityController ??
        (_ownedQualityController = RenderQualityController(
          requestedMode: widget.renderQualityMode,
          adaptiveRendering: widget.adaptiveRendering,
        ));
    _lastRequestedMode = _qualityController.requestedMode;
    _lastEffectiveMode = _qualityController.effectiveMode;
    _lastEffectiveBudget = _qualityController.effectiveBudget;
    _qualityController.addListener(_onQualityChanged);
    SchedulerBinding.instance.addTimingsCallback(_onFrameTimings);
    _ticker = createTicker(_tick);
    _flight = createTicker(_fly);
    _presenter.setMethodCallHandler(_fromPresenter);
    if (widget.active) _ensureSurface();
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (_lastSentRenderSize != null &&
        widget.active &&
        session != null &&
        _hasScene) {
      final nextSize = _computeRenderSize();
      if (nextSize != _lastSentRenderSize) {
        _sendCamera();
      }
    }
  }

  void _onQualityChanged() {
    if (!mounted) return;
    final nextRequested = _qualityController.requestedMode;
    final nextEffective = _qualityController.effectiveMode;
    final nextBudget = _qualityController.effectiveBudget;
    final requestedChanged = nextRequested != _lastRequestedMode;
    final effectiveChanged = nextEffective != _lastEffectiveMode;
    final shadingChanged =
        _lastEffectiveBudget == null ||
        nextBudget.directionalShadowsEnabled !=
            _lastEffectiveBudget!.directionalShadowsEnabled ||
        nextBudget.proceduralFinishDetail !=
            _lastEffectiveBudget!.proceduralFinishDetail ||
        nextBudget.specularEnabled != _lastEffectiveBudget!.specularEnabled;
    _lastRequestedMode = nextRequested;
    _lastEffectiveMode = nextEffective;
    _lastEffectiveBudget = nextBudget;
    final sizeChanged =
        widget.active &&
        session != null &&
        _lastSentRenderSize != null &&
        _computeRenderSize() != _lastSentRenderSize;
    if ((sizeChanged || shadingChanged) &&
        widget.active &&
        session != null &&
        _hasScene) {
      _sendCamera();
    }
    if (requestedChanged || effectiveChanged || sizeChanged) {
      setState(() {});
    }
  }

  void _onFrameTimings(List<FrameTiming> timings) {
    if (!mounted || !widget.active || session == null) {
      _pendingCameraSubmitMicros = 0;
      return;
    }
    if (_qualityController.interactionState !=
        InteractionRenderState.interactive) {
      _pendingCameraSubmitMicros = 0;
      return;
    }
    final submitMicros = _pendingCameraSubmitMicros;
    _pendingCameraSubmitMicros = 0;
    for (var i = 0; i < timings.length; i++) {
      final frameMicros = timings[i].totalSpan.inMicroseconds;
      final measuredMicros = i == 0
          ? math.max(frameMicros, submitMicros)
          : frameMicros;
      _qualityController.recordFrameInterval(
        Duration(microseconds: measuredMicros),
      );
    }
  }

  /// Calls the presenter makes on its own: `health` reports a frame failure
  /// (`error` set) or the recovery that follows it (`error` null). A `fatal`
  /// health event (such as browser WebGPU/WebGL device or context loss)
  /// releases the dead GPU session and notifies the host via `onUnavailable`.
  Future<Object?> _fromPresenter(MethodCall call) async {
    final args = call.arguments;
    if (call.method != 'health' || args is! Map || args['session'] != session) {
      return null;
    }
    if (mounted) {
      final error = args['error'];
      if (args['fatal'] == true && error is String) {
        final details = '3D GPU surface lost: $error';
        _releaseSurface();
        setState(() {
          _surfaceUnavailable = true;
          _error = details;
          _renderError = null;
        });
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) widget.onUnavailable?.call(details);
        });
        return null;
      }
      setState(
        () => _renderError = error is String
            ? '3D rendering failed: $error'
            : null,
      );
    }
    return null;
  }

  void _releaseSurface() {
    final activeSession = session;
    _generation++;
    _loading = false;
    _hasScene = false;
    _poseOnly = false;
    _sceneDirty = true;
    _resetSurface = true;
    _sceneToken = null;
    _poseVersion = null;
    _pendingFrameEntityIds = null;
    _pendingFrameFallbackToScene = false;
    _uploadedModels.clear();
    _pendingCamera = null;
    _lastSentRenderSize = null;
    _cameraScheduled = false;
    session = null;
    textureId = null;
    if (activeSession != null) {
      _presenter
          .invokeMethod<void>('destroy', {'session': activeSession})
          .catchError((Object _) {});
    }
  }

  @override
  void didUpdateWidget(ThreeDView old) {
    super.didUpdateWidget(old);
    if (old.qualityController != widget.qualityController) {
      _qualityController.removeListener(_onQualityChanged);
      _ownedQualityController?.dispose();
      _ownedQualityController = null;
      _qualityController =
          widget.qualityController ??
          (_ownedQualityController = RenderQualityController(
            requestedMode: widget.renderQualityMode,
            adaptiveRendering: widget.adaptiveRendering,
          ));
      _lastRequestedMode = _qualityController.requestedMode;
      _lastEffectiveMode = _qualityController.effectiveMode;
      _lastEffectiveBudget = _qualityController.effectiveBudget;
      _qualityController.addListener(_onQualityChanged);
      if (widget.active &&
          session != null &&
          _hasScene &&
          _computeRenderSize() != _lastSentRenderSize) {
        _sendCamera();
      }
    } else {
      if (old.renderQualityMode != widget.renderQualityMode) {
        _qualityController.setRequestedMode(widget.renderQualityMode);
      }
      if (old.adaptiveRendering != widget.adaptiveRendering) {
        _qualityController.setAdaptiveRendering(widget.adaptiveRendering);
      }
    }
    if (old.handle != widget.handle ||
        old.revision != widget.revision ||
        old.assetRevision != widget.assetRevision ||
        old.levelIds.join(',') != widget.levelIds.join(',') ||
        old.ghostedIds.join(',') != widget.ghostedIds.join(',')) {
      _generation++;
      _sceneDirty = true;
      _poseOnly = false;
      if (old.handle != widget.handle) {
        _interrupt();
        _uploadedModels.clear();
        _nativePlacementGhostSeq = null;
        _resetSurface = true;
        _hasScene = false;
        _sceneToken = null;
        _poseVersion = null;
        if (old.handleReloadRevision == widget.handleReloadRevision) {
          _fitNext = true;
          _origin = [0, 0];
        }
      }
    } else if (old.poseRevision != widget.poseRevision ||
        old.selectedIds.join(',') != widget.selectedIds.join(',')) {
      // Preview changes must not starve the display by invalidating every
      // in-flight load. Present that result, then load the latest pose. There
      // is at most one in flight and one dirty/latest request, never a queue.
      // During a full load, the pending update can reuse that load's baseline.
      if (!_sceneDirty) _poseOnly = _hasScene || _loading;
      _sceneDirty = true;
    }
    if (old.selectedIds.join(',') != widget.selectedIds.join(',') &&
        _pendingFrameEntityIds != null &&
        _pendingFrameEntityIds!.join(',') != widget.selectedIds.join(',')) {
      _pendingFrameEntityIds = null;
      _pendingFrameFallbackToScene = false;
    }
    if (old.placement != widget.placement) {
      if (widget.placement == null) {
        _hoverAt = null;
        _lastHoverAt = null;
        _pendingHoverAt = null;
        _placementPreview = null;
        // Clear asynchronously so disabling placement during a background
        // place/save worker never blocks the UI thread on the plan mutex.
        _clearNativePlacementGhostAsync(refreshScene: widget.active);
      } else if (_lastHoverAt != null) {
        _scheduleHoverProbe(_lastHoverAt!);
      }
    }
    if (widget.active) {
      _ensureSurface();
    } else {
      _held.clear();
      _ticker.stop();
      _flight.stop();
      _pendingFrameEntityIds = null;
      _pendingFrameFallbackToScene = false;
      _focus.unfocus();
      _clearNativePlacementGhostAsync(refreshScene: false);
      if (old.active && session != null) {
        _releaseSurface();
      }
    }
  }

  @override
  void dispose() {
    _generation++;
    SchedulerBinding.instance.removeTimingsCallback(_onFrameTimings);
    _qualityController.removeListener(_onQualityChanged);
    _ownedQualityController?.dispose();
    _ownedQualityController = null;
    _clearNativePlacementGhostAsync(refreshScene: false);
    _cameraTick.dispose();
    _presenter.setMethodCallHandler(null);
    _ticker.dispose();
    _flight.dispose();
    _focus.dispose();
    if (session != null)
      _presenter
          .invokeMethod<void>('destroy', {'session': session})
          .catchError((Object _) {});
    super.dispose();
  }

  Future<void> _ensureSurface() async {
    if (_creating || _surfaceUnavailable || !mounted || !widget.active) return;
    if (session == null) {
      _creating = true;
      try {
        final result = (await _presenter.invokeMapMethod<String, Object?>(
          'create',
        ))!;
        if (!mounted || !widget.active) {
          await _presenter.invokeMethod<void>('destroy', {
            'session': result['session'],
          });
          return;
        }
        setState(() {
          textureId = result['textureId'] as int;
          session = result['session'] as int;
          _presenterLoadsScene = result['loadScene'] == true;
          _error = null;
        });
      } catch (e) {
        if (mounted) {
          final details = '3D GPU surface unavailable: $e';
          setState(() => _error = details);
          if (e is PlatformException &&
              (e.code == 'no-webgpu' || e.code == 'webgpu-disabled')) {
            // A rejected adapter is not made available by another edit, resize
            // or file open. Do not repeatedly initialize it on widget updates.
            _surfaceUnavailable = true;
            _pendingFrameEntityIds = null;
            _pendingFrameFallbackToScene = false;
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (mounted) widget.onUnavailable?.call(details);
            });
          }
        }
        return;
      } finally {
        _creating = false;
      }
    }
    if (_sceneDirty && !_loading) _loadScene();
  }

  Future<void> _loadScene() async {
    if (session == null || _loading || !widget.active) return;
    final generation = _generation, handle = widget.handle, surface = session!;
    final poseOnly = _poseOnly && _hasScene;
    final started = sceneClock.elapsedMicroseconds;
    final poseRevision = widget.poseRevision;
    var installed = false;
    var receivedInstanceOnly = false;
    _poseOnly = false;
    _loading = true;
    _loadingPoseOnly = poseOnly;
    _sceneDirty = false;
    setState(() => _error = null);
    bool current() =>
        mounted &&
        generation == _generation &&
        session == surface &&
        widget.active;
    try {
      if (_resetSurface) {
        await _presenter.invokeMethod<void>('reset', {'session': surface});
        _resetSurface = false;
      }
      sceneRequests++;
      final Map<String, Object?> scene;
      if (_presenterLoadsScene) {
        scene = (await _presenter.invokeMapMethod<String, Object?>(
          'loadScene',
          {
            'session': surface,
            'plan': handle,
            'generation': ++_loadNumber,
            'levelIds': widget.levelIds,
            'ghostedIds': widget.ghostedIds,
            'selectedIds': widget.selectedIds,
            'poseOnly': poseOnly,
            'sceneToken': _sceneToken,
          },
        ))!;
      } else {
        scene = (await widget.core.assetsInBackground(handle, {
          'kind': 'scene',
          'levelIds': widget.levelIds,
          'ghostedIds': widget.ghostedIds,
          'selectedIds': widget.selectedIds,
          'poseOnly': poseOnly,
          'sceneToken': _sceneToken,
        })) as Map<String, Object?>;
      }
      receivedInstanceOnly = scene['instanceOnly'] == true;
      if (!current()) {
        // A presenter that loads in Rust has already installed this scene,
        // but its camera metadata was not applied: load again when shown.
        _sceneDirty = true;
        return;
      }
      if (_presenterLoadsScene) {
        _finishScene(scene);
        installed = true;
        return;
      }
      // Mutable geometry must not replace resident meshes individually: old
      // nodes/camera could render with only some meshes rebased to a new origin.
      final packet = await prepareScenePacket(scene, current: current);
      if (packet == null) return;
      for (final digest in (scene['requiredModels'] as List).cast<String>()) {
        if (_uploadedModels.contains(digest)) continue;
        if (!current()) return;
        meshRequests++;
        final mesh = (await widget.core.assetsInBackground(handle, {
          'kind': 'mesh',
          'digest': digest,
        })) as Map<String, Object?>;
        if (!current()) return;
        final texture = mesh['texture'] as Map<String, Object?>?;
        final materialBytes = mesh['materialBytes'] as List?;
        await _presenter.invokeMethod<void>('mesh', {
          'session': surface,
          'id': digest,
          if (texture != null)
            'texture': {
              'width': texture['width'],
              'height': texture['height'],
              'layers': texture['layers'],
              'rgba': Uint8List.fromList((texture['rgba'] as List).cast<int>()),
              'coordinates': Float32List.fromList(
                (texture['coordinates'] as List)
                    .cast<num>()
                    .map((v) => v.toDouble())
                    .toList(),
              ),
            },
          if (materialBytes != null)
            'materials': materialBytes is Uint8List
                ? materialBytes
                : Uint8List.fromList(materialBytes.cast<int>()),
          'vertices': Float32List.fromList(
            (mesh['vertices'] as List)
                .cast<num>()
                .map((v) => v.toDouble())
                .toList(),
          ),
        });
        _uploadedModels.add(digest);
      }
      if (!current()) return;
      final nextCamera = Camera3D.copy(camera);
      _rebaseCamera(nextCamera, scene);
      nextCamera.radius = math.max(1, (scene['radius'] as num).toDouble());
      if (_fitNext) {
        nextCamera.fit(
          (scene['center'] as List)
              .cast<num>()
              .map((v) => v.toDouble())
              .toList(),
          (scene['radius'] as num).toDouble(),
          aspect: _viewportAspect,
        );
      }
      _installingScene = true;
      _pendingCamera = null;
      try {
        await _presenter.invokeMethod<void>('scene', {
          ..._cameraPacket(nextCamera),
          'session': surface,
          'meshes': packet.meshes,
          'nodes': packet.nodes,
        });
        // Some presenters retire unreferenced meshes at scene commit. A color
        // undo or cleared placement ghost must upload its mesh again rather
        // than assume residency.
        if (scene['instanceOnly'] != true) {
          _uploadedModels.retainAll(
            (scene['requiredModels'] as List).cast<String>(),
          );
        } else {
          _uploadedModels.retainAll({
            for (final node in (scene['nodes'] as List))
              if (node is Map && node['mesh'] is String) node['mesh'] as String,
          });
        }
        // Even if a newer revision arrived during commit, this is the scene
        // now on screen. Adopt its origin before navigation or the next load.
        if (mounted && session == surface && widget.handle == handle) {
          _finishScene(scene);
          installed = true;
        }
      } finally {
        _installingScene = false;
        if (mounted && _pendingCamera != null) _sendCamera();
      }
      if (!current()) return;
    } catch (e) {
      if (current()) {
        if (poseOnly ||
            receivedInstanceOnly ||
            (_presenterLoadsScene &&
                _sceneToken != null &&
                '$e'.contains('unknown mesh'))) {
          // A presenter may have lost resident resources. Retry once with a
          // complete scene; never keep requesting names-only data after that.
          _hasScene = false;
          _poseOnly = false;
          _sceneToken = null;
          _sceneDirty = true;
        } else {
          setState(() => _error = 'Could not build 3D scene: $e');
        }
      }
    } finally {
      loadSamples?.add(
        SceneLoadSample(
          poseOnly || receivedInstanceOnly,
          started,
          sceneClock.elapsedMicroseconds,
          installed,
          poseRevision,
        ),
      );
      _loading = false;
      _loadingPoseOnly = false;
      if (mounted) {
        setState(() {});
        if (_sceneDirty && widget.active) {
          _loadScene();
        } else if (_pendingFrameEntityIds != null &&
            _hasScene &&
            widget.active) {
          final pendingIds = _pendingFrameEntityIds!;
          final pendingFallback = _pendingFrameFallbackToScene;
          _pendingFrameEntityIds = null;
          _pendingFrameFallbackToScene = false;
          _executeFrameEntities(pendingIds, fallbackToScene: pendingFallback);
        }
      }
    }
  }

  void _finishScene(Map<String, Object?> scene) {
    final nextOrigin = (scene['originMm'] as List).cast<num>();
    final shiftX = (_origin[0] - nextOrigin[0]) / 1000;
    final shiftZ = -(_origin[1] - nextOrigin[1]) / 1000;
    _rebaseCamera(camera, scene);
    // Framing animation and camera adopt the committed origin together.
    for (final point in [_flightFrom, _flightTo]) {
      if (point.length == 3) {
        point[0] += shiftX;
        point[2] += shiftZ;
      }
    }
    _origin = (scene['originMm'] as List)
        .cast<num>()
        .map((v) => v.toDouble())
        .toList();
    _center = (scene['center'] as List)
        .cast<num>()
        .map((v) => v.toDouble())
        .toList();
    _radius = (scene['radius'] as num).toDouble();
    camera.radius = math.max(1, _radius);
    _hasScene = true;
    _sceneToken = (scene['sceneToken'] as num?)?.toInt();
    _poseVersion = (scene['poseVersion'] as num?)?.toInt();
    if (_fitNext) {
      camera.fit(_center, _radius, aspect: _viewportAspect);
      _fitNext = false;
    }
    setState(
      () => _diagnostics = (scene['diagnostics'] as List).cast<String>(),
    );
    _sendCamera();
    if (widget.placement != null &&
        _lastHoverAt != null &&
        !_mouseDragging &&
        _down.isEmpty) {
      _scheduleHoverProbe(_lastHoverAt!);
    }
  }

  /// Zooms toward the scene point under logical pixel [at].
  void _zoomAt(Offset at, double factor) {
    _qualityController.notifyInteraction();
    final ray = camera.ray(at.dx, at.dy, _size.width, _size.height);
    if (ray == null) {
      camera.zoom(factor);
    } else {
      camera.zoomToward(factor, ray.$2);
    }
    _sendCamera();
  }

  void _rebaseCamera(Camera3D target, Map<String, Object?> scene) {
    final origin = (scene['originMm'] as List).cast<num>();
    target.rebase(
      (_origin[0] - origin[0]) / 1000,
      -(_origin[1] - origin[1]) / 1000,
    );
  }

  RenderSurfaceSize _computeRenderSize() {
    final ratio = MediaQuery.devicePixelRatioOf(context);
    return computeBoundedRenderSize(
      _size,
      ratio,
      _qualityController.effectiveBudget,
    );
  }

  Map<String, Object?> _cameraPacket(Camera3D target) {
    final budget = _qualityController.effectiveBudget;
    final surfaceSize = _computeRenderSize();
    _lastSentRenderSize = surfaceSize;
    return {
      'session': session,
      'matrix': target.matrix(_size.width / math.max(1, _size.height)),
      'width': surfaceSize.width,
      'height': surfaceSize.height,
      'shadowsEnabled': budget.directionalShadowsEnabled,
      'finishDetail': budget.proceduralFinishDetail.index,
      'specularEnabled': budget.specularEnabled,
    };
  }

  void _notifyOverlayCameraChanged() {
    if (widget.placement == null || _placementPreview == null) return;
    if (SchedulerBinding.instance.schedulerPhase ==
        SchedulerPhase.persistentCallbacks) {
      // Currently in layout/build; this frame already snapshots the camera.
      return;
    }
    _cameraTick.value++;
  }

  void _sendCamera() {
    if (!mounted || !widget.active || session == null) return;
    _pendingCamera = _cameraPacket(camera);
    _notifyOverlayCameraChanged();
    if (widget.placement != null &&
        _lastHoverAt != null &&
        !_mouseDragging &&
        _down.isEmpty) {
      _scheduleHoverProbe(_lastHoverAt!);
    }
    if (_cameraScheduled) return;
    _cameraScheduled = true;
    SchedulerBinding.instance.addPostFrameCallback((_) {
      _cameraScheduled = false;
      _flushCamera();
    });
    SchedulerBinding.instance.scheduleFrame();
  }

  Future<void> _flushCamera() async {
    if (_cameraInFlight || _installingScene || !mounted) return;
    final packet = _pendingCamera;
    if (packet == null) return;
    _pendingCamera = null;
    _cameraInFlight = true;
    final startedMicros = sceneClock.elapsedMicroseconds;
    try {
      await _presenter.invokeMethod<void>('camera', packet);
      if (mounted && _cameraError != null) setState(() => _cameraError = null);
    } catch (e) {
      if (mounted) setState(() => _cameraError = '3D camera update failed: $e');
    } finally {
      final submitMicros = sceneClock.elapsedMicroseconds - startedMicros;
      if (submitMicros > _pendingCameraSubmitMicros) {
        _pendingCameraSubmitMicros = submitMicros;
      }
      _cameraInFlight = false;
      if (_pendingCamera != null && mounted) _flushCamera();
    }
  }

  void _tick(Duration elapsed) {
    final dt = _lastTick == null
        ? 0.0
        : (elapsed - _lastTick!).inMicroseconds / 1e6;
    _lastTick = elapsed;
    if (!widget.active || _held.isEmpty) return;
    bool down(LogicalKeyboardKey k) => _held.contains(k);
    final speed =
        math.min(dt, 0.05) *
        (HardwareKeyboard.instance.isShiftPressed ? 9.0 : 3.0);
    if (camera.walking) {
      camera.move(
        (down(LogicalKeyboardKey.keyW) || down(LogicalKeyboardKey.arrowUp)
                ? speed
                : 0) -
            (down(LogicalKeyboardKey.keyS) || down(LogicalKeyboardKey.arrowDown)
                ? speed
                : 0),
        (down(LogicalKeyboardKey.keyD) ? speed : 0) -
            (down(LogicalKeyboardKey.keyA) ? speed : 0),
        (down(LogicalKeyboardKey.keyE) ? speed : 0) -
            (down(LogicalKeyboardKey.keyQ) ? speed : 0),
      );
      if (down(LogicalKeyboardKey.arrowLeft)) camera.yaw += speed * 0.4;
      if (down(LogicalKeyboardKey.arrowRight)) camera.yaw -= speed * 0.4;
    } else {
      camera.orbit(
        (down(LogicalKeyboardKey.arrowRight) ? speed * 30 : 0) -
            (down(LogicalKeyboardKey.arrowLeft) ? speed * 30 : 0),
        (down(LogicalKeyboardKey.arrowDown) ? speed * 30 : 0) -
            (down(LogicalKeyboardKey.arrowUp) ? speed * 30 : 0),
      );
    }
    _qualityController.notifyInteraction();
    _sendCamera();
  }

  /// A synchronous view query against the presented scene, or null when it
  /// is stale, refused, or no scene is installed yet.
  Map<String, Object?>? _sceneQuery(Map<String, Object?> request) {
    final token = _sceneToken, poseVersion = _poseVersion;
    if (!_hasScene || token == null || poseVersion == null) return null;
    final reply = widget.core.assets(
      widget.handle,
      jsonEncode({
        ...request,
        'levelIds': widget.levelIds,
        'ghostedIds': widget.ghostedIds,
        'sceneToken': token,
        'poseVersion': poseVersion,
      }),
    );
    if (!reply.succeeded) return null;
    final result = jsonDecode(reply.text!) as Map<String, Object?>;
    return result['stale'] == true ? null : result;
  }

  /// The pick answer under logical pixel [at]: `{hit: …}` with a null hit
  /// for empty space, or null when no current scene could answer (stale,
  /// loading or refused), which callers must not treat as empty space.
  Map<String, Object?>? pickAt(Offset at) {
    final ray = camera.ray(at.dx, at.dy, _size.width, _size.height);
    if (ray == null) return null;
    return _sceneQuery({
      'kind': 'pick3d',
      'originM': ray.$1,
      'direction': ray.$2,
      'rangeM': camera.visibleRange(ray.$2),
    });
  }

  Map<String, Object?>? _placementQueryPayload(
    Offset at,
    ThreeDPlacementSpec spec, {
    bool preview = false,
  }) {
    final token = _sceneToken, poseVersion = _poseVersion;
    if (!_hasScene || token == null || poseVersion == null) return null;
    final ray = camera.ray(at.dx, at.dy, _size.width, _size.height);
    if (ray == null) return null;
    return {
      'levelIds': widget.levelIds,
      'ghostedIds': widget.ghostedIds,
      'activeLevelId': spec.activeLevelId,
      'sceneToken': token,
      'poseVersion': poseVersion,
      'rangeM': camera.visibleRange(ray.$2),
      'originM': ray.$1,
      'direction': ray.$2,
      if (spec.defaultAttachment != null)
        'defaultAttachment': spec.defaultAttachment,
      if (spec.defaultElevationMm != null)
        'defaultElevationMm': spec.defaultElevationMm,
      'wallMount': spec.wallMount,
      'rotationDeg': spec.rotationDeg,
      if (spec.dimensionsMm != null) 'dimensionsMm': spec.dimensionsMm,
      if (spec.digest != null) 'digest': spec.digest,
      if (spec.parametricSpec != null) 'parametricSpec': spec.parametricSpec,
      if (preview) 'preview': true,
    };
  }

  /// Resolves the 3D surface placement target under logical pixel [at], or
  /// null when placement is inactive or the presented scene is stale/unavailable.
  Map<String, Object?>? placementAt(Offset at, {bool preview = false}) {
    final spec = widget.placement;
    if (spec == null) return null;
    final payload = _placementQueryPayload(at, spec, preview: preview);
    if (payload == null) return null;
    final reply = widget.core.assets(
      widget.handle,
      jsonEncode({'kind': 'placement3d', ...payload}),
    );
    if (!reply.succeeded) return null;
    final result = jsonDecode(reply.text!) as Map<String, Object?>;
    return result['stale'] == true ? null : result;
  }

  void _requestGhostSceneUpdate() {
    if (!mounted || !widget.active || session == null) return;
    if (!_sceneDirty) _poseOnly = _hasScene || _loading;
    _sceneDirty = true;
    if (!_loading) _loadScene();
  }

  void _clearNativePlacementGhost({
    required bool refreshScene,
    bool keepWarm = false,
  }) {
    final seq = _nativePlacementGhostSeq;
    if (seq == null) return;
    _nativePlacementGhostSeq = null;
    final reply = widget.core.assets(
      widget.handle,
      jsonEncode({
        'kind': 'clearPlacementPreview',
        'ifSeq': seq,
        if (keepWarm) 'keepWarm': true,
      }),
    );
    if (!refreshScene || !reply.succeeded || reply.text == null) return;
    final result = jsonDecode(reply.text!) as Map<String, Object?>;
    if (result['changed'] == true) {
      _requestGhostSceneUpdate();
    }
  }

  void _clearNativePlacementGhostAsync({required bool refreshScene}) {
    final seq = _nativePlacementGhostSeq;
    if (seq == null) return;
    _nativePlacementGhostSeq = null;
    final handle = widget.handle;
    unawaited(
      widget.core
          .assetsInBackground(handle, {
            'kind': 'clearPlacementPreview',
            'ifSeq': seq,
          })
          .then((raw) {
            if (!refreshScene ||
                !mounted ||
                widget.handle != handle ||
                !widget.active ||
                _nativePlacementGhostSeq != null) {
              return;
            }
            final result = raw as Map<String, Object?>?;
            if (result?['changed'] == true) {
              _requestGhostSceneUpdate();
            }
          })
          .catchError((Object _) {}),
    );
  }

  void _scheduleHoverProbe(Offset at) {
    _lastHoverAt = at;
    _pendingHoverAt = at;
    if (_hoverProbeScheduled) return;
    _hoverProbeScheduled = true;
    SchedulerBinding.instance.addPostFrameCallback((_) {
      _hoverProbeScheduled = false;
      if (!mounted || !widget.active || widget.placement == null) return;
      if (_mouseDragging || _down.isNotEmpty) return;
      final targetAt = _pendingHoverAt;
      _pendingHoverAt = null;
      if (targetAt == null) return;
      final answer = placementAt(targetAt, preview: true);
      if (answer == null) return;
      final target = answer['target'] as Map<String, Object?>?;
      _nativePlacementGhostSeq =
          target != null && target['previewFootprintMm'] != null
          ? (answer['ghostSeq'] as num?)?.toInt()
          : null;
      if (answer['ghostChanged'] == true) {
        _requestGhostSceneUpdate();
      }
      final next = _ThreeDPlacementPreview.fromResponse(answer);
      if (_hoverAt != targetAt || _placementPreview != next) {
        setState(() {
          _hoverAt = targetAt;
          _placementPreview = next;
        });
      }
    });
    SchedulerBinding.instance.scheduleFrame();
  }

  void _clearPlacementHover() {
    _lastHoverAt = null;
    _pendingHoverAt = null;
    _clearNativePlacementGhost(refreshScene: true);
    if (_hoverAt != null || _placementPreview != null) {
      setState(() {
        _hoverAt = null;
        _placementPreview = null;
      });
    }
  }

  void _click(Offset at, Duration now) {
    if (widget.placement case final spec?) {
      final onPlace = widget.onPlace;
      if (onPlace == null) return;
      final payload = _placementQueryPayload(at, spec);
      if (payload == null) return;
      final answer = placementAt(at);
      if (answer == null) return;
      final target = answer['target'] as Map<String, Object?>?;
      final reason = answer['reason'] as String?;
      if (target == null) {
        _clearNativePlacementGhost(refreshScene: true);
        setState(() {
          _hoverAt = at;
          _placementPreview = _ThreeDPlacementPreview.fromResponse(answer);
        });
      } else {
        // Clear the native ghost before launching the placement worker so
        // disabling placement during _fileActionPending never contends with
        // Request::Place on the plan mutex, while keeping the decoded/synthesized
        // mesh warm across the immediate redraw so commit promotes it in place.
        _clearNativePlacementGhost(refreshScene: true, keepWarm: true);
      }
      onPlace(
        ThreeDPlacementRequest(
          placement3d: payload,
          previewTarget: target,
          rejectReason: reason,
        ),
      );
      return;
    }
    final open =
        _lastClickTime != null &&
        _lastClickAt != null &&
        now - _lastClickTime! < const Duration(milliseconds: 400) &&
        (at - _lastClickAt!).distance < 6;
    _lastClickTime = open ? null : now;
    _lastClickAt = at;
    final onPick = widget.onPick;
    if (onPick == null) return;
    final answer = pickAt(at);
    // The scene on screen is being replaced: neither select nor clear.
    if (answer == null) return;
    final hit = answer['hit'] as Map<String, Object?>?;
    final point = (hit?['pointM'] as List?)?.cast<num>();
    onPick(
      ScenePick(
        entityId: hit?['entityId'] as String?,
        levelId: hit?['levelId'] as String?,
        planMm: point == null
            ? null
            : Offset(
                _origin[0] + point[0] * 1000,
                _origin[1] - point[2] * 1000,
              ),
        position: at,
        open: open,
      ),
    );
  }

  /// Frames [entityIds] using occlusion-scored 3D viewpoint selection when
  /// available, falling back to bounding-sphere framing or [onFrameOccluded]
  /// when no unobstructed 3D viewpoint exists.
  ///
  /// When a scene reload or pose refresh is in flight (for example, right after
  /// activating another floor), queues the latest request and runs it once the
  /// matching scene installs.
  ///
  /// Returns `true` when 3D camera framing started, applied, or was queued for
  /// the pending scene install, or `false` when framing deferred to
  /// [onFrameOccluded] or had nothing to frame.
  bool frameEntities(List<String> entityIds, {bool fallbackToScene = false}) {
    if (!widget.active || _surfaceUnavailable) {
      _pendingFrameEntityIds = null;
      _pendingFrameFallbackToScene = false;
      return false;
    }
    if (entityIds.isEmpty) {
      _pendingFrameEntityIds = null;
      _pendingFrameFallbackToScene = false;
      if (fallbackToScene && _hasScene) {
        _flyTo(_center, _radius);
        return true;
      }
      if (fallbackToScene) {
        _pendingFrameEntityIds = const [];
        _pendingFrameFallbackToScene = true;
        return true;
      }
      return false;
    }
    if (!_hasScene ||
        _loading ||
        _sceneDirty ||
        _sceneToken == null ||
        _poseVersion == null) {
      _pendingFrameEntityIds = List<String>.of(entityIds);
      _pendingFrameFallbackToScene = fallbackToScene;
      return true;
    }
    _pendingFrameEntityIds = null;
    _pendingFrameFallbackToScene = false;
    return _executeFrameEntities(entityIds, fallbackToScene: fallbackToScene);
  }

  bool _executeFrameEntities(
    List<String> entityIds, {
    required bool fallbackToScene,
  }) {
    if (entityIds.isEmpty) {
      if (fallbackToScene) {
        _flyTo(_center, _radius);
        return true;
      }
      return false;
    }
    final frameReply = _sceneQuery({
      'kind': 'frame3d',
      'entityIds': entityIds,
      'aspect': _viewportAspect,
    });
    final frame = frameReply?['frame'] as Map<String, Object?>?;
    if (frame != null) {
      final occluded = frame['occluded'] == true;
      if (occluded && widget.onFrameOccluded != null) {
        final handled = widget.onFrameOccluded!(
          List<String>.unmodifiable(entityIds),
        );
        if (handled) {
          _interrupt();
          return false;
        }
      }
      final target = (frame['targetM'] as List?)
          ?.cast<num>()
          .map((v) => v.toDouble())
          .toList();
      final extent = (frame['extentM'] as num?)?.toDouble();
      final yaw = (frame['yawRad'] as num?)?.toDouble();
      final pitch = (frame['pitchRad'] as num?)?.toDouble();
      final distance = (frame['distanceM'] as num?)?.toDouble();
      if (target != null &&
          target.length == 3 &&
          extent != null &&
          yaw != null &&
          pitch != null &&
          distance != null &&
          target.every((v) => v.isFinite) &&
          extent.isFinite &&
          yaw.isFinite &&
          pitch.isFinite &&
          distance.isFinite) {
        _flyTo(target, extent, yaw: yaw, pitch: pitch, distance: distance);
        return true;
      }
    }
    final bounds =
        _sceneQuery({'kind': 'bounds3d', 'entityIds': entityIds})?['bounds']
            as Map<String, Object?>?;
    if (bounds == null) {
      if (fallbackToScene) {
        _flyTo(_center, _radius);
        return true;
      }
      return false;
    }
    final low = (bounds['lowM'] as List).cast<num>();
    final high = (bounds['highM'] as List).cast<num>();
    final half = [for (var i = 0; i < 3; i++) (high[i] - low[i]) / 2];
    _flyTo([
      for (var i = 0; i < 3; i++) (low[i] + high[i]) / 2,
    ], math.sqrt(half.fold<double>(0, (s, v) => s + v * v)));
    return true;
  }

  /// Frames the selection, or the whole scene when nothing selected is drawn.
  void frameSelection() {
    frameEntities(widget.selectedIds, fallbackToScene: true);
  }

  /// Animates the orbit camera to frame a target sphere (and optional yaw,
  /// pitch, and distance) over 250 ms, snapping immediately under reduced motion.
  void _flyTo(
    List<double> center,
    double extent, {
    double? yaw,
    double? pitch,
    double? distance,
  }) {
    final targetDistance = (distance != null && distance.isFinite)
        ? math.max(0.15, distance)
        : camera.framingDistance(
            extent,
            _size.width / math.max(1, _size.height),
          );
    final targetYaw = (yaw != null && yaw.isFinite) ? yaw : camera.yaw;
    final targetPitch = (pitch != null && pitch.isFinite)
        ? pitch.clamp(0.05, 1.45)
        : camera.pitch.clamp(0.05, 1.45);
    final reduceMotion = MediaQuery.maybeDisableAnimationsOf(context) ?? false;
    if (reduceMotion) {
      _stopFlight();
      camera.framePose(
        target: center,
        extent: extent,
        yaw: targetYaw,
        pitch: targetPitch,
        distance: targetDistance,
      );
      _sendCamera();
      setState(() {});
      return;
    }
    camera.walking = false;
    _flightFrom = List.of(camera.target);
    _flightFromDistance = camera.distance;
    _flightFromYaw = camera.yaw;
    _flightYawDelta = Camera3D.shortestAngleDelta(camera.yaw, targetYaw);
    _flightFromPitch = camera.pitch;
    _flightTo = List.of(center);
    camera.radius = math.max(camera.radius, extent);
    _flightToDistance = targetDistance;
    _flightToPitch = targetPitch;
    _flightStart = null;
    if (!_flight.isActive) _flight.start();
    setState(() {});
  }

  void _fly(Duration elapsed) {
    _flightStart ??= elapsed;
    final t = math.min(1.0, (elapsed - _flightStart!).inMicroseconds / 250000);
    final k = 1 - math.pow(1 - t, 3).toDouble();
    camera.target = [
      for (var i = 0; i < 3; i++)
        _flightFrom[i] + (_flightTo[i] - _flightFrom[i]) * k,
    ];
    camera.distance =
        _flightFromDistance + (_flightToDistance - _flightFromDistance) * k;
    camera.yaw = _flightFromYaw + _flightYawDelta * k;
    camera.pitch = _flightFromPitch + (_flightToPitch - _flightFromPitch) * k;
    if (t < 1) _qualityController.notifyInteraction();
    _sendCamera();
    if (t >= 1) _flight.stop();
  }

  void _stopFlight() {
    if (_flight.isActive) _flight.stop();
  }

  /// Any direct navigation takes over from an animated or queued framing.
  void _interrupt() {
    _stopFlight();
    _pendingFrameEntityIds = null;
    _pendingFrameFallbackToScene = false;
  }

  Future<Map<String, Object?>> stats() async => (await _presenter
      .invokeMapMethod<String, Object?>('stats', {'session': session}))!;
  Future<void> diagnosticCapture() async {
    await _presenter.invokeMethod<void>('diagnosticCapture', {
      'session': session,
    });
    _sendCamera();
  }

  /// Probe/automation seam using exactly the normal coalesced camera path.
  void cameraChanged() => _sendCamera();

  /// An explicit one-time native orientation diagnostic, outside normal frames.
  /// Diagnostic: counts red pixels in the top half and blue pixels in the
  /// bottom half of the texture as FLUTTER composites it, so the check covers
  /// the presenter's hand-off and Flutter's sampling, not only what the
  /// renderer drew. Same classification as the native readback.
  Future<Map<String, int>> compositedOrientation() async {
    final boundary =
        _textureBoundary.currentContext?.findRenderObject()
            as RenderRepaintBoundary?;
    if (boundary == null) return {'topRedPixels': 0, 'bottomBluePixels': 0};
    final image = await boundary.toImage();
    try {
      final bytes = (await image.toByteData())!;
      var top = 0, bottom = 0;
      for (var i = 0; i < bytes.lengthInBytes; i += 4) {
        final r = bytes.getUint8(i), g = bytes.getUint8(i + 1);
        final b = bytes.getUint8(i + 2);
        final row = i ~/ 4 ~/ image.width;
        if (row < image.height ~/ 2 && r > 80 && r > 2 * b && r > 2 * g) top++;
        if (row >= image.height ~/ 2 && b > 80 && b > 2 * r && b > 2 * g) {
          bottom++;
        }
      }
      return {'topRedPixels': top, 'bottomBluePixels': bottom};
    } finally {
      image.dispose();
    }
  }

  Future<Map<String, Object?>> probeOrientation() async {
    await _presenter.invokeMethod<void>('orientationProbe', {
      'session': session,
    });
    Map<String, Object?> result = {};
    for (var i = 0; i < 200; i++) {
      await Future<void>.delayed(const Duration(milliseconds: 20));
      result = (await _presenter.invokeMapMethod<String, Object?>(
        'orientationStats',
        {'session': session},
      ))!;
      if ((result['topRedPixels'] as int) > 1000 &&
          (result['bottomBluePixels'] as int) > 1000)
        break;
    }
    return result;
  }

  @override
  Widget build(BuildContext context) {
    // Stretched: a toolbar narrower than the pane left a gap at its sides
    // through which whatever lay behind the 3D view showed.
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (!_cleanView)
          Material(
            color: Theme.of(context).colorScheme.surfaceContainerLow,
            child: SingleChildScrollView(
              scrollDirection: Axis.horizontal,
              child: Row(
                children: [
                  const Padding(
                    padding: EdgeInsets.symmetric(horizontal: 12),
                    child: Text('3D view'),
                  ),
                  ChoiceChip(
                    key: const ValueKey('3d-orbit'),
                    label: const Text('Orbit'),
                    selected: !camera.walking,
                    onSelected: (_) {
                      _interrupt();
                      setState(
                        () => camera.fit(
                          _center,
                          _radius,
                          aspect: _viewportAspect,
                        ),
                      );
                      _sendCamera();
                      _focus.requestFocus();
                    },
                  ),
                  const SizedBox(width: 8),
                  ChoiceChip(
                    key: const ValueKey('3d-walk'),
                    label: const Text('Walk through'),
                    selected: camera.walking,
                    onSelected: (_) {
                      _interrupt();
                      setState(
                        () => camera.enterWalk(widget.floorElevationMm / 1000),
                      );
                      _sendCamera();
                      _focus.requestFocus();
                    },
                  ),
                  IconButton(
                    key: const ValueKey('3d-fit'),
                    tooltip: 'Fit 3D scene',
                    onPressed: () {
                      _interrupt();
                      setState(
                        () => camera.fit(
                          _center,
                          _radius,
                          aspect: _viewportAspect,
                        ),
                      );
                      _sendCamera();
                      _focus.requestFocus();
                    },
                    icon: const Icon(Icons.fit_screen),
                  ),
                  const SizedBox(width: 4),
                  ActionChip(
                    key: const ValueKey('3d-clean-view'),
                    avatar: const Icon(Icons.visibility_off_outlined, size: 16),
                    label: const Text('Clean view'),
                    tooltip:
                        'Hide 3D overlays for clean viewing (Esc to restore)',
                    visualDensity: VisualDensity.compact,
                    onPressed: () {
                      setState(() => _cleanView = true);
                      _focus.requestFocus();
                    },
                  ),
                  const SizedBox(width: 4),
                  _buildQualityQuickSwitch(context),
                  IconButton(
                    tooltip: '3D renderer statistics',
                    onPressed: () async {
                      final data = await stats();
                      if (!context.mounted) return;
                      final surfaceSize = _computeRenderSize();
                      final lines = [
                        ...data.entries.map((e) => '${e.key}: ${e.value}'),
                        'qualityRequested: ${_qualityController.requestedMode.name}',
                        'qualityEffective: ${_qualityController.effectiveMode.name}',
                        'adaptiveRendering: ${_qualityController.adaptiveRendering}',
                        'interactionState: ${_qualityController.interactionState.name}',
                        'boundedRenderSize: ${surfaceSize.width}x${surfaceSize.height}',
                      ];
                      showDialog<void>(
                        context: context,
                        builder: (_) => AlertDialog(
                          title: const Text('3D renderer'),
                          content: SelectableText(lines.join('\n')),
                          actions: [
                            TextButton(
                              onPressed: () => Navigator.pop(context),
                              child: const Text('Close'),
                            ),
                          ],
                        ),
                      );
                    },
                    icon: const Icon(Icons.speed),
                  ),
                ],
              ),
            ),
          ),
        Expanded(
          child: LayoutBuilder(
            builder: (context, constraints) {
              if (_size != constraints.biggest &&
                  !constraints.biggest.isEmpty) {
                _size = constraints.biggest;
                _sendCamera();
              }
              return Stack(
                fit: StackFit.expand,
                children: [
                  Focus(
                    focusNode: _focus,
                    onFocusChange: (focused) {
                      if (!focused) {
                        _held.clear();
                        _ticker.stop();
                      }
                    },
                    onKeyEvent: (_, event) {
                      final key = event.logicalKey;
                      if (event is KeyUpEvent) {
                        _held.remove(key);
                        if (_held.isEmpty) _ticker.stop();
                        return KeyEventResult.handled;
                      }
                      if (event is! KeyDownEvent && event is! KeyRepeatEvent)
                        return KeyEventResult.ignored;
                      // Let the shell handle Save instead of walking backwards.
                      final keyboard = HardwareKeyboard.instance;
                      if (key == LogicalKeyboardKey.keyS &&
                          (keyboard.isControlPressed ||
                              keyboard.isMetaPressed)) {
                        return KeyEventResult.ignored;
                      }
                      final history = EditorWorkflows.heldHistoryShortcut(key);
                      if (history != null) {
                        (history == HistoryShortcut.redo
                                ? widget.onRedo
                                : widget.onUndo)
                            ?.call();
                        return KeyEventResult.handled;
                      }
                      if (key == LogicalKeyboardKey.escape) {
                        if (widget.placement != null) {
                          widget.onCancelPlacement?.call();
                          return KeyEventResult.handled;
                        }
                        if (_cleanView) {
                          setState(() => _cleanView = false);
                          return KeyEventResult.handled;
                        }
                      }
                      if (key == LogicalKeyboardKey.keyR &&
                          widget.placement != null &&
                          !keyboard.isControlPressed &&
                          !keyboard.isMetaPressed &&
                          !keyboard.isAltPressed) {
                        if (!widget.placement!.isWallOnly) {
                          widget.onRotatePlacement?.call(
                            keyboard.isShiftPressed ? -90 : 90,
                          );
                        }
                        return KeyEventResult.handled;
                      }
                      if (key == LogicalKeyboardKey.keyF) {
                        if (event is KeyDownEvent) frameSelection();
                        return KeyEventResult.handled;
                      }
                      if (key == LogicalKeyboardKey.home) {
                        _interrupt();
                        camera.fit(_center, _radius, aspect: _viewportAspect);
                        _sendCamera();
                        return KeyEventResult.handled;
                      }
                      const keys = [
                        LogicalKeyboardKey.keyW,
                        LogicalKeyboardKey.keyA,
                        LogicalKeyboardKey.keyS,
                        LogicalKeyboardKey.keyD,
                        LogicalKeyboardKey.keyQ,
                        LogicalKeyboardKey.keyE,
                        LogicalKeyboardKey.arrowUp,
                        LogicalKeyboardKey.arrowDown,
                        LogicalKeyboardKey.arrowLeft,
                        LogicalKeyboardKey.arrowRight,
                      ];
                      if (keys.contains(key)) {
                        _interrupt();
                        _held.add(key);
                        if (!_ticker.isActive) {
                          _lastTick = null;
                          _ticker.start();
                        }
                        return KeyEventResult.handled;
                      }
                      return KeyEventResult.ignored;
                    },
                    child: MouseRegion(
                      cursor: widget.placement == null
                          ? MouseCursor.defer
                          : (_placementPreview?.valid == false
                                ? SystemMouseCursors.forbidden
                                : SystemMouseCursors.precise),
                      onHover: (e) {
                        if (widget.placement == null) return;
                        if (_mouseDragging || _down.isNotEmpty) return;
                        _scheduleHoverProbe(e.localPosition);
                      },
                      onExit: (_) => _clearPlacementHover(),
                      child: Listener(
                        onPointerDown: (e) {
                          _focus.requestFocus();
                          _interrupt();
                          _down.add(e.pointer);
                          _pressAt = e.localPosition;
                          // A second finger makes this a gesture, never a click.
                          _pressMoved = _down.length > 1;
                          _pivot = null;
                          final primary =
                              e.kind != PointerDeviceKind.mouse ||
                              e.buttons == kPrimaryMouseButton;
                          _pressPrimary = primary;
                          if (e.kind == PointerDeviceKind.mouse) {
                            _mouseDragging = true;
                            _pan =
                                e.buttons == kMiddleMouseButton ||
                                e.buttons == kSecondaryMouseButton ||
                                HardwareKeyboard.instance.isShiftPressed;
                          }
                          if (primary && !_pan && !camera.walking) {
                            _pivot =
                                ((pickAt(e.localPosition)?['hit']
                                            as Map?)?['pointM']
                                        as List?)
                                    ?.cast<num>()
                                    .map((v) => v.toDouble())
                                    .toList();
                          }
                        },
                        onPointerMove: (e) {
                          final press = _pressAt;
                          if (press != null &&
                              (e.localPosition - press).distance >
                                  (e.kind == PointerDeviceKind.mouse
                                      ? 4
                                      : 10)) {
                            _pressMoved = true;
                            _hoverAt = null;
                            _lastHoverAt = null;
                            _pendingHoverAt = null;
                            _clearNativePlacementGhost(refreshScene: true);
                            if (_placementPreview != null) {
                              setState(() => _placementPreview = null);
                            }
                          }
                          if (!_mouseDragging ||
                              e.kind != PointerDeviceKind.mouse)
                            return;
                          if (_pressMoved && e.delta != Offset.zero) {
                            _qualityController.notifyInteraction();
                          }
                          if (_pan)
                            camera.pan(e.delta.dx, e.delta.dy);
                          else if (_pivot case final pivot?)
                            camera.orbitAround(pivot, e.delta.dx, e.delta.dy);
                          else
                            camera.orbit(e.delta.dx, e.delta.dy);
                          _sendCamera();
                        },
                        onPointerUp: (e) {
                          _down.remove(e.pointer);
                          // Shift-drag pans, but a Shift-click still selects.
                          final click =
                              _pressAt != null && !_pressMoved && _pressPrimary;
                          final wasDrag = _pressAt != null && _pressMoved;
                          _mouseDragging = false;
                          _pressAt = null;
                          _pivot = null;
                          if (click) {
                            _click(e.localPosition, e.timeStamp);
                          } else if (wasDrag &&
                              widget.placement != null &&
                              _down.isEmpty &&
                              e.kind == PointerDeviceKind.mouse &&
                              e.localPosition.dx >= 0 &&
                              e.localPosition.dy >= 0 &&
                              e.localPosition.dx <= _size.width &&
                              e.localPosition.dy <= _size.height) {
                            _scheduleHoverProbe(e.localPosition);
                          }
                        },
                        onPointerCancel: (e) {
                          _down.remove(e.pointer);
                          _mouseDragging = false;
                          _pressAt = null;
                          _pivot = null;
                        },
                        onPointerSignal: (e) {
                          if (e is PointerScrollEvent) {
                            GestureBinding.instance.pointerSignalResolver
                                .register(e, (_) {
                                  _interrupt();
                                  _zoomAt(
                                    e.localPosition,
                                    math.exp(e.scrollDelta.dy * 0.002),
                                  );
                                });
                          } else if (e is PointerScaleEvent) {
                            // Web pinch (ctrl+wheel); scale > 1 zooms in.
                            GestureBinding.instance.pointerSignalResolver
                                .register(e, (_) {
                                  _interrupt();
                                  _zoomAt(e.localPosition, 1 / e.scale);
                                });
                          }
                        },
                        onPointerPanZoomStart: (_) {
                          _interrupt();
                          _lastScale = 1;
                        },
                        onPointerPanZoomUpdate: (e) {
                          camera.pan(e.panDelta.dx, e.panDelta.dy);
                          _zoomAt(e.localPosition, _lastScale / e.scale);
                          _lastScale = e.scale;
                        },
                        child: GestureDetector(
                          onScaleStart: (_) => _lastScale = 1,
                          onScaleUpdate: (e) {
                            if (_mouseDragging) return;
                            if (e.focalPointDelta != Offset.zero ||
                                (e.scale - _lastScale).abs() > 1e-4) {
                              _qualityController.notifyInteraction();
                            }
                            if (e.pointerCount >= 2) {
                              camera.pan(
                                e.focalPointDelta.dx,
                                e.focalPointDelta.dy,
                              );
                              camera.zoom(_lastScale / e.scale);
                            } else if (_pivot case final pivot?) {
                              camera.orbitAround(
                                pivot,
                                e.focalPointDelta.dx,
                                e.focalPointDelta.dy,
                              );
                            } else {
                              camera.orbit(
                                e.focalPointDelta.dx,
                                e.focalPointDelta.dy,
                              );
                            }
                            _lastScale = e.scale;
                            _sendCamera();
                          },
                          child: Stack(
                            fit: StackFit.expand,
                            children: [
                              ColoredBox(
                                color: PlannerColors.stage3d,
                                child: textureId == null
                                    ? const SizedBox()
                                    : RepaintBoundary(
                                        key: _textureBoundary,
                                        child: _presenter.surface(textureId!),
                                      ),
                              ),
                              if (widget.placement != null &&
                                  _placementPreview != null &&
                                  _hoverAt != null)
                                IgnorePointer(
                                  child: ValueListenableBuilder<int>(
                                    valueListenable: _cameraTick,
                                    builder: (_, _, _) => CustomPaint(
                                      key: const ValueKey(
                                        '3d-placement-overlay',
                                      ),
                                      painter: _ThreeDPlacementOverlayPainter(
                                        camera: Camera3D.copy(camera),
                                        preview: _placementPreview!,
                                        hoverAt: _hoverAt!,
                                        units: widget.units,
                                        hasMeshGhost:
                                            _hasNativePlacementGhost &&
                                            widget.placement!.dimensionsMm !=
                                                null,
                                      ),
                                    ),
                                  ),
                                ),
                              if (_loading && !_loadingPoseOnly && !_cleanView)
                                const Positioned(
                                  top: 8,
                                  right: 8,
                                  child: Card(
                                    child: Padding(
                                      padding: EdgeInsets.all(8),
                                      child: Text('Updating 3D scene…'),
                                    ),
                                  ),
                                ),
                              if (!_cleanView)
                                Positioned(
                                  left: 8,
                                  bottom: 8,
                                  right: 8,
                                  child: IgnorePointer(
                                    child: Text(
                                      widget.placement != null
                                          ? (widget.placement!.isWallOnly
                                                ? 'Click a wall to place · drag to orbit · Esc to cancel'
                                                : 'Click floor, surface, or wall to place · drag to orbit · R to rotate · Esc to cancel')
                                          : camera.walking
                                          ? 'Drag to look · WASD to move · Q/E height · Shift faster'
                                          : 'Click to select · drag to orbit · right/Shift-drag to pan · scroll to zoom · F to frame',
                                      style: const TextStyle(
                                        fontSize: 12,
                                        color: PlannerColors.inkSecondary,
                                      ),
                                    ),
                                  ),
                                ),
                              if (_diagnostics.isNotEmpty && !_cleanView)
                                Positioned(
                                  left: 8,
                                  top: 8,
                                  child: Tooltip(
                                    message: _diagnostics.join('\n'),
                                    child: Text(
                                      '${_diagnostics.length} model warning(s)',
                                      style: const TextStyle(
                                        color: PlannerColors.inkSecondary,
                                      ),
                                    ),
                                  ),
                                ),
                            ],
                          ),
                        ),
                      ),
                    ),
                  ),
                  if (widget.placement case final spec?)
                    Positioned(
                      top: 10,
                      left: 12,
                      right: 12,
                      child: Align(
                        alignment: Alignment.topCenter,
                        child: _buildPlacementBanner(context, spec),
                      ),
                    ),
                  if (!_cleanView && widget.floatingOverlay != null)
                    Positioned(
                      left: 12,
                      bottom: 32,
                      child: widget.floatingOverlay!,
                    ),
                  if (_cleanView)
                    Positioned(
                      top: 10,
                      right: 10,
                      child: Tooltip(
                        message: 'Show 3D controls (Esc)',
                        child: Material(
                          color: PlannerColors.surface.withValues(alpha: 0.82),
                          shape: const StadiumBorder(
                            side: BorderSide(color: PlannerColors.hairline),
                          ),
                          child: InkWell(
                            key: const ValueKey('3d-clean-view-restore'),
                            customBorder: const StadiumBorder(),
                            onTap: () {
                              setState(() => _cleanView = false);
                              _focus.requestFocus();
                            },
                            child: const Padding(
                              padding: EdgeInsets.symmetric(
                                horizontal: 10,
                                vertical: 6,
                              ),
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  Icon(
                                    Icons.visibility_outlined,
                                    size: 16,
                                    color: PlannerColors.inkSecondary,
                                  ),
                                  SizedBox(width: 6),
                                  Text(
                                    'Show HUD',
                                    style: TextStyle(
                                      fontSize: 12,
                                      fontWeight: FontWeight.w500,
                                      color: PlannerColors.ink,
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  // A sibling of the navigation handlers: selecting diagnostic
                  // text must not focus the camera or orbit/pan the scene.
                  if (_shownError case final error?)
                    Center(
                      child: SingleChildScrollView(
                        child: Card(
                          child: Padding(
                            padding: const EdgeInsets.all(16),
                            child: Column(
                              mainAxisSize: MainAxisSize.min,
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Text(
                                  session == null
                                      ? '3D could not start'
                                      : '3D could not update',
                                  style: Theme.of(context)
                                      .textTheme
                                      .titleMedium,
                                ),
                                const SizedBox(height: 8),
                                Text(
                                  session == null
                                      ? 'The 3D view is unavailable with your current graphics setup. '
                                            'You can continue editing and saving your plan in 2D.'
                                      : 'The 3D view could not display the latest changes. '
                                            'You can continue editing and saving your plan in 2D.',
                                ),
                                ExpansionTile(
                                  key: ValueKey(error),
                                  title: const Text('3D diagnostics'),
                                  children: [SelectableText(error)],
                                ),
                                const SizedBox(height: 8),
                                TextButton.icon(
                                  onPressed: () async {
                                    try {
                                      await Clipboard.setData(
                                        ClipboardData(text: error),
                                      );
                                    } catch (_) {
                                      if (!context.mounted) return;
                                      ScaffoldMessenger.of(context)
                                          .showSnackBar(
                                            const SnackBar(
                                              content: Text(
                                                'Could not copy the 3D error. Select the text and copy it manually.',
                                              ),
                                            ),
                                          );
                                    }
                                  },
                                  icon: const Icon(Icons.copy_outlined),
                                  label: const Text('Copy 3D error'),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                ],
              );
            },
          ),
        ),
      ],
    );
  }

  Widget _buildQualityQuickSwitch(BuildContext context) {
    final requested = _qualityController.requestedMode;
    final effective = _qualityController.effectiveMode;
    final tooltip = effective == requested
        ? '3D graphics quality: ${requested.label}'
        : '3D graphics quality: ${requested.label} (currently ${effective.label})';
    final colorScheme = Theme.of(context).colorScheme;
    return PopupMenuButton<RenderQualityMode>(
      key: const ValueKey('3d-quality-selector'),
      tooltip: tooltip,
      initialValue: requested,
      onSelected: (mode) {
        _qualityController.setRequestedMode(mode);
        widget.onRenderQualityModeChanged?.call(mode);
        _focus.requestFocus();
      },
      itemBuilder: (_) => [
        for (final mode in RenderQualityMode.values)
          PopupMenuItem<RenderQualityMode>(
            key: ValueKey('3d-quality-${mode.name}'),
            value: mode,
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                SizedBox(
                  width: 20,
                  child: mode == requested
                      ? Icon(Icons.check, size: 16, color: colorScheme.primary)
                      : null,
                ),
                const SizedBox(width: 6),
                Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      mode.label,
                      style: const TextStyle(fontWeight: FontWeight.w500),
                    ),
                    Text(
                      '${mode.budget.maxDpr.toStringAsFixed(1)}x DPR · '
                      '≤${(mode.budget.maxRenderPixels / 1000000).toStringAsFixed(1)}M px',
                      style: TextStyle(
                        fontSize: 11,
                        color: colorScheme.onSurfaceVariant,
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
      ],
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
        decoration: ShapeDecoration(
          color: colorScheme.surface,
          shape: StadiumBorder(
            side: BorderSide(color: colorScheme.outlineVariant),
          ),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(Icons.tune, size: 15, color: colorScheme.onSurfaceVariant),
            const SizedBox(width: 5),
            Text(
              requested.label,
              style: Theme.of(context).textTheme.labelMedium
                  ?.copyWith(fontWeight: FontWeight.w500),
            ),
            const SizedBox(width: 2),
            Icon(
              Icons.arrow_drop_down,
              size: 16,
              color: colorScheme.onSurfaceVariant,
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildPlacementBanner(BuildContext context, ThreeDPlacementSpec spec) {
    final hint = spec.isWallOnly
        ? 'Click a wall to place'
        : spec.isCeiling
        ? 'Click floor or ceiling'
        : 'Click floor, surface, or wall';
    return Material(
      key: const ValueKey('3d-placement-banner'),
      color: PlannerColors.surface.withValues(alpha: 0.94),
      elevation: 2,
      shadowColor: const Color(0x26000000),
      shape: const StadiumBorder(
        side: BorderSide(color: PlannerColors.hairline),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
        child: SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              const Icon(
                Icons.push_pin_outlined,
                size: 16,
                color: PlannerColors.primary,
              ),
              const SizedBox(width: 8),
              Text(
                'Place ${spec.name}',
                style: const TextStyle(
                  fontSize: 12.5,
                  fontWeight: FontWeight.w600,
                  color: PlannerColors.ink,
                ),
              ),
              const SizedBox(width: 8),
              Text(
                hint,
                style: const TextStyle(
                  fontSize: 12,
                  color: PlannerColors.inkSecondary,
                ),
              ),
              if (spec.canToggleWallMount &&
                  widget.onToggleWallMount != null) ...[
                const SizedBox(width: 10),
                FilterChip(
                  key: const ValueKey('3d-wall-mount-toggle'),
                  label: const Text('Wall mount'),
                  selected: spec.wallMount,
                  visualDensity: VisualDensity.compact,
                  materialTapTargetSize: MaterialTapTargetSize.shrinkWrap,
                  onSelected: (_) {
                    widget.onToggleWallMount!.call();
                    _focus.requestFocus();
                  },
                ),
              ],
              if (!spec.isWallOnly && widget.onRotatePlacement != null) ...[
                const SizedBox(width: 4),
                IconButton(
                  key: const ValueKey('3d-rotate-placement'),
                  tooltip: 'Rotate 90° (R)',
                  visualDensity: VisualDensity.compact,
                  constraints: const BoxConstraints.tightFor(
                    width: 28,
                    height: 28,
                  ),
                  padding: EdgeInsets.zero,
                  onPressed: () {
                    widget.onRotatePlacement!(90);
                    _focus.requestFocus();
                  },
                  icon: const Icon(Icons.rotate_right, size: 17),
                ),
              ],
              if (widget.onCancelPlacement != null) ...[
                const SizedBox(width: 4),
                TextButton(
                  key: const ValueKey('3d-cancel-placement'),
                  style: TextButton.styleFrom(
                    visualDensity: VisualDensity.compact,
                    padding: const EdgeInsets.symmetric(
                      horizontal: 8,
                      vertical: 4,
                    ),
                    minimumSize: Size.zero,
                    tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                  ),
                  onPressed: widget.onCancelPlacement,
                  child: const Text('Cancel'),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}

class _ThreeDPlacementPreview {
  const _ThreeDPlacementPreview({
    required this.valid,
    this.surface,
    this.elevationMm = 0,
    this.pointM,
    this.cornersM,
    this.frontM,
    this.anchorM,
    this.reason,
  });

  final bool valid;
  final String? surface;
  final double elevationMm;
  final List<double>? pointM;
  final List<List<double>>? cornersM;
  final List<double>? frontM;
  final List<double>? anchorM;
  final String? reason;

  static List<double>? _vec3(Object? raw) {
    if (raw is! List || raw.length != 3) return null;
    final out = <double>[];
    for (final v in raw) {
      if (v is! num || !v.isFinite) return null;
      out.add(v.toDouble());
    }
    return out;
  }

  factory _ThreeDPlacementPreview.fromResponse(Map<String, Object?> response) {
    final target = response['target'] as Map<String, Object?>?;
    if (target == null) {
      return _ThreeDPlacementPreview(
        valid: false,
        reason: response['reason'] as String?,
      );
    }
    List<List<double>>? corners;
    final rawCorners = target['previewCornersM'];
    if (rawCorners is List && rawCorners.length == 4) {
      final parsed = <List<double>>[];
      for (final c in rawCorners) {
        final v = _vec3(c);
        if (v == null) {
          parsed.clear();
          break;
        }
        parsed.add(v);
      }
      if (parsed.length == 4) corners = parsed;
    }
    return _ThreeDPlacementPreview(
      valid: true,
      surface: target['surface'] as String?,
      elevationMm: (target['elevationMm'] as num?)?.toDouble() ?? 0,
      pointM: _vec3(target['pointM']),
      cornersM: corners,
      frontM: _vec3(target['previewFrontM']),
      anchorM: _vec3(target['previewAnchorM']),
    );
  }

  static bool _sameVec(List<double>? a, List<double>? b) {
    if (identical(a, b)) return true;
    if (a == null || b == null || a.length != b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if ((a[i] - b[i]).abs() > 1e-4) return false;
    }
    return true;
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    if (other is! _ThreeDPlacementPreview) return false;
    final sameCorners =
        identical(cornersM, other.cornersM) ||
        (cornersM != null &&
            other.cornersM != null &&
            cornersM!.length == other.cornersM!.length &&
            [
              for (var i = 0; i < cornersM!.length; i++)
                _sameVec(cornersM![i], other.cornersM![i]),
            ].every((v) => v));
    return valid == other.valid &&
        surface == other.surface &&
        (elevationMm - other.elevationMm).abs() < 0.5 &&
        reason == other.reason &&
        _sameVec(pointM, other.pointM) &&
        _sameVec(frontM, other.frontM) &&
        _sameVec(anchorM, other.anchorM) &&
        sameCorners;
  }

  @override
  int get hashCode => Object.hash(valid, surface, elevationMm.round(), reason);
}

class _ThreeDPlacementOverlayPainter extends CustomPainter {
  const _ThreeDPlacementOverlayPainter({
    required this.camera,
    required this.preview,
    required this.hoverAt,
    required this.units,
    this.hasMeshGhost = false,
  });

  final Camera3D camera;
  final _ThreeDPlacementPreview preview;
  final Offset hoverAt;
  final UnitSystem units;
  final bool hasMeshGhost;

  String _badgeLabel() {
    if (!preview.valid) {
      final r = preview.reason;
      if (r != null && r.toLowerCase().contains('wall')) {
        return 'Aim at a wall';
      }
      return 'Aim at floor or wall';
    }
    return switch (preview.surface) {
      'floor' => 'Floor',
      'ground' => 'Ground',
      'againstWall' => 'Against wall',
      'wall' => 'On wall · ${units.length(preview.elevationMm)}',
      'assetTop' => 'On surface · ${units.length(preview.elevationMm)}',
      'assetSide' => 'Beside item',
      'ceiling' => 'Ceiling',
      _ => 'Surface',
    };
  }

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final aspect = size.width / math.max(1.0, size.height);
    final vp = camera.matrix(aspect);
    Offset? proj(List<double>? p) => p == null
        ? null
        : Camera3D.projectWithMatrix(vp, p, size.width, size.height);

    final color = preview.valid ? PlannerColors.primary : PlannerColors.amber;

    if (preview.valid) {
      // Ceiling / elevated plumb line down to the floor anchor, clipped
      // against the camera near plane and viewport before dashing.
      final anchor = proj(preview.anchorM);
      final pin = proj(preview.pointM);
      if (preview.anchorM case final anchorM?) {
        if (preview.pointM case final pointM?) {
          final guide = Camera3D.projectSegmentWithMatrix(
            vp,
            anchorM,
            pointM,
            size.width,
            size.height,
          );
          if (guide != null) {
            final linePaint = Paint()
              ..color = color.withValues(alpha: 0.72)
              ..strokeWidth = 1.5
              ..style = PaintingStyle.stroke;
            _drawDashedLine(canvas, guide.$1, guide.$2, size, linePaint);
          }
          if (anchor != null &&
              anchor.dx >= -16 &&
              anchor.dy >= -16 &&
              anchor.dx <= size.width + 16 &&
              anchor.dy <= size.height + 16) {
            canvas.drawCircle(
              anchor,
              4.0,
              Paint()
                ..color = color.withValues(alpha: 0.85)
                ..style = PaintingStyle.stroke
                ..strokeWidth = 1.5,
            );
          }
        }
      }

      // Perspective-projected footprint or wall rectangle.
      if (preview.cornersM case final cornersM?) {
        final pts = [for (final c in cornersM) proj(c)];
        if (pts.every((p) => p != null)) {
          final quad = pts.cast<Offset>();
          final path = Path()
            ..moveTo(quad[0].dx, quad[0].dy)
            ..lineTo(quad[1].dx, quad[1].dy)
            ..lineTo(quad[2].dx, quad[2].dy)
            ..lineTo(quad[3].dx, quad[3].dy)
            ..close();
          canvas.drawPath(
            path,
            Paint()
              ..color = color.withValues(alpha: hasMeshGhost ? 0.06 : 0.22)
              ..style = PaintingStyle.fill,
          );
          canvas.drawPath(
            path,
            Paint()
              ..color = color.withValues(alpha: hasMeshGhost ? 0.72 : 1.0)
              ..style = PaintingStyle.stroke
              ..strokeWidth = hasMeshGhost ? 1.5 : 2.0
              ..strokeJoin = StrokeJoin.round,
          );
          final frontTip = proj(preview.frontM);
          if (frontTip != null) {
            final isWall = preview.surface == 'wall';
            final origin = isWall
                ? Offset(
                    (quad[0].dx + quad[1].dx + quad[2].dx + quad[3].dx) / 4,
                    (quad[0].dy + quad[1].dy + quad[2].dy + quad[3].dy) / 4,
                  )
                : Offset(
                    (quad[2].dx + quad[3].dx) / 2,
                    (quad[2].dy + quad[3].dy) / 2,
                  );
            if (!isWall) {
              canvas.drawLine(
                quad[2],
                quad[3],
                Paint()
                  ..color = color
                  ..strokeWidth = hasMeshGhost ? 2.4 : 3.2
                  ..strokeCap = StrokeCap.round,
              );
            }
            _drawArrow(canvas, origin, frontTip, color);
          }
        }
      }

      // Surface pin dot + halo (shown when no 3D mesh ghost is drawn).
      if (!hasMeshGhost) {
        final pinAt = pin ?? hoverAt;
        canvas.drawCircle(
          pinAt,
          8.0,
          Paint()
            ..color = color.withValues(alpha: 0.22)
            ..style = PaintingStyle.fill,
        );
        canvas.drawCircle(
          pinAt,
          8.0,
          Paint()
            ..color = color
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.6,
        );
        canvas.drawCircle(
          pinAt,
          3.0,
          Paint()
            ..color = color
            ..style = PaintingStyle.fill,
        );
      }
    } else {
      // Muted invalid reticle.
      final p = Paint()
        ..color = color
        ..strokeWidth = 1.6
        ..style = PaintingStyle.stroke;
      canvas.drawCircle(hoverAt, 7, p);
      canvas.drawLine(
        hoverAt + const Offset(-4, -4),
        hoverAt + const Offset(4, 4),
        p,
      );
      canvas.drawLine(
        hoverAt + const Offset(4, -4),
        hoverAt + const Offset(-4, 4),
        p,
      );
    }

    // Surface pill label beside cursor, clamped inside viewport.
    final tp = TextPainter(
      text: TextSpan(
        text: _badgeLabel(),
        style: TextStyle(
          fontSize: 11.5,
          fontWeight: FontWeight.w600,
          color: preview.valid ? PlannerColors.ink : color,
        ),
      ),
      textDirection: TextDirection.ltr,
      maxLines: 1,
    )..layout();
    const padX = 8.0, padY = 4.0;
    final boxW = tp.width + padX * 2;
    final boxH = tp.height + padY * 2;
    final left = (hoverAt.dx + 14)
        .clamp(8.0, math.max(8.0, size.width - boxW - 8.0))
        .toDouble();
    final top = (hoverAt.dy - boxH - 12)
        .clamp(8.0, math.max(8.0, size.height - boxH - 8.0))
        .toDouble();
    final rect = RRect.fromRectAndRadius(
      Rect.fromLTWH(left, top, boxW, boxH),
      const Radius.circular(999),
    );
    canvas.drawRRect(
      rect,
      Paint()
        ..color = PlannerColors.surface.withValues(alpha: 0.92)
        ..style = PaintingStyle.fill,
    );
    canvas.drawRRect(
      rect,
      Paint()
        ..color = color.withValues(alpha: 0.65)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.2,
    );
    tp.paint(canvas, Offset(left + padX, top + padY));
  }

  void _drawDashedLine(
    Canvas canvas,
    Offset a,
    Offset b,
    Size viewport,
    Paint paint,
  ) {
    // Defense-in-depth 2D Liang-Barsky clip against the viewport before
    // generating dash segments, bounding iteration count by viewport diagonal.
    var t0 = 0.0, t1 = 1.0;
    final dx = b.dx - a.dx, dy = b.dy - a.dy;
    bool clip2d(double p, double q) {
      if (p == 0) return q >= 0;
      final r = q / p;
      if (p < 0) {
        if (r > t1) return false;
        if (r > t0) t0 = r;
      } else {
        if (r < t0) return false;
        if (r < t1) t1 = r;
      }
      return true;
    }

    const pad = 16.0;
    if (!clip2d(-dx, a.dx + pad) ||
        !clip2d(dx, viewport.width + pad - a.dx) ||
        !clip2d(-dy, a.dy + pad) ||
        !clip2d(dy, viewport.height + pad - a.dy)) {
      return;
    }
    final start = Offset(a.dx + dx * t0, a.dy + dy * t0);
    final endPt = Offset(a.dx + dx * t1, a.dy + dy * t1);
    final delta = endPt - start;
    final dist = delta.distance;
    if (!dist.isFinite || dist < 1) return;
    final dir = delta / dist;
    const dash = 5.0, gap = 4.0;
    var t = 0.0;
    while (t < dist) {
      final segEnd = math.min(t + dash, dist);
      canvas.drawLine(start + dir * t, start + dir * segEnd, paint);
      t += dash + gap;
    }
  }

  void _drawArrow(Canvas canvas, Offset from, Offset to, Color color) {
    final delta = to - from;
    final dist = delta.distance;
    if (dist < 4) return;
    final dir = delta / dist;
    final perp = Offset(-dir.dy, dir.dx);
    final paint = Paint()
      ..color = color
      ..strokeWidth = 2.0
      ..strokeCap = StrokeCap.round;
    canvas.drawLine(from, to, paint);
    final head = math.min(7.0, dist * 0.45);
    canvas.drawLine(to, to - dir * head + perp * (head * 0.6), paint);
    canvas.drawLine(to, to - dir * head - perp * (head * 0.6), paint);
  }

  static bool _sameCameraPose(Camera3D a, Camera3D b) =>
      a.yaw == b.yaw &&
      a.pitch == b.pitch &&
      a.distance == b.distance &&
      a.radius == b.radius &&
      a.walking == b.walking &&
      a.target[0] == b.target[0] &&
      a.target[1] == b.target[1] &&
      a.target[2] == b.target[2] &&
      a.walkEye[0] == b.walkEye[0] &&
      a.walkEye[1] == b.walkEye[1] &&
      a.walkEye[2] == b.walkEye[2];

  @override
  bool shouldRepaint(_ThreeDPlacementOverlayPainter old) =>
      old.preview != preview ||
      old.hoverAt != hoverAt ||
      old.units != units ||
      old.hasMeshGhost != hasMeshGhost ||
      !_sameCameraPose(old.camera, camera);
}
