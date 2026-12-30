import 'dart:async';
import 'dart:typed_data';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/core/domowik_core.dart' show ok, rejected;
import 'package:domowik_editor/hosted_workflow.dart';
import 'package:domowik_editor/plan_session.dart';
import 'package:flutter_test/flutter_test.dart';

const _session = AccountSession(token: 'csrf');
final _plan = HostedPlan(
  id: 'plan-1',
  title: 'Flat',
  revision: '1',
  updatedAt: DateTime.utc(2026),
);
const _lease = HostedPlanLease(
  leaseId: 'lease-1',
  revision: '1',
  expiresInSeconds: 90,
);

Uint8List _bytes(List<int> values) => Uint8List.fromList(values);

class _Client implements HostedPlanClient, UnloadLeaseReleaser {
  final calls = <String>[];
  final unloadLeases = <String>{};

  @override
  void registerUnloadLease(
    AccountSession session,
    String planId,
    String leaseId,
  ) {
    unloadLeases.add('$planId:$leaseId');
  }

  @override
  void unregisterUnloadLease(String planId, String leaseId) {
    unloadLeases.remove('$planId:$leaseId');
  }

  HostedPlanLease acquireResult = _lease;
  HostedPlanLease renewResult = const HostedPlanLease(
    leaseId: 'lease-1',
    revision: '0',
  );
  HostedPlanDownload downloadResult = HostedPlanDownload(
    bytes: _bytes([1]),
    revision: '1',
  );
  HostedPlan saveResult = HostedPlan(
    id: 'plan-1',
    title: 'Flat',
    revision: '2',
    updatedAt: DateTime.utc(2026),
  );
  Future<HostedPlanLease> Function()? acquire;
  Future<HostedPlanLease> Function()? renew;
  Future<HostedPlanDownload> Function()? download;
  Future<HostedPlan> Function(String revision)? save;
  Future<void> Function()? release;

  @override
  Future<HostedPlanLease> acquireLease(
    AccountSession session,
    String planId, {
    bool force = false,
  }) {
    calls.add('acquire:$force');
    return acquire?.call() ?? Future.value(acquireResult);
  }

  @override
  Future<HostedPlanDownload> downloadPlan(
    AccountSession session,
    String planId,
  ) {
    calls.add('download');
    return download?.call() ?? Future.value(downloadResult);
  }

  @override
  Future<HostedPlanLease> renewLease(
    AccountSession session,
    String planId,
    String leaseId,
  ) {
    calls.add('renew');
    return renew?.call() ?? Future.value(renewResult);
  }

  @override
  Future<void> releaseLease(
    AccountSession session,
    String planId,
    String leaseId,
  ) {
    calls.add('release');
    return release?.call() ?? Future.value();
  }

  @override
  Future<HostedPlan> savePlanContent(
    AccountSession session,
    String planId,
    String leaseId,
    String expectedRevision,
    Uint8List bytes,
  ) {
    calls.add('save:$leaseId:$expectedRevision:${bytes.join(',')}');
    return save?.call(expectedRevision) ?? Future.value(saveResult);
  }

  @override
  Future<HostedPlan> createPlan(AccountSession session, String title) =>
      throw UnimplementedError();

  @override
  Future<HostedPlan> renamePlan(
    AccountSession session,
    String planId,
    String title,
  ) => throw UnimplementedError();

  @override
  Future<void> deletePlan(AccountSession session, String planId) =>
      throw UnimplementedError();

  @override
  Future<HostedPlan> importPlan(
    AccountSession session,
    String title,
    Uint8List bytes,
  ) => throw UnimplementedError();

  @override
  Future<List<HostedPlan>> listPlans(AccountSession session) =>
      throw UnimplementedError();

  @override
  Future<HostedPlan> getPlan(AccountSession session, String planId) =>
      throw UnimplementedError();
}

class _Document implements HostedPlanDocument {
  Uint8List bytes = _bytes([7]);
  int generation = 0;
  int markSavedCalls = 0;
  bool dirty = true;

  @override
  bool get isDirty => dirty;

  @override
  HostedDocumentCapture capture() => HostedDocumentCapture(
    bytes: Uint8List.fromList(bytes),
    token: generation,
  );

  @override
  PlanFileResult markSaved(HostedDocumentCapture capture) {
    markSavedCalls++;
    if (capture.token != generation) {
      return const PlanFileResult(rejected, detail: 'changed during save');
    }
    dirty = false;
    return const PlanFileResult(ok);
  }
}

HostedWorkflowCoordinator _coordinator(
  _Client client, {
  Duration saveTimeout = const Duration(seconds: 30),
}) => HostedWorkflowCoordinator(
  client: client,
  session: _session,
  renewalInterval: const Duration(days: 1),
  saveTimeout: saveTimeout,
);

void main() {
  test(
    'acquires the browser lease before downloading and checks its revision',
    () async {
      final client = _Client();
      final workflow = _coordinator(client);
      final checkout = await workflow.checkout(_plan);
      expect(client.calls, ['acquire:false', 'download']);
      expect(checkout.download.bytes, [1]);
      expect(workflow.expectedRevision, '1');
      expect(await workflow.release(), isTrue);
      await workflow.dispose();
    },
  );

  test(
    'a changed download revision refuses checkout and releases its lease',
    () async {
      final client = _Client()
        ..downloadResult = HostedPlanDownload(
          bytes: _bytes([3]),
          revision: '2',
        );
      final workflow = _coordinator(client);
      await expectLater(
        workflow.checkout(_plan),
        throwsA(isA<AccountException>()),
      );
      expect(client.calls, ['acquire:false', 'download', 'release']);
      expect(workflow.lease, isNull);
      expect(workflow.state, HostedWorkflowState.conflict);
      await workflow.dispose();
    },
  );

  test(
    'save uses the expected revision and only a completed PUT advances it',
    () async {
      final client = _Client();
      final workflow = _coordinator(client);
      await workflow.checkout(_plan);
      final document = _Document();
      final result = await workflow.save(document);
      expect(client.calls.last, 'save:lease-1:1:7');
      expect(result.revision, '2');
      expect(result.localDocumentClean, isTrue);
      expect(document.dirty, isFalse);
      expect(workflow.expectedRevision, '2');

      client.renewResult = const HostedPlanLease(
        leaseId: 'lease-1',
        revision: '1',
      );
      await workflow.renew();
      expect(
        workflow.expectedRevision,
        '2',
        reason: 'renew cannot regress PUT revision',
      );
      await workflow.release();
      await workflow.dispose();
    },
  );

  test('edits during an in-flight save stay dirty and recoverable', () async {
    final client = _Client();
    final pendingSave = Completer<HostedPlan>();
    client.save = (_) => pendingSave.future;
    final workflow = _coordinator(client);
    await workflow.checkout(_plan);
    final document = _Document();
    final saving = workflow.save(document);
    document.bytes = _bytes([8, 9]);
    document.generation++;
    pendingSave.complete(client.saveResult);
    final result = await saving;
    expect(result.localDocumentClean, isFalse);
    expect(document.dirty, isTrue);
    expect(workflow.state, HostedWorkflowState.recoveryRequired);
    expect(workflow.recoveryBytes, [8, 9]);
    expect(workflow.expectedRevision, '2');
    await workflow.release();
    await workflow.dispose();
  });

  test('timed out PUT stays blocked and ignores a late success', () async {
    final client = _Client();
    final pendingSave = Completer<HostedPlan>();
    client.save = (_) => pendingSave.future;
    final workflow = _coordinator(
      client,
      saveTimeout: const Duration(milliseconds: 15),
    );
    await workflow.checkout(_plan);
    final document = _Document();

    await expectLater(
      workflow.save(document),
      throwsA(isA<TimeoutException>()),
    );
    expect(workflow.state, HostedWorkflowState.recoveryRequired);
    expect(workflow.expectedRevision, '1');
    expect(workflow.recoveryBytes, [7]);
    expect(document.dirty, isTrue);
    expect(document.markSavedCalls, 0);

    pendingSave.complete(client.saveResult);
    await Future<void>.delayed(Duration.zero);
    expect(workflow.expectedRevision, '1');
    expect(workflow.recoveryBytes, [7]);
    expect(document.dirty, isTrue);
    expect(document.markSavedCalls, 0);
    expect(await workflow.release(), isTrue);
    await workflow.dispose();
  });

  test(
    'a stale renewal cannot turn a revision conflict back into ready',
    () async {
      final client = _Client();
      final pendingRenew = Completer<HostedPlanLease>();
      client.renew = () => pendingRenew.future;
      client.save = (_) => Future.error(
        const AccountException('stale writer', code: 'revision-conflict'),
      );
      final workflow = _coordinator(client);
      await workflow.checkout(_plan);
      final renewing = workflow.renew();
      final document = _Document();
      await expectLater(
        workflow.save(document),
        throwsA(isA<AccountException>()),
      );
      expect(workflow.state, HostedWorkflowState.conflict);
      pendingRenew.complete(
        const HostedPlanLease(leaseId: 'lease-1', revision: '1'),
      );
      await renewing;
      expect(workflow.state, HostedWorkflowState.conflict);
      expect(workflow.expectedRevision, '1');
      expect(workflow.recoveryBytes, [7]);
      await workflow.release();
      await workflow.dispose();
    },
  );

  test('checkout disposed while acquiring releases the late lease', () async {
    final client = _Client();
    final pendingAcquire = Completer<HostedPlanLease>();
    client.acquire = () => pendingAcquire.future;
    final workflow = _coordinator(client);
    final opening = workflow.checkout(_plan);
    await workflow.dispose();
    pendingAcquire.complete(_lease);
    await expectLater(opening, throwsA(isA<StateError>()));
    expect(client.calls, ['acquire:false', 'release']);
    expect(workflow.state, HostedWorkflowState.disposed);
    expect(workflow.lease, isNull);
  });

  test(
    'checkout disposed while downloading cannot install a lease or timer',
    () async {
      final client = _Client();
      final pendingDownload = Completer<HostedPlanDownload>();
      client.download = () => pendingDownload.future;
      final workflow = _coordinator(client);
      final opening = workflow.checkout(_plan);
      await Future<void>.delayed(Duration.zero);
      await workflow.dispose();
      pendingDownload.complete(client.downloadResult);
      await expectLater(opening, throwsA(isA<StateError>()));
      expect(client.calls, ['acquire:false', 'download', 'release']);
      expect(workflow.state, HostedWorkflowState.disposed);
      expect(workflow.lease, isNull);
    },
  );

  test(
    'release is excluded during save, then can detach after completion',
    () async {
      final client = _Client();
      final pendingSave = Completer<HostedPlan>();
      client.save = (_) => pendingSave.future;
      final workflow = _coordinator(client);
      await workflow.checkout(_plan);
      final saving = workflow.save(_Document());
      await expectLater(workflow.release(), throwsA(isA<StateError>()));
      await expectLater(workflow.save(_Document()), throwsA(isA<StateError>()));
      pendingSave.complete(client.saveResult);
      await saving;
      expect(await workflow.release(), isTrue);
      expect(workflow.state, HostedWorkflowState.idle);
      await workflow.dispose();
    },
  );

  test('approved detach proceeds when the lease already expired', () async {
    final client = _Client()
      ..release = () => Future.error(
        const AccountException('expired', code: 'lease-not-held'),
      );
    final workflow = _coordinator(client);
    await workflow.checkout(_plan);
    expect(await workflow.release(), isTrue);
    expect(workflow.lease, isNull);
    expect(workflow.state, HostedWorkflowState.idle);
    await workflow.dispose();
  });

  test(
    'successful late save does not hide lease loss reported by renewal',
    () async {
      final client = _Client();
      final pendingSave = Completer<HostedPlan>();
      client.save = (_) => pendingSave.future;
      client.renew = () => Future.error(
        const AccountException('lease expired', code: 'lease-not-held'),
      );
      client.release = () => Future.error(
        const AccountException('lease expired', code: 'lease-not-held'),
      );
      final workflow = _coordinator(client);
      await workflow.checkout(_plan);
      final saving = workflow.save(_Document());
      await expectLater(workflow.renew(), throwsA(isA<AccountException>()));
      expect(workflow.state, HostedWorkflowState.leaseLost);
      pendingSave.complete(client.saveResult);
      await saving;
      expect(workflow.state, HostedWorkflowState.leaseLost);
      expect(workflow.expectedRevision, '2');
      expect(await workflow.release(), isTrue);
      await workflow.dispose();
    },
  );

  test('a transient renewal failure keeps the writer usable', () async {
    final client = _Client()
      ..renew = () => Future.error(const AccountException('offline'));
    final workflow = _coordinator(client);
    await workflow.checkout(_plan);
    await expectLater(workflow.renew(), throwsA(isA<AccountException>()));
    expect(workflow.state, HostedWorkflowState.ready);
    await workflow.save(_Document());
    expect(client.calls.last, 'save:lease-1:1:7');
    await workflow.dispose();
  });

  test('recover re-acquires a lost lease at the confirmed revision', () async {
    final client = _Client()
      ..renew = () => Future.error(
        const AccountException('expired', code: 'lease-not-held'),
      );
    final workflow = _coordinator(client);
    await workflow.checkout(_plan);
    await expectLater(workflow.renew(), throwsA(isA<AccountException>()));
    expect(workflow.state, HostedWorkflowState.leaseLost);
    await expectLater(workflow.save(_Document()), throwsA(isA<StateError>()));

    client.acquireResult = const HostedPlanLease(
      leaseId: 'lease-2',
      revision: '1',
    );
    await workflow.recover();
    expect(workflow.state, HostedWorkflowState.ready);
    expect(workflow.lease?.leaseId, 'lease-2');
    await workflow.save(_Document());
    expect(client.calls.last, 'save:lease-2:1:7');
    await workflow.dispose();
  });

  test(
    'recover after an unacknowledged save retries on the same lease',
    () async {
      final client = _Client();
      final pendingSave = Completer<HostedPlan>();
      client.save = (_) => pendingSave.future;
      final workflow = _coordinator(
        client,
        saveTimeout: const Duration(milliseconds: 15),
      );
      await workflow.checkout(_plan);
      await expectLater(
        workflow.save(_Document()),
        throwsA(isA<TimeoutException>()),
      );
      client.renewResult = const HostedPlanLease(
        leaseId: 'lease-1',
        revision: '1',
      );
      await workflow.recover();
      expect(workflow.state, HostedWorkflowState.ready);
      expect(
        client.calls.where((call) => call.startsWith('acquire')),
        hasLength(1),
      );
      client.save = null;
      await workflow.save(_Document());
      expect(client.calls.last, 'save:lease-1:1:7');
      await workflow.dispose();
    },
  );

  test('recover refuses a moved revision and the conflict is sticky', () async {
    final client = _Client();
    client.save = (_) => Future.error(const AccountException('timeout'));
    final workflow = _coordinator(client);
    await workflow.checkout(_plan);
    await expectLater(
      workflow.save(_Document()),
      throwsA(isA<AccountException>()),
    );
    // The unacknowledged upload landed, or another writer saved.
    client.renewResult = const HostedPlanLease(
      leaseId: 'lease-1',
      revision: '2',
    );
    await expectLater(
      workflow.recover(),
      throwsA(
        isA<AccountException>().having(
          (error) => error.code,
          'code',
          'revision-conflict',
        ),
      ),
    );
    expect(workflow.state, HostedWorkflowState.conflict);
    expect(workflow.expectedRevision, '1');
    expect(client.calls.last, 'release');

    final calls = client.calls.length;
    client.renewResult = const HostedPlanLease(
      leaseId: 'lease-1',
      revision: '1',
    );
    await expectLater(workflow.recover(), throwsA(isA<AccountException>()));
    expect(
      client.calls,
      hasLength(calls),
      reason: 'no request once conflicted',
    );
    await workflow.dispose();
  });

  test('recover reports a lease held elsewhere and stays lost', () async {
    final client = _Client()
      ..renew = () => Future.error(
        const AccountException('expired', code: 'lease-not-held'),
      );
    final workflow = _coordinator(client);
    await workflow.checkout(_plan);
    await expectLater(workflow.renew(), throwsA(isA<AccountException>()));
    client.acquire = () =>
        Future.error(const AccountException('held', code: 'lease-held'));
    await expectLater(
      workflow.recover(),
      throwsA(
        isA<AccountException>().having((e) => e.code, 'code', 'lease-held'),
      ),
    );
    expect(workflow.state, HostedWorkflowState.leaseLost);
    expect(workflow.lease?.leaseId, 'lease-1');
    await workflow.dispose();
  });

  test('attach keeps the editor baseline when the server moved on', () async {
    final client = _Client()
      ..acquireResult = const HostedPlanLease(
        leaseId: 'lease-1',
        revision: '3',
      );
    final workflow = _coordinator(client);
    expect(await workflow.attach(_plan, baseline: '1'), isFalse);
    expect(workflow.state, HostedWorkflowState.conflict);
    expect(workflow.expectedRevision, '1');
    expect(client.calls, ['acquire:false', 'release']);
    await workflow.dispose();
  });

  test('attach at the matching revision saves without downloading', () async {
    final client = _Client();
    final workflow = _coordinator(client);
    expect(await workflow.attach(_plan, baseline: '1'), isTrue);
    expect(workflow.state, HostedWorkflowState.ready);
    await workflow.save(_Document());
    expect(client.calls, ['acquire:false', 'save:lease-1:1:7']);
    await workflow.dispose();
  });

  test('a lease granted after the request timed out is released', () async {
    final client = _Client();
    final lateAcquire = Completer<HostedPlanLease>();
    client.acquire = () => lateAcquire.future;
    final workflow = HostedWorkflowCoordinator(
      client: client,
      session: _session,
      renewalInterval: const Duration(days: 1),
      requestTimeout: const Duration(milliseconds: 15),
    );
    await expectLater(
      workflow.attach(_plan, baseline: '1'),
      throwsA(isA<TimeoutException>()),
    );
    expect(workflow.lease, isNull);
    lateAcquire.complete(_lease);
    await Future<void>.delayed(Duration.zero);
    expect(client.calls, ['acquire:false', 'release']);
    await workflow.dispose();
  });

  test(
    'a conflicted writer does not resume renewal after a failed release',
    () async {
      final client = _Client()
        ..acquireResult = const HostedPlanLease(
          leaseId: 'lease-1',
          revision: '2',
        )
        ..release = () => Future.error(const AccountException('offline'));
      final workflow = HostedWorkflowCoordinator(
        client: client,
        session: _session,
        renewalInterval: const Duration(milliseconds: 5),
      );
      expect(await workflow.attach(_plan, baseline: '1'), isFalse);
      expect(await workflow.release(bestEffort: false), isFalse);
      await Future<void>.delayed(const Duration(milliseconds: 30));
      expect(client.calls.where((call) => call == 'renew'), isEmpty);
      await workflow.dispose();
    },
  );

  test(
    'saving newer edits after an acknowledged save needs no reconnect',
    () async {
      final client = _Client();
      final pendingSave = Completer<HostedPlan>();
      client.save = (_) => pendingSave.future;
      final workflow = _coordinator(client);
      await workflow.checkout(_plan);
      final document = _Document();
      final saving = workflow.save(document);
      document.generation++;
      pendingSave.complete(client.saveResult);
      expect((await saving).localDocumentClean, isFalse);
      expect(workflow.state, HostedWorkflowState.recoveryRequired);

      client.save = null;
      client.saveResult = HostedPlan(
        id: 'plan-1',
        title: 'Flat',
        revision: '3',
        updatedAt: DateTime.utc(2026),
      );
      expect((await workflow.save(document)).localDocumentClean, isTrue);
      expect(client.calls.where((call) => call == 'renew'), isEmpty);
      expect(
        client.calls.where((call) => call.startsWith('acquire')),
        hasLength(1),
      );
      expect(client.calls.last, 'save:lease-1:2:7');
      await workflow.dispose();
    },
  );

  test(
    'tracks active leases for page-unload release across lifecycle transitions',
    () async {
      final client = _Client();
      final workflow = _coordinator(client);
      await workflow.checkout(_plan);
      expect(client.unloadLeases, {'plan-1:lease-1'});

      // Overlapping checkout of a second plan keeps the second lease registered
      // after the first workflow releases and disposes.
      final secondPlan = HostedPlan(
        id: 'plan-2',
        title: 'Cabin',
        revision: '1',
        updatedAt: DateTime.utc(2026),
      );
      client.acquireResult = const HostedPlanLease(
        leaseId: 'lease-2',
        revision: '1',
        expiresInSeconds: 90,
      );
      final second = _coordinator(client);
      await second.checkout(secondPlan);
      expect(client.unloadLeases, {'plan-1:lease-1', 'plan-2:lease-2'});

      await workflow.release();
      await workflow.dispose();
      expect(client.unloadLeases, {'plan-2:lease-2'});

      // Recovering with a new lease replaces the registered lease ID.
      client.renew = () =>
          Future.error(const AccountException('gone', code: 'lease-not-held'));
      await expectLater(second.renew(), throwsA(isA<AccountException>()));
      expect(client.unloadLeases, isEmpty);

      client.acquireResult = const HostedPlanLease(
        leaseId: 'lease-3',
        revision: '1',
        expiresInSeconds: 90,
      );
      await second.recover();
      expect(client.unloadLeases, {'plan-2:lease-3'});

      await second.dispose();
      expect(client.unloadLeases, isEmpty);
    },
  );

  test('dispose with releaseRemote false cleans up locally without releasing on server', () async {
    final client = _Client();
    final workflow = _coordinator(client);
    await workflow.checkout(_plan);
    expect(client.unloadLeases, {'plan-1:lease-1'});

    await workflow.dispose(releaseRemote: false);
    expect(workflow.state, HostedWorkflowState.disposed);
    expect(client.unloadLeases, isEmpty);
    expect(client.calls, ['acquire:false', 'download']);
  });

  test('releaseWithOutcome distinguishes confirmed, detachedLocally, and failedLeasePreserved', () async {
    // 1. Confirmed release on success.
    final client = _Client();
    final confirmed = _coordinator(client);
    await confirmed.checkout(_plan);
    expect(
      await confirmed.releaseWithOutcome(bestEffort: false),
      HostedLeaseReleaseOutcome.confirmed,
    );
    expect(confirmed.lease, isNull);
    await confirmed.dispose();

    // 2. Transient failure with bestEffort: false preserves lease & saveability.
    final preservedClient = _Client()
      ..release = () => Future.error(const AccountException('offline'));
    final preserved = _coordinator(preservedClient);
    await preserved.checkout(_plan);
    expect(
      await preserved.releaseWithOutcome(bestEffort: false),
      HostedLeaseReleaseOutcome.failedLeasePreserved,
    );
    expect(preserved.lease?.leaseId, 'lease-1');
    expect(preserved.expectedRevision, '1');
    expect(preserved.state, HostedWorkflowState.ready);
    final saved = await preserved.save(_Document());
    expect(saved.revision, '2');
    await preserved.dispose(releaseRemote: false);

    // 3. Transient failure with bestEffort: true returns detachedLocally and
    // clears local lease state so callers know to dispose/clear the workflow.
    final detachedClient = _Client()
      ..release = () => Future.error(const AccountException('offline'));
    final detached = _coordinator(detachedClient);
    await detached.checkout(_plan);
    expect(
      await detached.releaseWithOutcome(bestEffort: true),
      HostedLeaseReleaseOutcome.detachedLocally,
    );
    expect(detached.lease, isNull);
    expect(detached.expectedRevision, isNull);
    expect(detached.state, HostedWorkflowState.idle);
    await detached.dispose(releaseRemote: false);
  });

  test(
    'checkout bounds acquire, download, and cleanup release timeouts',
    () async {
      // Stalled acquireLease times out and releases a late-arriving lease.
      final lateAcquire = Completer<HostedPlanLease>();
      final client1 = _Client()..acquire = () => lateAcquire.future;
      final wf1 = HostedWorkflowCoordinator(
        client: client1,
        session: _session,
        requestTimeout: const Duration(milliseconds: 30),
        saveTimeout: const Duration(milliseconds: 50),
        renewalInterval: const Duration(days: 1),
      );
      await expectLater(wf1.checkout(_plan), throwsA(isA<TimeoutException>()));
      lateAcquire.complete(_lease);
      await Future<void>.delayed(Duration.zero);
      expect(client1.calls, ['acquire:false', 'release']);
      await wf1.dispose();

      // Stalled downloadPlan + stalled cleanup releaseLease both time out cleanly.
      final stalledDownload = Completer<HostedPlanDownload>();
      final stalledRelease = Completer<void>();
      final client2 = _Client();
      client2.download = () => stalledDownload.future;
      client2.release = () => stalledRelease.future;
      final wf2 = HostedWorkflowCoordinator(
        client: client2,
        session: _session,
        requestTimeout: const Duration(milliseconds: 30),
        saveTimeout: const Duration(milliseconds: 40),
        releaseTimeout: const Duration(milliseconds: 30),
        renewalInterval: const Duration(days: 1),
      );
      await expectLater(wf2.checkout(_plan), throwsA(isA<TimeoutException>()));
      expect(wf2.lease, isNull);
      expect(wf2.state, HostedWorkflowState.recoveryRequired);
      await wf2.dispose(releaseRemote: false);
    },
  );

  test(
    'adoptServerRevision advances expectedRevision and rejects non-ready states',
    () async {
      final client = _Client();
      final workflow = _coordinator(client);
      expect(
        () => workflow.adoptServerRevision('2'),
        throwsA(isA<StateError>()),
      );
      await workflow.checkout(_plan);
      expect(workflow.expectedRevision, '1');
      workflow.adoptServerRevision('4');
      expect(workflow.expectedRevision, '4');
      expect(workflow.plan?.revision, '4');
      await workflow.save(_Document());
      expect(client.calls.last, 'save:lease-1:4:7');
      await workflow.dispose();
    },
  );
}
