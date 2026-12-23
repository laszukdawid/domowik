import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/camera_3d.dart';
import 'package:domowik_editor/core/domowik_core.dart' show DomowikCore;
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/editor_shell.dart';
import 'package:domowik_editor/file_workflows.dart';
import 'package:domowik_editor/hosted_live_sync.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/plan_session.dart';
import 'package:domowik_editor/plan_viewport.dart';
import 'package:domowik_editor/three_d_view.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

const _accountSession = AccountSession(token: 'csrf');

class _LiveSyncHostedClient implements AccountClient, HostedPlanClient {
  _LiveSyncHostedClient(this.seedBytes);

  final Uint8List seedBytes;
  final plans = <String, HostedPlan>{};
  final packages = <String, Uint8List>{};
  final calls = <String>[];
  String? failSaveCode;
  String? failAcquireCode;
  String? failRenewCode;
  int _nextId = 1;

  @override
  ServerEndpoint get server => ServerEndpoint('https://planner.example');

  @override
  bool get signInLeavesEditor => true;

  HostedPlan addPlan(String title, Uint8List bytes, {String revision = '1'}) {
    final id = 'hosted-${_nextId++}';
    final plan = HostedPlan(
      id: id,
      title: title,
      revision: revision,
      updatedAt: DateTime.utc(2026),
    );
    plans[id] = plan;
    packages[id] = Uint8List.fromList(bytes);
    return plan;
  }

  void pushRemoteRevision(
    String planId,
    Uint8List bytes, {
    required String revision,
    String? title,
  }) {
    final existing = plans[planId]!;
    plans[planId] = HostedPlan(
      id: existing.id,
      title: title ?? existing.title,
      revision: revision,
      updatedAt: DateTime.utc(2026),
    );
    packages[planId] = Uint8List.fromList(bytes);
  }

  @override
  Future<AccountSession?> restore() async => _accountSession;

  @override
  Future<AccountSession?> signIn() async => _accountSession;

  @override
  Future<void> signOut(AccountSession session) async {}

  @override
  Future<AccountProfile> profile(AccountSession session) async =>
      AccountProfile(
        email: 'person@example.test',
        plans: plans.values.toList(),
      );

  @override
  Future<List<HostedPlan>> listPlans(AccountSession session) async {
    calls.add('list');
    return plans.values.toList();
  }

  @override
  Future<HostedPlan> getPlan(AccountSession session, String planId) async {
    calls.add('get:$planId');
    return plans[planId]!;
  }

  @override
  Future<HostedPlan> createPlan(AccountSession session, String title) async {
    calls.add('create:$title');
    return addPlan(title, seedBytes);
  }

  @override
  Future<HostedPlan> renamePlan(
    AccountSession session,
    String planId,
    String title,
  ) async {
    calls.add('rename:$planId:$title');
    final existing = plans[planId]!;
    final renamed = HostedPlan(
      id: existing.id,
      title: title,
      revision: existing.revision,
      updatedAt: DateTime.utc(2026),
    );
    plans[planId] = renamed;
    return renamed;
  }

  @override
  Future<void> deletePlan(AccountSession session, String planId) async {
    calls.add('delete:$planId');
    plans.remove(planId);
    packages.remove(planId);
  }

  @override
  Future<HostedPlan> importPlan(
    AccountSession session,
    String title,
    Uint8List bytes,
  ) async {
    calls.add('import:$title');
    return addPlan(title, bytes);
  }

  @override
  Future<HostedPlanLease> acquireLease(
    AccountSession session,
    String planId, {
    bool force = false,
  }) async {
    calls.add('acquire:$planId:$force');
    final code = failAcquireCode;
    failAcquireCode = null;
    if (code != null) {
      throw AccountException('another writer holds this plan', code: code);
    }
    return HostedPlanLease(
      leaseId: 'lease-$planId-${calls.length}',
      revision: plans[planId]!.revision,
      expiresInSeconds: 90,
    );
  }

  @override
  Future<HostedPlanLease> renewLease(
    AccountSession session,
    String planId,
    String leaseId,
  ) async {
    calls.add('renew:$planId');
    final code = failRenewCode;
    if (code != null) throw AccountException('lease expired', code: code);
    return HostedPlanLease(
      leaseId: leaseId,
      revision: plans[planId]!.revision,
      expiresInSeconds: 90,
    );
  }

  @override
  Future<void> releaseLease(
    AccountSession session,
    String planId,
    String leaseId,
  ) async {
    calls.add('release:$planId');
  }

  @override
  Future<HostedPlanDownload> downloadPlan(
    AccountSession session,
    String planId,
  ) async {
    calls.add('download:$planId');
    final plan = plans[planId]!;
    return HostedPlanDownload(
      bytes: Uint8List.fromList(packages[planId]!),
      revision: plan.revision,
    );
  }

  @override
  Future<HostedPlan> savePlanContent(
    AccountSession session,
    String planId,
    String leaseId,
    String expectedRevision,
    Uint8List bytes,
  ) async {
    calls.add('save:$planId:$expectedRevision');
    final code = failSaveCode;
    failSaveCode = null;
    if (code != null) {
      throw AccountException('write failed', code: code);
    }
    final nextRev = '${int.parse(expectedRevision) + 1}';
    final updated = HostedPlan(
      id: planId,
      title: plans[planId]!.title,
      revision: nextRev,
      updatedAt: DateTime.utc(2026),
    );
    plans[planId] = updated;
    packages[planId] = Uint8List.fromList(bytes);
    return updated;
  }
}

class _NoopDialogs implements FileDialogs {
  @override
  Future<PlanSource?> openPlan() async => null;

  @override
  Future<PlanTarget?> savePlan(String suggestedName) async => null;

  @override
  void setCloseHandler(Future<bool> Function()? handler) {}
}

/// Builds a `.domo` package using the real Rust core with custom levels/walls.
Uint8List _buildPackage(
  FfiCore core, {
  required List<({String id, String name, double elevationMm})> extraLevels,
  required List<({String id, String levelId, Offset startMm, Offset endMm})>
  walls,
}) {
  final opened = core.createDefault();
  final handle = opened.handle;
  try {
    final doc = jsonDecode(core.snapshot(handle).text!) as Map<String, Object?>;
    final groundId =
        ((doc['levels'] as List).first as Map<String, Object?>)['id'] as String;
    var opCounter = 1;
    String nextOpId() =>
        '01950000-0000-7000-8000-${(0x900000000000 + opCounter++).toRadixString(16).padLeft(12, '0')}';
    final ops = <Map<String, Object?>>[
      for (final level in extraLevels)
        {
          'operationId': nextOpId(),
          'entityId': level.id,
          'kind': 'createEntity',
          'entity': {
            'type': 'level',
            'id': level.id,
            'name': level.name,
            'elevationMm': level.elevationMm,
            'floorThicknessMm': 200.0,
            'defaultWallHeightMm': 2500.0,
            'defaultCeilingHeightMm': 2500.0,
          },
        },
      for (final wall in walls)
        {
          'operationId': nextOpId(),
          'entityId': wall.id,
          'kind': 'createEntity',
          'entity': {
            'type': 'wall',
            'id': wall.id,
            'levelId': wall.levelId == 'GROUND' ? groundId : wall.levelId,
            'startMm': [wall.startMm.dx, wall.startMm.dy],
            'endMm': [wall.endMm.dx, wall.endMm.dy],
            'thicknessMm': 200.0,
            'heightMm': 2500.0,
          },
        },
    ];
    if (ops.isNotEmpty) {
      final reply = core.execute(handle, jsonEncode({'operations': ops}));
      expect(reply.succeeded, isTrue, reason: core.lastError(handle));
    }
    return core.encode(handle).bytes!;
  } finally {
    core.close(handle);
  }
}

class _FakeSceneCore extends Fake implements DomowikCore {
  _FakeSceneCore(this.sceneByHandle);

  final Map<int, Map<String, Object?>> sceneByHandle;

  @override
  Future<Object?> assetsInBackground(
    int handle,
    Map<String, Object?> request,
  ) async => sceneByHandle[handle]!;
}

void main() {
  late Bridge bridge;
  late FfiCore core;
  late _LiveSyncHostedClient client;
  late Uint8List seedBytes;

  setUp(() {
    final suffix = Platform.isMacOS ? 'dylib' : 'so';
    bridge = Bridge.fromLibrary(
      DynamicLibrary.open(
        File('target/release/libdomowik_bridge.$suffix').absolute.path,
      ),
    );
    core = FfiCore(bridge);
    final opened = core.createDefault();
    seedBytes = core.encode(opened.handle).bytes!;
    core.close(opened.handle);
    client = _LiveSyncHostedClient(seedBytes);
  });

  Future<void> start(
    WidgetTester tester, {
    Duration pollInterval = const Duration(milliseconds: 200),
    Size surfaceSize = const Size(1200, 850),
  }) async {
    await tester.binding.setSurfaceSize(surfaceSize);
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      MaterialApp(
        home: PlanPage(
          bridgeLoader: () => FfiCore(bridge),
          accountClient: client,
          fileDialogs: _NoopDialogs(),
          liveSyncPollInterval: pollInterval,
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(bridge.openPlans(), 1);
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox.shrink());
      expect(bridge.openPlans(), 0);
      expect(bridge.outstandingBuffers(), 0);
    });
  }

  Future<void> tap(WidgetTester tester, Finder finder) async {
    await tester.tap(finder);
    await tester.pumpAndSettle();
  }

  Future<void> openHosted(WidgetTester tester, HostedPlan plan) async {
    await tap(tester, find.byKey(const ValueKey('plan-file-menu')));
    await tap(tester, find.byKey(const ValueKey('plan-menu-open-online')));
    await tap(tester, find.byKey(ValueKey('online-open-${plan.id}')));
    await tester.pumpAndSettle();
  }

  PlanPainter readPainter(WidgetTester tester) {
    final paint = tester.widget<CustomPaint>(
      find.byWidgetPredicate(
        (w) => w is CustomPaint && w.painter is PlanPainter,
      ),
    );
    return paint.painter! as PlanPainter;
  }

  Future<void> drawWall(WidgetTester tester, {double y = 160}) async {
    await tap(tester, find.byKey(const ValueKey('wall-chain-tool')));
    final canvas = find.byWidgetPredicate(
      (w) => w is CustomPaint && w.painter is PlanPainter,
    );
    await tester.dragFrom(
      tester.getTopLeft(canvas) + Offset(120, y),
      const Offset(220, 0),
    );
    await tester.pumpAndSettle();
    await tap(tester, find.byKey(const ValueKey('select-tool')));
  }

  testWidgets(
    'entering AI live sync saves dirty edits first, releases lease, and fails cleanly when save fails',
    (tester) async {
      await start(tester);
      // Local/offline plan does not show AI live sync toggle.
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsNothing);

      final plan = client.addPlan('Live Apt', seedBytes);
      await openHosted(tester, plan);
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsOneWidget);

      await drawWall(tester);
      expect(readPainter(tester).walls, hasLength(1));

      // If saving fails when entering AI live sync, stay in normal editing mode
      // and never release the writer lease.
      client.failSaveCode = 'service-busy';
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsOneWidget);
      expect(client.calls.where((c) => c == 'release:${plan.id}'), isEmpty);

      // Now allow save to succeed: saves to rev 2, releases lease, and enters
      // AI live sync showing rev 2.
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(client.calls, contains('save:${plan.id}:1'));
      expect(client.calls, contains('release:${plan.id}'));
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsOneWidget,
      );
      expect(find.text('AI live sync · rev 2'), findsOneWidget);
      expect(find.byKey(const ValueKey('ai-live-sync-resume')), findsOneWidget);
    },
  );

  testWidgets(
    'live polling hot-reloads remote revisions while preserving active floor (id + name fallback) and 2D viewport, and resume syncs revision jumps',
    (tester) async {
      const level2Id = '01950000-0000-7000-8000-000000000002';
      const level2ReplacementId = '01950000-0000-7000-8000-000000000022';
      const wallA = '01950000-0000-7000-8000-000000000101';
      const wallB = '01950000-0000-7000-8000-000000000102';
      const wallC = '01950000-0000-7000-8000-000000000103';
      const wallD = '01950000-0000-7000-8000-000000000104';

      final rev1Bytes = _buildPackage(
        core,
        extraLevels: const [
          (id: level2Id, name: 'Upper Floor', elevationMm: 3000.0),
        ],
        walls: const [
          (
            id: wallA,
            levelId: level2Id,
            startMm: Offset(0, 0),
            endMm: Offset(4000, 0),
          ),
        ],
      );
      final rev2Bytes = _buildPackage(
        core,
        extraLevels: const [
          (id: level2Id, name: 'Upper Floor', elevationMm: 3000.0),
        ],
        walls: const [
          (
            id: wallA,
            levelId: level2Id,
            startMm: Offset(0, 0),
            endMm: Offset(4000, 0),
          ),
          (
            id: wallB,
            levelId: level2Id,
            startMm: Offset(4000, 0),
            endMm: Offset(4000, 3500),
          ),
        ],
      );
      // Rev 3 replaces level2Id with a new ID keeping the same level name.
      final rev3Bytes = _buildPackage(
        core,
        extraLevels: const [
          (id: level2ReplacementId, name: 'Upper Floor', elevationMm: 3000.0),
        ],
        walls: const [
          (
            id: wallC,
            levelId: level2ReplacementId,
            startMm: Offset(0, 0),
            endMm: Offset(5000, 0),
          ),
        ],
      );
      // Rev 4 lands between the last poll and clicking Resume editing.
      final rev4Bytes = _buildPackage(
        core,
        extraLevels: const [
          (id: level2ReplacementId, name: 'Upper Floor', elevationMm: 3000.0),
        ],
        walls: const [
          (
            id: wallC,
            levelId: level2ReplacementId,
            startMm: Offset(0, 0),
            endMm: Offset(5000, 0),
          ),
          (
            id: wallD,
            levelId: level2ReplacementId,
            startMm: Offset(5000, 0),
            endMm: Offset(5000, 2500),
          ),
        ],
      );

      await start(tester, pollInterval: const Duration(milliseconds: 200));
      final plan = client.addPlan('Duplex', rev1Bytes);
      await openHosted(tester, plan);

      // Open inspector if collapsed, switch to Floor tab, and activate Upper Floor.
      if (find
          .byKey(const ValueKey('editor-inspector-panel'))
          .evaluate()
          .isEmpty) {
        await tap(tester, find.byKey(const ValueKey('inspector-toggle')));
      }
      await tap(tester, find.byKey(const ValueKey('inspector-floor-tab')));
      await tap(tester, find.byKey(const ValueKey('level-$level2Id')));
      expect(readPainter(tester).walls, hasLength(1));

      // Pan & zoom the 2D canvas to a distinct custom viewport.
      final canvasFinder = find.byWidgetPredicate(
        (w) => w is CustomPaint && w.painter is PlanPainter,
      );
      final center = tester.getCenter(canvasFinder);
      final mouse = await tester.createGesture(
        kind: PointerDeviceKind.mouse,
        buttons: kMiddleMouseButton,
      );
      await mouse.down(center);
      await mouse.moveBy(const Offset(90, -55));
      await mouse.up();
      await tester.pumpAndSettle();
      await tap(tester, find.byTooltip('Zoom in'));
      final PlanViewport savedView = readPainter(tester).view;

      // Enter AI live sync.
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(find.text('AI live sync · rev 1'), findsOneWidget);

      // Assistant pushes rev 2 (same levelId, 2 walls on Upper Floor).
      client.pushRemoteRevision(plan.id, rev2Bytes, revision: '2');
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pumpAndSettle();

      expect(readPainter(tester).walls, hasLength(2));
      expect(
        readPainter(tester).view,
        savedView,
        reason: '2D pan/zoom viewport must be preserved on hot-reload',
      );
      expect(find.text('AI live sync · rev 2'), findsOneWidget);
      expect(
        find.textContaining('Updated by assistant (rev 2)'),
        findsOneWidget,
      );

      // Assistant pushes rev 3 (levelId recreated with same name 'Upper Floor').
      client.pushRemoteRevision(plan.id, rev3Bytes, revision: '3');
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pumpAndSettle();

      expect(
        readPainter(tester).walls,
        hasLength(1),
        reason: 'active floor falls back by matching level name',
      );
      expect(readPainter(tester).walls.single.id, wallC);
      expect(readPainter(tester).view, savedView);
      expect(find.text('AI live sync · rev 3'), findsOneWidget);

      // Server advances to rev 4 BEFORE the next poll, and user clicks Resume.
      client.pushRemoteRevision(plan.id, rev4Bytes, revision: '4');
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-resume')));

      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsOneWidget);
      expect(
        readPainter(tester).walls,
        hasLength(2),
        reason: 'resume must hot-load rev 4 before re-enabling edits',
      );
      expect(readPainter(tester).view, savedView);
      expect(
        find.textContaining('Resumed editing (updated to rev 4)'),
        findsOneWidget,
      );

      // Polling is stopped after resume.
      final getsAfterResume = client.calls
          .where((c) => c == 'get:${plan.id}')
          .length;
      await tester.pump(const Duration(milliseconds: 600));
      await tester.pumpAndSettle();
      expect(
        client.calls.where((c) => c == 'get:${plan.id}').length,
        getsAfterResume,
      );
    },
  );

  testWidgets(
    'hot-reload falls back to first level when active floor is deleted, edit intent resumes cleanly, and switching plans stops polling',
    (tester) async {
      const level2Id = '01950000-0000-7000-8000-000000000032';
      const groundWall = '01950000-0000-7000-8000-000000000301';
      const upperWall = '01950000-0000-7000-8000-000000000302';

      final rev1Bytes = _buildPackage(
        core,
        extraLevels: const [
          (id: level2Id, name: 'Roof Deck', elevationMm: 3000.0),
        ],
        walls: const [
          (
            id: groundWall,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3000, 0),
          ),
          (
            id: upperWall,
            levelId: level2Id,
            startMm: Offset(0, 0),
            endMm: Offset(2500, 0),
          ),
        ],
      );
      // Rev 2 removes Roof Deck completely -> must fall back to Ground Floor.
      final rev2Bytes = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: groundWall,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3000, 0),
          ),
        ],
      );

      await start(tester, pollInterval: const Duration(milliseconds: 200));
      final plan = client.addPlan('Fallback Test', rev1Bytes);
      await openHosted(tester, plan);

      if (find
          .byKey(const ValueKey('editor-inspector-panel'))
          .evaluate()
          .isEmpty) {
        await tap(tester, find.byKey(const ValueKey('inspector-toggle')));
      }
      await tap(tester, find.byKey(const ValueKey('inspector-floor-tab')));
      await tap(tester, find.byKey(const ValueKey('level-$level2Id')));
      expect(readPainter(tester).walls.single.id, upperWall);

      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(find.text('AI live sync · rev 1'), findsOneWidget);

      // Push rev 2 without Roof Deck -> falls back to Ground Floor cleanly.
      client.pushRemoteRevision(plan.id, rev2Bytes, revision: '2');
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pumpAndSettle();
      expect(readPainter(tester).walls.single.id, groundWall);
      expect(find.text('AI live sync · rev 2'), findsOneWidget);

      // Selecting Walls tool while observing triggers Resume editing cleanly.
      await tap(tester, find.byKey(const ValueKey('wall-chain-tool')));
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsOneWidget);

      // Re-enter AI live sync, then switch to a new local plan -> polling stops.
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(find.text('AI live sync · rev 2'), findsOneWidget);
      await tap(tester, find.byKey(const ValueKey('plan-file-menu')));
      await tap(tester, find.byKey(const ValueKey('plan-menu-new-local')));
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsNothing);
      final getsAfterSwitch = client.calls
          .where((c) => c == 'get:${plan.id}')
          .length;
      await tester.pump(const Duration(milliseconds: 600));
      await tester.pumpAndSettle();
      expect(
        client.calls.where((c) => c == 'get:${plan.id}').length,
        getsAfterSwitch,
      );
    },
  );

  testWidgets(
    'passive lease-loss and revision-conflict surface 1-click Reload latest online plan preserving viewport',
    (tester) async {
      const wallRemote = '01950000-0000-7000-8000-000000000201';
      final remoteRev2 = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallRemote,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3500, 0),
          ),
        ],
      );

      await start(tester);
      final plan = client.addPlan('Forced Plan', seedBytes);
      await openHosted(tester, plan);
      await tap(tester, find.byTooltip('Zoom in'));
      final savedView = readPainter(tester).view;

      // Simulate an MCP agent forcing the lease and pushing rev 2.
      client.pushRemoteRevision(plan.id, remoteRev2, revision: '2');
      client.failRenewCode = 'lease-not-held';
      await tester.pump(const Duration(seconds: 50));
      await tester.pumpAndSettle();

      final reloadButton = find.byKey(
        const ValueKey('reload-latest-online-plan'),
      );
      expect(reloadButton, findsOneWidget);

      // Clear failRenewCode so checkout/renewal succeeds on reload.
      client.failRenewCode = null;
      await tap(tester, reloadButton);

      expect(readPainter(tester).walls, hasLength(1));
      expect(readPainter(tester).walls.single.id, wallRemote);
      expect(readPainter(tester).view, savedView);
      expect(
        find.textContaining('Reloaded latest online plan (rev 2)'),
        findsOneWidget,
      );
      expect(reloadButton, findsNothing);

      // Now simulate revision-conflict on Save while another session still
      // holds the lease: clicking Reload downloads rev 3 and smoothly switches
      // into AI live sync.
      const wallRemote3 = '01950000-0000-7000-8000-000000000202';
      final remoteRev3 = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallRemote,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3500, 0),
          ),
          (
            id: wallRemote3,
            levelId: 'GROUND',
            startMm: Offset(3500, 0),
            endMm: Offset(3500, 3000),
          ),
        ],
      );
      await drawWall(tester);
      client.pushRemoteRevision(plan.id, remoteRev3, revision: '3');
      client.failSaveCode = 'revision-conflict';
      await tap(tester, find.byKey(const ValueKey('save-action')));

      expect(reloadButton, findsOneWidget);
      client.failAcquireCode = 'lease-held';
      await tap(tester, reloadButton);

      expect(readPainter(tester).walls, hasLength(2));
      expect(readPainter(tester).view, savedView);
      expect(find.text('AI live sync · rev 3'), findsOneWidget);
    },
  );

  testWidgets(
    'ThreeDView preserves 3D camera pose and rebases origin across live hot-reload handle swap',
    (tester) async {
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        ThreeDViewState.channel,
        (call) async =>
            call.method == 'create' ? {'textureId': 91, 'session': 1} : null,
      );
      addTearDown(
        () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          ThreeDViewState.channel,
          null,
        ),
      );

      final sceneCore = _FakeSceneCore({
        1: {
          'originMm': [1000.0, 2000.0],
          'center': [0.0, 1.0, 0.0],
          'radius': 4.0,
          'meshes': <String, Object?>{},
          'requiredModels': <String>[],
          'nodes': <Object?>[],
          'diagnostics': <String>[],
        },
        2: {
          // New handle shifted scene origin by +500mm in X, -1000mm in Y.
          'originMm': [1500.0, 1000.0],
          'center': [0.0, 1.0, 0.0],
          'radius': 6.0,
          'meshes': <String, Object?>{},
          'requiredModels': <String>[],
          'nodes': <Object?>[],
          'diagnostics': <String>[],
        },
        3: {
          'originMm': [0.0, 0.0],
          'center': [1.0, 1.0, 1.0],
          'radius': 3.0,
          'meshes': <String, Object?>{},
          'requiredModels': <String>[],
          'nodes': <Object?>[],
          'diagnostics': <String>[],
        },
      });

      final key = GlobalKey<ThreeDViewState>();
      Widget buildView(int handle, int reloadRev) => MaterialApp(
        home: Scaffold(
          body: ThreeDView(
            key: key,
            core: sceneCore,
            handle: handle,
            handleReloadRevision: reloadRev,
            revision: handle,
            levelIds: const ['l1'],
            ghostedIds: const [],
            floorElevationMm: 0,
            active: true,
          ),
        ),
      );

      await tester.pumpWidget(buildView(1, 0));
      await tester.pumpAndSettle();

      // Move camera away from default fit pose.
      final cam = key.currentState!.camera;
      cam.yaw = 1.42;
      cam.pitch = 0.55;
      cam.distance = 8.5;
      cam.target = [2.0, 1.2, -1.5];

      // Hot-reload handle 1 -> 2 with incremented handleReloadRevision:
      // pose must be preserved and target rebased by ((1000-1500)/1000, -(2000-1000)/1000) = (-0.5, -1.0).
      await tester.pumpWidget(buildView(2, 1));
      await tester.pumpAndSettle();

      expect(cam.yaw, closeTo(1.42, 1e-6));
      expect(cam.pitch, closeTo(0.55, 1e-6));
      expect(cam.distance, closeTo(8.5, 1e-6));
      expect(cam.target[0], closeTo(1.5, 1e-6));
      expect(cam.target[1], closeTo(1.2, 1e-6));
      expect(cam.target[2], closeTo(-2.5, 1e-6));

      // Normal plan switch (handle 2 -> 3, handleReloadRevision unchanged):
      // camera must auto-fit the new plan.
      await tester.pumpWidget(buildView(3, 1));
      await tester.pumpAndSettle();
      expect(cam.yaw, closeTo(Camera3D.defaultYaw, 1e-6));
      expect(cam.pitch, closeTo(Camera3D.defaultPitch, 1e-6));
      expect(cam.target[0], closeTo(1.0, 1e-6));

      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpAndSettle();
    },
  );

  testWidgets('EditorShell renders liveSyncControl cleanly across widths', (
    tester,
  ) async {
    for (final size in const [
      Size(1280, 800),
      Size(920, 800),
      Size(390, 844),
    ]) {
      await tester.binding.setSurfaceSize(size);
      await tester.pumpWidget(
        MaterialApp(
          home: EditorShell(
            fileName: 'My Floor Plan',
            isOnline: true,
            liveSyncControl: Builder(
              builder: (context) => HostedLiveSyncPill(
                phase: HostedLiveSyncPhase.observing,
                revision: '12',
                compact: EditorCompactScope.of(context),
                onEnterLiveSync: () {},
                onResumeEditing: () {},
              ),
            ),
            onNew: () {},
            onOpen: () {},
            onSave: () {},
            onSaveAs: () {},
            onUndo: null,
            onRedo: null,
            leftRail: const SizedBox(width: 56),
            mobileBottomDock: const SizedBox(height: 56),
            tools: const SizedBox(),
            inspector: const SizedBox(),
            canvas: const SizedBox(),
            status: 'Updated by assistant (rev 12)',
            statusIsError: false,
            showStatusBar: false,
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(
        tester.takeException(),
        isNull,
        reason: 'No layout overflow at $size',
      );
    }
    await tester.binding.setSurfaceSize(null);
  });
}
