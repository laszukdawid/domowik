import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/hosted_api.dart';
import 'package:domowik_editor/hosted_live_sync.dart';
import 'package:domowik_editor/hosted_workflow.dart';
import 'package:domowik_editor/level_state.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

const _session = AccountSession(token: 'csrf');

HostedPlan _plan({String revision = '1', String title = 'Flat'}) => HostedPlan(
  id: 'plan-1',
  title: title,
  revision: revision,
  updatedAt: DateTime.utc(2026),
);

Uint8List _bytes(List<int> values) => Uint8List.fromList(values);

class _FakeHostedClient implements HostedPlanClient, UnloadLeaseReleaser {
  final calls = <String>[];
  final unloadLeases = <String>{};

  HostedPlan remotePlan = _plan(revision: '1');
  HostedPlanDownload downloadResult = HostedPlanDownload(
    bytes: _bytes([1, 2, 3]),
    revision: '1',
  );
  HostedPlanLease acquireResult = const HostedPlanLease(
    leaseId: 'lease-1',
    revision: '1',
    expiresInSeconds: 90,
  );
  HostedPlanLease renewResult = const HostedPlanLease(
    leaseId: 'lease-1',
    revision: '1',
    expiresInSeconds: 90,
  );

  Future<HostedPlan> Function()? onGetPlan;
  Future<HostedPlanDownload> Function()? onDownload;
  Future<HostedPlanLease> Function()? onAcquire;
  Future<HostedPlanLease> Function()? onRenew;
  Future<void> Function()? onRelease;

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

  @override
  Future<HostedPlan> getPlan(AccountSession session, String planId) {
    calls.add('getPlan:$planId');
    return onGetPlan?.call() ?? Future.value(remotePlan);
  }

  @override
  Future<HostedPlanDownload> downloadPlan(
    AccountSession session,
    String planId,
  ) {
    calls.add('download:$planId');
    return onDownload?.call() ?? Future.value(downloadResult);
  }

  @override
  Future<HostedPlanLease> acquireLease(
    AccountSession session,
    String planId, {
    bool force = false,
  }) {
    calls.add('acquire:$planId:$force');
    return onAcquire?.call() ?? Future.value(acquireResult);
  }

  @override
  Future<HostedPlanLease> renewLease(
    AccountSession session,
    String planId,
    String leaseId,
  ) {
    calls.add('renew:$planId:$leaseId');
    return onRenew?.call() ?? Future.value(renewResult);
  }

  @override
  Future<void> releaseLease(
    AccountSession session,
    String planId,
    String leaseId,
  ) {
    calls.add('release:$planId:$leaseId');
    return onRelease?.call() ?? Future.value();
  }

  @override
  Future<List<HostedPlan>> listPlans(AccountSession session) =>
      throw UnimplementedError();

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
  Future<HostedPlan> savePlanContent(
    AccountSession session,
    String planId,
    String leaseId,
    String expectedRevision,
    Uint8List bytes,
  ) => throw UnimplementedError();
}

class _TestProtocol extends HostedPlanProtocol {
  _TestProtocol(this.handler);

  final Future<HostedResponse> Function(HostedRequest request) handler;

  @override
  ServerEndpoint get server => ServerEndpoint('https://planner.example');

  @override
  String get leaseMode => 'browser';

  @override
  Map<String, String> credentials(
    AccountSession session, {
    required bool mutation,
  }) => {'Authorization': 'Bearer ${session.token}'};

  @override
  Future<HostedResponse> transport(HostedRequest request) => handler(request);
}

LevelInfo _level(String id, String name, double elevationMm) => LevelInfo(
  id: id,
  name: name,
  elevationMm: elevationMm,
  floorThicknessMm: 200,
  defaultWallHeightMm: 2500,
  defaultCeilingHeightMm: 2500,
);

void main() {
  group('HostedPlanProtocol.getPlan', () {
    test('requests GET /api/v1/plans/{id} and parses HostedPlan', () async {
      HostedRequest? seen;
      final protocol = _TestProtocol((request) async {
        seen = request;
        final payload = utf8.encode(
          jsonEncode({
            'id': 'plan 1',
            'title': 'Studio',
            'revision': '7',
            'updatedAtEpoch': 1770000000,
          }),
        );
        return HostedResponse(200, Uint8List.fromList(payload), (_) => null);
      });

      final plan = await protocol.getPlan(_session, 'plan 1');
      expect(seen?.method, 'GET');
      expect(seen?.url.path, '/api/v1/plans/plan%201');
      expect(plan.id, 'plan 1');
      expect(plan.title, 'Studio');
      expect(plan.revision, '7');
    });
  });

  group('resolveHotReloadActiveLevelId', () {
    final levels = [
      _level('l1', 'Ground Floor', 0),
      _level('l2', 'First Floor', 3000),
      _level('l3', 'Attic', 6000),
    ];

    test('preserves exact previousLevelId when present', () {
      expect(
        resolveHotReloadActiveLevelId(
          levels,
          previousLevelId: 'l2',
          previousLevelName: 'Ground Floor',
        ),
        'l2',
      );
    });

    test('falls back to matching level name when id was removed', () {
      expect(
        resolveHotReloadActiveLevelId(
          levels,
          previousLevelId: 'removed-id',
          previousLevelName: 'First Floor',
        ),
        'l2',
      );
      expect(
        resolveHotReloadActiveLevelId(
          levels,
          previousLevelId: 'removed-id',
          previousLevelName: '  attic ',
        ),
        'l3',
      );
    });

    test('falls back to first level when neither id nor name matches', () {
      expect(
        resolveHotReloadActiveLevelId(
          levels,
          previousLevelId: 'removed-id',
          previousLevelName: 'Basement',
        ),
        'l1',
      );
    });

    test('returns null for empty level list', () {
      expect(
        resolveHotReloadActiveLevelId(
          const [],
          previousLevelId: 'l1',
          previousLevelName: 'Ground Floor',
        ),
        isNull,
      );
    });
  });

  group('HostedWorkflowCoordinator.acquireOrSync', () {
    test(
      'skips download when lease revision matches currentRevision',
      () async {
        final client = _FakeHostedClient()
          ..acquireResult = const HostedPlanLease(
            leaseId: 'lease-2',
            revision: '4',
            expiresInSeconds: 90,
          );
        final workflow = HostedWorkflowCoordinator(
          client: client,
          session: _session,
          renewalInterval: const Duration(days: 1),
        );

        final resumed = await workflow.acquireOrSync(
          _plan(revision: '4'),
          currentRevision: '4',
        );
        expect(resumed.download, isNull);
        expect(resumed.lease.leaseId, 'lease-2');
        expect(workflow.expectedRevision, '4');
        expect(workflow.state, HostedWorkflowState.ready);
        expect(client.calls, ['acquire:plan-1:false']);
        expect(client.unloadLeases, {'plan-1:lease-2'});

        await workflow.dispose();
      },
    );

    test(
      'downloads latest revision when server advanced before acquire',
      () async {
        final client = _FakeHostedClient()
          ..acquireResult = const HostedPlanLease(
            leaseId: 'lease-3',
            revision: '6',
            expiresInSeconds: 90,
          )
          ..downloadResult = HostedPlanDownload(
            bytes: _bytes([9, 8, 7]),
            revision: '6',
          );
        final workflow = HostedWorkflowCoordinator(
          client: client,
          session: _session,
          renewalInterval: const Duration(days: 1),
        );

        final resumed = await workflow.acquireOrSync(
          _plan(revision: '4'),
          currentRevision: '4',
        );
        expect(resumed.download, isNotNull);
        expect(resumed.download!.bytes, [9, 8, 7]);
        expect(resumed.download!.revision, '6');
        expect(resumed.plan.revision, '6');
        expect(workflow.expectedRevision, '6');
        expect(workflow.state, HostedWorkflowState.ready);
        expect(client.calls, ['acquire:plan-1:false', 'download:plan-1']);

        await workflow.dispose();
      },
    );

    test(
      'releases lease and throws conflict if download revision disagrees',
      () async {
        final client = _FakeHostedClient()
          ..acquireResult = const HostedPlanLease(
            leaseId: 'lease-3',
            revision: '6',
            expiresInSeconds: 90,
          )
          ..downloadResult = HostedPlanDownload(
            bytes: _bytes([9]),
            revision: '7',
          );
        final workflow = HostedWorkflowCoordinator(
          client: client,
          session: _session,
          renewalInterval: const Duration(days: 1),
        );

        await expectLater(
          workflow.acquireOrSync(_plan(revision: '4'), currentRevision: '4'),
          throwsA(
            isA<AccountException>().having(
              (e) => e.code,
              'code',
              'revision-conflict',
            ),
          ),
        );
        expect(client.calls, [
          'acquire:plan-1:false',
          'download:plan-1',
          'release:plan-1:lease-3',
        ]);
        expect(workflow.lease, isNull);
        expect(workflow.state, HostedWorkflowState.conflict);

        await workflow.dispose();
      },
    );
  });

  group('HostedLiveSyncController', () {
    test('entering on dirty plan saves first, tracks saved revision, and releases lease', () async {
      final client = _FakeHostedClient();
      final controller = HostedLiveSyncController(
        pollInterval: const Duration(days: 1),
      );
      addTearDown(controller.dispose);

      var currentRev = '1';
      final events = <String>[];
      final entered = await controller.enter(
        client: client,
        session: _session,
        plan: _plan(revision: '1'),
        readCurrentRevision: () => currentRev,
        isDirty: true,
        saveBeforeObserve: () async {
          events.add('save');
          currentRev = '2';
          return true;
        },
        releaseLease: () async {
          events.add('release');
          return true;
        },
        onRemoteRevision: (_) async => true,
      );

      expect(entered, isTrue);
      expect(events, ['save', 'release']);
      expect(controller.phase, HostedLiveSyncPhase.observing);
      expect(controller.currentRevision, '2');
      expect(controller.isActive, isTrue);
    });

    test(
      'entering aborts cleanly without releasing lease when save fails',
      () async {
        final client = _FakeHostedClient();
        final controller = HostedLiveSyncController(
          pollInterval: const Duration(days: 1),
        );
        addTearDown(controller.dispose);

        var released = false;
        final entered = await controller.enter(
          client: client,
          session: _session,
          plan: _plan(revision: '1'),
          readCurrentRevision: () => '1',
          isDirty: true,
          saveBeforeObserve: () async => false,
          releaseLease: () async {
            released = true;
            return true;
          },
          onRemoteRevision: (_) async => true,
        );

        expect(entered, isFalse);
        expect(released, isFalse);
        expect(controller.phase, HostedLiveSyncPhase.idle);
        expect(controller.isActive, isFalse);
      },
    );

    test('polling detects revision advances and enforces non-overlapping in-flight guard', () async {
      final client = _FakeHostedClient();
      final controller = HostedLiveSyncController(
        pollInterval: const Duration(days: 1),
      );
      addTearDown(controller.dispose);

      final updates = <HostedLiveSyncUpdate>[];
      await controller.enter(
        client: client,
        session: _session,
        plan: _plan(revision: '1'),
        readCurrentRevision: () => '1',
        isDirty: false,
        saveBeforeObserve: () async => true,
        releaseLease: () async => true,
        onRemoteRevision: (update) async {
          updates.add(update);
          return true;
        },
      );

      // Hold the first poll in flight and try triggering overlapping polls.
      final firstPoll = Completer<HostedPlan>();
      client.onGetPlan = () => firstPoll.future;
      client.downloadResult = HostedPlanDownload(
        bytes: _bytes([4, 5]),
        revision: '2',
      );

      final p1 = controller.pollOnce();
      expect(controller.isPollInFlight, isTrue);
      final p2 = controller.pollOnce();
      final p3 = controller.pollOnce();
      expect(await p2, isFalse);
      expect(await p3, isFalse);
      expect(
        client.calls.where((c) => c.startsWith('getPlan:')),
        hasLength(1),
        reason: 'in-flight guard blocks overlapping poll requests',
      );

      firstPoll.complete(_plan(revision: '2'));
      expect(await p1, isTrue);
      expect(controller.isPollInFlight, isFalse);
      expect(controller.currentRevision, '2');
      expect(updates, hasLength(1));
      expect(updates.single.revision, '2');
      expect(updates.single.download.bytes, [4, 5]);

      // Unchanged revision triggers no download.
      client.onGetPlan = null;
      client.remotePlan = _plan(revision: '2');
      expect(await controller.pollOnce(), isFalse);
      expect(
        client.calls.where((c) => c.startsWith('download:')),
        hasLength(1),
      );
    });

    test(
      'stop ignores late in-flight poll completion and cancels further updates',
      () async {
        final client = _FakeHostedClient();
        final controller = HostedLiveSyncController(
          pollInterval: const Duration(days: 1),
        );
        addTearDown(controller.dispose);

        final updates = <HostedLiveSyncUpdate>[];
        await controller.enter(
          client: client,
          session: _session,
          plan: _plan(revision: '1'),
          readCurrentRevision: () => '1',
          isDirty: false,
          saveBeforeObserve: () async => true,
          releaseLease: () async => true,
          onRemoteRevision: (update) async {
            updates.add(update);
            return true;
          },
        );

        final pendingGet = Completer<HostedPlan>();
        client.onGetPlan = () => pendingGet.future;
        final poll = controller.pollOnce();

        controller.stop();
        expect(controller.phase, HostedLiveSyncPhase.idle);

        pendingGet.complete(_plan(revision: '9'));
        expect(await poll, isFalse);
        expect(updates, isEmpty);
        expect(client.calls.where((c) => c.startsWith('download:')), isEmpty);
      },
    );

    test('resume catches revision jump between last poll and lease acquire before returning', () async {
      final client = _FakeHostedClient()
        ..acquireResult = const HostedPlanLease(
          leaseId: 'lease-resumed',
          revision: '3',
          expiresInSeconds: 90,
        )
        ..downloadResult = HostedPlanDownload(
          bytes: _bytes([3, 3, 3]),
          revision: '3',
        );
      final controller = HostedLiveSyncController(
        pollInterval: const Duration(days: 1),
      );
      addTearDown(controller.dispose);

      await controller.enter(
        client: client,
        session: _session,
        plan: _plan(revision: '2'),
        readCurrentRevision: () => '2',
        isDirty: false,
        saveBeforeObserve: () async => true,
        releaseLease: () async => true,
        onRemoteRevision: (_) async => true,
      );

      final appliedRevisions = <String>[];
      final outcome = await controller.resume(
        createWorkflow: (c, s) => HostedWorkflowCoordinator(
          client: c,
          session: s,
          renewalInterval: const Duration(days: 1),
        ),
        applyLatestRevision: (update) async {
          appliedRevisions.add(update.revision);
          return true;
        },
      );

      expect(outcome, isNotNull);
      expect(outcome!.revisionAdvanced, isTrue);
      expect(appliedRevisions, ['3']);
      expect(outcome.workflow.expectedRevision, '3');
      expect(outcome.workflow.state, HostedWorkflowState.ready);
      expect(controller.phase, HostedLiveSyncPhase.idle);
      await outcome.workflow.dispose();
    });

    test(
      'resume stays safely in observing mode when lease is held by assistant',
      () async {
        final client = _FakeHostedClient()
          ..onAcquire = () =>
              Future.error(const AccountException('busy', code: 'lease-held'));
        final controller = HostedLiveSyncController(
          pollInterval: const Duration(days: 1),
        );
        addTearDown(controller.dispose);

        await controller.enter(
          client: client,
          session: _session,
          plan: _plan(revision: '2'),
          readCurrentRevision: () => '2',
          isDirty: false,
          saveBeforeObserve: () async => true,
          releaseLease: () async => true,
          onRemoteRevision: (_) async => true,
        );

        await expectLater(
          controller.resume(
            createWorkflow: (c, s) => HostedWorkflowCoordinator(
              client: c,
              session: s,
              renewalInterval: const Duration(days: 1),
            ),
            applyLatestRevision: (_) async => true,
          ),
          throwsA(
            isA<AccountException>().having((e) => e.code, 'code', 'lease-held'),
          ),
        );
        expect(controller.phase, HostedLiveSyncPhase.observing);
        expect(controller.currentRevision, '2');
      },
    );

    test('resume does not hang when download fails and releaseLease cleanup stalls', () async {
      final stalledRelease = Completer<void>();
      final client = _FakeHostedClient()
        ..acquireResult = const HostedPlanLease(
          leaseId: 'lease-stalled',
          revision: '5',
          expiresInSeconds: 90,
        );
      client.onDownload = () => Future.error(
        const AccountException('download failed', code: 'network-error'),
      );
      client.onRelease = () => stalledRelease.future;
      final controller = HostedLiveSyncController(
        pollInterval: const Duration(days: 1),
      );
      addTearDown(controller.dispose);

      await controller.enter(
        client: client,
        session: _session,
        plan: _plan(revision: '2'),
        readCurrentRevision: () => '2',
        isDirty: false,
        saveBeforeObserve: () async => true,
        releaseLease: () async => true,
        onRemoteRevision: (_) async => true,
      );

      await expectLater(
        controller
            .resume(
              createWorkflow: (c, s) => HostedWorkflowCoordinator(
                client: c,
                session: s,
                requestTimeout: const Duration(milliseconds: 40),
                saveTimeout: const Duration(milliseconds: 80),
                releaseTimeout: const Duration(milliseconds: 40),
                renewalInterval: const Duration(days: 1),
              ),
              applyLatestRevision: (_) async => true,
            )
            .timeout(const Duration(seconds: 2)),
        throwsA(
          isA<AccountException>().having(
            (e) => e.code,
            'code',
            'network-error',
          ),
        ),
      );
      expect(controller.phase, HostedLiveSyncPhase.observing);
      expect(controller.currentRevision, '2');
    });

    test('suspend cancels in-flight polls and restore resumes observation with callbacks intact', () async {
      final client = _FakeHostedClient();
      final controller = HostedLiveSyncController(
        pollInterval: const Duration(days: 1),
      );
      addTearDown(controller.dispose);

      final updates = <HostedLiveSyncUpdate>[];
      final errors = <Object>[];
      await controller.enter(
        client: client,
        session: _session,
        plan: _plan(revision: '1'),
        readCurrentRevision: () => '1',
        isDirty: false,
        saveBeforeObserve: () async => true,
        releaseLease: () async => true,
        onRemoteRevision: (u) async {
          updates.add(u);
          return true;
        },
        onPollError: errors.add,
      );

      final pendingGet = Completer<HostedPlan>();
      client.onGetPlan = () => pendingGet.future;
      final inFlight = controller.pollOnce();

      final suspension = controller.suspend();
      expect(suspension, isNotNull);
      expect(controller.phase, HostedLiveSyncPhase.idle);

      // Late poll completion must be ignored while suspended.
      pendingGet.complete(_plan(revision: '2'));
      expect(await inFlight, isFalse);
      expect(updates, isEmpty);

      // Restore observation and verify both error callback and updates work.
      controller.restore(suspension!);
      expect(controller.phase, HostedLiveSyncPhase.observing);
      expect(controller.currentRevision, '1');

      client.onGetPlan = () => Future.error(const AccountException('offline'));
      expect(await controller.pollOnce(), isFalse);
      expect(errors, hasLength(1));

      client.onGetPlan = null;
      client.remotePlan = _plan(revision: '2');
      client.downloadResult = HostedPlanDownload(
        bytes: _bytes([7, 8]),
        revision: '2',
      );
      expect(await controller.pollOnce(), isTrue);
      expect(updates, hasLength(1));
      expect(updates.single.revision, '2');
    });

    test('suspend while resuming captures restorable observer and releases cancelled late lease', () async {
      final pendingAcquire = Completer<HostedPlanLease>();
      final client = _FakeHostedClient()
        ..onAcquire = () => pendingAcquire.future;
      final controller = HostedLiveSyncController(
        pollInterval: const Duration(days: 1),
      );
      addTearDown(controller.dispose);

      await controller.enter(
        client: client,
        session: _session,
        plan: _plan(revision: '1'),
        readCurrentRevision: () => '1',
        isDirty: false,
        saveBeforeObserve: () async => true,
        releaseLease: () async => true,
        onRemoteRevision: (_) async => true,
      );

      final resumeFuture = controller.resume(
        createWorkflow: (c, s) => HostedWorkflowCoordinator(
          client: c,
          session: s,
          renewalInterval: const Duration(days: 1),
        ),
        applyLatestRevision: (_) async => true,
      );
      expect(controller.phase, HostedLiveSyncPhase.resuming);

      // Suspending during resume must capture the observer snapshot.
      final suspension = controller.suspend();
      expect(suspension, isNotNull);
      expect(suspension!.plan.id, 'plan-1');
      expect(suspension.currentRevision, '1');
      expect(controller.phase, HostedLiveSyncPhase.idle);

      // Restore observation and resolve the superseded acquireLease: it must
      // release the late lease and leave restored observation untouched.
      controller.restore(suspension);
      expect(controller.phase, HostedLiveSyncPhase.observing);
      pendingAcquire.complete(
        const HostedPlanLease(
          leaseId: 'late-lease',
          revision: '1',
          expiresInSeconds: 90,
        ),
      );
      expect(await resumeFuture, isNull);
      expect(controller.phase, HostedLiveSyncPhase.observing);
      expect(client.calls, contains('release:plan-1:late-lease'));
    });

    test('preserves viewOnly/lockedElsewhere reason across suspend/restore and forwards force on resume', () async {
      final client = _FakeHostedClient()
        ..remotePlan = _plan(revision: '2')
        ..acquireResult = const HostedPlanLease(
          leaseId: 'lease-2',
          revision: '2',
          expiresInSeconds: 90,
        )
        ..downloadResult = HostedPlanDownload(
          bytes: _bytes([4, 5, 6]),
          revision: '2',
        );
      final controller = HostedLiveSyncController(
        pollInterval: const Duration(days: 1),
      );
      addTearDown(controller.dispose);

      controller.startObservingDetached(
        client: client,
        session: _session,
        plan: _plan(revision: '1'),
        currentRevision: '1',
        reason: HostedObserveReason.viewOnly,
        onRemoteRevision: (_) async => true,
      );
      expect(controller.reason, HostedObserveReason.viewOnly);

      controller.markLockedElsewhere();
      expect(controller.reason, HostedObserveReason.lockedElsewhere);

      final suspension = controller.suspend();
      expect(suspension, isNotNull);
      expect(suspension!.reason, HostedObserveReason.lockedElsewhere);
      controller.restore(suspension);
      expect(controller.reason, HostedObserveReason.lockedElsewhere);

      final appliedRevisions = <String>[];
      final outcome = await controller.resume(
        force: true,
        createWorkflow: (c, s) => HostedWorkflowCoordinator(
          client: c,
          session: s,
          renewalInterval: const Duration(days: 1),
        ),
        applyLatestRevision: (update) async {
          appliedRevisions.add(update.revision);
          return true;
        },
      );
      expect(outcome, isNotNull);
      expect(client.calls, contains('acquire:plan-1:true'));
      expect(appliedRevisions, ['2']);
      expect(controller.phase, HostedLiveSyncPhase.idle);
      await outcome!.workflow.dispose();
    });

    test(
      'same-revision resume checks isStillCurrent before clearing observation',
      () async {
        final pendingAcquire = Completer<HostedPlanLease>();
        final client = _FakeHostedClient()
          ..onAcquire = () => pendingAcquire.future;
        final controller = HostedLiveSyncController(
          pollInterval: const Duration(days: 1),
        );
        addTearDown(controller.dispose);

        controller.startObservingDetached(
          client: client,
          session: _session,
          plan: _plan(revision: '1'),
          currentRevision: '1',
          reason: HostedObserveReason.lockedElsewhere,
          onRemoteRevision: (_) async => true,
        );

        var stillCurrent = true;
        final resumeFuture = controller.resume(
          force: true,
          isStillCurrent: () => stillCurrent,
          createWorkflow: (c, s) => HostedWorkflowCoordinator(
            client: c,
            session: s,
            renewalInterval: const Duration(days: 1),
          ),
          applyLatestRevision: (_) async => true,
        );
        expect(controller.phase, HostedLiveSyncPhase.resuming);

        // Session goes stale before the same-revision acquire completes.
        stillCurrent = false;
        pendingAcquire.complete(
          const HostedPlanLease(
            leaseId: 'stale-takeover-lease',
            revision: '1',
            expiresInSeconds: 90,
          ),
        );
        expect(await resumeFuture, isNull);
        expect(client.calls, contains('release:plan-1:stale-takeover-lease'));
      },
    );

    test(
      'HTTP 401 on poll stops observation immediately instead of retrying',
      () async {
        final client = _FakeHostedClient()
          ..onGetPlan = () => Future.error(
            const AccountException(
              'session expired',
              statusCode: 401,
              code: 'unauthenticated',
            ),
          );
        final controller = HostedLiveSyncController(
          pollInterval: const Duration(milliseconds: 20),
        );
        addTearDown(controller.dispose);

        Object? seenError;
        controller.startObservingDetached(
          client: client,
          session: _session,
          plan: _plan(revision: '1'),
          currentRevision: '1',
          reason: HostedObserveReason.lockedElsewhere,
          onRemoteRevision: (_) async => true,
          onPollError: (err) => seenError = err,
        );

        expect(await controller.pollOnce(), isFalse);
        expect(controller.phase, HostedLiveSyncPhase.idle);
        expect(controller.isActive, isFalse);
        expect(seenError, isA<AccountException>());
        final callsAfter401 = client.calls
            .where((c) => c.startsWith('getPlan:'))
            .length;
        await Future<void>.delayed(const Duration(milliseconds: 80));
        expect(
          client.calls.where((c) => c.startsWith('getPlan:')).length,
          callsAfter401,
        );
      },
    );
  });

  group('HostedLiveSyncPill widget', () {
    testWidgets('renders idle toggle and active observer pill with Resume', (
      tester,
    ) async {
      var entered = 0;
      var resumed = 0;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: HostedLiveSyncPill(
              phase: HostedLiveSyncPhase.idle,
              revision: '2',
              onEnterLiveSync: () => entered++,
              onResumeEditing: () => resumed++,
            ),
          ),
        ),
      );
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsOneWidget);
      expect(find.text('AI live sync'), findsOneWidget);
      expect(
        tester
            .getSize(find.byKey(const ValueKey('ai-live-sync-toggle')))
            .height,
        greaterThanOrEqualTo(HostedLiveSyncPill.minHitTargetHeight),
      );
      await tester.tap(find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(entered, 1);

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: HostedLiveSyncPill(
              phase: HostedLiveSyncPhase.observing,
              revision: '5',
              onEnterLiveSync: () => entered++,
              onResumeEditing: () => resumed++,
            ),
          ),
        ),
      );
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsOneWidget,
      );
      expect(
        find.byKey(const ValueKey('ai-live-sync-indicator')),
        findsOneWidget,
      );
      expect(find.text('AI live sync · rev 5'), findsOneWidget);
      expect(find.text('Resume editing'), findsOneWidget);
      expect(
        tester
            .getSize(find.byKey(const ValueKey('ai-live-sync-resume')))
            .height,
        greaterThanOrEqualTo(HostedLiveSyncPill.minHitTargetHeight),
      );
      await tester.tap(find.byKey(const ValueKey('ai-live-sync-resume')));
      expect(resumed, 1);
    });

    testWidgets(
      'renders view-only Edit plan and locked-elsewhere Take over controls with >= 44px targets',
      (tester) async {
        var resumed = 0;
        var takenOver = 0;
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: HostedLiveSyncPill(
                phase: HostedLiveSyncPhase.observing,
                reason: HostedObserveReason.viewOnly,
                revision: '3',
                onEnterLiveSync: () {},
                onResumeEditing: () => resumed++,
                onTakeOverEditing: () => takenOver++,
              ),
            ),
          ),
        );
        expect(find.text('View only · rev 3'), findsOneWidget);
        expect(find.text('Edit plan'), findsOneWidget);
        expect(
          tester
              .getSize(find.byKey(const ValueKey('ai-live-sync-resume')))
              .height,
          greaterThanOrEqualTo(HostedLiveSyncPill.minHitTargetHeight),
        );
        await tester.tap(find.byKey(const ValueKey('ai-live-sync-resume')));
        expect(resumed, 1);
        expect(takenOver, 0);

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: HostedLiveSyncPill(
                phase: HostedLiveSyncPhase.observing,
                reason: HostedObserveReason.lockedElsewhere,
                revision: '3',
                onEnterLiveSync: () {},
                onResumeEditing: () => resumed++,
                onTakeOverEditing: () => takenOver++,
              ),
            ),
          ),
        );
        expect(find.text('Editing elsewhere · rev 3'), findsOneWidget);
        expect(find.text('Take over'), findsOneWidget);
        expect(
          tester
              .getSize(find.byKey(const ValueKey('ai-live-sync-takeover')))
              .height,
          greaterThanOrEqualTo(HostedLiveSyncPill.minHitTargetHeight),
        );
        await tester.tap(find.byKey(const ValueKey('ai-live-sync-takeover')));
        expect(takenOver, 1);
      },
    );

    testWidgets(
      'preserves >= 44px Resume hit target and truncates long revision cleanly at 200% text scale',
      (tester) async {
        var resumed = 0;
        await tester.pumpWidget(
          MaterialApp(
            home: MediaQuery(
              data: const MediaQueryData(textScaler: TextScaler.linear(2.0)),
              child: Scaffold(
                body: Center(
                  child: SizedBox(
                    width: 260,
                    child: HostedLiveSyncPill(
                      phase: HostedLiveSyncPhase.observing,
                      revision: '2026-12-24-very-long-revision-identifier-9999',
                      compact: true,
                      hasError: true,
                      onEnterLiveSync: () {},
                      onResumeEditing: () => resumed++,
                    ),
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull);
        final resumeSize = tester.getSize(
          find.byKey(const ValueKey('ai-live-sync-resume')),
        );
        expect(resumeSize.height, greaterThanOrEqualTo(44.0));
        expect(resumeSize.width, greaterThanOrEqualTo(44.0));
        await tester.tap(find.byKey(const ValueKey('ai-live-sync-resume')));
        expect(resumed, 1);
      },
    );
  });
}
