// Deduplicated, generation-safe asynchronous asset hydration controller
// (PERF-04) and measured editable proxy helpers.
//
// Keeps catalog placement and RoomFragment preview nonblocking by decoupling
// immediate measured proxies (`VisualResourceState.proxy`) from asynchronous
// GLB download/decode/import (`interactive` -> `detailed`), with bounded
// concurrency, content-key deduplication, plan-generation cancellation,
// retryable failure states, and explicit save-state reporting.

import 'dart:async';
import 'dart:collection';
import 'dart:math' as math;
import 'dart:ui' show Offset, Rect;

import 'package:flutter/foundation.dart';

import 'asset_library.dart';
import 'catalog.dart';

/// Explicit lifecycle state of an asynchronously hydrated visual resource.
enum VisualResourceState {
  /// Immediate measured proxy or preview active while bytes load/decode.
  proxy,

  /// Authoritative model bytes imported into the plan; interactive in 2D & 3D.
  interactive,

  /// Full derived visual detail (such as 2D preview image) ready.
  detailed,

  /// Loading or import failed transiently; retryable via [AssetHydrationQueue.retry].
  failed,
}

/// Cancellation and epoch token passed to hydration loaders and commit callbacks.
class AssetHydrationToken {
  AssetHydrationToken._({
    required this.key,
    required this.planHandle,
    required this.planGeneration,
    required this.attempt,
    required bool Function() isCancelled,
  }) : _isCancelled = isCancelled;

  final String key;
  final int planHandle;
  final int planGeneration;
  final int attempt;
  final bool Function() _isCancelled;

  /// True once this task has been cancelled, superseded by a plan switch/close,
  /// or its owning queue has been disposed.
  bool get isCancelled => _isCancelled();
}

/// Immutable snapshot of one deduplicated asset hydration entry.
class PendingAssetHydration {
  PendingAssetHydration({
    required this.key,
    required this.label,
    required this.planHandle,
    required this.planGeneration,
    required this.state,
    required Set<String> instanceIds,
    required this.attempt,
    required this.inFlight,
    required this.affectsSave,
    this.error,
  }) : instanceIds = Set<String>.unmodifiable(instanceIds);

  final String key;
  final String label;
  final int planHandle;
  final int planGeneration;
  final VisualResourceState state;
  final Set<String> instanceIds;
  final int attempt;
  final bool inFlight;
  final bool affectsSave;
  final String? error;

  bool get isPending => state == VisualResourceState.proxy;
  bool get isFailed => state == VisualResourceState.failed;
  bool get isHydrated =>
      state == VisualResourceState.interactive ||
      state == VisualResourceState.detailed;
}

/// Deduplicated, bounded-concurrency, generation-safe asset hydration queue.
///
/// Key invariants:
/// - Concurrent requests for the same content [key] (`digest` or `catalogId`)
///   within the same `(planHandle, planGeneration)` share one in-flight load
///   and increment [deduplicated].
/// - At most [maxConcurrent] loaders execute concurrently.
/// - Switching or closing plans via [beginPlan] or [cancelAllForPlan] cancels
///   pending work and guarantees stale completions are discarded without
///   mutating another plan handle.
/// - Failed entries remain inspectable and retryable via [retry] without
///   discarding attached instance IDs.
class AssetHydrationQueue extends ChangeNotifier {
  AssetHydrationQueue({this.maxConcurrent = 2, int initialPlanHandle = 0})
    : assert(maxConcurrent >= 1, 'maxConcurrent must be at least 1'),
      _activePlanHandle = initialPlanHandle;

  final int maxConcurrent;

  int _activePlanHandle;
  int _planGeneration = 0;
  int _runSeq = 0;
  bool _disposed = false;

  final Map<String, _HydrationEntry<dynamic>> _entries = {};
  final Queue<String> _waitQueue = Queue<String>();
  final Set<String> _inFlightKeys = <String>{};

  int _queued = 0;
  int _completed = 0;
  int _deduplicated = 0;
  int _cancelled = 0;
  int _failed = 0;

  /// Active plan handle tracked by this queue.
  int get activePlanHandle => _activePlanHandle;

  /// Monotonic plan generation bumped whenever plans switch or are cancelled.
  int get planGeneration => _planGeneration;

  /// Deterministic counters for diagnostics and CI invariants.
  int get queued => _queued;
  int get completed => _completed;
  int get deduplicated => _deduplicated;
  int get cancelled => _cancelled;
  int get failed => _failed;

  /// Number of loaders currently executing.
  int get inFlightCount => _inFlightKeys.length;

  /// Number of entries currently in [VisualResourceState.proxy] for the active plan.
  int get pendingCount =>
      _activeEntries.where((e) => e.state == VisualResourceState.proxy).length;

  /// Number of entries currently in [VisualResourceState.failed] for the active plan.
  int get failedCount =>
      _activeEntries.where((e) => e.state == VisualResourceState.failed).length;

  /// True when saving right now would miss models that belong to placed plan
  /// content and have not yet finished hydrating (either in-flight/queued or
  /// failed and awaiting retry).
  bool get hasPendingForSave => _activeEntries.any(
    (e) =>
        e.affectsSave &&
        (e.state == VisualResourceState.proxy ||
            e.state == VisualResourceState.failed),
  );

  /// True when at least one save-relevant hydration is actively queued or running.
  bool get hasInFlightForSave => _activeEntries.any(
    (e) => e.affectsSave && e.state == VisualResourceState.proxy,
  );

  /// True when at least one save-relevant hydration is in the failed state.
  bool get hasFailedForSave => _activeEntries.any(
    (e) => e.affectsSave && e.state == VisualResourceState.failed,
  );

  Iterable<_HydrationEntry<dynamic>> get _activeEntries =>
      _entries.values.where(
        (e) =>
            e.planHandle == _activePlanHandle &&
            e.planGeneration == _planGeneration,
      );

  /// Immutable snapshots of all entries for the current plan generation.
  List<PendingAssetHydration> get entries => [
    for (final e in _activeEntries) e.snapshot(),
  ];

  /// Immutable snapshots of entries still in [VisualResourceState.proxy].
  List<PendingAssetHydration> get pendingEntries => [
    for (final e in _activeEntries)
      if (e.state == VisualResourceState.proxy) e.snapshot(),
  ];

  /// Immutable snapshots of entries in [VisualResourceState.failed].
  List<PendingAssetHydration> get failedEntries => [
    for (final e in _activeEntries)
      if (e.state == VisualResourceState.failed) e.snapshot(),
  ];

  PendingAssetHydration? entryForKey(String key) {
    final entry = _entries[key];
    if (entry == null ||
        entry.planHandle != _activePlanHandle ||
        entry.planGeneration != _planGeneration) {
      return null;
    }
    return entry.snapshot();
  }

  VisualResourceState? stateForKey(String key) => entryForKey(key)?.state;

  PendingAssetHydration? entryForInstance(String instanceId) {
    for (final entry in _activeEntries) {
      if (entry.instanceIds.contains(instanceId)) {
        return entry.snapshot();
      }
    }
    return null;
  }

  /// True if [instanceId] is tracked by an unhydrated (`proxy` or `failed`)
  /// hydration entry for the active plan.
  bool isInstancePendingProxy(String instanceId) {
    final entry = entryForInstance(instanceId);
    return entry != null && !entry.isHydrated;
  }

  /// Switches the active plan handle, cancelling every pending/in-flight task
  /// from the previous plan and advancing [planGeneration].
  void beginPlan(int handle) {
    if (_disposed) return;
    _cancelAllActiveInternal();
    _entries.clear();
    _waitQueue.clear();
    _inFlightKeys.clear();
    _planGeneration++;
    _activePlanHandle = handle;
    notifyListeners();
  }

  /// Enqueues an asynchronous asset hydration for [key] on [planHandle].
  ///
  /// When [key] is already queued or in-flight for the same
  /// `(planHandle, planGeneration)`, the work is deduplicated: [instanceId]
  /// (if any) is attached, [affectsSave] is promoted if true, and [onLoaded]
  /// is registered without starting a second loader.
  Future<VisualResourceState> enqueue<T>({
    required String key,
    required String label,
    required int planHandle,
    int? planGeneration,
    String? instanceId,
    bool affectsSave = true,
    required Future<T> Function(AssetHydrationToken token) load,
    FutureOr<VisualResourceState> Function(
      T payload,
      Set<String> instanceIds,
      AssetHydrationToken token,
    )?
    onLoaded,
    void Function(
      Object error,
      Set<String> instanceIds,
      AssetHydrationToken token,
    )?
    onFailed,
  }) {
    if (_disposed) {
      _cancelled++;
      return Future<VisualResourceState>.value(VisualResourceState.failed);
    }
    if (_activePlanHandle == 0 &&
        _entries.isEmpty &&
        planGeneration == null &&
        planHandle != 0) {
      _activePlanHandle = planHandle;
    }
    final expectedGen = planGeneration ?? _planGeneration;
    if (planHandle != _activePlanHandle || expectedGen != _planGeneration) {
      _cancelled++;
      return Future<VisualResourceState>.value(VisualResourceState.failed);
    }

    final existing = _entries[key];
    if (existing != null &&
        existing.planHandle == planHandle &&
        existing.planGeneration == expectedGen) {
      if (instanceId != null) {
        existing.instanceIds.add(instanceId);
      }
      if (affectsSave) {
        existing.affectsSave = true;
      }
      if (existing.state == VisualResourceState.proxy) {
        _deduplicated++;
        if (onLoaded != null && existing is _HydrationEntry<T>) {
          existing.extraOnLoaded.add(onLoaded);
        }
        if (onFailed != null) {
          existing.extraOnFailed.add(onFailed);
        }
        notifyListeners();
        return existing.completer.future;
      }
      if (existing.state == VisualResourceState.interactive ||
          existing.state == VisualResourceState.detailed) {
        _deduplicated++;
        notifyListeners();
        return Future<VisualResourceState>.value(existing.state);
      }
      // Previously failed: re-use the entry (retaining any prior instanceIds)
      // with the fresh callbacks and re-queue.
      final entry = _HydrationEntry<T>(
        key: key,
        label: label,
        planHandle: planHandle,
        planGeneration: expectedGen,
        attempt: existing.attempt + 1,
        affectsSave: existing.affectsSave || affectsSave,
        instanceIds: Set<String>.of(existing.instanceIds),
        load: load,
        onLoaded: onLoaded,
        onFailed: onFailed,
      );
      _entries[key] = entry;
      _queued++;
      _waitQueue.addLast(key);
      notifyListeners();
      _pump();
      return entry.completer.future;
    }

    final entry = _HydrationEntry<T>(
      key: key,
      label: label,
      planHandle: planHandle,
      planGeneration: expectedGen,
      attempt: 1,
      affectsSave: affectsSave,
      instanceIds: {if (instanceId != null) instanceId},
      load: load,
      onLoaded: onLoaded,
      onFailed: onFailed,
    );
    _entries[key] = entry;
    _queued++;
    _waitQueue.addLast(key);
    notifyListeners();
    _pump();
    return entry.completer.future;
  }

  /// Cancels a pending or in-flight hydration for [key].
  ///
  /// Returns true if an active (`proxy`) entry was cancelled. Stale in-flight
  /// results from the cancelled loader are silently discarded.
  bool cancel(String key) {
    if (_disposed) return false;
    final entry = _entries[key];
    if (entry == null) return false;
    final wasActive = entry.state == VisualResourceState.proxy;
    entry.cancelled = true;
    entry.inFlight = false;
    _waitQueue.remove(key);
    _inFlightKeys.remove(key);
    _entries.remove(key);
    if (wasActive) {
      _cancelled++;
      if (!entry.completer.isCompleted) {
        entry.completer.complete(VisualResourceState.failed);
      }
      notifyListeners();
      _pump();
      return true;
    }
    notifyListeners();
    return false;
  }

  /// Cancels all pending/in-flight hydrations associated with [handle] and
  /// advances [planGeneration] when [handle] is the active handle so any
  /// already-running loader discards its result on completion.
  void cancelAllForPlan(int handle) {
    if (_disposed) return;
    final matchingKeys = [
      for (final e in _entries.entries)
        if (e.value.planHandle == handle) e.key,
    ];
    var changed = false;
    for (final key in matchingKeys) {
      final entry = _entries.remove(key);
      if (entry == null) continue;
      final wasActive = entry.state == VisualResourceState.proxy;
      entry.cancelled = true;
      entry.inFlight = false;
      _waitQueue.remove(key);
      _inFlightKeys.remove(key);
      if (wasActive) {
        _cancelled++;
        if (!entry.completer.isCompleted) {
          entry.completer.complete(VisualResourceState.failed);
        }
      }
      changed = true;
    }
    if (handle == _activePlanHandle) {
      _planGeneration++;
      changed = true;
    }
    if (changed) {
      notifyListeners();
      _pump();
    }
  }

  /// Retries a failed hydration entry for [key], transitioning
  /// `failed -> proxy` and re-queueing it under the concurrency bound.
  ///
  /// Returns null if [key] does not exist for the active plan or is not failed.
  Future<VisualResourceState>? retry(String key) {
    if (_disposed) return null;
    final entry = _entries[key];
    if (entry == null ||
        entry.planHandle != _activePlanHandle ||
        entry.planGeneration != _planGeneration ||
        entry.state != VisualResourceState.failed) {
      return null;
    }
    entry.state = VisualResourceState.proxy;
    entry.error = null;
    entry.cancelled = false;
    entry.inFlight = false;
    entry.attempt++;
    entry.completer = Completer<VisualResourceState>();
    _queued++;
    _waitQueue.addLast(key);
    notifyListeners();
    _pump();
    return entry.completer.future;
  }

  /// Retries every failed hydration entry for the active plan.
  List<Future<VisualResourceState>> retryAllFailed() {
    final keys = [
      for (final e in _activeEntries)
        if (e.state == VisualResourceState.failed) e.key,
    ];
    return [
      for (final key in keys)
        if (retry(key) case final f?) f,
    ];
  }

  /// Promotes an [VisualResourceState.interactive] entry to
  /// [VisualResourceState.detailed] once full visual resources (such as 2D
  /// previews) are ready.
  void markDetailed(String key) {
    if (_disposed) return;
    final entry = _entries[key];
    if (entry == null ||
        entry.planHandle != _activePlanHandle ||
        entry.planGeneration != _planGeneration) {
      return;
    }
    if (entry.state == VisualResourceState.interactive) {
      entry.state = VisualResourceState.detailed;
      notifyListeners();
    }
  }

  /// Detaches a deleted/undone proxy instance from its hydration entry.
  /// When [cancelIfOrphaned] is true and no other instance awaits that key,
  /// the pending hydration is cancelled.
  void detachInstance(String instanceId, {bool cancelIfOrphaned = false}) {
    if (_disposed) return;
    String? orphanKey;
    var changed = false;
    for (final entry in _activeEntries) {
      if (entry.instanceIds.remove(instanceId)) {
        changed = true;
        if (cancelIfOrphaned && entry.instanceIds.isEmpty) {
          orphanKey = entry.key;
        }
        break;
      }
    }
    if (orphanKey != null) {
      cancel(orphanKey);
    } else if (changed) {
      notifyListeners();
    }
  }

  /// Waits until all currently queued/in-flight entries for the active plan settle.
  Future<void> waitForIdle() async {
    while (!_disposed) {
      final futures = [
        for (final e in _activeEntries)
          if (e.state == VisualResourceState.proxy && !e.completer.isCompleted)
            e.completer.future,
      ];
      if (futures.isEmpty) return;
      await Future.wait<VisualResourceState>(futures);
    }
  }

  void _cancelAllActiveInternal() {
    for (final entry in _entries.values) {
      final wasActive = entry.state == VisualResourceState.proxy;
      entry.cancelled = true;
      entry.inFlight = false;
      if (wasActive) {
        _cancelled++;
        if (!entry.completer.isCompleted) {
          entry.completer.complete(VisualResourceState.failed);
        }
      }
    }
  }

  void _pump() {
    if (_disposed) return;
    while (_inFlightKeys.length < maxConcurrent && _waitQueue.isNotEmpty) {
      final key = _waitQueue.removeFirst();
      final entry = _entries[key];
      if (entry == null ||
          entry.cancelled ||
          entry.inFlight ||
          entry.state != VisualResourceState.proxy ||
          entry.planHandle != _activePlanHandle ||
          entry.planGeneration != _planGeneration) {
        continue;
      }
      _inFlightKeys.add(key);
      entry.inFlight = true;
      final runSeq = ++_runSeq;
      entry.activeRunSeq = runSeq;
      final token = AssetHydrationToken._(
        key: key,
        planHandle: entry.planHandle,
        planGeneration: entry.planGeneration,
        attempt: entry.attempt,
        isCancelled: () =>
            _disposed ||
            entry.cancelled ||
            entry.activeRunSeq != runSeq ||
            entry.planHandle != _activePlanHandle ||
            entry.planGeneration != _planGeneration ||
            !identical(_entries[key], entry),
      );
      notifyListeners();
      unawaited(_execute(entry, token, runSeq));
    }
  }

  Future<void> _execute<T>(
    _HydrationEntry<T> entry,
    AssetHydrationToken token,
    int runSeq,
  ) async {
    try {
      final nextState = await entry.run(token);
      if (token.isCancelled) return;
      entry.inFlight = false;
      entry.error = null;
      entry.state = nextState;
      _completed++;
      if (!entry.completer.isCompleted) {
        entry.completer.complete(nextState);
      }
    } on Object catch (error) {
      if (token.isCancelled) return;
      entry.inFlight = false;
      entry.error = '$error';
      entry.state = VisualResourceState.failed;
      _failed++;
      entry.notifyFailed(error, token);
      if (!entry.completer.isCompleted) {
        entry.completer.complete(VisualResourceState.failed);
      }
    } finally {
      if (!_disposed &&
          identical(_entries[entry.key], entry) &&
          entry.activeRunSeq == runSeq) {
        _inFlightKeys.remove(entry.key);
        notifyListeners();
        _pump();
      } else if (!_disposed) {
        _inFlightKeys.remove(entry.key);
        _pump();
      }
    }
  }

  @override
  void dispose() {
    _cancelAllActiveInternal();
    _entries.clear();
    _waitQueue.clear();
    _inFlightKeys.clear();
    _disposed = true;
    super.dispose();
  }
}

class _HydrationEntry<T> {
  _HydrationEntry({
    required this.key,
    required this.label,
    required this.planHandle,
    required this.planGeneration,
    required this.attempt,
    required this.affectsSave,
    required this.instanceIds,
    required this.load,
    this.onLoaded,
    this.onFailed,
  });

  final String key;
  final String label;
  final int planHandle;
  final int planGeneration;
  int attempt;
  bool affectsSave;
  final Set<String> instanceIds;
  final Future<T> Function(AssetHydrationToken token) load;
  final FutureOr<VisualResourceState> Function(
    T payload,
    Set<String> instanceIds,
    AssetHydrationToken token,
  )?
  onLoaded;
  final List<
    FutureOr<VisualResourceState> Function(
      T payload,
      Set<String> instanceIds,
      AssetHydrationToken token,
    )
  >
  extraOnLoaded = [];
  final void Function(
    Object error,
    Set<String> instanceIds,
    AssetHydrationToken token,
  )?
  onFailed;
  final List<
    void Function(
      Object error,
      Set<String> instanceIds,
      AssetHydrationToken token,
    )
  >
  extraOnFailed = [];

  VisualResourceState state = VisualResourceState.proxy;
  String? error;
  bool inFlight = false;
  bool cancelled = false;
  int activeRunSeq = 0;
  Completer<VisualResourceState> completer = Completer<VisualResourceState>();

  PendingAssetHydration snapshot() => PendingAssetHydration(
    key: key,
    label: label,
    planHandle: planHandle,
    planGeneration: planGeneration,
    state: state,
    instanceIds: instanceIds,
    attempt: attempt,
    inFlight: inFlight,
    affectsSave: affectsSave,
    error: error,
  );

  /// Runs [load] and any registered [onLoaded] callbacks under this entry's
  /// concrete generic type [T], avoiding dynamic variance failures when invoked
  /// from the heterogeneous queue map.
  Future<VisualResourceState> run(AssetHydrationToken token) async {
    final payload = await load(token);
    if (token.isCancelled) return VisualResourceState.proxy;
    var nextState = VisualResourceState.interactive;
    final instances = Set<String>.unmodifiable(instanceIds);
    if (onLoaded != null) {
      nextState = await onLoaded!(payload, instances, token);
      if (token.isCancelled) return VisualResourceState.proxy;
    }
    if (extraOnLoaded.isNotEmpty) {
      final extras = List.of(extraOnLoaded);
      extraOnLoaded.clear();
      for (final extra in extras) {
        final result = await extra(
          payload,
          Set<String>.unmodifiable(instanceIds),
          token,
        );
        if (token.isCancelled) return VisualResourceState.proxy;
        if (result == VisualResourceState.detailed) {
          nextState = VisualResourceState.detailed;
        }
      }
    }
    return nextState;
  }

  void notifyFailed(Object error, AssetHydrationToken token) {
    final instances = Set<String>.unmodifiable(instanceIds);
    try {
      onFailed?.call(error, instances, token);
      for (final extra in extraOnFailed) {
        extra(error, instances, token);
      }
    } on Object {
      // Error observer failures must not stall the hydration queue.
    }
  }
}

/// Returns true only when [dimensionsMm] provides finite, positive, bounded
/// `[widthMm, depthMm, heightMm]` measurements. Never returns true for missing
/// or invalid dimensions so callers never invent fit-critical proxy sizes.
bool hasTrustworthyModelDimensions(List<num>? dimensionsMm) {
  if (dimensionsMm == null || dimensionsMm.length < 3) return false;
  for (var i = 0; i < 3; i++) {
    final v = dimensionsMm[i].toDouble();
    if (!v.isFinite || v <= 0.0 || v > 1000000.0) return false;
  }
  return true;
}

/// Computes the 4 centered, rotated corners in plan mm in the same corner order
/// as the Rust core (`corners_at`: lower-left, lower-right, upper-right, upper-left).
List<Offset> computeOrientedProxyCorners({
  required Offset centerMm,
  required double widthMm,
  required double depthMm,
  required double rotationDeg,
}) {
  final normDeg = ((rotationDeg % 360.0) + 360.0) % 360.0;
  final rad = normDeg * math.pi / 180.0;
  final sin = math.sin(rad);
  final cos = math.cos(rad);
  final hw = widthMm / 2.0;
  final hd = depthMm / 2.0;
  Offset rot(double x, double y) => Offset(
    centerMm.dx + (cos * x - sin * y),
    centerMm.dy + (sin * x + cos * y),
  );
  return [rot(-hw, -hd), rot(hw, -hd), rot(hw, hd), rot(-hw, hd)];
}

/// Tests whether [pointMm] is within [radiusMm] of an oriented rectangular
/// measured proxy, returning the closest point on the footprint or null.
Offset? hitTestOrientedProxy({
  required Offset pointMm,
  required double radiusMm,
  required Offset centerMm,
  required double widthMm,
  required double depthMm,
  required double rotationDeg,
}) {
  if (!pointMm.dx.isFinite || !pointMm.dy.isFinite || radiusMm < 0.0) {
    return null;
  }
  final normDeg = ((rotationDeg % 360.0) + 360.0) % 360.0;
  final rad = normDeg * math.pi / 180.0;
  final sin = math.sin(rad);
  final cos = math.cos(rad);
  final dx = pointMm.dx - centerMm.dx;
  final dy = pointMm.dy - centerMm.dy;
  final localX = cos * dx + sin * dy;
  final localY = -sin * dx + cos * dy;
  final hw = widthMm / 2.0;
  final hd = depthMm / 2.0;
  final cx = localX.clamp(-hw, hw);
  final cy = localY.clamp(-hd, hd);
  final dist = math.sqrt(
    (localX - cx) * (localX - cx) + (localY - cy) * (localY - cy),
  );
  if (dist > radiusMm) return null;
  return Offset(
    centerMm.dx + cos * cx - sin * cy,
    centerMm.dy + sin * cx + cos * cy,
  );
}

/// Returns true if the oriented proxy's axis-aligned envelope intersects [rectMm].
bool proxyIntersectsRect({
  required Rect rectMm,
  required Offset centerMm,
  required double widthMm,
  required double depthMm,
  required double rotationDeg,
}) {
  final corners = computeOrientedProxyCorners(
    centerMm: centerMm,
    widthMm: widthMm,
    depthMm: depthMm,
    rotationDeg: rotationDeg,
  );
  var minX = corners.first.dx;
  var maxX = corners.first.dx;
  var minY = corners.first.dy;
  var maxY = corners.first.dy;
  for (final c in corners.skip(1)) {
    if (c.dx < minX) minX = c.dx;
    if (c.dx > maxX) maxX = c.dx;
    if (c.dy < minY) minY = c.dy;
    if (c.dy > maxY) maxY = c.dy;
  }
  return maxX >= rectMm.left &&
      minX <= rectMm.right &&
      maxY >= rectMm.top &&
      minY <= rectMm.bottom;
}

/// An editable measured proxy placed immediately while its catalog GLB downloads
/// and imports asynchronously.
///
/// Tracks user moves, rotations, and dimension edits made before hydration
/// completes so the real model commits once at the exact latest pose with zero
/// extra undo entries.
class MeasuredProxyAsset {
  MeasuredProxyAsset({
    required this.id,
    required this.levelId,
    required this.catalog,
    required this.position,
    required this.widthMm,
    required this.depthMm,
    required this.heightMm,
    this.rotationDeg = 0.0,
    this.elevationMm = 0.0,
    this.rotationXDeg = 0.0,
    this.rotationYDeg = 0.0,
    this.dimensionsEdited = false,
    this.readyToCommit = false,
  });

  final String id;
  final String levelId;
  final CatalogModel catalog;
  Offset position;
  double widthMm;
  double depthMm;
  double heightMm;
  double rotationDeg;
  double elevationMm;
  double rotationXDeg;
  double rotationYDeg;
  bool dimensionsEdited;
  bool readyToCommit;

  String get digest => catalog.digest;
  String get name => catalog.name;
  String? get role => catalog.role;

  String get layer => switch (catalog.role) {
    'lampCeiling' || 'lampWall' => 'lighting',
    'switch' || 'receptacle' || 'thermostat' => 'electrical',
    'toilet' || 'sink' || 'shower' || 'bathtub' => 'plumbing',
    'appliance' => 'appliances',
    'rug' => 'decor',
    _ => 'furniture',
  };

  bool get isFloorSurface =>
      catalog.defaultAttachment == 'floorSurface' || catalog.role == 'rug';

  AssetFootprint toAssetFootprint() {
    final corners = computeOrientedProxyCorners(
      centerMm: position,
      widthMm: widthMm,
      depthMm: depthMm,
      rotationDeg: rotationDeg,
    );
    return AssetFootprint.fromJson({
      'id': id,
      'levelId': levelId,
      'digest': null,
      'sourceKind': 'placeholder',
      'renderKey': id,
      'name': name,
      'positionMm': [position.dx, position.dy],
      'dimensionsMm': [widthMm, depthMm],
      'scaleUniform': 1.0,
      'heightMm': heightMm,
      'rotationDeg': rotationDeg,
      'pose3d': [elevationMm, rotationXDeg, rotationYDeg],
      if (role != null) 'role': role,
      'layer': layer,
      'isFloorSurface': isFloorSurface,
      'cornersMm': [
        for (final c in corners) [c.dx, c.dy],
      ],
    });
  }
}
