import 'dart:async';
import 'dart:convert';
import 'dart:ffi' hide Size;
import 'dart:io';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/account_button.dart';
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/file_workflows.dart';
import 'package:domowik_editor/main.dart';
import 'package:domowik_editor/plan_session.dart';
import 'package:domowik_editor/property_planner.dart';
import 'package:domowik_editor/user_config.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

const _accountSession = AccountSession(token: 'csrf');

class _HostedClient implements AccountClient, HostedPlanClient {
  _HostedClient(this.packageBytes);

  final Uint8List packageBytes;
  final plans = <String, HostedPlan>{};
  final packages = <String, Uint8List>{};
  final calls = <String>[];
  final savedRevisions = <String>[];
  final savedBytes = <Uint8List>[];
  Completer<HostedPlan>? pendingSave;
  Completer<HostedPlan>? pendingImport;
  Completer<HostedPlanDownload>? pendingDownload;
  Completer<HostedPlanLease>? pendingAcquire;
  String? failSaveCode;
  String? failGetCode;
  int? failGetStatusCode;
  String? failAcquireCode;
  bool holdLeaseUntilForce = false;
  String? failRenewCode;
  String? failDeleteCode;
  String? failSignOutMessage;
  String? failSignOutCode;
  int _nextId = 1;
  int signOutCalls = 0;
  bool leavesEditor = true;

  @override
  ServerEndpoint get server => ServerEndpoint('https://planner.example');

  @override
  bool get signInLeavesEditor => leavesEditor;

  HostedPlan _newPlan(String title, Uint8List bytes) {
    final id = 'hosted-${_nextId++}';
    final plan = HostedPlan(
      id: id,
      title: title,
      revision: '1',
      updatedAt: DateTime.utc(2026),
    );
    plans[id] = plan;
    packages[id] = Uint8List.fromList(bytes);
    return plan;
  }

  AccountSession? restored = _accountSession;

  @override
  Future<AccountSession?> restore() async => restored;

  @override
  Future<AccountSession?> signIn() async => _accountSession;

  @override
  Future<void> signOut(AccountSession session) async {
    signOutCalls++;
    if (failSignOutMessage != null) {
      throw AccountException(failSignOutMessage!, code: failSignOutCode);
    }
  }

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
    if (failGetCode != null || failGetStatusCode != null) {
      throw AccountException(
        'getPlan refused',
        statusCode: failGetStatusCode,
        code: failGetCode,
      );
    }
    final plan = plans[planId];
    if (plan == null) {
      throw const AccountException('missing plan', code: 'plan-not-found');
    }
    return plan;
  }

  @override
  Future<HostedPlan> createPlan(AccountSession session, String title) async {
    calls.add('create:$title');
    return _newPlan(title, packageBytes);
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
    final code = failDeleteCode;
    failDeleteCode = null;
    if (code != null) {
      throw AccountException('could not delete plan', code: code);
    }
    if (!plans.containsKey(planId)) {
      throw const AccountException('missing plan', code: 'plan-not-found');
    }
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
    final pending = pendingImport;
    if (pending != null) {
      pendingImport = null;
      return pending.future;
    }
    return _newPlan(title, bytes);
  }

  @override
  Future<HostedPlanLease> acquireLease(
    AccountSession session,
    String planId, {
    bool force = false,
  }) async {
    calls.add('acquire:$planId:$force');
    final pending = pendingAcquire;
    if (pending != null) {
      pendingAcquire = null;
      return pending.future;
    }
    if (holdLeaseUntilForce && !force) {
      throw const AccountException(
        'another writer holds this plan',
        code: 'lease-held',
      );
    }
    final code = failAcquireCode;
    failAcquireCode = null;
    if (code != null) {
      throw AccountException('another writer holds this plan', code: code);
    }
    if (force) {
      holdLeaseUntilForce = false;
    }
    return HostedPlanLease(
      leaseId: 'lease-$planId',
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
    // Sticky, like a lease that has really expired on the server.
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
    final pending = pendingDownload;
    if (pending != null) {
      pendingDownload = null;
      return pending.future;
    }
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
  ) {
    calls.add('save:$planId:$leaseId');
    savedRevisions.add(expectedRevision);
    savedBytes.add(Uint8List.fromList(bytes));
    final code = failSaveCode;
    failSaveCode = null;
    if (code != null) {
      return Future.error(AccountException('write failed', code: code));
    }
    final completer = pendingSave;
    pendingSave = null;
    Future<HostedPlan> acknowledge(HostedPlan response) async {
      plans[planId] = response;
      packages[planId] = Uint8List.fromList(bytes);
      return response;
    }

    if (completer != null) return completer.future.then(acknowledge);
    return acknowledge(
      HostedPlan(
        id: planId,
        title: plans[planId]!.title,
        revision: '${int.parse(expectedRevision) + 1}',
        updatedAt: DateTime.utc(2026),
      ),
    );
  }
}

class _PropertyHostedClient extends _HostedClient
    implements PropertyPlannerClient {
  _PropertyHostedClient(super.packageBytes);

  final linked = <PlannerPlanSummary>[];
  String propertyName = 'Maple House';
  String propertyId = 'property-1';
  bool failPlanPropertyContext = false;
  final propertyContextLookups = <String>[];
  final propertyHints = <String?>[];
  Completer<PlannerPropertyOverview>? pendingOverview;

  @override
  Future<PlannerPropertyOverview> propertyOverview(
    AccountSession session, {
    String? propertyHint,
  }) async {
    propertyHints.add(propertyHint);
    if (pendingOverview != null) return pendingOverview!.future;
    return PlannerPropertyOverview(
      property: PlannerNamedId(id: propertyId, name: propertyName),
      locations: const [PlannerNamedId(id: 'loc-1', name: 'Kitchen')],
      plans: List.of(linked),
    );
  }

  @override
  Future<PlannerPlanContext> planPropertyContext(
    AccountSession session,
    String planId,
  ) async {
    propertyContextLookups.add(planId);
    if (failPlanPropertyContext) {
      throw const AccountException(
        'Property service temporarily unavailable',
        statusCode: 503,
        code: 'property-upstream-unavailable',
      );
    }
    final summary = linked
        .where((candidate) => candidate.id == planId)
        .firstOrNull;
    if (summary == null) {
      throw const AccountException(
        'this plan has no property link',
        statusCode: 409,
        code: 'property-unlinked',
      );
    }
    return PlannerPlanContext(
      plan: summary,
      property: PlannerNamedId(id: propertyId, name: propertyName),
      locations: const [PlannerNamedId(id: 'loc-1', name: 'Kitchen')],
      roomLinks: const [],
    );
  }

  @override
  Future<void> deletePlan(AccountSession session, String planId) async {
    await super.deletePlan(session, planId);
    linked.removeWhere((summary) => summary.id == planId);
  }

  @override
  Future<void> linkPlanProperty(
    AccountSession session,
    String planId,
    String propertyId,
  ) async {
    calls.add('linkProperty:$planId:$propertyId');
    final plan = plans[planId];
    if (plan != null && !linked.any((summary) => summary.id == planId)) {
      linked.add(PlannerPlanSummary(id: plan.id, title: plan.title));
    }
  }

  @override
  Future<void> unlinkPlanProperty(AccountSession session, String planId) async {
    calls.add('unlinkProperty:$planId');
    linked.removeWhere((summary) => summary.id == planId);
  }

  @override
  Future<void> linkRoomLocation(
    AccountSession session,
    String planId,
    String roomId,
    String locationId,
  ) async {}

  @override
  Future<void> unlinkRoomLocation(
    AccountSession session,
    String planId,
    String roomId,
  ) async {}

  @override
  Future<PlannerRoomInventory> roomInventory(
    AccountSession session,
    String planId,
    String roomId,
  ) => throw UnimplementedError();

  @override
  Future<PlannerAssetItemCard> fetchAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async =>
      PlannerAssetItemCard(linked: false, assetInstanceId: assetInstanceId);

  @override
  Future<PlannerAssetItemCard> linkAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
    String itemId,
  ) async => PlannerAssetItemCard(
    linked: true,
    assetInstanceId: assetInstanceId,
    itemId: itemId,
  );

  @override
  Future<void> unlinkAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async {}

  @override
  Future<List<PlannerAssetItemDetail>> fetchPropertyItems(
    AccountSession session,
    String planId, {
    String? locationId,
  }) async => const [];

  String? currentHomePlanId;
  final locateTargets = <String, PlannerLocateTarget>{};
  final locateRefRequests = <String>[];
  int transientLocateFailures = 0;

  @override
  Future<PlannerCurrentHomeStatus> setCurrentHomePlan(
    AccountSession session,
    String planId, {
    String? expectedPropertyId,
  }) async {
    calls.add('setCurrentHome:$planId:${expectedPropertyId ?? ''}');
    currentHomePlanId = planId;
    for (var i = 0; i < linked.length; i++) {
      final s = linked[i];
      linked[i] = PlannerPlanSummary(
        id: s.id,
        title: s.title,
        isCurrentHome: s.id == planId,
      );
    }
    return PlannerCurrentHomeStatus(
      planId: planId,
      propertyId: propertyId,
      isCurrentHome: true,
      confirmedRevision: plans[planId]?.revision ?? '1',
    );
  }

  @override
  Future<void> clearCurrentHomePlan(
    AccountSession session,
    String planId, {
    String? expectedPropertyId,
  }) async {
    calls.add('clearCurrentHome:$planId:${expectedPropertyId ?? ''}');
    if (currentHomePlanId == planId) currentHomePlanId = null;
    for (var i = 0; i < linked.length; i++) {
      final s = linked[i];
      if (s.id == planId) {
        linked[i] = PlannerPlanSummary(
          id: s.id,
          title: s.title,
          isCurrentHome: false,
        );
      }
    }
  }

  @override
  Future<PlannerLocateTarget> resolveLocateRef(
    AccountSession session,
    String locateRef,
  ) async {
    locateRefRequests.add(locateRef);
    if (transientLocateFailures > 0) {
      transientLocateFailures--;
      throw const AccountException(
        'temporary planner outage',
        statusCode: 503,
        code: 'service-unavailable',
      );
    }
    final target = locateTargets[locateRef];
    if (target == null) {
      throw const AccountException(
        'deep-link target reference was not found or has expired',
        statusCode: 404,
        code: 'locate-ref-not-found',
      );
    }
    return target;
  }

  @override
  Future<PlannerAssetLocationBinding> fetchAssetLocation(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async => PlannerAssetLocationBinding(
    linked: false,
    assetInstanceId: assetInstanceId,
  );

  @override
  Future<PlannerAssetLocationBinding> linkAssetLocation(
    AccountSession session,
    String planId,
    String assetInstanceId,
    String locationId,
  ) async => PlannerAssetLocationBinding(
    linked: true,
    assetInstanceId: assetInstanceId,
    locationId: locationId,
  );

  @override
  Future<void> unlinkAssetLocation(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async {}

  PlannerPendingLocationMoves? pendingMovesResponse;
  Future<PlannerPendingLocationMoves> Function(
    AccountSession session,
    String planId,
  )?
  onFetchPendingLocationMoves;
  final List<String> pendingMovesRequests = [];
  final List<
    ({
      String planId,
      String requestId,
      int planRevision,
      List<PlannerReconcileMoveInput> moves,
    })
  >
  reconcileMoveRequests = [];
  Future<PlannerReconcileLocationMovesResult> Function(
    String planId,
    String requestId,
    int planRevision,
    List<PlannerReconcileMoveInput> moves,
  )?
  onReconcileLocationMoves;

  @override
  Future<PlannerPendingLocationMoves> fetchPendingLocationMoves(
    AccountSession session,
    String planId,
  ) async {
    pendingMovesRequests.add(planId);
    final handler = onFetchPendingLocationMoves;
    if (handler != null) {
      return handler(session, planId);
    }
    return pendingMovesResponse ?? const PlannerPendingLocationMoves.empty();
  }

  @override
  Future<PlannerReconcileLocationMovesResult> reconcileLocationMoves(
    AccountSession session,
    String planId, {
    required String requestId,
    required int planRevision,
    required List<PlannerReconcileMoveInput> moves,
  }) async {
    reconcileMoveRequests.add((
      planId: planId,
      requestId: requestId,
      planRevision: planRevision,
      moves: moves,
    ));
    final handler = onReconcileLocationMoves;
    if (handler != null) {
      return handler(planId, requestId, planRevision, moves);
    }
    return PlannerReconcileLocationMovesResult(
      requestId: requestId,
      planRevision: planRevision,
      results: [
        for (final mv in moves)
          PlannerReconcileItemOutcome(
            itemId: mv.itemId,
            status: 'applied',
            locationId: mv.toLocationId,
            revision: mv.expectedRevision + 1,
          ),
      ],
    );
  }

  @override
  Future<bool> openItemUri(Uri uri) async => true;
}

class _Dialogs implements FileDialogs {
  PlanSource? nextOpen;
  PlanTarget? nextSave;
  Future<bool> Function()? closeHandler;
  int saveCalls = 0;
  String? suggestedName;

  @override
  Future<PlanSource?> openPlan() async => nextOpen;

  @override
  Future<PlanTarget?> savePlan(String suggestedName) async {
    saveCalls++;
    this.suggestedName = suggestedName;
    return nextSave;
  }

  @override
  void setCloseHandler(Future<bool> Function()? handler) {
    closeHandler = handler;
  }
}

void main() {
  late Bridge bridge;
  late _HostedClient client;
  late _Dialogs dialogs;
  late Uint8List seedBytes;

  setUp(() {
    final suffix = Platform.isMacOS ? 'dylib' : 'so';
    bridge = Bridge.fromLibrary(
      DynamicLibrary.open(
        File('target/release/libdomowik_bridge.$suffix').absolute.path,
      ),
    );
    final core = FfiCore(bridge);
    final opened = core.createDefault();
    seedBytes = core.encode(opened.handle).bytes!;
    core.close(opened.handle);
    client = _HostedClient(seedBytes);
    dialogs = _Dialogs();
  });

  Future<void> start(
    WidgetTester tester, {
    AccountClient? accountClient,
    AccountClient? Function(String? savedServerUrl)? accountClients,
    UserConfigStore? configStore,
    String? propertyHint,
    String? locateRef,
    Uri? startupUri,
  }) async {
    await tester.binding.setSurfaceSize(const Size(1200, 850));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      MaterialApp(
        home: PlanPage(
          bridgeLoader: () => FfiCore(bridge),
          accountClient: accountClients == null
              ? (accountClient ?? client)
              : null,
          accountClients: accountClients,
          configStore: configStore,
          fileDialogs: dialogs,
          propertyHint: propertyHint,
          locateRef: locateRef,
          startupUri: startupUri,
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

  Future<void> drawWall(WidgetTester tester, {double y = 150}) async {
    await tester.tap(find.byKey(const ValueKey('wall-chain-tool')));
    await tester.pumpAndSettle();
    final canvas = find.byWidgetPredicate(
      (widget) => widget is CustomPaint && widget.painter is PlanPainter,
    );
    await tester.dragFrom(
      tester.getTopLeft(canvas) + Offset(100, y),
      const Offset(250, 0),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(ChoiceChip, 'Select'));
    await tester.pumpAndSettle();
  }

  Future<HostedPlan> createHosted(WidgetTester tester, String title) async {
    await tap(tester, find.byKey(const ValueKey('plan-file-menu')));
    await tap(tester, find.byKey(const ValueKey('plan-menu-new-online')));
    await tester.enterText(
      find.byKey(const ValueKey('online-plan-title')),
      title,
    );
    await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
    await tester.pumpAndSettle();
    return client.plans.values.single;
  }

  Future<void> showOnlinePlans(WidgetTester tester) async {
    await tap(tester, find.byKey(const ValueKey('plan-file-menu')));
    await tap(tester, find.byKey(const ValueKey('plan-menu-open-online')));
  }

  Future<void> openHosted(WidgetTester tester, HostedPlan plan) async {
    await showOnlinePlans(tester);
    await tap(tester, find.byKey(ValueKey('online-open-${plan.id}')));
    await tester.pumpAndSettle();
  }

  Future<void> saveMenu(WidgetTester tester, String key) async {
    await tap(tester, find.byKey(const ValueKey('save-menu')));
    await tap(tester, find.byKey(ValueKey(key)));
  }

  Future<void> newLocalPlan(WidgetTester tester) async {
    await tap(tester, find.byKey(const ValueKey('plan-file-menu')));
    await tap(tester, find.byKey(const ValueKey('plan-menu-new-local')));
  }

  void expectOnlineTitle(String title) {
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('plan-storage-badge')),
        matching: find.text('Online'),
      ),
      findsOneWidget,
    );
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('plan-title')),
        matching: find.text(title),
        matchRoot: true,
      ),
      findsOneWidget,
    );
  }

  void expectOfflineTitle(String title) {
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('plan-storage-badge')),
        matching: find.text('Offline'),
      ),
      findsOneWidget,
    );
    expect(
      find.descendant(
        of: find.byKey(const ValueKey('plan-title')),
        matching: find.text(title),
        matchRoot: true,
      ),
      findsOneWidget,
    );
  }

  testWidgets('create, open, edit during save, local copy and hosted resave', (
    tester,
  ) async {
    await start(tester);
    final plan = await createHosted(tester, 'Project');
    expect(client.calls.take(2), [
      'create:Project',
      'acquire:${plan.id}:false',
    ]);
    expectOnlineTitle('Project');

    await drawWall(tester);
    final pending = Completer<HostedPlan>();
    client.pendingSave = pending;
    tester.widget<InkWell>(find.byKey(const ValueKey('save-action'))).onTap!();
    await tester.pump();
    await drawWall(tester, y: 260);
    pending.complete(
      HostedPlan(
        id: plan.id,
        title: plan.title,
        revision: '2',
        updatedAt: DateTime.utc(2026),
      ),
    );
    await tester.pumpAndSettle();
    expect(client.savedRevisions, ['1']);
    expectOnlineTitle('Project • Unsaved');

    Uint8List? localCopy;
    dialogs.nextSave = PlanByteTarget('Project.domo', (bytes) async {
      localCopy = Uint8List.fromList(bytes);
      return true;
    });
    await saveMenu(tester, 'save-as');
    expect(dialogs.suggestedName, 'Project.domo');
    expect(localCopy, isNotNull);
    expect(localCopy, isNot(client.savedBytes.single));
    expectOnlineTitle('Project • Unsaved');

    await tap(tester, find.byKey(const ValueKey('save-action')));
    expect(client.savedRevisions, ['1', '2']);
    expectOnlineTitle('Project');
    expect(find.textContaining('Unsaved'), findsNothing);
    await newLocalPlan(tester);
    expect(find.text('Save your changes?'), findsNothing);
    expectOfflineTitle('Untitled plan');
  });

  testWidgets(
    'dirty cancel and failed local open preserve hosted editor state',
    (tester) async {
      await start(tester);
      final plan = client._newPlan('Existing', seedBytes);
      await openHosted(tester, plan);
      await drawWall(tester);

      await newLocalPlan(tester);
      expect(find.text('Save your changes?'), findsOneWidget);
      await tap(tester, find.text('Cancel'));
      expectOnlineTitle('Existing • Unsaved');
      expect(
        client.calls.where((call) => call == 'release:${plan.id}'),
        isEmpty,
      );

      dialogs.nextOpen = PlanBytes('bad.domo', Uint8List.fromList([1, 2, 3]));
      await tap(tester, find.byKey(const ValueKey('plan-file-menu')));
      await tap(tester, find.byKey(const ValueKey('plan-menu-open-local')));
      expect(find.text('Save your changes?'), findsOneWidget);
      await tap(tester, find.text("Don't save"));
      await tester.pumpAndSettle();
      expectOnlineTitle('Existing • Unsaved');
      expect(
        client.calls.where((call) => call == 'release:${plan.id}'),
        isEmpty,
      );
    },
  );

  testWidgets('non-lease open failure is visible in the library', (
    tester,
  ) async {
    await start(tester);
    final current = client._newPlan('Current', seedBytes);
    await openHosted(tester, current);
    expectOnlineTitle('Current');

    final broken = client._newPlan('Unavailable elsewhere', seedBytes);
    client.failAcquireCode = 'service-unavailable';
    await openHosted(tester, broken);

    final error = find.byKey(const ValueKey('online-plans-action-error'));
    expect(error, findsOneWidget);
    expect(
      find.descendant(
        of: error,
        matching: find.textContaining('Your current plan remains open.'),
      ),
      findsOneWidget,
    );
    expectOnlineTitle('Current');
    expect(find.byKey(const ValueKey('online-plans-dialog')), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'lease-held open falls back to read-only view mode and Take over acquires with force',
    (tester) async {
      await start(tester);
      final current = client._newPlan('Current', seedBytes);
      await openHosted(tester, current);
      expectOnlineTitle('Current');

      final held = client._newPlan('Held elsewhere', seedBytes);
      client.holdLeaseUntilForce = true;
      await openHosted(tester, held);

      // Opened cleanly in read-only locked-elsewhere mode, releasing Current's lease.
      expectOnlineTitle('Held elsewhere');
      expect(find.byKey(const ValueKey('online-plans-dialog')), findsNothing);
      expect(find.text('Editing elsewhere · rev 1'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('ai-live-sync-takeover')),
        findsOneWidget,
      );
      expect(
        client.calls.where((c) => c == 'release:${current.id}'),
        hasLength(1),
      );

      // Accidental edits stay blocked while another tab holds the lease (never force-steals).
      await drawWall(tester);
      await tester.pumpAndSettle();
      expect(
        client.calls.where((c) => c == 'acquire:${held.id}:true'),
        isEmpty,
      );
      expect(
        find.byKey(const ValueKey('ai-live-sync-takeover')),
        findsOneWidget,
      );

      // Explicit Take over calls acquire with force=true and takes the lock from the other holder.
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-takeover')));
      await tester.pumpAndSettle();
      expect(
        client.calls.where((c) => c == 'acquire:${held.id}:true'),
        hasLength(1),
      );
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsOneWidget);
      expect(find.byKey(const ValueKey('ai-live-sync-takeover')), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('signed-in Save defaults to online storage and adopts the plan', (
    tester,
  ) async {
    await start(tester);
    await drawWall(tester);
    expect(client.calls.where((call) => call.startsWith('import:')), isEmpty);
    expectOfflineTitle('Untitled plan • Unsaved');

    await tap(tester, find.byKey(const ValueKey('save-action')));
    await tester.enterText(
      find.byKey(const ValueKey('online-plan-title')),
      'Explicit copy',
    );
    await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
    await tester.pumpAndSettle();

    final plan = client.plans.values.single;
    expect(plan.title, 'Explicit copy');
    expect(client.calls, [
      'import:Explicit copy',
      'acquire:${plan.id}:false',
    ], reason: 'adopts the upload without downloading it again');
    expectOnlineTitle('Explicit copy');

    await drawWall(tester, y: 260);
    await tap(tester, find.byKey(const ValueKey('save-action')));
    expect(client.savedRevisions, ['1']);
    expect(dialogs.saveCalls, 0);
    expectOnlineTitle('Explicit copy');
  });

  testWidgets('a failed switch after upload keeps the current plan', (
    tester,
  ) async {
    await start(tester);
    await drawWall(tester);
    client.failAcquireCode = 'lease-held';
    await saveMenu(tester, 'save-as-online');
    await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
    await tester.pumpAndSettle();

    expect(client.plans, hasLength(1), reason: 'the upload itself succeeded');
    expectOfflineTitle('Untitled plan • Unsaved');
    expect(find.textContaining('Open online plan'), findsOneWidget);
  });

  testWidgets(
    'unconfirmed local recovery download cannot authorize replacement',
    (tester) async {
      await start(tester);
      final plan = client._newPlan('Keep me', seedBytes);
      await openHosted(tester, plan);
      await drawWall(tester);
      dialogs.nextSave = PlanByteTarget('recovery.domo', (_) async => false);

      await newLocalPlan(tester);
      await tap(tester, find.byKey(const ValueKey('leave-download-copy')));
      await tester.pumpAndSettle();
      expectOnlineTitle('Keep me • Unsaved');
      expect(find.text('Untitled plan'), findsNothing);
      expect(
        client.calls.where((call) => call == 'release:${plan.id}'),
        isEmpty,
      );
    },
  );

  testWidgets('large online plan list remains scrollable inside its bound', (
    tester,
  ) async {
    await start(tester);
    for (var i = 0; i < 35; i++) {
      client._newPlan('Plan $i', seedBytes);
    }
    await showOnlinePlans(tester);
    expect(find.byKey(const ValueKey('online-plans-dialog')), findsOneWidget);
    expect(tester.takeException(), isNull);
    final list = find.descendant(
      of: find.byKey(const ValueKey('online-plans-dialog')),
      matching: find.byType(ListView),
    );
    await tester.scrollUntilVisible(
      find.byKey(const ValueKey('online-open-hosted-35')),
      250,
      scrollable: find.descendant(of: list, matching: find.byType(Scrollable)),
    );
    expect(find.byKey(const ValueKey('online-open-hosted-35')), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('Save again retries an unconfirmed save when nobody else saved', (
    tester,
  ) async {
    await start(tester);
    final plan = client._newPlan('Recover', seedBytes);
    await openHosted(tester, plan);
    await drawWall(tester);
    client.failSaveCode = 'service-busy';
    await tap(tester, find.byKey(const ValueKey('save-action')));
    expect(client.savedRevisions, ['1']);
    expectOnlineTitle('Recover • Not saved online');

    await tap(tester, find.byKey(const ValueKey('save-action')));
    expect(client.savedRevisions, ['1', '1']);
    expect(client.calls, contains('renew:${plan.id}'));
    expectOnlineTitle('Recover');
    expect(find.textContaining('Unsaved'), findsNothing);
  });

  testWidgets('Save refuses to overwrite a newer online version', (
    tester,
  ) async {
    await start(tester);
    final plan = client._newPlan('Shared', seedBytes);
    await openHosted(tester, plan);
    await drawWall(tester);
    client.failSaveCode = 'service-busy';
    await tap(tester, find.byKey(const ValueKey('save-action')));
    // Another session saved meanwhile.
    client.plans[plan.id] = HostedPlan(
      id: plan.id,
      title: plan.title,
      revision: '2',
      updatedAt: DateTime.utc(2026),
    );

    await tap(tester, find.byKey(const ValueKey('save-action')));
    expect(client.savedRevisions, ['1'], reason: 'no blind overwrite');
    expect(
      find.textContaining('online version changed since your last confirmed'),
      findsWidgets,
    );
    expectOnlineTitle('Shared • Not saved online');

    await saveMenu(tester, 'save-as-online');
    await tester.enterText(
      find.byKey(const ValueKey('online-plan-title')),
      'Shared (mine)',
    );
    await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
    await tester.pumpAndSettle();
    expectOnlineTitle('Shared (mine)');
    expect(client.calls, contains('release:${plan.id}'));
  });

  testWidgets('a lost lease is re-acquired by the next Save', (tester) async {
    await start(tester);
    final plan = client._newPlan('Idle tab', seedBytes);
    await openHosted(tester, plan);
    await drawWall(tester);
    client.failRenewCode = 'lease-not-held';
    await tester.pump(const Duration(seconds: 50));
    await tester.pumpAndSettle();
    expectOnlineTitle('Idle tab • Unsaved');

    await tap(tester, find.byKey(const ValueKey('save-action')));
    expect(
      client.calls.where((call) => call == 'acquire:${plan.id}:false'),
      hasLength(2),
    );
    expect(client.savedRevisions, ['1']);
    expectOnlineTitle('Idle tab');
  });

  testWidgets('a lease held by another session is explained on Save', (
    tester,
  ) async {
    await start(tester);
    final plan = client._newPlan('Two tabs', seedBytes);
    await openHosted(tester, plan);
    await drawWall(tester);
    client.failRenewCode = 'lease-not-held';
    await tester.pump(const Duration(seconds: 50));
    await tester.pumpAndSettle();
    client.failAcquireCode = 'lease-held';

    await tap(tester, find.byKey(const ValueKey('save-action')));
    expect(client.savedRevisions, isEmpty);
    expect(find.textContaining('open in another tab'), findsWidgets);
    expectOnlineTitle('Two tabs • Not saved online');
  });

  testWidgets('reopening the same plan stays explicit', (tester) async {
    await start(tester);
    final plan = client._newPlan('Reopen', seedBytes);
    await openHosted(tester, plan);
    await drawWall(tester);

    await openHosted(tester, plan);
    expect(find.text('Save your changes?'), findsOneWidget);
    await tap(tester, find.text("Don't save"));
    await tester.pumpAndSettle();
    expect(
      client.calls.where((call) => call == 'release:${plan.id}'),
      hasLength(1),
    );
    expect(
      client.calls.where((call) => call == 'acquire:${plan.id}:false'),
      hasLength(2),
    );
    expectOnlineTitle('Reopen');
  });

  for (final moved in [false, true]) {
    testWidgets(
      'a failed reopen keeps the edits and ${moved ? 'refuses' : 'allows'} Save',
      (tester) async {
        await start(tester);
        final plan = client._newPlan('Broken', seedBytes);
        await openHosted(tester, plan);
        await drawWall(tester);
        client.packages[plan.id] = Uint8List.fromList([1, 2, 3]);
        if (moved) {
          client.plans[plan.id] = HostedPlan(
            id: plan.id,
            title: plan.title,
            revision: '2',
            updatedAt: DateTime.utc(2026),
          );
        }

        await openHosted(tester, plan);
        await tap(tester, find.text("Don't save"));
        await tester.pumpAndSettle();
        await tap(tester, find.text('Close'));
        expectOnlineTitle(
          moved ? 'Broken • Not saved online' : 'Broken • Unsaved',
        );

        await tap(tester, find.byKey(const ValueKey('save-action')));
        expect(client.savedRevisions, moved ? isEmpty : ['1']);
      },
    );
  }

  testWidgets(
    'sign-out is guarded by dirty confirmation and releases the lease',
    (tester) async {
      await start(tester);
      final plan = client._newPlan('Logout', seedBytes);
      await openHosted(tester, plan);
      await drawWall(tester);

      await tap(tester, find.byKey(const ValueKey('account')));
      await tap(tester, find.byKey(const ValueKey('sign-out')));
      expect(find.text('Save your changes?'), findsOneWidget);
      await tap(tester, find.text('Cancel'));
      expect(client.signOutCalls, 0);
      expectOnlineTitle('Logout • Unsaved');

      await tap(tester, find.byKey(const ValueKey('account')));
      await tap(tester, find.byKey(const ValueKey('sign-out')));
      await tap(tester, find.text("Don't save"));
      await tester.pumpAndSettle();
      expect(client.signOutCalls, 1);
      expect(
        client.calls.where((call) => call == 'release:${plan.id}'),
        hasLength(1),
      );
      expectOfflineTitle('Untitled plan • Unsaved');

      // The online title never became a local file: Save asks where.
      dialogs.nextSave = null;
      tester
          .widget<InkWell>(find.byKey(const ValueKey('save-action')))
          .onTap!();
      await tester.pumpAndSettle();
      expect(dialogs.saveCalls, 1);
      expect(File('Logout').existsSync(), isFalse);
    },
  );

  testWidgets('a desktop recovery copy is a file and keeps the plan online', (
    tester,
  ) async {
    final root = Directory.systemTemp.createTempSync('domowik-copy-');
    addTearDown(() => root.deleteSync(recursive: true));
    await start(tester);
    final plan = client._newPlan('Copy me', seedBytes);
    await openHosted(tester, plan);
    await drawWall(tester);
    final copy = '${root.path}/copy.domo';
    dialogs.nextSave = PlanPathTarget(copy);

    await tap(tester, find.byKey(const ValueKey('save-menu')));
    await tester.tap(find.byKey(const ValueKey('save-as')));
    // The copy is real file I/O, which needs the real event loop.
    for (
      var i = 0;
      i < 50 && find.textContaining('saved a copy').evaluate().isEmpty;
      i++
    ) {
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 20)),
      );
      await tester.pump();
    }
    await tester.pumpAndSettle();
    expect(dialogs.suggestedName, 'Copy me.domo');
    expect(File(copy).lengthSync(), greaterThan(0));
    expect(root.listSync(), hasLength(1), reason: 'no temporary file left');
    expectOnlineTitle('Copy me • Unsaved');
    expect(client.calls.where((call) => call.startsWith('release')), isEmpty);

    // Save still goes online, never to the copy.
    tester.widget<InkWell>(find.byKey(const ValueKey('save-action'))).onTap!();
    await tester.pumpAndSettle();
    expect(client.calls.last, startsWith('save:${plan.id}'));
  });

  testWidgets('desktop sign-in keeps unsaved work open without asking', (
    tester,
  ) async {
    client
      ..restored = null
      ..leavesEditor = false;
    await start(tester);
    await drawWall(tester);
    await tap(tester, find.byKey(const ValueKey('account')));
    expect(find.text('Save your changes?'), findsNothing);
    expect(find.textContaining('• Unsaved'), findsOneWidget);
    expect(find.text('person@example.test'), findsOneWidget);
    expect(client.calls, isEmpty, reason: 'signing in uploads nothing');
  });

  testWidgets('a close releases the online lease after approval', (
    tester,
  ) async {
    await start(tester);
    final plan = client._newPlan('Closing', seedBytes);
    await openHosted(tester, plan);
    expect(await dialogs.closeHandler!(), isTrue);
    expect(client.calls.last, 'release:${plan.id}');
  });

  testWidgets('changing the server settles online work and starts signed out', (
    tester,
  ) async {
    final other = _HostedClient(seedBytes)
      ..restored = null
      ..leavesEditor = false;
    final requested = <String?>[];
    final store = UserConfigStore.inMemory();
    await start(
      tester,
      configStore: store,
      accountClients: (saved) {
        requested.add(saved);
        return saved == 'https://other.example' ? other : client;
      },
    );
    expect(requested, [null]);
    final plan = client._newPlan('Moving', seedBytes);
    await openHosted(tester, plan);
    await drawWall(tester);

    Future<void> changeServer(String choice) async {
      await tap(tester, find.byTooltip('Preferences'));
      await tester.enterText(
        find.byKey(const ValueKey('server-url')),
        'https://Other.example/',
      );
      await tap(tester, find.widgetWithText(FilledButton, 'Save').last);
      expect(find.text('Save your changes?'), findsOneWidget);
      // The leave dialog sits above Preferences.
      await tap(tester, find.text(choice).last);
    }

    await changeServer('Cancel');
    expect(find.byType(AlertDialog), findsOneWidget, reason: 'still open');
    await tap(tester, find.text('Cancel'));
    expect(store.serverUrl, isNull);
    expect(client.signOutCalls, 0);
    expectOnlineTitle('Moving • Unsaved');

    await changeServer("Don't save");
    expect(store.serverUrl, 'https://other.example');
    expect(requested, [null, 'https://other.example']);
    expect(client.calls.last, 'release:${plan.id}');
    expect(client.signOutCalls, 1);
    expect(other.calls, isEmpty, reason: 'nothing moves to the new server');
    expectOfflineTitle('Untitled plan • Unsaved');
    expect(find.text('Sign in'), findsOneWidget);
    expect(find.text('Server changed to planner.example'), findsOneWidget);

    // Signing in and opening a plan on the switched server still succeeds.
    final otherPlan = other._newPlan('New Server Home', seedBytes);
    await tap(tester, find.byKey(const ValueKey('account')));
    await tester.pumpAndSettle();
    await showOnlinePlans(tester);
    await tap(tester, find.byKey(ValueKey('online-open-${otherPlan.id}')));
    await tap(tester, find.text("Don't save"));
    await tester.pumpAndSettle();
    expectOnlineTitle('New Server Home');
  });

  testWidgets('turning the server off removes accounts', (tester) async {
    final store = UserConfigStore.inMemory();
    await start(
      tester,
      configStore: store,
      accountClients: (saved) => saved == '' ? null : client,
    );
    await tap(tester, find.byTooltip('Preferences'));
    await tester.enterText(find.byKey(const ValueKey('server-url')), '');
    await tap(tester, find.widgetWithText(FilledButton, 'Save'));
    expect(store.serverUrl, '');
    expect(find.byKey(const ValueKey('account')), findsNothing);
    expect(client.signOutCalls, 1);
  });

  testWidgets(
    'visiting with a property hint automatically opens its linked plan',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes);
      final plan = propertyClient._newPlan('Ground Floor', seedBytes);
      propertyClient.linked.add(
        PlannerPlanSummary(id: plan.id, title: plan.title),
      );

      await start(
        tester,
        accountClient: propertyClient,
        propertyHint: 'property-1',
      );

      expect(propertyClient.propertyHints, ['property-1']);
      expectOnlineTitle('Ground Floor');
      expect(
        find.byKey(const ValueKey('property-planner-dialog')),
        findsNothing,
      );
    },
  );

  testWidgets(
    'visiting with a property hint opens Property plans when none is linked yet',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes);

      await start(
        tester,
        accountClient: propertyClient,
        propertyHint: 'property-1',
      );

      expect(propertyClient.propertyHints, ['property-1']);
      expect(
        find.byKey(const ValueKey('property-planner-dialog')),
        findsOneWidget,
      );
      expect(find.text('HomeHero property: Maple House'), findsOneWidget);
      expect(
        find.text('Sign-in and property access are checked separately.'),
        findsNothing,
      );
    },
  );

  testWidgets('slow property lookup does not clobber a renamed blank plan', (
    tester,
  ) async {
    final overviewCompleter = Completer<PlannerPropertyOverview>();
    final propertyClient = _PropertyHostedClient(seedBytes)
      ..pendingOverview = overviewCompleter;
    final plan = propertyClient._newPlan('Ground Floor', seedBytes);
    propertyClient.linked.add(
      PlannerPlanSummary(id: plan.id, title: plan.title),
    );

    await start(
      tester,
      accountClient: propertyClient,
      propertyHint: 'property-1',
    );

    // User renames the blank plan while the property lookup is still pending.
    await tap(tester, find.byKey(const ValueKey('plan-title')));
    await tester.enterText(
      find.byKey(const ValueKey('plan-title-input')),
      'My Local Sketch',
    );
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pumpAndSettle();
    expectOfflineTitle('My Local Sketch');

    overviewCompleter.complete(
      PlannerPropertyOverview(
        property: const PlannerNamedId(id: 'property-1', name: 'Maple House'),
        locations: const [PlannerNamedId(id: 'loc-1', name: 'Kitchen')],
        plans: List.of(propertyClient.linked),
      ),
    );
    await tester.pumpAndSettle();

    expectOfflineTitle('My Local Sketch');
    expect(find.byKey(const ValueKey('property-planner-dialog')), findsNothing);
  });

  testWidgets(
    'failed auto-open checkout falls back to Property plans with alternatives',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes)
        ..failAcquireCode = 'service-unavailable';
      final first = propertyClient._newPlan('Ground Floor', seedBytes);
      final second = propertyClient._newPlan('Renovation', seedBytes);
      propertyClient.linked.addAll([
        PlannerPlanSummary(id: first.id, title: first.title),
        PlannerPlanSummary(id: second.id, title: second.title),
      ]);

      await start(
        tester,
        accountClient: propertyClient,
        propertyHint: 'property-1',
      );

      expect(
        find.byKey(const ValueKey('property-planner-dialog')),
        findsOneWidget,
      );
      expect(
        find.byKey(const ValueKey('property-planner-error')),
        findsOneWidget,
      );
      expect(find.text('Ground Floor'), findsOneWidget);
      expect(find.text('Renovation'), findsOneWidget);

      // Clicking the alternative plan card opens it directly once server recovers.
      propertyClient.failAcquireCode = null;
      await tap(tester, find.byKey(ValueKey('property-plan-${second.id}')));
      expectOnlineTitle('Renovation');
    },
  );

  testWidgets(
    'property auto-open falls back to read-only view when another tab holds the lease',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes)
        ..failAcquireCode = 'lease-held';
      final first = propertyClient._newPlan('Ground Floor', seedBytes);
      propertyClient.linked.add(
        PlannerPlanSummary(
          id: first.id,
          title: first.title,
          isCurrentHome: true,
        ),
      );

      await start(
        tester,
        accountClient: propertyClient,
        propertyHint: 'property-1',
      );

      expectOnlineTitle('Ground Floor');
      expect(
        find.byKey(const ValueKey('property-planner-dialog')),
        findsNothing,
      );
      expect(find.text('Editing elsewhere · rev 1'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('ai-live-sync-takeover')),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'deletes unwanted online plans after confirmation and detaches cleanly when deleting the open plan',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes);
      final openPlan = propertyClient._newPlan('Active Layout', seedBytes);
      final sparePlan = propertyClient._newPlan('Old Draft', seedBytes);
      propertyClient.linked.add(
        PlannerPlanSummary(id: openPlan.id, title: openPlan.title),
      );

      await start(tester, accountClient: propertyClient);
      await openHosted(tester, openPlan);
      await drawWall(tester);
      expectOnlineTitle('Active Layout • Unsaved');

      // Open the hosted library and cancel deleting the spare plan first.
      await showOnlinePlans(tester);
      await tap(tester, find.byKey(ValueKey('online-delete-${sparePlan.id}')));
      expect(
        find.byKey(const ValueKey('online-delete-confirm-dialog')),
        findsOneWidget,
      );
      expect(find.textContaining('currently open'), findsNothing);
      await tap(tester, find.byKey(const ValueKey('online-delete-cancel')));
      expect(propertyClient.plans.containsKey(sparePlan.id), isTrue);

      // Confirm deleting the spare plan: removes it and keeps Active Layout open.
      await tap(tester, find.byKey(ValueKey('online-delete-${sparePlan.id}')));
      await tap(tester, find.byKey(const ValueKey('online-delete-confirm')));
      await tester.pumpAndSettle();
      expect(propertyClient.calls, contains('delete:${sparePlan.id}'));
      expect(propertyClient.plans.containsKey(sparePlan.id), isFalse);
      expect(find.text('Old Draft'), findsNothing);
      expectOnlineTitle('Active Layout • Unsaved');

      // Delete the currently open, property-linked plan: confirmation warns about
      // both open state and property linkage, then detaches cleanly without
      // losing the drawn wall on the canvas.
      await tap(tester, find.byKey(ValueKey('online-delete-${openPlan.id}')));
      expect(
        find.byKey(const ValueKey('online-delete-confirm-dialog')),
        findsOneWidget,
      );
      expect(find.textContaining('currently open'), findsOneWidget);
      expect(
        find.textContaining('linked to property "Maple House"'),
        findsOneWidget,
      );
      await tap(tester, find.byKey(const ValueKey('online-delete-confirm')));
      await tester.pumpAndSettle();

      expect(propertyClient.calls, contains('delete:${openPlan.id}'));
      expect(
        propertyClient.calls.where((call) => call == 'release:${openPlan.id}'),
        isEmpty,
        reason: 'deleted plan needs no redundant lease release',
      );
      expect(find.text('No online plans yet'), findsOneWidget);
      await tap(tester, find.text('Close'));

      expectOfflineTitle('Untitled plan • Unsaved');
      expect(
        find.textContaining(
          'Deleted online plan "Active Layout"; current plan remains open locally',
        ),
        findsOneWidget,
      );

      // The drawn wall is still in memory: Undo is enabled and Save uploads it
      // as a fresh online plan.
      expect(
        tester
            .widget<IconButton>(find.widgetWithIcon(IconButton, Icons.undo))
            .onPressed,
        isNotNull,
      );
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Recovered Layout',
      );
      await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
      await tester.pumpAndSettle();
      expectOnlineTitle('Recovered Layout');
      expect(propertyClient.plans.values.single.title, 'Recovered Layout');
    },
  );

  testWidgets(
    'visiting with a property hint, closing the empty modal, drawing, and saving links the plan so reopening auto-opens it',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes);

      await start(
        tester,
        accountClient: propertyClient,
        propertyHint: 'property-1',
      );
      expect(
        find.byKey(const ValueKey('property-planner-dialog')),
        findsOneWidget,
      );
      await tap(tester, find.text('Close'));

      await drawWall(tester);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Main Residence',
      );
      await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
      await tester.pumpAndSettle();

      final savedPlan = propertyClient.plans.values.single;
      expect(
        propertyClient.calls,
        contains('linkProperty:${savedPlan.id}:property-1'),
      );
      expectOnlineTitle('Main Residence');
      expect(
        find.textContaining('Saved as new property plan "Main Residence"'),
        findsOneWidget,
      );

      // Simulate reopening the editor with the same ?property=property-1 hint:
      // it now auto-opens "Main Residence" instead of showing the empty dialog.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpWidget(
        MaterialApp(
          home: PlanPage(
            bridgeLoader: () => FfiCore(bridge),
            accountClient: propertyClient,
            fileDialogs: dialogs,
            propertyHint: 'property-1',
          ),
        ),
      );
      await tester.pumpAndSettle();

      expectOnlineTitle('Main Residence');
      expect(
        find.byKey(const ValueKey('property-planner-dialog')),
        findsNothing,
      );
    },
  );

  testWidgets(
    'drawing before desktop sign-in preserves property hint on Save, while opening an unlinked plan clears it',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes)
        ..restored = null
        ..leavesEditor = false;
      final unlinked = propertyClient._newPlan('Separate Cabin', seedBytes);

      await start(
        tester,
        accountClient: propertyClient,
        propertyHint: 'property-1',
      );
      await drawWall(tester);
      await tap(tester, find.byKey(const ValueKey('account')));
      expect(find.text('person@example.test'), findsOneWidget);

      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Drawn Before Sign-In',
      );
      await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
      await tester.pumpAndSettle();

      final linkedPlan = propertyClient.plans.values.firstWhere(
        (plan) => plan.title == 'Drawn Before Sign-In',
      );
      expect(
        propertyClient.calls,
        contains('linkProperty:${linkedPlan.id}:property-1'),
      );

      // Opening an unlinked plan from Open online plan and saving a copy does
      // NOT link the unrelated copy to property-1.
      propertyClient.calls.clear();
      await openHosted(tester, unlinked);
      await saveMenu(tester, 'save-as-online');
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Cabin Copy',
      );
      await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
      await tester.pumpAndSettle();
      expect(
        propertyClient.calls.where((call) => call.startsWith('linkProperty:')),
        isEmpty,
      );

      // Desktop offline sign-out still detaches and clears the local session.
      propertyClient.failSignOutMessage = 'Could not reach server';
      await tap(tester, find.byKey(const ValueKey('account')));
      await tap(tester, find.byKey(const ValueKey('sign-out')));
      expect(propertyClient.signOutCalls, 1);
      expect(find.text('Sign in'), findsOneWidget);
      expect(find.textContaining('Signed out on this device'), findsOneWidget);
    },
  );

  testWidgets(
    'opening a property-linked plan via Open online plan preserves its property link on Save as new online plan',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes);
      final linkedOriginal = propertyClient._newPlan('Main House', seedBytes);
      propertyClient.linked.add(
        PlannerPlanSummary(id: linkedOriginal.id, title: linkedOriginal.title),
      );

      // Open without any ?property= URL hint, via Open online plan.
      await start(tester, accountClient: propertyClient);
      await openHosted(tester, linkedOriginal);
      expectOnlineTitle('Main House');

      await saveMenu(tester, 'save-as-online');
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Main House Option B',
      );
      await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
      await tester.pumpAndSettle();

      final copied = propertyClient.plans.values.firstWhere(
        (plan) => plan.title == 'Main House Option B',
      );
      expect(
        propertyClient.calls,
        contains('linkProperty:${copied.id}:property-1'),
      );
      expectOnlineTitle('Main House Option B');
    },
  );

  testWidgets(
    'desktop local-signout-failed keeps session active and refuses to claim device sign-out',
    (tester) async {
      final desktopClient = _HostedClient(seedBytes)
        ..leavesEditor = false
        ..failSignOutMessage =
            'Could not remove saved credentials from this device'
        ..failSignOutCode = 'local-signout-failed';

      await start(tester, accountClient: desktopClient);
      expect(find.text('person@example.test'), findsOneWidget);

      await tap(tester, find.byKey(const ValueKey('account')));
      await tap(tester, find.byKey(const ValueKey('sign-out')));

      expect(desktopClient.signOutCalls, 1);
      expect(find.text('person@example.test'), findsOneWidget);
      expect(find.text('Sign in'), findsNothing);
      expect(find.textContaining('Signed out on this device'), findsNothing);
      expect(
        find.textContaining('Could not sign out on this device'),
        findsWidgets,
      );

      // Once local storage is writable again, retrying sign-out succeeds.
      desktopClient
        ..failSignOutMessage = null
        ..failSignOutCode = null;
      await tap(tester, find.byKey(const ValueKey('account')));
      await tap(tester, find.byKey(const ValueKey('sign-out')));
      expect(desktopClient.signOutCalls, 2);
      expect(find.text('Sign in'), findsOneWidget);
    },
  );

  testWidgets(
    'Save as new online plan retries failed checkout planPropertyContext and links recovered property',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes)
        ..failPlanPropertyContext = true;
      final linkedOriginal = propertyClient._newPlan('Main House', seedBytes);
      propertyClient.linked.add(
        PlannerPlanSummary(id: linkedOriginal.id, title: linkedOriginal.title),
      );

      await start(tester, accountClient: propertyClient);
      await openHosted(tester, linkedOriginal);
      expectOnlineTitle('Main House');

      // Property service recovers before the user saves a new online copy.
      propertyClient.propertyContextLookups.clear();
      propertyClient.failPlanPropertyContext = false;

      await saveMenu(tester, 'save-as-online');
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Main House Recovered Copy',
      );
      await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
      await tester.pumpAndSettle();

      expect(
        find.byKey(const ValueKey('save-copy-without-property-link-dialog')),
        findsNothing,
      );
      expect(propertyClient.propertyContextLookups, [linkedOriginal.id]);
      final copied = propertyClient.plans.values.firstWhere(
        (plan) => plan.title == 'Main House Recovered Copy',
      );
      expect(
        propertyClient.calls,
        contains('linkProperty:${copied.id}:property-1'),
      );
      expectOnlineTitle('Main House Recovered Copy');
    },
  );

  testWidgets(
    'Save as new online plan prompts before saving unlinked when planPropertyContext remains unavailable',
    (tester) async {
      final propertyClient = _PropertyHostedClient(seedBytes)
        ..failPlanPropertyContext = true;
      final linkedOriginal = propertyClient._newPlan('Main House', seedBytes);
      propertyClient.linked.add(
        PlannerPlanSummary(id: linkedOriginal.id, title: linkedOriginal.title),
      );

      await start(tester, accountClient: propertyClient);
      await openHosted(tester, linkedOriginal);
      expectOnlineTitle('Main House');
      propertyClient.calls.clear();

      // Still failing during Save as new online plan -> confirmation dialog.
      await saveMenu(tester, 'save-as-online');
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Unlinked Copy',
      );
      await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
      await tester.pumpAndSettle();

      expect(
        find.byKey(const ValueKey('save-copy-without-property-link-dialog')),
        findsOneWidget,
      );

      // Cancel aborts before importPlan is ever called.
      await tap(
        tester,
        find.byKey(const ValueKey('cancel-save-without-property-link')),
      );
      await tester.pumpAndSettle();
      expect(
        propertyClient.plans.values.where((p) => p.title == 'Unlinked Copy'),
        isEmpty,
      );
      expect(
        propertyClient.calls.where((call) => call.startsWith('import:')),
        isEmpty,
      );
      expectOnlineTitle('Main House');

      // Explicit Save without link proceeds and uploads the unlinked copy.
      await saveMenu(tester, 'save-as-online');
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Unlinked Copy',
      );
      await tap(tester, find.byKey(const ValueKey('online-title-confirm')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('save-copy-without-property-link-dialog')),
        findsOneWidget,
      );
      await tap(
        tester,
        find.byKey(const ValueKey('confirm-save-without-property-link')),
      );
      await tester.pumpAndSettle();

      expect(
        propertyClient.plans.values.where((p) => p.title == 'Unlinked Copy'),
        hasLength(1),
      );
      expect(
        propertyClient.calls.where((call) => call.startsWith('linkProperty:')),
        isEmpty,
      );
      expectOnlineTitle('Unlinked Copy');
    },
  );

  testWidgets(
    'startup ?ref= deep link opens exact target plan, switches floor, selects target, and never falls back on 404',
    (tester) async {
      // Build a two-level plan with an enclosed room on the second level.
      final core = FfiCore(bridge);
      final opened = core.createDefault();
      final handle = opened.handle;
      const level2Id = '01950000-0000-7000-8000-000000000202';
      final addLevel = core.execute(
        handle,
        jsonEncode({
          'batchId': '01950000-0000-7000-8000-000000000200',
          'label': 'add level',
          'operations': [
            {
              'operationId': '01950000-0000-7000-8000-000000000201',
              'entityId': level2Id,
              'kind': 'createEntity',
              'entity': {
                'type': 'level',
                'id': level2Id,
                'name': 'Second floor',
                'elevationMm': 3000.0,
                'floorThicknessMm': 200.0,
                'defaultWallHeightMm': 2500.0,
                'defaultCeilingHeightMm': 2500.0,
              },
            },
          ],
        }),
      );
      expect(addLevel.succeeded, isTrue, reason: core.lastError(handle));
      for (final seg in const [
        [
          [0.0, 0.0],
          [4000.0, 0.0],
        ],
        [
          [4000.0, 0.0],
          [4000.0, 3000.0],
        ],
        [
          [4000.0, 3000.0],
          [0.0, 3000.0],
        ],
        [
          [0.0, 3000.0],
          [0.0, 0.0],
        ],
      ]) {
        final w = core.edit(
          handle,
          jsonEncode({
            'kind': 'addWall',
            'levelId': level2Id,
            'start': seg[0],
            'end': seg[1],
            'thicknessMm': 150.0,
          }),
        );
        expect(w.succeeded, isTrue, reason: core.lastError(handle));
      }
      final r = core.edit(
        handle,
        jsonEncode({
          'kind': 'addRoom',
          'levelId': level2Id,
          'seed': [2000.0, 1500.0],
          'name': 'Office',
        }),
      );
      expect(r.succeeded, isTrue, reason: core.lastError(handle));
      final afterRoom =
          (jsonDecode(core.derived(handle, level2Id).text!) as Map);
      final roomRecords = afterRoom['roomRecords'] as List;
      final officeRoomId = (roomRecords.first as Map)['id'] as String;
      final targetBytes = core.encode(handle).bytes!;
      core.close(handle);

      const validRef = 'locref_0123456789abcdef0123456789abcdef';
      const missingRef = 'locref_fedcba9876543210fedcba9876543210';

      final propertyClient = _PropertyHostedClient(seedBytes);
      // Put a DIFFERENT plan first in linkedPlans to prove ?ref= opens the
      // exact target plan and never falls back to linkedPlans.first.
      final draftFirst = propertyClient._newPlan('Remodel Draft', seedBytes);
      final currentHome = propertyClient._newPlan('Our Home', targetBytes);
      propertyClient.linked.addAll([
        PlannerPlanSummary(
          id: draftFirst.id,
          title: draftFirst.title,
          isCurrentHome: false,
        ),
        PlannerPlanSummary(
          id: currentHome.id,
          title: currentHome.title,
          isCurrentHome: true,
        ),
      ]);
      propertyClient.locateTargets[validRef] = PlannerLocateTarget(
        planId: currentHome.id,
        propertyId: propertyClient.propertyId,
        levelId: level2Id,
        entityKind: 'room',
        entityId: officeRoomId,
      );

      // 1. Valid ref opens Our Home (NOT Remodel Draft) in view-only mode without
      //    claiming a writer lease, switches to Second floor, and selects the target room.
      propertyClient.failAcquireCode = 'lease-held';
      await start(
        tester,
        accountClient: propertyClient,
        propertyHint: propertyClient.propertyId,
        locateRef: validRef,
      );
      await tester.pumpAndSettle();
      expect(propertyClient.locateRefRequests, [validRef]);
      expect(
        propertyClient.calls.where((c) => c.startsWith('acquire:')),
        isEmpty,
      );
      expectOnlineTitle('Our Home');
      expect(find.text('View only · rev 1'), findsOneWidget);
      expect(find.byKey(const ValueKey('ai-live-sync-resume')), findsOneWidget);
      final painter =
          tester
                  .widgetList<CustomPaint>(find.byType(CustomPaint))
                  .firstWhere((cp) => cp.painter is PlanPainter)
                  .painter!
              as PlanPainter;
      expect(painter.walls, hasLength(4));
      expect(painter.derived.rooms.map((r) => r.label), contains('Office'));
      expect(painter.selected, officeRoomId);

      // Clicking Edit plan while another tab holds the lease transitions cleanly
      // from View only -> Editing elsewhere + Take over (without force-stealing).
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-resume')));
      await tester.pumpAndSettle();
      expect(
        propertyClient.calls.where(
          (c) => c == 'acquire:${currentHome.id}:false',
        ),
        hasLength(1),
      );
      expect(
        propertyClient.calls.where(
          (c) => c == 'acquire:${currentHome.id}:true',
        ),
        isEmpty,
      );
      expect(find.text('Editing elsewhere · rev 1'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('ai-live-sync-takeover')),
        findsOneWidget,
      );

      // Clicking Take over acquires with force=true and enables editing.
      propertyClient.failAcquireCode = null;
      await tap(tester, find.byKey(const ValueKey('ai-live-sync-takeover')));
      await tester.pumpAndSettle();
      expect(
        propertyClient.calls.where(
          (c) => c == 'acquire:${currentHome.id}:true',
        ),
        hasLength(1),
      );
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsOneWidget);

      // 2. Missing/expired ref shows clean error and NEVER falls back to Remodel Draft.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final freshClient = _PropertyHostedClient(seedBytes);
      final draftOnly = freshClient._newPlan('Remodel Draft', seedBytes);
      freshClient.linked.add(
        PlannerPlanSummary(
          id: draftOnly.id,
          title: draftOnly.title,
          isCurrentHome: false,
        ),
      );
      await start(
        tester,
        accountClient: freshClient,
        propertyHint: freshClient.propertyId,
        locateRef: missingRef,
      );
      await tester.pumpAndSettle();
      expect(freshClient.locateRefRequests, [missingRef]);
      expect(
        freshClient.calls.where((c) => c.startsWith('download:')),
        isEmpty,
      );
      expect(
        find.textContaining('Could not open linked target'),
        findsOneWidget,
      );

      // 3. Unsaved edits before sign-in trigger the unsaved-changes guard when
      //    ?ref= resolves after desktop sign-in (cancel preserves edits).
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final dirtyClient = _PropertyHostedClient(seedBytes)
        ..restored = null
        ..leavesEditor = false;
      final targetAfterDirty = dirtyClient._newPlan('Our Home', targetBytes);
      dirtyClient.linked.add(
        PlannerPlanSummary(
          id: targetAfterDirty.id,
          title: targetAfterDirty.title,
          isCurrentHome: true,
        ),
      );
      dirtyClient.locateTargets[validRef] = PlannerLocateTarget(
        planId: targetAfterDirty.id,
        propertyId: dirtyClient.propertyId,
        levelId: level2Id,
        entityKind: 'room',
        entityId: officeRoomId,
      );
      await start(
        tester,
        accountClient: dirtyClient,
        propertyHint: dirtyClient.propertyId,
        locateRef: validRef,
      );
      await drawWall(tester);
      await tap(tester, find.byKey(const ValueKey('account')));
      await tester.pumpAndSettle();
      expect(dirtyClient.locateRefRequests, [validRef]);
      expect(find.text('Save your changes?'), findsOneWidget);
      await tap(tester, find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(
        dirtyClient.calls.where((c) => c.startsWith('download:')),
        isEmpty,
      );
      expectOfflineTitle('Untitled plan • Unsaved');

      // 4. Empty or malformed ?ref=&property=... NEVER falls back to linkedPlans.first.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final emptyRefClient = _PropertyHostedClient(seedBytes);
      final emptyRefDraft = emptyRefClient._newPlan('Remodel Draft', seedBytes);
      emptyRefClient.linked.add(
        PlannerPlanSummary(
          id: emptyRefDraft.id,
          title: emptyRefDraft.title,
          isCurrentHome: false,
        ),
      );
      await start(
        tester,
        accountClient: emptyRefClient,
        startupUri: Uri.parse(
          'https://planner.example/?property=${emptyRefClient.propertyId}&ref=',
        ),
      );
      await tester.pumpAndSettle();
      expect(emptyRefClient.locateRefRequests, isEmpty);
      expect(
        emptyRefClient.calls.where((c) => c.startsWith('download:')),
        isEmpty,
      );
      expect(find.textContaining('invalid reference'), findsOneWidget);

      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final badRefClient = _PropertyHostedClient(seedBytes);
      final badRefDraft = badRefClient._newPlan('Remodel Draft', seedBytes);
      badRefClient.linked.add(
        PlannerPlanSummary(
          id: badRefDraft.id,
          title: badRefDraft.title,
          isCurrentHome: false,
        ),
      );
      await start(
        tester,
        accountClient: badRefClient,
        propertyHint: badRefClient.propertyId,
        locateRef: 'bad',
      );
      await tester.pumpAndSettle();
      expect(badRefClient.locateRefRequests, isEmpty);
      expect(
        badRefClient.calls.where((c) => c.startsWith('download:')),
        isEmpty,
      );
      expect(find.textContaining('invalid reference'), findsOneWidget);

      // 5. Transient 503 on ?ref= preserves a Retry SnackBar action and opens on retry.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final retryClient = _PropertyHostedClient(seedBytes)
        ..transientLocateFailures = 1;
      final retryPlan = retryClient._newPlan('Our Home', targetBytes);
      retryClient.linked.add(
        PlannerPlanSummary(
          id: retryPlan.id,
          title: retryPlan.title,
          isCurrentHome: true,
        ),
      );
      retryClient.locateTargets[validRef] = PlannerLocateTarget(
        planId: retryPlan.id,
        propertyId: retryClient.propertyId,
        levelId: level2Id,
        entityKind: 'room',
        entityId: officeRoomId,
      );
      await start(
        tester,
        accountClient: retryClient,
        propertyHint: retryClient.propertyId,
        locateRef: validRef,
      );
      await tester.pumpAndSettle();
      expect(retryClient.locateRefRequests, [validRef]);
      expect(find.text('Retry'), findsOneWidget);
      await tap(tester, find.text('Retry'));
      await tester.pumpAndSettle();
      expect(retryClient.locateRefRequests, [validRef, validRef]);
      expectOnlineTitle('Our Home');

      // 6. Account change while ?ref= checkout download is in-flight disposes
      //    the stale checkout and NEVER installs the previous account's plan.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final stalledDownload = Completer<HostedPlanDownload>();
      final raceClient = _PropertyHostedClient(seedBytes)
        ..leavesEditor = false
        ..pendingDownload = stalledDownload;
      final racePlan = raceClient._newPlan('Old Account Home', targetBytes);
      raceClient.linked.add(
        PlannerPlanSummary(
          id: racePlan.id,
          title: racePlan.title,
          isCurrentHome: true,
        ),
      );
      raceClient.locateTargets[validRef] = PlannerLocateTarget(
        planId: racePlan.id,
        propertyId: raceClient.propertyId,
        levelId: level2Id,
        entityKind: 'room',
        entityId: officeRoomId,
      );
      await start(
        tester,
        accountClient: raceClient,
        propertyHint: raceClient.propertyId,
        locateRef: validRef,
      );
      await tester.pump();
      expect(raceClient.calls, contains('download:${racePlan.id}'));
      // Background session change/expiry while the checkout download is pending.
      tester
          .widget<AccountButton>(find.byType(AccountButton))
          .onSessionChanged!(null);
      await tester.pump();
      stalledDownload.complete(
        HostedPlanDownload(bytes: targetBytes, revision: racePlan.revision),
      );
      await tester.pumpAndSettle();
      expect(find.text('Old Account Home'), findsNothing);
      expect(raceClient.calls.where((c) => c.startsWith('acquire:')), isEmpty);
    },
  );

  testWidgets(
    'session expiry, account change, and drag hover keep read-only observation safe without acquiring stale leases',
    (tester) async {
      // Part 1: Drag hover over a view-only ?ref= plan is side-effect-free and
      // never acquires a writer lease even when the plan is unlocked.
      const hoverRef = 'locref_abcdef0123456789abcdef0123456789';
      final hoverClient = _PropertyHostedClient(seedBytes);
      final hoverPlan = hoverClient._newPlan('Unlocked Home', seedBytes);
      hoverClient.linked.add(
        PlannerPlanSummary(
          id: hoverPlan.id,
          title: hoverPlan.title,
          isCurrentHome: true,
        ),
      );
      hoverClient.locateTargets[hoverRef] = PlannerLocateTarget(
        planId: hoverPlan.id,
        propertyId: hoverClient.propertyId,
        levelId: 'GROUND',
        entityKind: 'room',
        entityId: 'room-1',
      );
      await start(
        tester,
        accountClient: hoverClient,
        propertyHint: hoverClient.propertyId,
        locateRef: hoverRef,
      );
      await tester.pumpAndSettle();
      expect(find.text('View only · rev 1'), findsOneWidget);

      final pageState = tester.state<PlanPageState>(find.byType(PlanPage));
      expect(
        pageState.canAcceptModelDropAtForTest(const Offset(400, 300)),
        isFalse,
      );
      await tester.pumpAndSettle();
      expect(
        hoverClient.calls.where((c) => c.startsWith('acquire:')),
        isEmpty,
        reason: 'dragover/dragenter hover must never acquire a writer lease',
      );
      expect(find.text('View only · rev 1'), findsOneWidget);

      // Part 2: Background session expiry stops read-only observer polling and
      // detaches hosted state while keeping open plan geometry loaded locally.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final expiryClient = _HostedClient(seedBytes)..holdLeaseUntilForce = true;
      final observedPlan = expiryClient._newPlan('Shared Home', seedBytes);
      await start(tester, accountClient: expiryClient);
      await openHosted(tester, observedPlan);
      expectOnlineTitle('Shared Home');
      expect(find.text('Editing elsewhere · rev 1'), findsOneWidget);

      final callsBeforeExpiry = expiryClient.calls
          .where((c) => c.startsWith('get:'))
          .length;
      tester
          .widget<AccountButton>(find.byType(AccountButton))
          .onSessionChanged!(null);
      await tester.pump();
      await tester.pump(const Duration(seconds: 3));
      expect(
        expiryClient.calls.where((c) => c.startsWith('get:')).length,
        callsBeforeExpiry,
        reason: 'expired session must stop observer polling immediately',
      );
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsNothing,
      );
      expectOfflineTitle('Shared Home');

      // Part 3: Account replacement while a same-revision Take over is in
      // flight releases the stale lease and never strands the plan online.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final takeoverClient = _HostedClient(seedBytes)
        ..holdLeaseUntilForce = true;
      final takeoverPlan = takeoverClient._newPlan('Account A Home', seedBytes);
      await start(tester, accountClient: takeoverClient);
      await openHosted(tester, takeoverPlan);
      expectOnlineTitle('Account A Home');
      expect(
        find.byKey(const ValueKey('ai-live-sync-takeover')),
        findsOneWidget,
      );

      final pendingTakeover = Completer<HostedPlanLease>();
      takeoverClient.pendingAcquire = pendingTakeover;
      await tester.tap(find.byKey(const ValueKey('ai-live-sync-takeover')));
      await tester.pump();
      expect(
        find.byKey(const ValueKey('ai-live-sync-busy-pill')),
        findsOneWidget,
      );

      // Account changes before the same-revision takeover resolves.
      tester
          .widget<AccountButton>(find.byType(AccountButton))
          .onSessionChanged!(const AccountSession(token: 'account-b-token'));
      await tester.pump();
      pendingTakeover.complete(
        HostedPlanLease(
          leaseId: 'stale-lease-a',
          revision: takeoverPlan.revision,
          expiresInSeconds: 90,
        ),
      );
      await tester.pumpAndSettle();

      expect(takeoverClient.calls, contains('release:${takeoverPlan.id}'));
      expectOfflineTitle('Account A Home');
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('ai-live-sync-toggle')), findsNothing);

      // Part 4: Server-returned HTTP 401 on observer poll stops observation,
      // detaches hosted plan (preserving open bytes), and resets AccountButton.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final auth401Client = _HostedClient(seedBytes)
        ..holdLeaseUntilForce = true;
      final auth401Plan = auth401Client._newPlan('Expiring Home', seedBytes);
      await start(tester, accountClient: auth401Client);
      await openHosted(tester, auth401Plan);
      expectOnlineTitle('Expiring Home');
      expect(find.text('Editing elsewhere · rev 1'), findsOneWidget);

      auth401Client
        ..failGetStatusCode = 401
        ..failGetCode = 'unauthenticated';
      await tester.pump(const Duration(seconds: 2));
      await tester.pumpAndSettle();
      final getsAfter401 = auth401Client.calls
          .where((c) => c.startsWith('get:'))
          .length;
      await tester.pump(const Duration(seconds: 3));
      expect(
        auth401Client.calls.where((c) => c.startsWith('get:')).length,
        getsAfter401,
        reason: 'HTTP 401 on poll must stop observation immediately',
      );
      expect(
        find.byKey(const ValueKey('ai-live-sync-active-pill')),
        findsNothing,
      );
      expectOfflineTitle('Expiring Home');
      expect(find.textContaining('Session expired'), findsOneWidget);

      // Part 5: Account change while Save as new online plan is in-flight
      // never attaches the previous account's workflow.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final saveAsClient = _HostedClient(seedBytes);
      await start(tester, accountClient: saveAsClient);
      await drawWall(tester);
      final pendingImport = Completer<HostedPlan>();
      saveAsClient.pendingImport = pendingImport;
      await saveMenu(tester, 'save-as-online');
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Stale Account Upload',
      );
      await tester.tap(find.byKey(const ValueKey('online-title-confirm')));
      await tester.pump();
      expect(saveAsClient.calls, contains('import:Stale Account Upload'));

      tester
          .widget<AccountButton>(find.byType(AccountButton))
          .onSessionChanged!(const AccountSession(token: 'account-b-token'));
      await tester.pump();
      final uploaded = saveAsClient._newPlan('Stale Account Upload', seedBytes);
      pendingImport.complete(uploaded);
      await tester.pumpAndSettle();

      expect(
        saveAsClient.calls.where((c) => c.startsWith('acquire:')),
        isEmpty,
        reason: 'stale Save as online must not attach old account workflow',
      );
      expectOfflineTitle('Untitled plan • Unsaved');

      // Part 6: Rejected importPlan after an account change is suppressed
      // instead of surfacing the old account's failure to the new session.
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump();
      final rejectSaveClient = _HostedClient(seedBytes);
      await start(tester, accountClient: rejectSaveClient);
      await drawWall(tester);
      final rejectedImport = Completer<HostedPlan>();
      rejectSaveClient.pendingImport = rejectedImport;
      await saveMenu(tester, 'save-as-online');
      await tester.enterText(
        find.byKey(const ValueKey('online-plan-title')),
        'Stale Failed Upload',
      );
      await tester.tap(find.byKey(const ValueKey('online-title-confirm')));
      await tester.pump();
      tester
          .widget<AccountButton>(find.byType(AccountButton))
          .onSessionChanged!(const AccountSession(token: 'account-c-token'));
      await tester.pump();
      rejectedImport.completeError(
        const AccountException('stale upload error', statusCode: 401),
      );
      await tester.pumpAndSettle();
      expect(find.textContaining('stale upload error'), findsNothing);
    },
  );

  testWidgets(
    'Stage 4 move confirmation prompts only on Current Home save, preserves Keep as draft only, preserves requestId across unchanged Refresh, validates responses, supports Recheck Sync, and renders scrollable narrow-viewport batches',
    (tester) async {
      final client = _PropertyHostedClient(seedBytes);
      final plan = client._newPlan('Our Home', seedBytes);

      PlannerPendingLocationMove makeMove({
        String itemId = 'it-micro',
        String itemName = 'Breville Microwave',
        String toLocationName = 'Utility Room',
        int expectedRev = 4,
      }) => PlannerPendingLocationMove(
        assetInstanceId: 'asset-$itemId',
        assetName: 'Microwave',
        itemId: itemId,
        itemName: itemName,
        fromLocationId: 'loc-kitchen',
        fromLocationName: 'Kitchen',
        toLocationId: 'loc-utility',
        toLocationName: toLocationName,
        expectedRevision: expectedRev,
        expectedItemCreatedAt: '2026-12-01T10:00:00Z',
        overlapRatio: 0.95,
      );

      // 1. Draft plan save (isCurrentHome: false) never displays the banner.
      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: false,
        reconcileEnabled: true,
        syncAllowed: null,
        planRevision: 2,
        moves: [makeMove()],
      );
      await start(tester, accountClient: client);
      await openHosted(tester, plan);
      await drawWall(tester);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pumpAndSettle();
      expect(client.pendingMovesRequests, isNotEmpty);
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );
      expect(client.reconcileMoveRequests, isEmpty);

      // 2. Current Home save shows banner; "Keep as draft only" dismisses
      //    without calling reconcileLocationMoves.
      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: true,
        planRevision: 3,
        moves: [makeMove()],
      );
      await drawWall(tester);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsOneWidget,
      );
      expect(
        find.text('Moved Breville Microwave to Utility Room. Update HomeHero?'),
        findsOneWidget,
      );
      await tester.tap(find.byKey(const ValueKey('pending-moves-keep-draft')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );
      expect(client.reconcileMoveRequests, isEmpty);

      // 3. Transient reconcile failure -> Refresh with unchanged payload MUST
      //    preserve the exact same idempotency requestId on retry; malformed
      //    responses are rejected without mutating the banner and also keep
      //    the requestId intact until a valid outcome arrives.
      var attempt = 0;
      client.onReconcileLocationMoves =
          (planId, requestId, planRevision, moves) async {
            attempt++;
            if (attempt == 1) {
              throw const AccountException(
                'Temporary HomeHero outage',
                statusCode: 503,
                code: 'reconcile-unavailable',
              );
            }
            if (attempt == 2) {
              // Mismatched echoed requestId must be rejected cleanly.
              return PlannerReconcileLocationMovesResult(
                requestId: '00000000-0000-4000-8000-000000000000',
                planRevision: planRevision,
                results: [
                  for (final mv in moves)
                    PlannerReconcileItemOutcome(
                      itemId: mv.itemId,
                      status: 'applied',
                      locationId: mv.toLocationId,
                      revision: mv.expectedRevision + 1,
                    ),
                ],
              );
            }
            return PlannerReconcileLocationMovesResult(
              requestId: requestId,
              planRevision: planRevision,
              results: [
                for (final mv in moves)
                  PlannerReconcileItemOutcome(
                    itemId: mv.itemId,
                    status: 'applied',
                    locationId: mv.toLocationId,
                    revision: mv.expectedRevision + 1,
                  ),
              ],
            );
          };
      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: true,
        planRevision: 4,
        moves: [makeMove()],
      );
      await drawWall(tester);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('pending-moves-confirm')));
      await tester.pumpAndSettle();
      expect(client.reconcileMoveRequests, hasLength(1));
      final firstRequestId = client.reconcileMoveRequests.first.requestId;
      expect(
        firstRequestId,
        matches(
          RegExp(
            r'^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$',
          ),
        ),
      );
      expect(find.byKey(const ValueKey('pending-moves-error')), findsOneWidget);

      // Tap Refresh while server returns the EXACT same revision and moves:
      // retrying Update HomeHero must still reuse `firstRequestId`.
      await tester.tap(find.byKey(const ValueKey('pending-moves-refresh')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('pending-moves-confirm')));
      await tester.pumpAndSettle();
      expect(client.reconcileMoveRequests, hasLength(2));
      expect(
        client.reconcileMoveRequests[1].requestId,
        firstRequestId,
        reason: 'unchanged Refresh after ambiguous failure must keep original requestId',
      );
      // Attempt 2 returned a mismatched requestId -> banner stays open with error.
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsOneWidget,
      );
      expect(find.textContaining('unexpected update response'), findsWidgets);

      // Attempt 3 retries with the same requestId and succeeds cleanly.
      await tester.tap(find.byKey(const ValueKey('pending-moves-confirm')));
      await tester.pumpAndSettle();
      expect(client.reconcileMoveRequests, hasLength(3));
      expect(client.reconcileMoveRequests[2].requestId, firstRequestId);
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );

      // 4. Conflict outcome locks Update HomeHero until Refresh; failed explicit
      //    Refresh surfaces an error, and empty Refresh clears with status.
      client.onReconcileLocationMoves =
          (planId, requestId, planRevision, moves) async =>
              PlannerReconcileLocationMovesResult(
                requestId: requestId,
                planRevision: planRevision,
                results: [
                  PlannerReconcileItemOutcome(
                    itemId: moves.single.itemId,
                    status: 'conflict',
                    currentLocationId: 'loc-garage',
                    currentRevision: 9,
                  ),
                ],
              );
      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: true,
        planRevision: 5,
        moves: [makeMove()],
      );
      await drawWall(tester);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('pending-moves-confirm')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('pending-moves-refresh')),
        findsOneWidget,
      );
      expect(
        tester
            .widget<FilledButton>(
              find.byKey(const ValueKey('pending-moves-confirm')),
            )
            .onPressed,
        isNull,
        reason: 'conflicted batch must require Refresh before re-confirming',
      );

      // Explicit Refresh failure updates error feedback instead of stalling.
      client.onFetchPendingLocationMoves = (_, _) async =>
          throw const AccountException('Refresh timed out', statusCode: 504);
      await tester.tap(find.byKey(const ValueKey('pending-moves-refresh')));
      await tester.pumpAndSettle();
      expect(find.textContaining('Refresh timed out'), findsWidgets);

      // Refresh finding 0 eligible moves dismisses bar with explicit message.
      client.onFetchPendingLocationMoves = null;
      client.pendingMovesResponse = const PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: true,
        planRevision: 5,
        moves: [],
      );
      await tester.tap(find.byKey(const ValueKey('pending-moves-refresh')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );
      expect(
        find.textContaining('No pending HomeHero room moves'),
        findsOneWidget,
      );

      // 5. Initial syncAllowed: false offers Recheck Sync, and a >50 batch
      //    shows the exact batch count and keeps destinations readable + buttons
      //    tappable on a narrow 360px viewport even with very long item names.
      final bigBatch = [
        makeMove(
          itemId: 'it-long-0',
          itemName: 'Extraordinarily Long Stainless Countertop Convection Microwave Oven Model 9000',
          toLocationName: 'Finished Basement Utility Room',
        ),
        for (var i = 1; i < 53; i++)
          makeMove(
            itemId: 'it-$i',
            itemName: 'Appliance Unit $i',
            toLocationName: 'Garage Bay $i',
          ),
      ];
      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: false,
        planRevision: 6,
        moves: bigBatch,
      );
      tester.view.physicalSize = const Size(360, 780);
      tester.view.devicePixelRatio = 1.0;
      addTearDown(() {
        tester.view.resetPhysicalSize();
        tester.view.resetDevicePixelRatio();
      });
      await drawWall(tester);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pumpAndSettle();

      expect(find.text('Recheck Sync'), findsOneWidget);
      expect(find.text('Update HomeHero (50 of 53)'), findsOneWidget);
      expect(find.byKey(const ValueKey('pending-moves-list')), findsOneWidget);
      // Destination for the long-named item is on its own dedicated line,
      // independent of both itemName and fromLocationName length.
      final dest0 = find.byKey(const ValueKey('pending-move-destination-0'));
      expect(dest0, findsOneWidget);
      expect(
        tester.widget<Text>(dest0).data,
        'To: Finished Basement Utility Room',
      );
      expect(tester.getRect(dest0).width, greaterThan(100));
      expect(
        tester
            .widget<FilledButton>(
              find.byKey(const ValueKey('pending-moves-confirm')),
            )
            .onPressed,
        isNull,
      );

      // Recheck Sync re-enables confirmation once Sync becomes active.
      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: true,
        planRevision: 6,
        moves: bigBatch,
      );
      await tester.tap(find.byKey(const ValueKey('pending-moves-refresh')));
      await tester.pumpAndSettle();
      expect(
        tester
            .widget<FilledButton>(
              find.byKey(const ValueKey('pending-moves-confirm')),
            )
            .onPressed,
        isNotNull,
      );
      expect(
        tester
            .widget<OutlinedButton>(
              find.byKey(const ValueKey('pending-moves-keep-draft')),
            )
            .onPressed,
        isNotNull,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'Stage 4 move reconciliation defers save checks while POST is in flight, isolates delayed saves across account switch, and invalidates previews on observer entry',
    (tester) async {
      // Part 1: Save while reconcile POST is in flight must NOT release the
      // write lock or overwrite the preview until the POST completes, then
      // runs the deferred check cleanly.
      final client = _PropertyHostedClient(seedBytes);
      final plan = client._newPlan('Race Guard Home', seedBytes);
      final initialMove = PlannerPendingLocationMove(
        assetInstanceId: 'asset-1',
        assetName: 'Microwave',
        itemId: 'it-1',
        itemName: 'Breville Microwave',
        fromLocationId: 'loc-kitchen',
        fromLocationName: 'Kitchen',
        toLocationId: 'loc-utility',
        toLocationName: 'Utility Room',
        expectedRevision: 1,
        expectedItemCreatedAt: '2026-12-01T10:00:00Z',
        overlapRatio: 0.92,
      );
      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: true,
        planRevision: 2,
        moves: [initialMove],
      );
      await start(tester, accountClient: client);
      await openHosted(tester, plan);
      await drawWall(tester, y: 150);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pumpAndSettle();

      final inFlightPost = Completer<PlannerReconcileLocationMovesResult>();
      client.onReconcileLocationMoves = (_, _, _, _) => inFlightPost.future;
      final confirmFinder = find.byKey(const ValueKey('pending-moves-confirm'));
      await tester.tap(confirmFinder);
      await tester.pump();
      expect(tester.widget<FilledButton>(confirmFinder).onPressed, isNull);

      final checksBeforeSecondSave = client.pendingMovesRequests.length;
      // Edit and save while POST is still unresolved.
      await tester.tap(find.byKey(const ValueKey('wall-chain-tool')));
      await tester.pump();
      final canvas = find.byWidgetPredicate(
        (widget) => widget is CustomPaint && widget.painter is PlanPainter,
      );
      await tester.dragFrom(
        tester.getTopLeft(canvas) + const Offset(100, 260),
        const Offset(250, 0),
      );
      await tester.pump();
      await tester.tap(find.widgetWithText(ChoiceChip, 'Select'));
      await tester.pump();

      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: true,
        planRevision: 3,
        moves: [
          PlannerPendingLocationMove(
            assetInstanceId: 'asset-2',
            assetName: 'Fridge',
            itemId: 'it-2',
            itemName: 'Bosch Fridge',
            fromLocationId: 'loc-kitchen',
            fromLocationName: 'Kitchen',
            toLocationId: 'loc-garage',
            toLocationName: 'Garage',
            expectedRevision: 2,
            expectedItemCreatedAt: '2026-12-01T10:00:00Z',
            overlapRatio: 0.90,
          ),
        ],
      );
      await tester.tap(find.byKey(const ValueKey('save-action')));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));

      expect(
        client.pendingMovesRequests.length,
        checksBeforeSecondSave,
        reason: 'save-triggered GET must be deferred while reconcile POST is in flight',
      );
      expect(
        tester.widget<FilledButton>(confirmFinder).onPressed,
        isNull,
        reason:
            'in-flight reconcile lock must remain held across concurrent save',
      );

      // Completing the original POST hides the stale preview immediately while
      // the deferred GET for rev 3 is still pending, so the old preview can
      // never be re-confirmed before the latest moves arrive.
      final deferredGet = Completer<PlannerPendingLocationMoves>();
      client.onFetchPendingLocationMoves = (_, _) => deferredGet.future;
      final submitted = client.reconcileMoveRequests.single;
      inFlightPost.complete(
        PlannerReconcileLocationMovesResult(
          requestId: submitted.requestId,
          planRevision: submitted.planRevision,
          results: [
            PlannerReconcileItemOutcome(
              itemId: submitted.moves.single.itemId,
              status: 'applied',
              locationId: submitted.moves.single.toLocationId,
              revision: 2,
            ),
          ],
        ),
      );
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(client.pendingMovesRequests.length, checksBeforeSecondSave + 1);
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
        reason: 'stale preview must not remain actionable while deferred GET is pending',
      );
      client.onFetchPendingLocationMoves = null;
      deferredGet.complete(client.pendingMovesResponse!);
      await tester.pumpAndSettle();
      expect(
        find.text('Moved Bosch Fridge to Garage. Update HomeHero?'),
        findsOneWidget,
      );

      // Part 2: Entering and resuming AI live sync while a reconcile POST is
      // STILL in flight must clear the preview WITHOUT releasing the in-flight
      // network write lock, so saving after resume defers GET until the first
      // POST actually settles (preventing duplicate concurrent POSTs).
      final observerInFlightPost =
          Completer<PlannerReconcileLocationMovesResult>();
      client.onReconcileLocationMoves = (_, _, _, _) =>
          observerInFlightPost.future;
      await tester.tap(find.byKey(const ValueKey('pending-moves-confirm')));
      await tester.pump();
      expect(client.reconcileMoveRequests, hasLength(2));

      await tester.tap(find.byKey(const ValueKey('ai-live-sync-toggle')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );
      await tester.tap(find.byKey(const ValueKey('ai-live-sync-resume')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );

      // Save after resuming while the pre-observer POST is still unresolved:
      // GET must stay deferred until the unresolved POST completes!
      final checksWhileLocked = client.pendingMovesRequests.length;
      await drawWall(tester, y: 310);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pump();
      expect(
        client.pendingMovesRequests.length,
        checksWhileLocked,
        reason: 'observer enter/resume must not release an in-flight reconcile lock',
      );
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );

      // Once the original POST finishes, the deferred check runs cleanly.
      final secondReq = client.reconcileMoveRequests[1];
      observerInFlightPost.complete(
        PlannerReconcileLocationMovesResult(
          requestId: secondReq.requestId,
          planRevision: secondReq.planRevision,
          results: [
            PlannerReconcileItemOutcome(
              itemId: secondReq.moves.single.itemId,
              status: 'applied',
              locationId: secondReq.moves.single.toLocationId,
              revision: 3,
            ),
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(client.pendingMovesRequests.length, checksWhileLocked + 1);
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsOneWidget,
      );

      // Part 3: Explicit Refresh superseded by a save when both GETs fail must
      // clear the Refresh spinner and re-enable the Refresh button instead of
      // spinning indefinitely.
      client.onReconcileLocationMoves = (_, _, _, _) async =>
          throw const AccountException('Retry needed', statusCode: 503);
      await tester.tap(find.byKey(const ValueKey('pending-moves-confirm')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('pending-moves-refresh')),
        findsOneWidget,
      );

      final firstRefreshGet = Completer<PlannerPendingLocationMoves>();
      final secondSaveGet = Completer<PlannerPendingLocationMoves>();
      var getCall = 0;
      client.onFetchPendingLocationMoves = (_, _) {
        getCall++;
        return getCall == 1 ? firstRefreshGet.future : secondSaveGet.future;
      };
      await tester.tap(find.byKey(const ValueKey('pending-moves-refresh')));
      await tester.pump();
      expect(
        tester
            .widget<TextButton>(
              find.byKey(const ValueKey('pending-moves-refresh')),
            )
            .onPressed,
        isNull,
      );

      // Draw & save while Refresh is pending -> supersedes Refresh GET.
      await tester.tap(find.byKey(const ValueKey('wall-chain-tool')));
      await tester.pump();
      await tester.dragFrom(
        tester.getTopLeft(canvas) + const Offset(100, 360),
        const Offset(250, 0),
      );
      await tester.pump();
      await tester.tap(find.widgetWithText(ChoiceChip, 'Select'));
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('save-action')));
      await tester.pump();

      firstRefreshGet.completeError(
        const AccountException('first failed', statusCode: 502),
      );
      secondSaveGet.completeError(
        const AccountException('second failed', statusCode: 502),
      );
      await tester.pumpAndSettle();
      client.onFetchPendingLocationMoves = null;
      expect(
        tester
            .widget<TextButton>(
              find.byKey(const ValueKey('pending-moves-refresh')),
            )
            .onPressed,
        isNotNull,
        reason: 'superseded explicit Refresh must not spin indefinitely when both GETs fail',
      );
      expect(find.textContaining('second failed'), findsWidgets);

      // Dismiss bar cleanly before testing cross-plan lock isolation and
      // delayed-save account switch.
      await tester.tap(find.byKey(const ValueKey('pending-moves-keep-draft')));
      await tester.pumpAndSettle();

      // Part 4: Starting a reconcile POST on Plan B must NOT erase Plan A's
      // in-flight reconcile lock when returning to Plan A before A's POST settles.
      final planB = client._newPlan('Second Home', seedBytes);
      client.pendingMovesResponse = PlannerPendingLocationMoves(
        isCurrentHome: true,
        reconcileEnabled: true,
        syncAllowed: true,
        planRevision: 8,
        moves: [initialMove],
      );
      await drawWall(tester, y: 380);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pumpAndSettle();

      final planAPost = Completer<PlannerReconcileLocationMovesResult>();
      final planBPost = Completer<PlannerReconcileLocationMovesResult>();
      client.onReconcileLocationMoves = (pId, _, _, _) =>
          pId == plan.id ? planAPost.future : planBPost.future;
      final reqCountBeforeCrossPlan = client.reconcileMoveRequests.length;
      await tester.tap(find.byKey(const ValueKey('pending-moves-confirm')));
      await tester.pump();
      expect(
        client.reconcileMoveRequests,
        hasLength(reqCountBeforeCrossPlan + 1),
      );

      Future<void> openHostedWhileBusy(HostedPlan target) async {
        await tester.tap(find.byKey(const ValueKey('plan-file-menu')));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 300));
        await tester.tap(find.byKey(const ValueKey('plan-menu-open-online')));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 300));
        await tester.tap(find.byKey(ValueKey('online-open-${target.id}')));
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 300));
      }

      await openHostedWhileBusy(planB);
      await drawWall(tester, y: 150);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('pending-moves-confirm')));
      await tester.pump();
      expect(
        client.reconcileMoveRequests,
        hasLength(reqCountBeforeCrossPlan + 2),
      );

      // Return to Plan A while Plan A's POST is STILL unresolved: saving Plan A
      // must keep GET deferred (preventing a second concurrent POST on Plan A).
      await openHostedWhileBusy(plan);
      final checksBeforeReturnSave = client.pendingMovesRequests.length;
      await drawWall(tester, y: 410);
      await tap(tester, find.byKey(const ValueKey('save-action')));
      await tester.pump();
      expect(
        client.pendingMovesRequests.length,
        checksBeforeReturnSave,
        reason: 'Plan B reconcile POST must not erase Plan A in-flight lock',
      );
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );

      // Settle both POSTs cleanly.
      final reqA = client.reconcileMoveRequests[reqCountBeforeCrossPlan];
      final reqB = client.reconcileMoveRequests[reqCountBeforeCrossPlan + 1];
      planBPost.complete(
        PlannerReconcileLocationMovesResult(
          requestId: reqB.requestId,
          planRevision: reqB.planRevision,
          results: [
            PlannerReconcileItemOutcome(
              itemId: reqB.moves.single.itemId,
              status: 'applied',
              locationId: reqB.moves.single.toLocationId,
              revision: 2,
            ),
          ],
        ),
      );
      planAPost.complete(
        PlannerReconcileLocationMovesResult(
          requestId: reqA.requestId,
          planRevision: reqA.planRevision,
          results: [
            PlannerReconcileItemOutcome(
              itemId: reqA.moves.single.itemId,
              status: 'applied',
              locationId: reqA.moves.single.toLocationId,
              revision: 2,
            ),
          ],
        ),
      );
      await tester.pumpAndSettle();
      expect(client.pendingMovesRequests.length, checksBeforeReturnSave + 1);
      await tester.tap(find.byKey(const ValueKey('pending-moves-keep-draft')));
      await tester.pumpAndSettle();

      // Part 5: A delayed hosted save completing after an account switch MUST
      // NOT restore `_hostedPlan` or launch pending-move discovery under the
      // new account.
      await drawWall(tester, y: 440);
      final pendingSave = Completer<HostedPlan>();
      client.pendingSave = pendingSave;
      final checksBeforeSwitch = client.pendingMovesRequests.length;
      tester
          .widget<InkWell>(find.byKey(const ValueKey('save-action')))
          .onTap!();
      await tester.pump();

      tester
          .widget<AccountButton>(find.byType(AccountButton))
          .onSessionChanged!(const AccountSession(token: 'account-b-token'));
      await tester.pump();
      expectOfflineTitle('Race Guard Home • Unsaved');

      pendingSave.complete(
        HostedPlan(
          id: plan.id,
          title: plan.title,
          revision: '99',
          updatedAt: DateTime.utc(2026),
        ),
      );
      await tester.pumpAndSettle();

      expectOfflineTitle('Race Guard Home • Unsaved');
      expect(
        client.pendingMovesRequests.length,
        checksBeforeSwitch,
        reason:
            'delayed save after account switch must never query pending moves',
      );
      expect(
        find.byKey(const ValueKey('pending-location-moves-bar')),
        findsNothing,
      );
    },
  );
}
