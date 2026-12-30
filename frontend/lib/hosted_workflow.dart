import 'dart:async';
import 'dart:typed_data';

import 'account.dart';
import 'core/domowik_core.dart' show rejected;
import 'plan_session.dart';

/// A small seam around the editor's one authoritative package encoder. Tests
/// can model delayed uploads without constructing a native/WASM core.
abstract interface class HostedPlanDocument {
  HostedDocumentCapture capture();
  PlanFileResult markSaved(HostedDocumentCapture capture);
  bool get isDirty;
}

class HostedDocumentCapture {
  const HostedDocumentCapture({required this.bytes, required this.token});

  final Uint8List bytes;
  final Object token;
}

/// Adapts the existing PlanSession encode/markSaved boundary. Rust remains
/// responsible for package semantics and for deciding whether a captured
/// edit revision is still current after a network request.
class PlanSessionHostedDocument implements HostedPlanDocument {
  const PlanSessionHostedDocument(this.session);

  final PlanSession session;

  @override
  bool get isDirty => session.isDirty;

  @override
  HostedDocumentCapture capture() {
    final snapshot = session.captureForSave();
    return HostedDocumentCapture(bytes: snapshot.bytes, token: snapshot);
  }

  @override
  PlanFileResult markSaved(HostedDocumentCapture capture) {
    final token = capture.token;
    if (token is! PlanSessionSnapshot) {
      return const PlanFileResult(rejected, detail: 'invalid save capture');
    }
    return session.markSaved(token);
  }
}

enum HostedWorkflowState {
  idle,
  checkingOut,
  ready,
  saving,
  leaseLost,
  conflict,
  recoveryRequired,
  disposed,
}

/// Distinguishes the outcomes of releasing a writer lease so callers never
/// leave a locally detached/cleared workflow installed as an active writer.
enum HostedLeaseReleaseOutcome {
  /// The server confirmed release (or confirmed the lease was already gone),
  /// or no lease was active. Local lease state is cleared.
  confirmed,

  /// Remote release failed transiently, and `bestEffort: true` detached the
  /// local lease state (the server lease will expire). The workflow has no
  /// usable lease or baseline left and must be disposed/cleared by the caller.
  detachedLocally,

  /// Remote release failed with `bestEffort: false`. The original lease and
  /// baseline remain intact on the workflow (with renewal restarted unless
  /// conflicted), so the caller may safely keep editing and saving.
  failedLeasePreserved,
}

class HostedPlanCheckout {
  const HostedPlanCheckout({
    required this.plan,
    required this.lease,
    required this.download,
  });

  final HostedPlan plan;
  final HostedPlanLease lease;
  final HostedPlanDownload download;
}

class HostedLeaseResume {
  const HostedLeaseResume({
    required this.plan,
    required this.lease,
    this.download,
  });

  final HostedPlan plan;
  final HostedPlanLease lease;

  /// Non-null when the server's revision advanced since the caller's last
  /// known revision. Callers must load [download] before allowing edits.
  final HostedPlanDownload? download;
}

class HostedSaveResult {
  const HostedSaveResult({
    required this.revision,
    required this.localDocumentClean,
  });

  final String revision;

  /// False when the server accepted the captured bytes but the editor changed
  /// during the upload, or the open document was replaced before completion.
  final bool localDocumentClean;
}

/// Coordinates one browser writer checkout. It never opens or interprets
/// package bytes itself: callers open checkout bytes through PlanSession, and
/// hosted saves encode and mark saved through [HostedPlanDocument].
class HostedWorkflowCoordinator {
  HostedWorkflowCoordinator({
    required this.client,
    required this.session,
    this.renewalInterval,
    this.saveTimeout = const Duration(seconds: 30),
    this.requestTimeout = const Duration(seconds: 10),
    this.releaseTimeout = const Duration(seconds: 3),
    this.onStateChanged,
  });

  final HostedPlanClient client;
  final AccountSession session;
  final Duration? renewalInterval;
  final Duration saveTimeout;

  /// Bounds lease requests (attach, renewal and recovery).
  final Duration requestTimeout;

  /// Bounds best-effort/cleanup lease release requests so teardown and resume
  /// cleanup can never hang indefinitely.
  final Duration releaseTimeout;
  final void Function(HostedWorkflowState state)? onStateChanged;

  Duration get _effectiveReleaseTimeout =>
      requestTimeout < releaseTimeout ? requestTimeout : releaseTimeout;

  HostedWorkflowState _state = HostedWorkflowState.idle;
  HostedPlan? _plan;
  HostedPlanLease? _lease;
  Timer? _renewalTimer;
  bool _renewing = false;
  bool _saving = false;
  Uint8List? _recoveryBytes;
  bool _disposed = false;
  int _checkoutGeneration = 0;

  UnloadLeaseReleaser? get _unloadReleaser {
    final c = client;
    return c is UnloadLeaseReleaser ? c as UnloadLeaseReleaser : null;
  }

  void _registerUnloadLease(HostedPlan plan, HostedPlanLease lease) {
    _unloadReleaser?.registerUnloadLease(session, plan.id, lease.leaseId);
  }

  void _unregisterUnloadLease(HostedPlan? plan, HostedPlanLease? lease) {
    if (plan != null && lease != null) {
      _unloadReleaser?.unregisterUnloadLease(plan.id, lease.leaseId);
    }
  }

  HostedWorkflowState get state => _state;
  HostedPlan? get plan => _plan;
  HostedPlanLease? get lease => _lease;
  String? get expectedRevision => _lease == null ? null : _expectedRevision;
  Uint8List? get recoveryBytes =>
      _recoveryBytes == null ? null : Uint8List.fromList(_recoveryBytes!);

  /// Advances the local expected revision after a server-executed mutation
  /// committed under this workflow's active writer lease and the caller
  /// reloaded the updated package bytes into the open document.
  void adoptServerRevision(String revision) {
    _checkLive();
    if (_lease == null || _state != HostedWorkflowState.ready) {
      throw StateError('No ready hosted writer lease is active');
    }
    _expectedRevision = revision;
    if (_plan case final current?) {
      _plan = HostedPlan(
        id: current.id,
        title: current.title,
        revision: revision,
        updatedAt: DateTime.now(),
      );
    }
    _recoveryBytes = null;
  }

  String? _expectedRevision;

  void _setState(HostedWorkflowState state) {
    if (_state == state) return;
    _state = state;
    onStateChanged?.call(state);
  }

  /// Acquires the browser lease before downloading. A changed revision
  /// between those two requests is refused and the newly acquired lease is
  /// released, so a caller never opens bytes under the wrong revision.
  Future<HostedPlanCheckout> checkout(HostedPlan plan) async {
    _checkLive();
    if (_lease != null || _state == HostedWorkflowState.checkingOut) {
      throw StateError(
        'Release the current hosted plan before opening another',
      );
    }
    final generation = ++_checkoutGeneration;
    _setState(HostedWorkflowState.checkingOut);
    HostedPlanLease? acquired;
    try {
      acquired = await _acquire(plan, force: false);
      _checkCheckout(generation);
      final download = await client
          .downloadPlan(session, plan.id)
          .timeout(saveTimeout);
      _checkCheckout(generation);
      if (download.revision != acquired.revision) {
        _setState(HostedWorkflowState.conflict);
        throw const AccountException(
          'The hosted plan changed while it was being opened',
          code: 'revision-conflict',
        );
      }
      _plan = plan;
      _lease = acquired;
      _expectedRevision = acquired.revision;
      _recoveryBytes = null;
      _registerUnloadLease(plan, acquired);
      _setState(HostedWorkflowState.ready);
      _startRenewal(acquired);
      return HostedPlanCheckout(
        plan: plan,
        lease: acquired,
        download: download,
      );
    } on Object {
      if (acquired != null) {
        try {
          await client
              .releaseLease(session, plan.id, acquired.leaseId)
              .timeout(_effectiveReleaseTimeout);
        } on Object {
          // The server expires leases; preserve the original checkout error.
        }
      }
      if (!_disposed &&
          generation == _checkoutGeneration &&
          _state != HostedWorkflowState.conflict) {
        _setState(HostedWorkflowState.recoveryRequired);
      }
      rethrow;
    }
  }

  /// Takes the writer lease for [plan] without downloading it, for bytes the
  /// editor already holds at revision [baseline]. Returns false when the
  /// server revision differs: the workflow is then in the sticky
  /// [HostedWorkflowState.conflict] and its lease is released best-effort.
  Future<bool> attach(HostedPlan plan, {required String baseline}) async {
    _checkLive();
    if (_lease != null || _state == HostedWorkflowState.checkingOut) {
      throw StateError(
        'Release the current hosted plan before opening another',
      );
    }
    final generation = ++_checkoutGeneration;
    _setState(HostedWorkflowState.checkingOut);
    final HostedPlanLease acquired;
    try {
      acquired = await _acquire(plan);
    } on Object {
      if (!_disposed && generation == _checkoutGeneration) {
        _setState(HostedWorkflowState.recoveryRequired);
      }
      rethrow;
    }
    if (_disposed || generation != _checkoutGeneration) {
      _releaseQuietly(plan, acquired);
      throw StateError('Hosted checkout was cancelled');
    }
    _plan = plan;
    _lease = acquired;
    _expectedRevision = baseline;
    if (acquired.revision != baseline) {
      _enterConflict();
      return false;
    }
    _registerUnloadLease(plan, acquired);
    _setState(HostedWorkflowState.ready);
    _startRenewal(acquired);
    return true;
  }

  /// Re-acquires the writer lease for [plan] (for example when leaving
  /// observer mode). If the server's revision differs from [currentRevision],
  /// downloads the latest package under the new lease and verifies that the
  /// downloaded revision matches the acquired lease before enabling renewal.
  Future<HostedLeaseResume> acquireOrSync(
    HostedPlan plan, {
    required String currentRevision,
    bool force = false,
  }) async {
    _checkLive();
    if (_lease != null || _state == HostedWorkflowState.checkingOut) {
      throw StateError(
        'Release the current hosted plan before opening another',
      );
    }
    final generation = ++_checkoutGeneration;
    _setState(HostedWorkflowState.checkingOut);
    HostedPlanLease? acquired;
    try {
      acquired = await _acquire(plan, force: force);
      _checkCheckout(generation);
      HostedPlanDownload? download;
      if (currentRevision.isEmpty || acquired.revision != currentRevision) {
        download = await client
            .downloadPlan(session, plan.id)
            .timeout(saveTimeout);
        _checkCheckout(generation);
        if (download.revision != acquired.revision) {
          _setState(HostedWorkflowState.conflict);
          throw const AccountException(
            'The hosted plan changed while resuming editing',
            code: 'revision-conflict',
          );
        }
      }
      final updatedPlan = HostedPlan(
        id: plan.id,
        title: plan.title,
        revision: acquired.revision,
        updatedAt: plan.updatedAt,
      );
      _plan = updatedPlan;
      _lease = acquired;
      _expectedRevision = acquired.revision;
      _recoveryBytes = null;
      _registerUnloadLease(updatedPlan, acquired);
      _setState(HostedWorkflowState.ready);
      _startRenewal(acquired);
      return HostedLeaseResume(
        plan: updatedPlan,
        lease: acquired,
        download: download,
      );
    } on Object {
      if (acquired != null) {
        try {
          await client
              .releaseLease(session, plan.id, acquired.leaseId)
              .timeout(_effectiveReleaseTimeout);
        } on Object {
          // The server expires leases; preserve the original error.
        }
      }
      if (!_disposed &&
          generation == _checkoutGeneration &&
          _state != HostedWorkflowState.conflict) {
        _setState(HostedWorkflowState.recoveryRequired);
      }
      rethrow;
    }
  }

  /// Renews the current writer lease. Lease responses can include a revision,
  /// but they never advance or roll back the revision used for conditional
  /// content saves; only an acknowledged PUT does that. Only a server answer
  /// that the lease is gone marks it lost; other failures leave renewal
  /// running so a brief outage does not end the checkout.
  Future<void> renew() async {
    _checkLive();
    final plan = _plan;
    final lease = _lease;
    if (plan == null || lease == null || _renewing) return;
    _renewing = true;
    try {
      final renewed = await client
          .renewLease(session, plan.id, lease.leaseId)
          .timeout(requestTimeout);
      if (_disposed || _lease?.leaseId != lease.leaseId) return;
      _lease = HostedPlanLease(
        leaseId: lease.leaseId,
        revision: lease.revision,
        mode: renewed.mode,
        expiresInSeconds: renewed.expiresInSeconds,
      );
    } on Object catch (error) {
      if (!_disposed &&
          _lease?.leaseId == lease.leaseId &&
          error is AccountException &&
          error.code == 'lease-not-held' &&
          _state != HostedWorkflowState.conflict) {
        _unregisterUnloadLease(plan, lease);
        _setState(HostedWorkflowState.leaseLost);
        _renewalTimer?.cancel();
      }
      rethrow;
    } finally {
      _renewing = false;
    }
  }

  /// Makes the writer usable again after a lost lease or an unacknowledged
  /// save, without force: renews the known lease, or acquires a new one once
  /// the server confirms the old one is gone. Saving resumes only while the
  /// server revision still equals the last acknowledged one, so a retry can
  /// never replace another writer's work; any other revision enters the
  /// sticky [HostedWorkflowState.conflict] and throws `revision-conflict`.
  /// Network failures rethrow and leave the state unchanged.
  Future<void> recover() async {
    _checkLive();
    final plan = _plan;
    final lease = _lease;
    final expected = _expectedRevision;
    if (plan == null || lease == null || expected == null) {
      throw StateError('No hosted writer lease is active');
    }
    if (_state == HostedWorkflowState.conflict) throw _conflict();
    if (_saving) throw StateError('A hosted save is already in progress');
    final generation = _checkoutGeneration;
    HostedPlanLease current;
    try {
      final renewed = await client
          .renewLease(session, plan.id, lease.leaseId)
          .timeout(requestTimeout);
      current = HostedPlanLease(
        leaseId: lease.leaseId,
        revision: renewed.revision,
        mode: renewed.mode,
        expiresInSeconds: renewed.expiresInSeconds,
      );
    } on AccountException catch (error) {
      if (error.code != 'lease-not-held') rethrow;
      current = await _acquire(plan);
    }
    if (_disposed || generation != _checkoutGeneration) {
      if (current.leaseId != lease.leaseId) _releaseQuietly(plan, current);
      throw StateError('Hosted checkout was cancelled');
    }
    if (current.leaseId != lease.leaseId) {
      _unregisterUnloadLease(plan, lease);
    }
    _lease = current;
    if (current.revision != expected) {
      _enterConflict();
      throw _conflict();
    }
    _registerUnloadLease(plan, current);
    _recoveryBytes = null;
    _setState(HostedWorkflowState.ready);
    _startRenewal(current);
  }

  static AccountException _conflict() => const AccountException(
    'The online version changed since the last confirmed save',
    code: 'revision-conflict',
  );

  /// Enters the sticky conflict state. The lease is released best-effort
  /// because a writer that cannot save must not lock others out; the plan
  /// and its baseline stay bound for messages and Save as.
  void _enterConflict() {
    _renewalTimer?.cancel();
    _renewalTimer = null;
    _setState(HostedWorkflowState.conflict);
    final plan = _plan;
    final lease = _lease;
    _unregisterUnloadLease(plan, lease);
    if (plan != null && lease != null) _releaseQuietly(plan, lease);
  }

  /// Acquires within [requestTimeout]. A lease granted after the timeout is
  /// released, so a slow answer cannot lock the plan.
  Future<HostedPlanLease> _acquire(HostedPlan plan, {bool force = false}) {
    final request = client.acquireLease(session, plan.id, force: force);
    return request.timeout(
      requestTimeout,
      onTimeout: () {
        request.then((late) => _releaseQuietly(plan, late)).ignore();
        throw TimeoutException(
          'No answer to the lease request',
          requestTimeout,
        );
      },
    );
  }

  void _releaseQuietly(HostedPlan plan, HostedPlanLease lease) {
    client
        .releaseLease(session, plan.id, lease.leaseId)
        .timeout(_effectiveReleaseTimeout)
        .ignore();
  }

  /// Uploads one Rust-encoded snapshot with the current lease and exact
  /// expected revision. Failures keep a downloadable recovery copy and leave
  /// the core dirty. A later edit during upload remains dirty because the
  /// capture's core revision, rather than the upload's completion time, is
  /// passed back to PlanSession.
  Future<HostedSaveResult> save(HostedPlanDocument document) async {
    _checkLive();
    final plan = _plan;
    final lease = _lease;
    final expected = _expectedRevision;
    if (plan == null || lease == null || expected == null) {
      throw StateError('No hosted writer lease is active');
    }
    if (_state == HostedWorkflowState.leaseLost ||
        _state == HostedWorkflowState.conflict) {
      throw StateError('The hosted writer must be recovered before saving');
    }
    if (_saving || _state == HostedWorkflowState.saving) {
      throw StateError('A hosted save is already in progress');
    }
    final generation = _checkoutGeneration;
    final leaseId = lease.leaseId;
    final capture = document.capture();
    _saving = true;
    _recoveryBytes = capture.bytes;
    _setState(HostedWorkflowState.saving);
    try {
      final saved = await client
          .savePlanContent(session, plan.id, leaseId, expected, capture.bytes)
          .timeout(saveTimeout);
      if (_disposed ||
          generation != _checkoutGeneration ||
          _lease?.leaseId != leaseId) {
        return HostedSaveResult(
          revision: saved.revision,
          localDocumentClean: false,
        );
      }
      _expectedRevision = saved.revision;
      final mark = document.markSaved(capture);
      final clean = mark.succeeded && !document.isDirty;
      if (clean) {
        _recoveryBytes = null;
      } else {
        try {
          _recoveryBytes = document.capture().bytes;
        } on Object {
          // The original upload snapshot remains a usable recovery copy.
        }
      }
      if (_state != HostedWorkflowState.leaseLost &&
          _state != HostedWorkflowState.conflict) {
        _setState(
          clean
              ? HostedWorkflowState.ready
              : HostedWorkflowState.recoveryRequired,
        );
      }
      return HostedSaveResult(
        revision: saved.revision,
        localDocumentClean: clean,
      );
    } on Object catch (error) {
      if (!_disposed &&
          generation == _checkoutGeneration &&
          _lease?.leaseId == leaseId) {
        final code = error is AccountException ? error.code : null;
        if (code == 'revision-conflict') {
          _enterConflict();
        } else if (_state != HostedWorkflowState.conflict) {
          if (code == 'lease-not-held') {
            _unregisterUnloadLease(plan, lease);
          }
          _setState(
            code == 'lease-not-held'
                ? HostedWorkflowState.leaseLost
                : HostedWorkflowState.recoveryRequired,
          );
        }
        try {
          _recoveryBytes = document.capture().bytes;
        } on Object {
          // Keep the exact bytes already offered to the server as fallback.
        }
      }
      rethrow;
    } finally {
      _saving = false;
    }
  }

  /// Releases the lease after the caller has completed its dirty-workflow
  /// decision, returning a structured [HostedLeaseReleaseOutcome] that
  /// distinguishes confirmed release, local best-effort detachment, and
  /// failure with the original lease preserved.
  Future<HostedLeaseReleaseOutcome> releaseWithOutcome({
    bool bestEffort = true,
  }) async {
    _checkLive();
    final plan = _plan;
    final lease = _lease;
    if (plan == null || lease == null) {
      return HostedLeaseReleaseOutcome.confirmed;
    }
    if (_saving) throw StateError('Wait for the hosted save to finish');
    _renewalTimer?.cancel();
    _renewalTimer = null;
    try {
      await client
          .releaseLease(session, plan.id, lease.leaseId)
          .timeout(_effectiveReleaseTimeout);
      _clearReleasedLease();
      return HostedLeaseReleaseOutcome.confirmed;
    } on AccountException catch (error) {
      if (error.code == 'lease-not-held') {
        _clearReleasedLease();
        return HostedLeaseReleaseOutcome.confirmed;
      }
      // Detaching after an approved local recovery/discard must not trap the
      // user behind a transient release failure. The server lease will expire.
      if (bestEffort) {
        _clearReleasedLease();
        return HostedLeaseReleaseOutcome.detachedLocally;
      }
      if (_state != HostedWorkflowState.conflict) {
        _startRenewal(lease);
      }
      return HostedLeaseReleaseOutcome.failedLeasePreserved;
    } on Object {
      if (bestEffort) {
        _clearReleasedLease();
        return HostedLeaseReleaseOutcome.detachedLocally;
      }
      if (_state != HostedWorkflowState.conflict) {
        _startRenewal(lease);
      }
      return HostedLeaseReleaseOutcome.failedLeasePreserved;
    }
  }

  /// Releases the lease after the caller has completed its dirty-workflow
  /// decision. The coordinator deliberately does not decide whether edits may
  /// be discarded; FileWorkflowController owns that interaction.
  ///
  /// Returns `true` only when the server confirmed release (or confirmed the
  /// lease was already gone). Callers that need to distinguish local
  /// best-effort detachment from a preserved lease should use
  /// [releaseWithOutcome].
  Future<bool> release({bool bestEffort = true}) async =>
      await releaseWithOutcome(bestEffort: bestEffort) ==
      HostedLeaseReleaseOutcome.confirmed;

  void _clearReleasedLease() {
    _unregisterUnloadLease(_plan, _lease);
    ++_checkoutGeneration;
    _renewalTimer?.cancel();
    _renewalTimer = null;
    _plan = null;
    _lease = null;
    _expectedRevision = null;
    _setState(HostedWorkflowState.idle);
  }

  void _startRenewal(HostedPlanLease lease) {
    final seconds = lease.expiresInSeconds ?? 90;
    final interval =
        renewalInterval ?? Duration(seconds: (seconds ~/ 2).clamp(10, 45));
    _renewalTimer?.cancel();
    _renewalTimer = Timer.periodic(interval, (_) {
      renew().ignore();
    });
  }

  void _checkLive() {
    if (_disposed) throw StateError('Hosted workflow is disposed');
  }

  void _checkCheckout(int generation) {
    if (_disposed || generation != _checkoutGeneration) {
      throw StateError('Hosted checkout was cancelled');
    }
  }

  /// Stops renewal and best-effort releases the lease unless [releaseRemote]
  /// is false (for example after the plan was already deleted on the server).
  /// A network interruption cannot make the server forget the lease; expiry
  /// remains its backstop.
  Future<void> dispose({bool releaseRemote = true}) async {
    if (_disposed) return;
    final plan = _plan;
    final lease = _lease;
    _unregisterUnloadLease(plan, lease);
    _disposed = true;
    ++_checkoutGeneration;
    _renewalTimer?.cancel();
    _renewalTimer = null;
    _setState(HostedWorkflowState.disposed);
    if (releaseRemote && plan != null && lease != null) {
      try {
        await client
            .releaseLease(session, plan.id, lease.leaseId)
            .timeout(_effectiveReleaseTimeout);
      } on Object {
        // The bounded lease expiry is the server-side cleanup path.
      }
    }
  }
}
