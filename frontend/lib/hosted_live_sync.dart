import 'dart:async';

import 'package:flutter/material.dart';

import 'account.dart';
import 'hosted_workflow.dart';
import 'level_state.dart';

/// Lifecycle phase for AI Live Sync (observer mode) on an open hosted plan.
enum HostedLiveSyncPhase {
  /// Normal interactive editing; the editor owns the writer lease.
  idle,

  /// Saving dirty local changes and releasing the writer lease.
  entering,

  /// Observer mode active: writer lease released, polling for remote revisions.
  observing,

  /// Observer mode active and currently downloading / hot-reloading a new
  /// revision reported by the server.
  syncing,

  /// Leaving observer mode: polling stopped, re-acquiring writer lease and
  /// syncing any revision that landed before lease acquisition.
  resuming,
}

/// Why the open hosted plan is being observed without holding a writer lease.
enum HostedObserveReason {
  /// User explicitly entered AI live sync (or reloaded after losing the lease
  /// during editing) to watch external assistant edits.
  aiLiveSync,

  /// Opened via a read-only lookup link (such as `?ref=`) without claiming a
  /// writer lease until the user chooses to edit.
  viewOnly,

  /// Another browser tab, device, or API session currently holds the writer
  /// lease; observing live updates read-only with an explicit takeover option.
  lockedElsewhere,
}

/// One remote revision fetched during observer mode or resume-time sync.
class HostedLiveSyncUpdate {
  const HostedLiveSyncUpdate({
    required this.plan,
    required this.download,
    required this.revision,
  });

  final HostedPlan plan;
  final HostedPlanDownload download;
  final String revision;
}

/// Result of leaving observer mode and re-acquiring the writer lease.
class HostedLiveSyncResumeOutcome {
  const HostedLiveSyncResumeOutcome({
    required this.plan,
    required this.workflow,
    this.download,
  });

  final HostedPlan plan;
  final HostedWorkflowCoordinator workflow;

  /// Non-null when a newer revision landed between the last poll and lease
  /// re-acquisition and was hot-loaded before returning control to editing.
  final HostedPlanDownload? download;

  bool get revisionAdvanced => download != null;
}

/// Captured observer configuration returned by
/// [HostedLiveSyncController.suspend] so a failed or cancelled transition
/// (such as a failed plan switch or Save as online) can cleanly restore live
/// observation of the original plan.
class HostedLiveSyncSuspension {
  const HostedLiveSyncSuspension._({
    required this.client,
    required this.session,
    required this.plan,
    required this.currentRevision,
    required this.reason,
    required this.onRemoteRevision,
    required this.onPollError,
  });

  final HostedPlanClient client;
  final AccountSession session;
  final HostedPlan plan;
  final String currentRevision;
  final HostedObserveReason reason;
  final Future<bool> Function(HostedLiveSyncUpdate update) onRemoteRevision;
  final void Function(Object error)? onPollError;
}

/// Chooses the active floor after a live hot-reload of a hosted plan:
/// 1. Exact matching [previousLevelId], if still present.
/// 2. Matching [previousLevelName] (exact match first, then trimmed
///    case-insensitive match), if [previousLevelId] was removed.
/// 3. First level in [levels], or null when [levels] is empty.
String? resolveHotReloadActiveLevelId(
  List<LevelInfo> levels, {
  String? previousLevelId,
  String? previousLevelName,
}) {
  if (levels.isEmpty) return null;
  if (previousLevelId != null &&
      levels.any((level) => level.id == previousLevelId)) {
    return previousLevelId;
  }
  final rawName = previousLevelName?.trim();
  if (rawName != null && rawName.isNotEmpty) {
    for (final level in levels) {
      if (level.name == previousLevelName) return level.id;
    }
    final folded = rawName.toLowerCase();
    for (final level in levels) {
      if (level.name.trim().toLowerCase() == folded) return level.id;
    }
  }
  return levels.first.id;
}

bool _isAuthExpiredError(Object error) =>
    error is AccountException &&
    (error.statusCode == 401 ||
        error.code == 'unauthenticated' ||
        error.code == 'unauthorized' ||
        error.code == 'session-expired');

/// Coordinates observer mode (AI live sync) for a single open hosted plan.
///
/// Owns phase transitions, strictly non-overlapping polling with an in-flight
/// guard, generation-based cancellation, and safe resume with revision-jump
/// reconciliation. Document handle replacement and UI presentation stay in the
/// caller via callbacks.
class HostedLiveSyncController {
  HostedLiveSyncController({
    this.pollInterval = const Duration(milliseconds: 1300),
    this.requestTimeout = const Duration(seconds: 10),
    this.downloadTimeout = const Duration(seconds: 30),
    this.onChanged,
  });

  final Duration pollInterval;
  final Duration requestTimeout;
  final Duration downloadTimeout;
  final VoidCallback? onChanged;

  HostedLiveSyncPhase _phase = HostedLiveSyncPhase.idle;
  HostedObserveReason _reason = HostedObserveReason.aiLiveSync;
  HostedPlanClient? _client;
  AccountSession? _session;
  HostedPlan? _plan;
  String _currentRevision = '';
  Future<bool> Function(HostedLiveSyncUpdate update)? _onRemoteRevision;
  void Function(Object error)? _onPollError;

  Timer? _pollTimer;
  int _generation = 0;
  int? _inFlightPollGeneration;
  bool _disposed = false;
  String? _lastError;
  DateTime? _lastSyncedAt;

  HostedLiveSyncPhase get phase => _phase;
  HostedObserveReason get reason => _reason;
  bool get isActive => _phase != HostedLiveSyncPhase.idle;
  bool get isObserving =>
      _phase == HostedLiveSyncPhase.observing ||
      _phase == HostedLiveSyncPhase.syncing;
  HostedPlan? get plan => _plan;
  String get currentRevision => _currentRevision;
  String? get lastError => _lastError;
  DateTime? get lastSyncedAt => _lastSyncedAt;
  bool get isPollInFlight =>
      _inFlightPollGeneration != null && _inFlightPollGeneration == _generation;

  void _notify() {
    if (!_disposed) onChanged?.call();
  }

  void _setPhase(HostedLiveSyncPhase next) {
    if (_phase == next) return;
    _phase = next;
    _notify();
  }

  /// Enters observer mode: saves dirty edits first if needed, releases the
  /// active writer lease, and starts polling [HostedPlanClient.getPlan].
  ///
  /// Returns true when observer mode is active; returns false (and restores
  /// [HostedLiveSyncPhase.idle]) if saving or lease release fails or if the
  /// controller is cancelled/disposed in flight.
  Future<bool> enter({
    required HostedPlanClient client,
    required AccountSession session,
    required HostedPlan plan,
    required String Function() readCurrentRevision,
    required bool isDirty,
    required Future<bool> Function() saveBeforeObserve,
    required Future<bool> Function() releaseLease,
    required Future<bool> Function(HostedLiveSyncUpdate update)
    onRemoteRevision,
    void Function(Object error)? onPollError,
    bool pollImmediately = false,
  }) async {
    if (_disposed || _phase != HostedLiveSyncPhase.idle) return false;
    final generation = ++_generation;
    _lastError = null;
    _reason = HostedObserveReason.aiLiveSync;
    _setPhase(HostedLiveSyncPhase.entering);
    try {
      if (isDirty) {
        final saved = await saveBeforeObserve();
        if (_disposed || generation != _generation) return false;
        if (!saved) {
          _setPhase(HostedLiveSyncPhase.idle);
          return false;
        }
      }
      final currentRevision = readCurrentRevision();
      final released = await releaseLease();
      if (_disposed || generation != _generation) return false;
      if (!released) {
        _setPhase(HostedLiveSyncPhase.idle);
        return false;
      }
      if (_disposed || generation != _generation) return false;
      _installObserver(
        client: client,
        session: session,
        plan: HostedPlan(
          id: plan.id,
          title: plan.title,
          revision: currentRevision.isNotEmpty
              ? currentRevision
              : plan.revision,
          updatedAt: plan.updatedAt,
        ),
        currentRevision: currentRevision,
        reason: HostedObserveReason.aiLiveSync,
        onRemoteRevision: onRemoteRevision,
        onPollError: onPollError,
        pollImmediately: pollImmediately,
      );
      return true;
    } on Object {
      if (!_disposed && generation == _generation) {
        _setPhase(HostedLiveSyncPhase.idle);
      }
      rethrow;
    }
  }

  /// Enters observer mode directly when no writer lease is currently held (for
  /// example after reloading the latest revision while another session holds
  /// the lock, opening a read-only `?ref=` deep link, or falling back when a
  /// plan's writer lease is held elsewhere).
  void startObservingDetached({
    required HostedPlanClient client,
    required AccountSession session,
    required HostedPlan plan,
    required String currentRevision,
    required Future<bool> Function(HostedLiveSyncUpdate update)
    onRemoteRevision,
    void Function(Object error)? onPollError,
    bool pollImmediately = false,
    HostedObserveReason reason = HostedObserveReason.aiLiveSync,
  }) {
    if (_disposed) return;
    _pollTimer?.cancel();
    _pollTimer = null;
    ++_generation;
    _lastError = null;
    _installObserver(
      client: client,
      session: session,
      plan: plan,
      currentRevision: currentRevision,
      reason: reason,
      onRemoteRevision: onRemoteRevision,
      onPollError: onPollError,
      pollImmediately: pollImmediately,
    );
  }

  /// Marks an active observer as locked elsewhere (for example after a polite
  /// edit attempt from `viewOnly` mode hits `lease-held`) so the UI surfaces
  /// the explicit Take over control.
  void markLockedElsewhere() {
    if (_disposed ||
        !isObserving ||
        _reason == HostedObserveReason.lockedElsewhere) {
      return;
    }
    _reason = HostedObserveReason.lockedElsewhere;
    _notify();
  }

  void _installObserver({
    required HostedPlanClient client,
    required AccountSession session,
    required HostedPlan plan,
    required String currentRevision,
    required HostedObserveReason reason,
    required Future<bool> Function(HostedLiveSyncUpdate update)
    onRemoteRevision,
    void Function(Object error)? onPollError,
    required bool pollImmediately,
  }) {
    _client = client;
    _session = session;
    _plan = plan;
    _currentRevision = currentRevision.isNotEmpty
        ? currentRevision
        : plan.revision;
    _reason = reason;
    _onRemoteRevision = onRemoteRevision;
    _onPollError = onPollError;
    _setPhase(HostedLiveSyncPhase.observing);
    _startPollingTimer();
    if (pollImmediately) {
      pollOnce().ignore();
    }
  }

  void _startPollingTimer() {
    _pollTimer?.cancel();
    _pollTimer = Timer.periodic(pollInterval, (_) {
      pollOnce().ignore();
    });
  }

  /// Runs one non-overlapping poll against `GET /api/v1/plans/{id}` and
  /// downloads + applies the new plan when the revision changed.
  Future<bool> pollOnce() async {
    if (_disposed || !isObserving) return false;
    final generation = _generation;
    if (_inFlightPollGeneration == generation) return false;
    final client = _client;
    final session = _session;
    final plan = _plan;
    final onRemoteRevision = _onRemoteRevision;
    if (client == null ||
        session == null ||
        plan == null ||
        onRemoteRevision == null) {
      return false;
    }
    _inFlightPollGeneration = generation;
    try {
      final remote = await client
          .getPlan(session, plan.id)
          .timeout(requestTimeout);
      if (_disposed || generation != _generation || !isObserving) {
        return false;
      }
      if (_lastError != null) {
        _lastError = null;
        _notify();
      }
      if (remote.revision.isEmpty || remote.revision == _currentRevision) {
        return false;
      }
      _setPhase(HostedLiveSyncPhase.syncing);
      final download = await client
          .downloadPlan(session, plan.id)
          .timeout(downloadTimeout);
      if (_disposed || generation != _generation || !isObserving) {
        return false;
      }
      final effectiveRevision = download.revision.isNotEmpty
          ? download.revision
          : remote.revision;
      final updatedPlan = HostedPlan(
        id: remote.id.isNotEmpty ? remote.id : plan.id,
        title: remote.title.isNotEmpty ? remote.title : plan.title,
        revision: effectiveRevision,
        updatedAt: remote.updatedAt,
      );
      final applied = await onRemoteRevision(
        HostedLiveSyncUpdate(
          plan: updatedPlan,
          download: download,
          revision: effectiveRevision,
        ),
      );
      if (_disposed || generation != _generation || !isObserving) {
        return false;
      }
      if (applied) {
        _plan = updatedPlan;
        _currentRevision = effectiveRevision;
        _lastSyncedAt = DateTime.now();
      }
      _setPhase(HostedLiveSyncPhase.observing);
      return applied;
    } on Object catch (error) {
      if (!_disposed && generation == _generation && isObserving) {
        if (_isAuthExpiredError(error)) {
          final onPollError = _onPollError;
          stop();
          onPollError?.call(error);
          return false;
        }
        _lastError = error is AccountException ? error.message : '$error';
        if (_phase == HostedLiveSyncPhase.syncing) {
          _setPhase(HostedLiveSyncPhase.observing);
        } else {
          _notify();
        }
        _onPollError?.call(error);
      }
      return false;
    } finally {
      if (_inFlightPollGeneration == generation) {
        _inFlightPollGeneration = null;
      }
    }
  }

  /// Stops polling, re-acquires the writer lease, and hot-loads any revision
  /// that landed on the server since the last poll before returning control to
  /// normal interactive editing.
  ///
  /// If lease acquisition or hot-loading fails, restarts observer polling so
  /// the user remains safely in AI live sync and rethrows the error.
  Future<HostedLiveSyncResumeOutcome?> resume({
    required HostedWorkflowCoordinator Function(
      HostedPlanClient client,
      AccountSession session,
    )
    createWorkflow,
    required Future<bool> Function(HostedLiveSyncUpdate update)
    applyLatestRevision,
    bool Function()? isStillCurrent,
    bool force = false,
  }) async {
    if (_disposed || !isObserving) return null;
    final client = _client;
    final session = _session;
    final plan = _plan;
    if (client == null || session == null || plan == null) {
      stop();
      return null;
    }
    bool current() =>
        !_disposed && (isStillCurrent == null || isStillCurrent());
    if (!current()) return null;
    final lastKnownRevision = _currentRevision;
    _pollTimer?.cancel();
    _pollTimer = null;
    final generation = ++_generation;
    _setPhase(HostedLiveSyncPhase.resuming);

    final candidate = createWorkflow(client, session);
    try {
      final resumed = await candidate.acquireOrSync(
        plan,
        currentRevision: lastKnownRevision,
        force: force,
      );
      if (!current() || generation != _generation) {
        await candidate.dispose();
        return null;
      }
      final download = resumed.download;
      if (download != null) {
        final applied = await applyLatestRevision(
          HostedLiveSyncUpdate(
            plan: resumed.plan,
            download: download,
            revision: resumed.lease.revision,
          ),
        );
        if (!current() || generation != _generation) {
          await candidate.dispose();
          return null;
        }
        if (!applied) {
          await candidate.dispose();
          throw StateError(
            'Could not load the latest online revision before resuming editing',
          );
        }
        _plan = resumed.plan;
        _currentRevision = resumed.lease.revision;
        _lastSyncedAt = DateTime.now();
      }
      if (!current() || generation != _generation) {
        await candidate.dispose();
        return null;
      }
      _clearBindings();
      _setPhase(HostedLiveSyncPhase.idle);
      return HostedLiveSyncResumeOutcome(
        plan: resumed.plan,
        workflow: candidate,
        download: download,
      );
    } on Object catch (error) {
      await candidate.dispose();
      if (current() && generation == _generation) {
        if (_isAuthExpiredError(error)) {
          stop();
          rethrow;
        }
        _setPhase(HostedLiveSyncPhase.observing);
        _startPollingTimer();
        rethrow;
      }
      return null;
    }
  }

  /// Suspends active live sync (stopping polling and invalidating any
  /// in-flight poll or resume) and returns a snapshot that can be passed to
  /// [restore] if the caller's transition fails or is cancelled.
  ///
  /// Preserves the observer snapshot both while actively observing/syncing and
  /// while a `resume()` lease acquisition is in flight, so cancelling a resume
  /// for a failed plan switch or Save as online never strands the original
  /// plan in an idle disconnected state. Returns `null` when idle or entering.
  HostedLiveSyncSuspension? suspend() {
    final client = _client;
    final session = _session;
    final plan = _plan;
    final onRemoteRevision = _onRemoteRevision;
    final onPollError = _onPollError;
    final currentRevision = _currentRevision;
    final reason = _reason;
    final canRestoreObserver =
        (isObserving || _phase == HostedLiveSyncPhase.resuming) &&
        client != null &&
        session != null &&
        plan != null &&
        onRemoteRevision != null;
    stop();
    if (!canRestoreObserver) return null;
    return HostedLiveSyncSuspension._(
      client: client,
      session: session,
      plan: plan,
      currentRevision: currentRevision,
      reason: reason,
      onRemoteRevision: onRemoteRevision,
      onPollError: onPollError,
    );
  }

  /// Restores a previously suspended observer session.
  void restore(
    HostedLiveSyncSuspension suspension, {
    bool pollImmediately = false,
  }) {
    startObservingDetached(
      client: suspension.client,
      session: suspension.session,
      plan: suspension.plan,
      currentRevision: suspension.currentRevision,
      reason: suspension.reason,
      onRemoteRevision: suspension.onRemoteRevision,
      onPollError: suspension.onPollError,
      pollImmediately: pollImmediately,
    );
  }

  /// Stops polling immediately and resets to [HostedLiveSyncPhase.idle].
  void stop() {
    _pollTimer?.cancel();
    _pollTimer = null;
    ++_generation;
    _inFlightPollGeneration = null;
    _clearBindings();
    if (!_disposed) {
      _setPhase(HostedLiveSyncPhase.idle);
    } else {
      _phase = HostedLiveSyncPhase.idle;
    }
  }

  void _clearBindings() {
    _client = null;
    _session = null;
    _plan = null;
    _currentRevision = '';
    _reason = HostedObserveReason.aiLiveSync;
    _onRemoteRevision = null;
    _onPollError = null;
    _lastError = null;
  }

  void dispose() {
    if (_disposed) return;
    _disposed = true;
    _pollTimer?.cancel();
    _pollTimer = null;
    ++_generation;
    _inFlightPollGeneration = null;
    _clearBindings();
    _phase = HostedLiveSyncPhase.idle;
  }
}

/// Header control placed beside the Online badge whenever a hosted online plan
/// is open. Lets the user enter AI live sync (observer mode) with one click
/// and shows a clear live-observer state with a 1-click Resume editing action.
class HostedLiveSyncPill extends StatelessWidget {
  const HostedLiveSyncPill({
    super.key,
    required this.phase,
    required this.revision,
    required this.onEnterLiveSync,
    required this.onResumeEditing,
    this.onTakeOverEditing,
    this.reason = HostedObserveReason.aiLiveSync,
    this.compact = false,
    this.hasError = false,
  });

  final HostedLiveSyncPhase phase;
  final String revision;
  final VoidCallback? onEnterLiveSync;
  final VoidCallback? onResumeEditing;
  final VoidCallback? onTakeOverEditing;
  final HostedObserveReason reason;
  final bool compact;
  final bool hasError;

  /// Minimum interactive hit-target height for accessible tap controls.
  static const double minHitTargetHeight = 44.0;

  /// Minimum interactive hit-target width for accessible tap controls.
  static const double minHitTargetWidth = 44.0;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final dark = Theme.of(context).brightness == Brightness.dark;
    final liveAccent = switch (reason) {
      HostedObserveReason.aiLiveSync =>
        dark ? const Color(0xFF34D399) : const Color(0xFF0F766E),
      HostedObserveReason.viewOnly => colors.primary,
      HostedObserveReason.lockedElsewhere =>
        dark ? const Color(0xFFFBBF24) : const Color(0xFFB45309),
    };
    final liveBackground = switch (reason) {
      HostedObserveReason.aiLiveSync =>
        dark
            ? const Color(0xFF064E3B).withValues(alpha: 0.72)
            : const Color(0xFFCCFBF1).withValues(alpha: 0.9),
      HostedObserveReason.viewOnly => colors.primaryContainer.withValues(
        alpha: dark ? 0.65 : 0.85,
      ),
      HostedObserveReason.lockedElsewhere =>
        dark
            ? const Color(0xFF78350F).withValues(alpha: 0.72)
            : const Color(0xFFFEF3C7).withValues(alpha: 0.95),
    };
    final liveForeground = switch (reason) {
      HostedObserveReason.aiLiveSync =>
        dark ? const Color(0xFFD1FAE5) : const Color(0xFF115E59),
      HostedObserveReason.viewOnly => colors.onPrimaryContainer,
      HostedObserveReason.lockedElsewhere =>
        dark ? const Color(0xFFFEF3C7) : const Color(0xFF92400E),
    };
    final actionForeground = switch (reason) {
      HostedObserveReason.aiLiveSync =>
        dark ? const Color(0xFF042F2E) : Colors.white,
      HostedObserveReason.viewOnly => colors.onPrimary,
      HostedObserveReason.lockedElsewhere =>
        dark ? const Color(0xFF451A03) : Colors.white,
    };
    final errorAccent = colors.error;

    switch (phase) {
      case HostedLiveSyncPhase.idle:
        return Semantics(
          container: true,
          button: true,
          enabled: onEnterLiveSync != null,
          label: 'AI live sync',
          child: Tooltip(
            message: 'Release the editing lock and watch live edits from an external assistant',
            child: Material(
              color: Colors.transparent,
              child: InkWell(
                key: const ValueKey('ai-live-sync-toggle'),
                onTap: onEnterLiveSync,
                customBorder: const StadiumBorder(),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(
                    minWidth: minHitTargetWidth,
                    minHeight: minHitTargetHeight,
                  ),
                  child: Center(
                    widthFactor: 1,
                    child: DecoratedBox(
                      decoration: ShapeDecoration(
                        color: colors.surfaceContainerHighest.withValues(
                          alpha: 0.65,
                        ),
                        shape: StadiumBorder(
                          side: BorderSide(
                            color: colors.outlineVariant.withValues(alpha: 0.8),
                          ),
                        ),
                      ),
                      child: Padding(
                        padding: EdgeInsets.symmetric(
                          horizontal: compact ? 8 : 10,
                          vertical: compact ? 4 : 5,
                        ),
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            Icon(
                              Icons.sync_rounded,
                              size: compact ? 13 : 14,
                              color: colors.primary,
                            ),
                            const SizedBox(width: 4),
                            Flexible(
                              child: ExcludeSemantics(
                                child: Text(
                                  compact ? 'AI sync' : 'AI live sync',
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  softWrap: false,
                                  style: TextStyle(
                                    fontSize: compact ? 10.5 : 11,
                                    fontWeight: FontWeight.w600,
                                    color: colors.onSurface,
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
              ),
            ),
          ),
        );

      case HostedLiveSyncPhase.entering:
      case HostedLiveSyncPhase.resuming:
        final label = phase == HostedLiveSyncPhase.entering
            ? 'Entering AI live sync…'
            : switch (reason) {
                HostedObserveReason.aiLiveSync => 'Resuming…',
                HostedObserveReason.viewOnly => 'Opening editor…',
                HostedObserveReason.lockedElsewhere => 'Taking over…',
              };
        final compactLabel = phase == HostedLiveSyncPhase.entering
            ? 'Syncing…'
            : switch (reason) {
                HostedObserveReason.aiLiveSync => 'Resuming…',
                HostedObserveReason.viewOnly => 'Opening…',
                HostedObserveReason.lockedElsewhere => 'Taking over…',
              };
        return Container(
          key: const ValueKey('ai-live-sync-busy-pill'),
          padding: EdgeInsets.symmetric(
            horizontal: compact ? 8 : 10,
            vertical: compact ? 4 : 5,
          ),
          decoration: BoxDecoration(
            color: liveBackground,
            borderRadius: BorderRadius.circular(999),
            border: Border.all(color: liveAccent.withValues(alpha: 0.4)),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              SizedBox(
                width: 10,
                height: 10,
                child: CircularProgressIndicator(
                  strokeWidth: 1.8,
                  color: liveAccent,
                ),
              ),
              const SizedBox(width: 6),
              Flexible(
                child: Text(
                  compact ? compactLabel : label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  softWrap: false,
                  style: TextStyle(
                    fontSize: compact ? 10.5 : 11,
                    fontWeight: FontWeight.w600,
                    color: liveForeground,
                  ),
                ),
              ),
            ],
          ),
        );

      case HostedLiveSyncPhase.observing:
      case HostedLiveSyncPhase.syncing:
        final revSuffix = revision.isEmpty ? '' : ' · rev $revision';
        final compactRevSuffix = revision.isEmpty ? '' : ' · r$revision';
        final label = switch (reason) {
          HostedObserveReason.aiLiveSync =>
            compact ? 'Live$compactRevSuffix' : 'AI live sync$revSuffix',
          HostedObserveReason.viewOnly =>
            compact ? 'View only' : 'View only$revSuffix',
          HostedObserveReason.lockedElsewhere =>
            compact ? 'Open elsewhere' : 'Editing elsewhere$revSuffix',
        };
        final statusTooltip = hasError
            ? (reason == HostedObserveReason.aiLiveSync
                  ? 'AI live sync could not reach the server; retrying…'
                  : 'Live updates could not reach the server; retrying…')
            : phase == HostedLiveSyncPhase.syncing
            ? (reason == HostedObserveReason.aiLiveSync
                  ? 'Applying live assistant update…'
                  : 'Loading latest online update…')
            : switch (reason) {
                HostedObserveReason.aiLiveSync => 'Observing live assistant edits without holding the writer lock',
                HostedObserveReason.viewOnly => 'Viewing without holding the editing lock. Click Edit plan to make changes.',
                HostedObserveReason.lockedElsewhere => 'Another tab or device is editing this plan. Watching live updates — click Take over to edit here.',
              };
        final isTakeover = reason == HostedObserveReason.lockedElsewhere;
        final actionCallback = isTakeover ? onTakeOverEditing : onResumeEditing;
        final actionKey = isTakeover
            ? const ValueKey('ai-live-sync-takeover')
            : const ValueKey('ai-live-sync-resume');
        final actionSemantics = switch (reason) {
          HostedObserveReason.aiLiveSync => 'Resume editing',
          HostedObserveReason.viewOnly => 'Edit plan',
          HostedObserveReason.lockedElsewhere => 'Take over editing',
        };
        final actionTooltip = switch (reason) {
          HostedObserveReason.aiLiveSync =>
            'Re-acquire the editing lock and resume editing',
          HostedObserveReason.viewOnly =>
            'Acquire the editing lock and edit this plan',
          HostedObserveReason.lockedElsewhere =>
            'Take the editing lock from the other tab or device',
        };
        final actionText = switch (reason) {
          HostedObserveReason.aiLiveSync =>
            compact ? 'Resume' : 'Resume editing',
          HostedObserveReason.viewOnly => compact ? 'Edit' : 'Edit plan',
          HostedObserveReason.lockedElsewhere => 'Take over',
        };
        final dotAccent = hasError ? errorAccent : liveAccent;
        final statusBadge = Tooltip(
          message: statusTooltip,
          child: DecoratedBox(
            decoration: BoxDecoration(
              color: hasError
                  ? colors.errorContainer.withValues(alpha: 0.85)
                  : liveBackground,
              borderRadius: BorderRadius.circular(999),
              border: Border.all(color: dotAccent.withValues(alpha: 0.45)),
            ),
            child: Padding(
              padding: EdgeInsets.symmetric(
                horizontal: compact ? 7 : 8,
                vertical: compact ? 4 : 5,
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Container(
                    key: const ValueKey('ai-live-sync-indicator'),
                    width: 10,
                    height: 10,
                    decoration: BoxDecoration(
                      color: dotAccent.withValues(alpha: 0.25),
                      shape: BoxShape.circle,
                    ),
                    alignment: Alignment.center,
                    child: Container(
                      width: 5.5,
                      height: 5.5,
                      decoration: BoxDecoration(
                        color: dotAccent,
                        shape: BoxShape.circle,
                      ),
                    ),
                  ),
                  const SizedBox(width: 5),
                  Flexible(
                    child: Text(
                      label,
                      key: const ValueKey('ai-live-sync-label'),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      softWrap: false,
                      style: TextStyle(
                        fontSize: compact ? 10.5 : 11,
                        fontWeight: FontWeight.w600,
                        color: hasError
                            ? colors.onErrorContainer
                            : liveForeground,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        );
        final actionButton = Semantics(
          container: true,
          button: true,
          enabled: actionCallback != null,
          label: actionSemantics,
          child: Tooltip(
            message: actionTooltip,
            child: Material(
              color: Colors.transparent,
              child: InkWell(
                key: actionKey,
                onTap: actionCallback,
                customBorder: const StadiumBorder(),
                child: ConstrainedBox(
                  constraints: const BoxConstraints(
                    minWidth: minHitTargetWidth,
                    minHeight: minHitTargetHeight,
                  ),
                  child: Center(
                    widthFactor: 1,
                    child: DecoratedBox(
                      decoration: ShapeDecoration(
                        color: actionCallback == null
                            ? liveAccent.withValues(alpha: 0.45)
                            : liveAccent,
                        shape: const StadiumBorder(),
                      ),
                      child: Padding(
                        padding: EdgeInsets.symmetric(
                          horizontal: compact ? 8 : 10,
                          vertical: compact ? 4.5 : 5.5,
                        ),
                        child: ExcludeSemantics(
                          child: Text(
                            actionText,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            softWrap: false,
                            style: TextStyle(
                              fontSize: compact ? 10.5 : 11,
                              fontWeight: FontWeight.w600,
                              color: actionForeground,
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        );
        return Container(
          key: const ValueKey('ai-live-sync-active-pill'),
          child: LayoutBuilder(
            builder: (context, constraints) {
              final textScale = MediaQuery.textScalerOf(context).scale(14) / 14;
              final minInlineWidth = (compact ? 170.0 : 210.0) * textScale;
              if (constraints.maxWidth.isFinite &&
                  constraints.maxWidth < minInlineWidth) {
                return Wrap(
                  spacing: compact ? 4 : 6,
                  runSpacing: 2,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    ConstrainedBox(
                      constraints: BoxConstraints(
                        maxWidth: constraints.maxWidth,
                      ),
                      child: statusBadge,
                    ),
                    ConstrainedBox(
                      constraints: BoxConstraints(
                        maxWidth: constraints.maxWidth,
                      ),
                      child: actionButton,
                    ),
                  ],
                );
              }
              return Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Flexible(child: statusBadge),
                  SizedBox(width: compact ? 4 : 6),
                  actionButton,
                ],
              );
            },
          ),
        );
    }
  }
}
