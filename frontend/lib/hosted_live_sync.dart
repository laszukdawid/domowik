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
  /// the lock).
  void startObservingDetached({
    required HostedPlanClient client,
    required AccountSession session,
    required HostedPlan plan,
    required String currentRevision,
    required Future<bool> Function(HostedLiveSyncUpdate update)
    onRemoteRevision,
    void Function(Object error)? onPollError,
    bool pollImmediately = false,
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
      onRemoteRevision: onRemoteRevision,
      onPollError: onPollError,
      pollImmediately: pollImmediately,
    );
  }

  void _installObserver({
    required HostedPlanClient client,
    required AccountSession session,
    required HostedPlan plan,
    required String currentRevision,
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
  }) async {
    if (_disposed || !isObserving) return null;
    final client = _client;
    final session = _session;
    final plan = _plan;
    if (client == null || session == null || plan == null) {
      stop();
      return null;
    }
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
      );
      if (_disposed || generation != _generation) {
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
        if (_disposed || generation != _generation) {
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
      _clearBindings();
      _setPhase(HostedLiveSyncPhase.idle);
      return HostedLiveSyncResumeOutcome(
        plan: resumed.plan,
        workflow: candidate,
        download: download,
      );
    } on Object {
      await candidate.dispose();
      if (!_disposed && generation == _generation) {
        _setPhase(HostedLiveSyncPhase.observing);
        _startPollingTimer();
      }
      rethrow;
    }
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
    this.compact = false,
  });

  final HostedLiveSyncPhase phase;
  final String revision;
  final VoidCallback? onEnterLiveSync;
  final VoidCallback? onResumeEditing;
  final bool compact;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final dark = Theme.of(context).brightness == Brightness.dark;
    final liveAccent = dark ? const Color(0xFF34D399) : const Color(0xFF0F766E);
    final liveBackground = dark
        ? const Color(0xFF064E3B).withValues(alpha: 0.72)
        : const Color(0xFFCCFBF1).withValues(alpha: 0.9);
    final liveForeground = dark
        ? const Color(0xFFD1FAE5)
        : const Color(0xFF115E59);

    switch (phase) {
      case HostedLiveSyncPhase.idle:
        return Tooltip(
          message: 'Release the editing lock and watch live edits from an external assistant',
          child: Material(
            color: colors.surfaceContainerHighest.withValues(alpha: 0.65),
            shape: StadiumBorder(
              side: BorderSide(
                color: colors.outlineVariant.withValues(alpha: 0.8),
              ),
            ),
            clipBehavior: Clip.antiAlias,
            child: InkWell(
              key: const ValueKey('ai-live-sync-toggle'),
              onTap: onEnterLiveSync,
              child: Padding(
                padding: EdgeInsets.symmetric(
                  horizontal: compact ? 7 : 9,
                  vertical: compact ? 2.5 : 3.5,
                ),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Icon(
                      Icons.sync_rounded,
                      size: compact ? 12.5 : 13.5,
                      color: colors.primary,
                    ),
                    const SizedBox(width: 4),
                    Text(
                      compact ? 'AI sync' : 'AI live sync',
                      style: TextStyle(
                        fontSize: compact ? 10.5 : 11,
                        fontWeight: FontWeight.w600,
                        color: colors.onSurface,
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        );

      case HostedLiveSyncPhase.entering:
      case HostedLiveSyncPhase.resuming:
        final label = phase == HostedLiveSyncPhase.entering
            ? 'Entering AI live sync…'
            : 'Resuming…';
        return Container(
          key: const ValueKey('ai-live-sync-busy-pill'),
          padding: EdgeInsets.symmetric(
            horizontal: compact ? 7 : 9,
            vertical: compact ? 2.5 : 3.5,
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
              Text(
                compact
                    ? (phase == HostedLiveSyncPhase.entering
                          ? 'Syncing…'
                          : 'Resuming…')
                    : label,
                style: TextStyle(
                  fontSize: compact ? 10.5 : 11,
                  fontWeight: FontWeight.w600,
                  color: liveForeground,
                ),
              ),
            ],
          ),
        );

      case HostedLiveSyncPhase.observing:
      case HostedLiveSyncPhase.syncing:
        final revSuffix = revision.isEmpty ? '' : ' · rev $revision';
        final compactRevSuffix = revision.isEmpty ? '' : ' · r$revision';
        final label = compact
            ? 'Live$compactRevSuffix'
            : 'AI live sync$revSuffix';
        return Container(
          key: const ValueKey('ai-live-sync-active-pill'),
          padding: EdgeInsets.fromLTRB(
            compact ? 6 : 7,
            compact ? 1.5 : 2,
            compact ? 2 : 2.5,
            compact ? 1.5 : 2,
          ),
          decoration: BoxDecoration(
            color: liveBackground,
            borderRadius: BorderRadius.circular(999),
            border: Border.all(color: liveAccent.withValues(alpha: 0.45)),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Tooltip(
                message: phase == HostedLiveSyncPhase.syncing
                    ? 'Applying live assistant update…'
                    : 'Observing live assistant edits without holding the writer lock',
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Container(
                      key: const ValueKey('ai-live-sync-indicator'),
                      width: 10,
                      height: 10,
                      decoration: BoxDecoration(
                        color: liveAccent.withValues(alpha: 0.25),
                        shape: BoxShape.circle,
                      ),
                      alignment: Alignment.center,
                      child: Container(
                        width: 5.5,
                        height: 5.5,
                        decoration: BoxDecoration(
                          color: liveAccent,
                          shape: BoxShape.circle,
                        ),
                      ),
                    ),
                    const SizedBox(width: 5),
                    Text(
                      label,
                      key: const ValueKey('ai-live-sync-label'),
                      style: TextStyle(
                        fontSize: compact ? 10.5 : 11,
                        fontWeight: FontWeight.w600,
                        color: liveForeground,
                      ),
                    ),
                  ],
                ),
              ),
              SizedBox(width: compact ? 5 : 7),
              Tooltip(
                message: 'Re-acquire the editing lock and resume editing',
                child: Material(
                  color: liveAccent,
                  shape: const StadiumBorder(),
                  clipBehavior: Clip.antiAlias,
                  child: InkWell(
                    key: const ValueKey('ai-live-sync-resume'),
                    onTap: onResumeEditing,
                    child: Padding(
                      padding: EdgeInsets.symmetric(
                        horizontal: compact ? 6 : 8,
                        vertical: compact ? 2 : 2.5,
                      ),
                      child: Text(
                        compact ? 'Resume' : 'Resume editing',
                        style: TextStyle(
                          fontSize: compact ? 10 : 10.5,
                          fontWeight: FontWeight.w600,
                          color: dark ? const Color(0xFF042F2E) : Colors.white,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ],
          ),
        );
    }
  }
}
