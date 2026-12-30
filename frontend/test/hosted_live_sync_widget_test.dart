import 'dart:async';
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
  String? failReleaseCode;
  String? failGetCode;
  Future<HostedPlan> Function(String planId)? onGetPlan;
  Future<HostedPlanDownload> Function(String planId)? onDownload;
  Future<HostedPlanLease> Function(String planId)? onAcquire;
  Future<HostedPlan> Function(String title, Uint8List bytes)? onImport;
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
    final hook = onGetPlan;
    if (hook != null) return hook(planId);
    final code = failGetCode;
    if (code != null) {
      throw AccountException('offline', code: code);
    }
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
    final hook = onImport;
    if (hook != null) return hook(title, bytes);
    return addPlan(title, bytes);
  }

  @override
  Future<HostedPlanLease> acquireLease(
    AccountSession session,
    String planId, {
    bool force = false,
  }) async {
    calls.add('acquire:$planId:$force');
    final hook = onAcquire;
    if (hook != null) return hook(planId);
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
    final code = failReleaseCode;
    failReleaseCode = null;
    if (code != null) {
      throw AccountException('release failed', code: code);
    }
  }

  @override
  Future<HostedPlanDownload> downloadPlan(
    AccountSession session,
    String planId,
  ) async {
    calls.add('download:$planId');
    final hook = onDownload;
    if (hook != null) return hook(planId);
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

class _TestDialogs implements FileDialogs {
  PlanTarget? nextSave;
  int saveCalls = 0;

  @override
  Future<PlanSource?> openPlan() async => null;

  @override
  Future<PlanTarget?> savePlan(String suggestedName) async {
    saveCalls++;
    return nextSave;
  }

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
  late _TestDialogs dialogs;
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
    dialogs = _TestDialogs();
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
          fileDialogs: dialogs,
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
      // Dirty document must confirm before discarding local edits.
      expect(find.text('Reload latest online plan?'), findsOneWidget);
      await tap(tester, find.byKey(const ValueKey('reload-dirty-discard')));

      expect(readPainter(tester).walls, hasLength(2));
      expect(readPainter(tester).view, savedView);
      expect(find.text('Editing elsewhere · rev 3'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('ai-live-sync-takeover')),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'dirty conflict recovery prompts with Cancel, Save as, and Discard without silently losing edits',
    (tester) async {
      const wallRemote2 = '01950000-0000-7000-8000-000000000401';
      const wallRemote3 = '01950000-0000-7000-8000-000000000402';
      final remoteRev2 = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallRemote2,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3200, 0),
          ),
        ],
      );
      final remoteRev3 = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallRemote2,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3200, 0),
          ),
          (
            id: wallRemote3,
            levelId: 'GROUND',
            startMm: Offset(3200, 0),
            endMm: Offset(3200, 2600),
          ),
        ],
      );

      await start(tester);
      final plan = client.addPlan('Conflict Guard', seedBytes);
      await openHosted(tester, plan);
      await drawWall(tester);
      expect(readPainter(tester).walls, hasLength(1));
      final localWallId = readPainter(tester).walls.single.id;

      client.pushRemoteRevision(plan.id, remoteRev2, revision: '2');
      client.failSaveCode = 'revision-conflict';
      await tap(tester, find.byKey(const ValueKey('save-action')));

      final reloadButton = find.byKey(
        const ValueKey('reload-latest-online-plan'),
      );
      expect(reloadButton, findsOneWidget);

      // 1. Cancel keeps local unsaved wall intact and does not reload.
      await tap(tester, reloadButton);
      expect(find.text('Reload latest online plan?'), findsOneWidget);
      await tap(tester, find.byKey(const ValueKey('reload-dirty-cancel')));
      expect(readPainter(tester).walls.single.id, localWallId);
      expect(reloadButton, findsOneWidget);

      // 2. Save as with unconfirmed download aborts reload and keeps local edits.
      dialogs.nextSave = PlanByteTarget('recovery.domo', (_) async => false);
      await tap(tester, reloadButton);
      await tap(tester, find.byKey(const ValueKey('reload-dirty-save-as')));
      expect(readPainter(tester).walls.single.id, localWallId);
      expect(reloadButton, findsOneWidget);

      // 3. Save as with confirmed copy writes local bytes then reloads rev 2.
      Uint8List? savedCopyBytes;
      dialogs.nextSave = PlanByteTarget('recovery.domo', (bytes) async {
        savedCopyBytes = Uint8List.fromList(bytes);
        return true;
      });
      await tap(tester, reloadButton);
      await tap(tester, find.byKey(const ValueKey('reload-dirty-save-as')));
      expect(savedCopyBytes, isNotNull);
      expect(readPainter(tester).walls.single.id, wallRemote2);
      expect(reloadButton, findsNothing);

      // 4. Discard on dirty conflict replaces local edits with remote rev 3.
      await drawWall(tester, y: 260);
      expect(readPainter(tester).walls, hasLength(2));
      client.pushRemoteRevision(plan.id, remoteRev3, revision: '3');
      client.failSaveCode = 'revision-conflict';
      await tap(tester, find.byKey(const ValueKey('save-action')));
      expect(reloadButton, findsOneWidget);

      await tap(tester, reloadButton);
      await tap(tester, find.byKey(const ValueKey('reload-dirty-discard')));
      expect(readPainter(tester).walls.map((w) => w.id).toSet(), {
        wallRemote2,
        wallRemote3,
      });
    },
  );

  testWidgets(
    'edits attempted during delayed recovery download are blocked and cannot be lost',
    (tester) async {
      const wallRemote = '01950000-0000-7000-8000-000000000501';
      final remoteRev2 = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallRemote,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(4000, 0),
          ),
        ],
      );

      await start(tester);
      final plan = client.addPlan('Exclusive Reload', seedBytes);
      await openHosted(tester, plan);

      // Trigger clean lease-loss so 1-click reload starts immediately.
      client.pushRemoteRevision(plan.id, remoteRev2, revision: '2');
      client.failRenewCode = 'lease-not-held';
      await tester.pump(const Duration(seconds: 50));
      await tester.pumpAndSettle();
      client.failRenewCode = null;

      final pendingDownload = Completer<HostedPlanDownload>();
      client.onDownload = (_) => pendingDownload.future;

      await tester.tap(find.byKey(const ValueKey('reload-latest-online-plan')));
      await tester.pump();
      await tester.pump();

      // While checkout download is in flight, attempting to draw a wall must be
      // blocked (warnIfMissed: false because AbsorbPointer blocks hits).
      await tester.tap(
        find.byKey(const ValueKey('wall-chain-tool')),
        warnIfMissed: false,
      );
      await tester.pump();
      final canvas = find.byWidgetPredicate(
        (w) => w is CustomPaint && w.painter is PlanPainter,
      );
      await tester.dragFrom(
        tester.getTopLeft(canvas) + const Offset(120, 180),
        const Offset(220, 0),
      );
      await tester.pump();
      expect(
        readPainter(tester).walls,
        isEmpty,
        reason:
            'document mutations must be blocked while recovery is in flight',
      );

      // Finish the delayed download -> rev 2 loads cleanly.
      client.onDownload = null;
      pendingDownload.complete(
        HostedPlanDownload(bytes: remoteRev2, revision: '2'),
      );
      await tester.pumpAndSettle();
      expect(readPainter(tester).walls, hasLength(1));
      expect(readPainter(tester).walls.single.id, wallRemote);
    },
  );

  testWidgets(
    'Save as online suspends observer polls during upload and restores observation on failure',
    (tester) async {
      const wallA1 = '01950000-0000-7000-8000-000000000601';
      const wallA2 = '01950000-0000-7000-8000-000000000602';
      final rev1Bytes = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallA1,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3000, 0),
          ),
        ],
      );
      final rev2Bytes = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallA1,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3000, 0),
          ),
          (
            id: wallA2,
            levelId: 'GROUND',
            startMm: Offset(3000, 0),
            endMm: Offset(3000, 3000),
          ),
        ],
      );

      await start(tester, pollInterval: const Duration(milliseconds: 200));
      final planA = client.addPlan('Plan A', rev1Bytes);
      await openHosted(tester, planA);
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(find.text('AI live sync · rev 1'), findsOneWidget);

      // 1. Failure path: importPlan throws -> observation of Plan A is restored.
      client.onImport = (_, _) => Future.error(
        const AccountException('import unavailable', code: 'service-busy'),
      );
      await tap(tester, find.byKey(const ValueKey('save-menu')));
      await tap(tester, find.byKey(const ValueKey('save-as-online')));
      await tester.enterText(find.byType(TextField).last, 'Failed Copy');
      await tap(tester, find.widgetWithText(FilledButton, 'Save').last);
      expect(find.text('AI live sync · rev 1'), findsOneWidget);

      // 2. Race path: an observer poll for rev 2 is in flight when Save as
      // online starts, and completes while importPlan is still pending.
      final pendingPoll = Completer<HostedPlan>();
      client.onGetPlan = (_) => pendingPoll.future;
      await tester.pump(const Duration(milliseconds: 220));

      final pendingImport = Completer<HostedPlan>();
      Uint8List? importedBytes;
      client.onImport = (title, bytes) {
        importedBytes = Uint8List.fromList(bytes);
        return pendingImport.future;
      };

      await tap(tester, find.byKey(const ValueKey('save-menu')));
      await tap(tester, find.byKey(const ValueKey('save-as-online')));
      await tester.enterText(find.byType(TextField).last, 'Copy B');
      await tester.tap(find.widgetWithText(FilledButton, 'Save').last);
      await tester.pump();
      await tester.pump();

      // Advance Plan A to rev 2 and complete the in-flight poll during upload.
      client.pushRemoteRevision(planA.id, rev2Bytes, revision: '2');
      client.onGetPlan = null;
      pendingPoll.complete(client.plans[planA.id]!);
      await tester.pump(const Duration(milliseconds: 300));

      // Complete importPlan -> Copy B is adopted cleanly with ONLY rev 1's wall.
      final planB = client.addPlan('Copy B', importedBytes!);
      client.onImport = null;
      pendingImport.complete(planB);
      await tester.pumpAndSettle();

      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsNothing,
      );
      expect(find.text('Copy B'), findsOneWidget);
      expect(readPainter(tester).walls, hasLength(1));
      expect(readPainter(tester).walls.single.id, wallA1);
    },
  );

  testWidgets(
    'failed plan switch while observing restores original observer polling',
    (tester) async {
      const wallA2 = '01950000-0000-7000-8000-000000000701';
      final rev2Bytes = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallA2,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(2800, 0),
          ),
        ],
      );

      await start(tester, pollInterval: const Duration(milliseconds: 200));
      final planA = client.addPlan('Observed A', seedBytes);
      final planB = client.addPlan('Locked B', seedBytes);
      await openHosted(tester, planA);
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(find.text('AI live sync · rev 1'), findsOneWidget);

      // Switching to Plan B fails with a server error (non-lease failure).
      client.failAcquireCode = 'service-unavailable';
      await openHosted(tester, planB);
      if (find.text('Close').evaluate().isNotEmpty) {
        await tap(tester, find.text('Close'));
      }

      // Plan A must still be observing and polling must still pick up rev 2.
      expect(find.text('AI live sync · rev 1'), findsOneWidget);
      client.pushRemoteRevision(planA.id, rev2Bytes, revision: '2');
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pumpAndSettle();
      expect(find.text('AI live sync · rev 2'), findsOneWidget);
      expect(readPainter(tester).walls.single.id, wallA2);
    },
  );

  testWidgets(
    'entering AI live sync uses post-save lease state and never leaves a detached workflow installed',
    (tester) async {
      await start(tester, pollInterval: const Duration(milliseconds: 200));
      final plan = client.addPlan('Lease Semantics', seedBytes);
      await openHosted(tester, plan);

      // Part A: Lease lost on dirty plan -> Save recovers fresh writer lease,
      // then releaseLease fails transiently -> bestEffort is false so the
      // fresh lease is preserved and a subsequent Save succeeds!
      await drawWall(tester, y: 150);
      client.failRenewCode = 'lease-not-held';
      await tester.pump(const Duration(seconds: 50));
      await tester.pumpAndSettle();
      client.failRenewCode = null;

      client.failReleaseCode = 'network-error';
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsOneWidget);

      // The recovered writer lease must still be valid for another edit + Save.
      await drawWall(tester, y: 260);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      expect(client.plans[plan.id]!.revision, '3');

      // Part B: Lease lost on clean plan -> releaseLease fails transiently ->
      // bestEffort: true detaches locally and cleanly enters AI live sync
      // (never leaving a cleared workflow installed).
      client.failRenewCode = 'lease-not-held';
      await tester.pump(const Duration(seconds: 50));
      await tester.pumpAndSettle();
      client.failRenewCode = null;

      client.failReleaseCode = 'network-error';
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsOneWidget,
      );
      expect(find.text('AI live sync · rev 3'), findsOneWidget);
    },
  );

  testWidgets(
    'detached observer after lease-held reload surfaces polling errors consistently',
    (tester) async {
      const wallRemote2 = '01950000-0000-7000-8000-000000000801';
      final remoteRev2 = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallRemote2,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3600, 0),
          ),
        ],
      );

      await start(tester, pollInterval: const Duration(milliseconds: 200));
      final plan = client.addPlan('Detached Errors', seedBytes);
      await openHosted(tester, plan);

      // Clean lease loss -> reload while another session holds the lease ->
      // enters detached observer mode.
      client.pushRemoteRevision(plan.id, remoteRev2, revision: '2');
      client.failRenewCode = 'lease-not-held';
      await tester.pump(const Duration(seconds: 50));
      await tester.pumpAndSettle();
      client.failRenewCode = null;
      client.failAcquireCode = 'lease-held';

      await tap(
        tester,
        find.byKey(const ValueKey('reload-latest-online-plan')),
      );
      expect(find.text('Editing elsewhere · rev 2'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('ai-live-sync-takeover')),
        findsOneWidget,
      );

      // Now simulate polling connectivity failure -> error surfaces in status
      // bar and pill!
      client.failGetCode = 'network-error';
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pumpAndSettle();
      expect(
        find.textContaining('Live updates could not reach the server'),
        findsOneWidget,
      );
      final pill = tester.widget<HostedLiveSyncPill>(
        find.byType(HostedLiveSyncPill),
      );
      expect(pill.hasError, isTrue);

      // Connectivity recovers -> error flag clears.
      client.failGetCode = null;
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pumpAndSettle();
      final recoveredPill = tester.widget<HostedLiveSyncPill>(
        find.byType(HostedLiveSyncPill),
      );
      expect(recoveredPill.hasError, isFalse);
    },
  );

  testWidgets(
    'failed plan switch while resuming restores original observer and cancels stale resume',
    (tester) async {
      const wallA2 = '01950000-0000-7000-8000-000000000901';
      final rev2Bytes = _buildPackage(
        core,
        extraLevels: const [],
        walls: const [
          (
            id: wallA2,
            levelId: 'GROUND',
            startMm: Offset(0, 0),
            endMm: Offset(3100, 0),
          ),
        ],
      );

      await start(tester, pollInterval: const Duration(milliseconds: 200));
      final planA = client.addPlan('Resuming A', seedBytes);
      final planB = client.addPlan('Locked B', seedBytes);
      await openHosted(tester, planA);
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-toggle')));
      expect(find.text('AI live sync · rev 1'), findsOneWidget);

      // Start Resume on Plan A with a delayed lease acquisition (phase = resuming).
      final delayedAcquireA = Completer<HostedPlanLease>();
      client.onAcquire = (planId) {
        if (planId == planA.id) return delayedAcquireA.future;
        return Future.error(
          const AccountException(
            'temporarily unavailable',
            code: 'service-unavailable',
          ),
        );
      };
      await tester.tap(find.byKey(const ValueKey('ai-live-sync-resume')));
      await tester.pump();
      expect(
        find.byKey(const ValueKey('ai-live-sync-busy-pill')),
        findsOneWidget,
      );

      // While Resume is in flight, attempt to open Plan B (which fails).
      await tester.tap(find.byKey(const ValueKey('plan-file-menu')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 300));
      await tester.tap(find.byKey(const ValueKey('plan-menu-open-online')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 300));
      await tester.tap(find.byKey(ValueKey('online-open-${planB.id}')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 300));
      if (find.text('Close').evaluate().isNotEmpty) {
        await tester.tap(find.text('Close'));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 300));
      }

      // Plan A's observation must be restored (not stranded idle/disconnected).
      expect(find.text('AI live sync · rev 1'), findsOneWidget);

      // Complete the cancelled Resume's acquireLease late -> its lease must be
      // released cleanly without hijacking restored observation.
      delayedAcquireA.complete(
        const HostedPlanLease(
          leaseId: 'stale-resume-lease',
          revision: '1',
          expiresInSeconds: 90,
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('AI live sync · rev 1'), findsOneWidget);

      // Polling on Plan A continues working and picks up rev 2.
      client.pushRemoteRevision(planA.id, rev2Bytes, revision: '2');
      await tester.pump(const Duration(milliseconds: 250));
      await tester.pumpAndSettle();
      expect(find.text('AI live sync · rev 2'), findsOneWidget);
      expect(readPainter(tester).walls.single.id, wallA2);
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
    for (final reason in HostedObserveReason.values) {
      for (final size in const [
        Size(1280, 800),
        Size(1040, 800),
        Size(920, 800),
        Size(820, 800),
        Size(660, 800),
        Size(390, 844),
      ]) {
        var actionTapped = 0;
        await tester.binding.setSurfaceSize(size);
        await tester.pumpWidget(
          MaterialApp(
            home: EditorShell(
              fileName: 'My Floor Plan',
              isOnline: true,
              liveSyncControl: Builder(
                builder: (context) => HostedLiveSyncPill(
                  phase: HostedLiveSyncPhase.observing,
                  reason: reason,
                  revision: '12',
                  compact: EditorCompactScope.of(context),
                  onEnterLiveSync: () {},
                  onResumeEditing: () => actionTapped++,
                  onTakeOverEditing: () => actionTapped++,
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
              status: 'Updated from online plan (rev 12)',
              statusIsError: false,
              showStatusBar: false,
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(
          tester.takeException(),
          isNull,
          reason: 'No layout overflow at $size for $reason',
        );
        final actionKey = reason == HostedObserveReason.lockedElsewhere
            ? const ValueKey('ai-live-sync-takeover')
            : const ValueKey('ai-live-sync-resume');
        await tester.tap(find.byKey(actionKey));
        expect(
          actionTapped,
          1,
          reason: 'Action button must remain hittable at $size for $reason',
        );
      }
    }
    await tester.binding.setSurfaceSize(null);
  });

  testWidgets(
    'EditorShell renders viewOnly and lockedElsewhere cleanly at 200% text scale and narrow widths',
    (tester) async {
      for (final reason in const [
        HostedObserveReason.viewOnly,
        HostedObserveReason.lockedElsewhere,
      ]) {
        for (final size in const [
          Size(390, 844),
          Size(660, 800),
          Size(920, 800),
        ]) {
          var tapped = 0;
          await tester.binding.setSurfaceSize(size);
          await tester.pumpWidget(
            MaterialApp(
              home: MediaQuery(
                data: MediaQueryData(
                  size: size,
                  textScaler: const TextScaler.linear(2.0),
                ),
                child: EditorShell(
                  fileName: 'Maple Street Home (Current)',
                  isOnline: true,
                  liveSyncControl: Builder(
                    builder: (context) => HostedLiveSyncPill(
                      phase: HostedLiveSyncPhase.observing,
                      reason: reason,
                      revision: '42',
                      compact: EditorCompactScope.of(context),
                      onEnterLiveSync: () {},
                      onResumeEditing: () => tapped++,
                      onTakeOverEditing: () => tapped++,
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
                  status: 'View-only mode',
                  statusIsError: false,
                  showStatusBar: false,
                ),
              ),
            ),
          );
          await tester.pumpAndSettle();
          expect(
            tester.takeException(),
            isNull,
            reason: 'No overflow at $size / 200% scale for $reason',
          );
          final actionKey = reason == HostedObserveReason.lockedElsewhere
              ? const ValueKey('ai-live-sync-takeover')
              : const ValueKey('ai-live-sync-resume');
          final finder = find.byKey(actionKey);
          expect(finder, findsOneWidget);
          expect(tester.getSize(finder).height, greaterThanOrEqualTo(44.0));
          await tester.tap(finder);
          expect(tapped, 1);
        }
      }
      await tester.binding.setSurfaceSize(null);
    },
  );

  testWidgets(
    'EditorShell preserves accessible Resume hit target (>= 44px) and semantics at narrow widths and 200% text scale',
    (tester) async {
      final semanticsHandle = tester.ensureSemantics();
      try {
        for (final size in const [Size(390, 844), Size(920, 800)]) {
          var resumed = 0;
          await tester.binding.setSurfaceSize(size);
          await tester.pumpWidget(
            MaterialApp(
              home: MediaQuery(
                data: MediaQueryData(
                  size: size,
                  textScaler: const TextScaler.linear(2.0),
                ),
                child: EditorShell(
                  fileName: 'Very Long Apartment Floor Plan Name',
                  isOnline: true,
                  liveSyncControl: Builder(
                    builder: (context) => HostedLiveSyncPill(
                      phase: HostedLiveSyncPhase.observing,
                      revision: '2026-12-24-very-long-revision-identifier-9999',
                      compact: EditorCompactScope.of(context),
                      onEnterLiveSync: () {},
                      onResumeEditing: () => resumed++,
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
                  status: 'Updated by assistant',
                  statusIsError: false,
                  showStatusBar: false,
                ),
              ),
            ),
          );
          await tester.pumpAndSettle();
          expect(
            tester.takeException(),
            isNull,
            reason: 'No overflow at $size with 200% text scale',
          );
          final resumeFinder = find.byKey(
            const ValueKey('ai-live-sync-resume'),
          );
          expect(resumeFinder, findsOneWidget);
          final resumeSize = tester.getSize(resumeFinder);
          expect(
            resumeSize.height,
            greaterThanOrEqualTo(44.0),
            reason: 'Resume button hit target must stay >= 44px at $size',
          );
          expect(resumeSize.width, greaterThanOrEqualTo(44.0));
          expect(
            tester.getSemantics(resumeFinder),
            matchesSemantics(
              isButton: true,
              isEnabled: true,
              hasEnabledState: true,
              hasTapAction: true,
              hasFocusAction: true,
              isFocusable: true,
              label: 'Resume editing',
              tooltip: 'Re-acquire the editing lock and resume editing',
            ),
          );
          await tester.tap(resumeFinder);
          expect(resumed, 1);
        }
      } finally {
        semanticsHandle.dispose();
        await tester.binding.setSurfaceSize(null);
      }
    },
  );
}
