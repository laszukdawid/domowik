import 'dart:async';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/property_planner.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

const _session = AccountSession(token: 'csrf');

class _Plans extends Fake implements HostedPlanClient {
  final plans = <HostedPlan>[
    HostedPlan(
      id: 'plan-1',
      title: 'Current',
      revision: '1',
      updatedAt: DateTime.utc(2026),
    ),
    HostedPlan(
      id: 'plan-2',
      title: 'Cabin',
      revision: '2',
      updatedAt: DateTime.utc(2026),
    ),
  ];
  var nextId = 3;

  @override
  Future<List<HostedPlan>> listPlans(AccountSession session) async =>
      List.of(plans);

  @override
  Future<HostedPlan> createPlan(AccountSession session, String title) async {
    final plan = HostedPlan(
      id: 'plan-${nextId++}',
      title: title,
      revision: '1',
      updatedAt: DateTime.utc(2026),
    );
    plans.add(plan);
    return plan;
  }
}

class _PropertyClient extends Fake implements PropertyPlannerClient {
  final linked = <PlannerPlanSummary>[
    const PlannerPlanSummary(id: 'plan-1', title: 'Current'),
  ];
  final links = <String, String>{};
  final calls = <String>[];
  Completer<PlannerPropertyOverview>? pendingOverview;
  Completer<PlannerPlanContext>? pendingPlanContext;

  PlannerPropertyOverview overview() => PlannerPropertyOverview(
    property: const PlannerNamedId(id: 'property-1', name: 'Home'),
    locations: const [PlannerNamedId(id: 'location-1', name: 'Kitchen')],
    plans: List.of(linked),
  );

  @override
  Future<PlannerPropertyOverview> propertyOverview(
    AccountSession session, {
    String? propertyHint,
  }) {
    calls.add('overview:$propertyHint');
    return pendingOverview?.future ?? Future.value(overview());
  }

  @override
  Future<void> linkPlanProperty(
    AccountSession session,
    String planId,
    String propertyId,
  ) async {
    calls.add('link-plan:$planId:$propertyId');
    final planTitle = switch (planId) {
      'plan-2' => 'Cabin',
      _ => 'Alternative layout',
    };
    if (!linked.any((plan) => plan.id == planId)) {
      linked.add(PlannerPlanSummary(id: planId, title: planTitle));
    }
  }

  @override
  Future<void> unlinkPlanProperty(AccountSession session, String planId) async {
    calls.add('unlink-plan:$planId');
    linked.removeWhere((plan) => plan.id == planId);
  }

  String? currentHomeResponsePropertyIdOverride;

  @override
  Future<PlannerCurrentHomeStatus> setCurrentHomePlan(
    AccountSession session,
    String planId, {
    String? expectedPropertyId,
  }) async {
    calls.add('set-current-home:$planId:${expectedPropertyId ?? ''}');
    for (var i = 0; i < linked.length; i++) {
      final p = linked[i];
      linked[i] = PlannerPlanSummary(
        id: p.id,
        title: p.title,
        isCurrentHome: p.id == planId,
      );
    }
    return PlannerCurrentHomeStatus(
      planId: planId,
      propertyId: currentHomeResponsePropertyIdOverride ?? 'property-1',
      isCurrentHome: true,
      confirmedRevision: '1',
    );
  }

  @override
  Future<void> clearCurrentHomePlan(
    AccountSession session,
    String planId, {
    String? expectedPropertyId,
  }) async {
    calls.add('clear-current-home:$planId:${expectedPropertyId ?? ''}');
    for (var i = 0; i < linked.length; i++) {
      final p = linked[i];
      if (p.id == planId) {
        linked[i] = PlannerPlanSummary(
          id: p.id,
          title: p.title,
          isCurrentHome: false,
        );
      }
    }
  }

  @override
  Future<PlannerPlanContext> planPropertyContext(
    AccountSession session,
    String planId,
  ) {
    calls.add('context:$planId');
    return pendingPlanContext?.future ??
        Future.value(
          PlannerPlanContext(
            plan: PlannerPlanSummary(id: planId, title: 'Current'),
            property: const PlannerNamedId(id: 'property-1', name: 'Home'),
            locations: const [
              PlannerNamedId(id: 'location-1', name: 'Kitchen'),
            ],
            roomLinks: [
              if (links['room-1'] case final locationId?)
                PlannerRoomLink(roomId: 'room-1', locationId: locationId),
            ],
          ),
        );
  }

  @override
  Future<void> linkRoomLocation(
    AccountSession session,
    String planId,
    String roomId,
    String locationId,
  ) async {
    calls.add('link-room:$planId:$roomId:$locationId');
    links[roomId] = locationId;
  }

  @override
  Future<void> unlinkRoomLocation(
    AccountSession session,
    String planId,
    String roomId,
  ) async {
    calls.add('unlink-room:$planId:$roomId');
    links.remove(roomId);
  }

  @override
  Future<PlannerRoomInventory> roomInventory(
    AccountSession session,
    String planId,
    String roomId,
  ) async {
    calls.add('inventory:$planId:$roomId');
    return const PlannerRoomInventory(
      property: PlannerNamedId(id: 'property-1', name: 'Home'),
      location: PlannerNamedId(id: 'location-1', name: 'Kitchen'),
      roomId: 'room-1',
      items: [
        PlannerInventoryItem(
          id: 'item/1',
          name: 'Mixer',
          detailsUrl: 'https://console.homehero.pro/view/item%2F1',
        ),
      ],
    );
  }

  @override
  Future<bool> openItemUri(Uri uri) async {
    calls.add('open:${uri.toString()}');
    return true;
  }
}

Widget _app(Widget child) => MaterialApp(home: Scaffold(body: child));

void main() {
  test('validates a property hint and fixed HomeHero item URLs', () {
    expect(validatedPropertyHint('property-1'), 'property-1');
    expect(validatedPropertyHint('bad/id'), isNull);
    expect(validatedPropertyHint('x' * 129), isNull);
    expect(
      validatedHomeHeroItemUri('https://console.homehero.pro/view/item%2F1')
          ?.host,
      'console.homehero.pro',
    );
    expect(
      validatedHomeHeroItemUri(
        'https://console.homehero.pro/view/item%2Fsamsung-fridge',
        expectedItemId: 'item/samsung-fridge',
      )?.toString(),
      'https://console.homehero.pro/view/item%2Fsamsung-fridge',
    );
    expect(
      validatedHomeHeroItemUri(
        'https://console.homehero.pro/view/item%2Fother-fridge',
        expectedItemId: 'item/samsung-fridge',
      ),
      isNull,
    );
    expect(
      validatedHomeHeroItemUri(
        'https://console.homehero.pro.evil.test/view/item',
      ),
      isNull,
    );
    expect(
      validatedHomeHeroItemUri('http://console.homehero.pro/view/item'),
      isNull,
    );
    expect(
      validatedHomeHeroItemUri(
        'https://console.homehero.pro/view/item?next=https://evil.test',
      ),
      isNull,
    );
  });

  test('validates configurable HomeHero Console origins and fails closed', () {
    expect(
      validatedHomeHeroConsoleOrigin('https://Console.Example.Test:8446/')
          ?.origin,
      'https://console.example.test:8446',
    );
    expect(
      validatedHomeHeroConsoleOrigin('https://console.homehero.pro:443')
          ?.origin,
      'https://console.homehero.pro',
    );
    expect(
      validatedHomeHeroConsoleOrigin('http://localhost:8081')?.origin,
      'http://localhost:8081',
    );
    expect(
      validatedHomeHeroConsoleOrigin('http://127.0.0.1:8081')?.origin,
      'http://127.0.0.1:8081',
    );
    expect(
      validatedHomeHeroConsoleOrigin('http://[::1]:8081')?.origin,
      'http://[::1]:8081',
    );

    // Reject insecure non-loopback HTTP, paths, credentials, queries, fragments, empty
    for (final bad in [
      '',
      '   ',
      'http://console.homehero.pro',
      'http://console.example:8446',
      'javascript:alert(1)',
      'https://console.example/subpath',
      'https://user:pass@console.example',
      'https://@console.example',
      'https://console.example?next=1',
      'https://console.example#frag',
      'https://console.example:0',
      'https://console.example:',
      'https://console.example:/',
      'https://console.example\\evil',
    ]) {
      expect(validatedHomeHeroConsoleOrigin(bad), isNull, reason: bad);
      expect(
        validatedHomeHeroItemUri(
          'https://console.homehero.pro/view/item-1',
          consoleOrigin: bad,
        ),
        isNull,
        reason: 'must fail closed for override $bad',
      );
    }

    // Reject empty userinfo or empty port in item URL authority
    expect(
      validatedHomeHeroItemUri('https://@console.homehero.pro/view/item-1'),
      isNull,
    );
    expect(
      validatedHomeHeroItemUri('https://console.homehero.pro:/view/item-1'),
      isNull,
    );

    // Custom HTTPS origin with custom port
    const customOrigin = 'https://console.staging.example:8446';
    expect(
      validatedHomeHeroItemUri(
        'https://console.staging.example:8446/view/item-1',
        expectedItemId: 'item-1',
        consoleOrigin: customOrigin,
      )?.toString(),
      'https://console.staging.example:8446/view/item-1',
    );
    expect(
      validatedHomeHeroItemUri(
        'https://console.homehero.pro/view/item-1',
        consoleOrigin: customOrigin,
      ),
      isNull,
    );
    expect(
      validatedHomeHeroItemUri(
        'https://console.staging.example:9999/view/item-1',
        consoleOrigin: customOrigin,
      ),
      isNull,
    );

    // Loopback HTTP origin
    expect(
      validatedHomeHeroItemUri(
        'http://localhost:8081/view/item-2',
        expectedItemId: 'item-2',
        consoleOrigin: 'http://localhost:8081',
      )?.toString(),
      'http://localhost:8081/view/item-2',
    );
  });

  testWidgets(
    'lists, links, creates, opens and unlinks property plan alternatives',
    (tester) async {
      final propertyClient = _PropertyClient();
      final planClient = _Plans();
      final sessionChanges = ValueNotifier<int>(0);
      addTearDown(sessionChanges.dispose);
      final documentChanges = ValueNotifier<int>(0);
      addTearDown(documentChanges.dispose);
      final opened = <String>[];
      await tester.pumpWidget(
        _app(
          PropertyPlannerManagerButton(
            client: propertyClient,
            planClient: planClient,
            session: _session,
            propertyHint: 'property-1',
            isSessionCurrent: (_) => true,
            sessionChanges: sessionChanges,
            onOpen: (plan) async {
              opened.add(plan.id);
              documentChanges.value++;
              return true;
            },
          ),
        ),
      );

      await tester.tap(find.byKey(const ValueKey('property-plans-button')));
      await tester.pumpAndSettle();
      expect(find.text('HomeHero property: Home'), findsOneWidget);
      expect(
        find.text('Sign-in and property access are checked separately.'),
        findsNothing,
      );
      expect(find.byIcon(Icons.open_in_new), findsNothing);
      expect(find.text('Current'), findsOneWidget);

      await tester.tap(
        find.byKey(const ValueKey('property-planner-link-existing')),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('property-link-plan-plan-2')));
      await tester.pumpAndSettle();
      expect(find.text('Cabin'), findsOneWidget);
      expect(propertyClient.calls, contains('link-plan:plan-2:property-1'));

      await tester.tap(find.byKey(const ValueKey('property-planner-create')));
      await tester.pumpAndSettle();
      await tester.tap(
        find.byKey(const ValueKey('property-planner-title-confirm')),
      );
      await tester.pumpAndSettle();
      expect(propertyClient.linked.map((plan) => plan.id), contains('plan-3'));
      expect(find.text('Alternative layout'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('property-plan-plan-2')));
      await tester.pumpAndSettle();
      expect(opened, ['plan-2']);
      expect(
        find.byKey(const ValueKey('property-planner-dialog')),
        findsNothing,
      );

      await tester.tap(find.byKey(const ValueKey('property-plans-button')));
      await tester.pumpAndSettle();
      await tester.tap(
        find.byKey(const ValueKey('property-plan-unlink-plan-2')),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Unlink').last);
      await tester.pumpAndSettle();
      expect(opened, ['plan-2'], reason: 'unlinking does not open the plan');
      expect(propertyClient.linked.any((plan) => plan.id == 'plan-2'), isFalse);
    },
  );

  testWidgets(
    'links a named room to a chosen location and reads transient inventory',
    (tester) async {
      final client = _PropertyClient();
      final sessionChanges = ValueNotifier<int>(0);
      addTearDown(sessionChanges.dispose);
      final contextChanges = ValueNotifier<int>(0);
      addTearDown(contextChanges.dispose);
      await tester.pumpWidget(
        _app(
          PropertyRoomInventoryDialog(
            client: client,
            session: _session,
            planId: 'plan-1',
            roomId: 'room-1',
            roomName: 'Kitchen room',
            isContextCurrent: () => true,
            sessionChanges: sessionChanges,
            contextChanges: contextChanges,
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(
        find.text('Choose a location to link this room and view inventory.'),
        findsOneWidget,
      );

      await tester.tap(find.byKey(const ValueKey('room-location-picker')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Kitchen').last);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('room-location-link')));
      await tester.pumpAndSettle();
      expect(find.text('Mixer'), findsOneWidget);
      expect(client.calls, contains('inventory:plan-1:room-1'));

      await tester.tap(find.byTooltip('Open item in HomeHero'));
      await tester.pump();
      expect(
        client.calls,
        contains('open:https://console.homehero.pro/view/item%2F1'),
      );

      await tester.tap(find.byKey(const ValueKey('room-location-unlink')));
      await tester.pumpAndSettle();
      expect(client.links, isEmpty);
      expect(
        find.text('Choose a location to link this room and view inventory.'),
        findsOneWidget,
      );
    },
  );

  testWidgets('discards a delayed property result after the account changes', (
    tester,
  ) async {
    final client = _PropertyClient()
      ..pendingOverview = Completer<PlannerPropertyOverview>();
    final planClient = _Plans();
    final sessionChanges = ValueNotifier<int>(0);
    addTearDown(sessionChanges.dispose);
    var current = true;
    await tester.pumpWidget(
      _app(
        PropertyPlannerManagerButton(
          client: client,
          planClient: planClient,
          session: _session,
          propertyHint: null,
          isSessionCurrent: (_) => current,
          sessionChanges: sessionChanges,
          onOpen: (_) async => true,
        ),
      ),
    );
    await tester.tap(find.byKey(const ValueKey('property-plans-button')));
    await tester.pump();
    current = false;
    client.pendingOverview!.complete(
      const PlannerPropertyOverview(
        property: PlannerNamedId(
          id: 'stale',
          name: 'Old account private property',
        ),
        locations: [],
        plans: [],
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));

    expect(find.text('Old account private property'), findsNothing);
  });

  testWidgets('session notification clears an already loaded room inventory', (
    tester,
  ) async {
    final client = _PropertyClient()..links['room-1'] = 'location-1';
    final sessionChanges = ValueNotifier<int>(0);
    addTearDown(sessionChanges.dispose);
    final contextChanges = ValueNotifier<int>(0);
    addTearDown(contextChanges.dispose);
    await tester.pumpWidget(
      _app(
        PropertyRoomInventoryDialog(
          client: client,
          session: _session,
          planId: 'plan-1',
          roomId: 'room-1',
          roomName: 'Kitchen room',
          isContextCurrent: () => sessionChanges.value == 0,
          sessionChanges: sessionChanges,
          contextChanges: contextChanges,
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Mixer'), findsOneWidget);

    sessionChanges.value++;
    await tester.pump();

    expect(find.text('Mixer'), findsNothing);
    expect(
      find.textContaining('account, plan or room changed'),
      findsOneWidget,
    );
    expect(client.calls.where((call) => call.startsWith('open:')), isEmpty);
  });

  testWidgets(
    'stale item tap is refused even before the context notifier rebuilds',
    (tester) async {
      final client = _PropertyClient()..links['room-1'] = 'location-1';
      final sessionChanges = ValueNotifier<int>(0);
      addTearDown(sessionChanges.dispose);
      final contextChanges = ValueNotifier<int>(0);
      addTearDown(contextChanges.dispose);
      var current = true;
      await tester.pumpWidget(
        _app(
          PropertyRoomInventoryDialog(
            client: client,
            session: _session,
            planId: 'plan-1',
            roomId: 'room-1',
            roomName: 'Kitchen room',
            isContextCurrent: () => current,
            sessionChanges: sessionChanges,
            contextChanges: contextChanges,
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(find.text('Mixer'), findsOneWidget);

      current = false;
      await tester.tap(find.byTooltip('Open item in HomeHero'));
      await tester.pump();

      expect(client.calls.where((call) => call.startsWith('open:')), isEmpty);
      expect(find.text('Mixer'), findsNothing);
    },
  );

  testWidgets('discards delayed room context after the current plan changes', (
    tester,
  ) async {
    final client = _PropertyClient()
      ..pendingPlanContext = Completer<PlannerPlanContext>();
    final sessionChanges = ValueNotifier<int>(0);
    addTearDown(sessionChanges.dispose);
    final contextChanges = ValueNotifier<int>(0);
    addTearDown(contextChanges.dispose);
    var current = true;
    await tester.pumpWidget(
      _app(
        PropertyRoomInventoryDialog(
          client: client,
          session: _session,
          planId: 'plan-1',
          roomId: 'room-1',
          roomName: 'Kitchen room',
          isContextCurrent: () => current,
          sessionChanges: sessionChanges,
          contextChanges: contextChanges,
        ),
      ),
    );
    await tester.pump();
    current = false;
    client.pendingPlanContext!.complete(
      const PlannerPlanContext(
        plan: PlannerPlanSummary(id: 'old-plan', title: 'Old plan'),
        property: PlannerNamedId(id: 'old-property', name: 'Stale property'),
        locations: [],
        roomLinks: [],
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));

    expect(find.text('Property: Stale property'), findsNothing);
    expect(
      find.text('Choose a location to link this room and view inventory.'),
      findsNothing,
    );
  });

  testWidgets(
    'PropertyRoomInventoryDialog readOnly keeps item viewing enabled while disabling location writes',
    (tester) async {
      final client = _PropertyClient()..links['room-1'] = 'location-1';
      final sessionChanges = ValueNotifier<int>(0);
      addTearDown(sessionChanges.dispose);
      final contextChanges = ValueNotifier<int>(0);
      addTearDown(contextChanges.dispose);
      await tester.pumpWidget(
        _app(
          PropertyRoomInventoryDialog(
            client: client,
            session: _session,
            planId: 'plan-1',
            roomId: 'room-1',
            roomName: 'Kitchen room',
            readOnly: true,
            isContextCurrent: () => true,
            sessionChanges: sessionChanges,
            contextChanges: contextChanges,
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Reading linked items and opening them in HomeHero stays enabled.
      expect(
        find.byKey(const ValueKey('homehero-item-item/1')),
        findsOneWidget,
      );
      await tester.tap(find.byTooltip('Open item in HomeHero'));
      await tester.pump();
      expect(
        client.calls,
        contains('open:https://console.homehero.pro/view/item%2F1'),
      );

      // Location picker, Link location, and Unlink location are disabled.
      final linkBtn = tester.widget<FilledButton>(
        find.byKey(const ValueKey('room-location-link')),
      );
      final unlinkBtn = tester.widget<OutlinedButton>(
        find.byKey(const ValueKey('room-location-unlink')),
      );
      expect(linkBtn.onPressed, isNull);
      expect(unlinkBtn.onPressed, isNull);
      expect(client.calls.where((c) => c.startsWith('link-room:')), isEmpty);
      expect(client.calls.where((c) => c.startsWith('unlink-room:')), isEmpty);
    },
  );

  test(
    'validatedLocateRef and Stage 3 model parsers validate strict bounds',
    () {
      const validRef = 'locref_0123456789abcdef0123456789abcdef';
      expect(validatedLocateRef(validRef), validRef);
      expect(validatedLocateRef('locref_short'), isNull);
      expect(validatedLocateRef('not_locref_1234567890'), isNull);
      expect(validatedLocateRef('locref_../traversal0000'), isNull);
      expect(validatedLocateRef(null), isNull);

      final target = PlannerLocateTarget.fromJson({
        'planId': 'plan-1',
        'propertyId': 'prop-1',
        'levelId': 'level-2',
        'entityKind': 'asset',
        'entityId': 'asset-9',
      });
      expect(target.planId, 'plan-1');
      expect(target.levelId, 'level-2');
      expect(target.entityKind, 'asset');
      expect(target.entityId, 'asset-9');

      expect(
        () => PlannerLocateTarget.fromJson({
          'planId': 'plan-1',
          'propertyId': 'prop-1',
          'levelId': 'level-2',
          'entityKind': 'wall',
          'entityId': 'w-1',
        }),
        throwsA(isA<AccountException>()),
      );

      final ctx = PlannerPlanContext.fromJson({
        'plan': {'id': 'plan-1', 'title': 'Our Home', 'isCurrentHome': true},
        'property': {'id': 'prop-1', 'name': 'Home'},
        'locations': const [],
        'roomLinks': const [],
        'assetLocationLinks': [
          {'assetInstanceId': 'desk-1', 'locationId': 'loc-desk'},
        ],
      });
      expect(ctx.plan.isCurrentHome, isTrue);
      expect(ctx.assetLocationLinks, hasLength(1));
      expect(ctx.assetLocationLinks.single.locationId, 'loc-desk');
    },
  );

  testWidgets(
    'Property plans dialog shows Current Home vs Draft / Alternative badges and toggles authority',
    (tester) async {
      final plans = _Plans();
      final client = _PropertyClient();
      client.linked
        ..clear()
        ..addAll(const [
          PlannerPlanSummary(
            id: 'plan-1',
            title: 'Current',
            isCurrentHome: true,
          ),
          PlannerPlanSummary(
            id: 'plan-2',
            title: 'Cabin',
            isCurrentHome: false,
          ),
        ]);
      final sessionChanges = ValueNotifier<int>(0);
      addTearDown(sessionChanges.dispose);

      await tester.pumpWidget(
        _app(
          PropertyPlannerManagerButton(
            client: client,
            planClient: plans,
            session: _session,
            propertyHint: 'property-1',
            isSessionCurrent: (s) => identical(s, _session),
            sessionChanges: sessionChanges,
            onOpen: (_) async => true,
          ),
        ),
      );
      await tester.tap(find.byKey(const ValueKey('property-plans-button')));
      await tester.pumpAndSettle();

      expect(find.text('Current Home'), findsOneWidget);
      expect(find.text('Draft / Alternative'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('property-plan-set-current-plan-2')),
        findsOneWidget,
      );

      // Switch Current Home to plan-2.
      await tester.tap(
        find.byKey(const ValueKey('property-plan-set-current-plan-2')),
      );
      await tester.pumpAndSettle();
      expect(client.calls, contains('set-current-home:plan-2:property-1'));
      expect(
        find.byKey(const ValueKey('property-plan-clear-current-plan-2')),
        findsOneWidget,
      );
      expect(
        find.byKey(const ValueKey('property-plan-set-current-plan-1')),
        findsOneWidget,
      );

      // Clear Current Home -> neither plan is promoted silently.
      await tester.tap(
        find.byKey(const ValueKey('property-plan-clear-current-plan-2')),
      );
      await tester.pumpAndSettle();
      expect(client.calls, contains('clear-current-home:plan-2:property-1'));
      expect(find.text('Current Home'), findsNothing);
      expect(find.text('Draft / Alternative'), findsNWidgets(2));

      // Response propertyId mismatch surfaces an explicit error and refreshes.
      client.currentHomeResponsePropertyIdOverride = 'property-other';
      await tester.tap(
        find.byKey(const ValueKey('property-plan-set-current-plan-1')),
      );
      await tester.pumpAndSettle();
      expect(
        find.textContaining('linked to a different property'),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'Property plans dialog hides Current Home controls when older server omits isCurrentHome',
    (tester) async {
      final plans = _Plans();
      final client = _PropertyClient();
      client.linked
        ..clear()
        ..add(
          PlannerPlanSummary.fromJson(const {
            'id': 'plan-1',
            'title': 'Current',
          }),
        );
      expect(client.linked.single.isCurrentHome, isNull);
      final sessionChanges = ValueNotifier<int>(0);
      addTearDown(sessionChanges.dispose);

      await tester.pumpWidget(
        _app(
          PropertyPlannerManagerButton(
            client: client,
            planClient: plans,
            session: _session,
            propertyHint: 'property-1',
            isSessionCurrent: (s) => identical(s, _session),
            sessionChanges: sessionChanges,
            onOpen: (_) async => true,
          ),
        ),
      );
      await tester.tap(find.byKey(const ValueKey('property-plans-button')));
      await tester.pumpAndSettle();

      expect(find.text('Current'), findsOneWidget);
      expect(find.text('Current Home'), findsNothing);
      expect(find.text('Draft / Alternative'), findsNothing);
      expect(
        find.byKey(const ValueKey('property-plan-set-current-plan-1')),
        findsNothing,
      );
      expect(
        find.byKey(const ValueKey('property-plan-clear-current-plan-1')),
        findsNothing,
      );
    },
  );

  test('PlannerPendingLocationMoves and reconcile results handle nullable syncAllowed and validation', () {
    final emptyUnknownSync = PlannerPendingLocationMoves.fromJson(const {
      'isCurrentHome': true,
      'reconcileEnabled': true,
      'planRevision': 4,
      'confirmedRevision': 3,
      'moves': <Object?>[],
    });
    expect(emptyUnknownSync.isCurrentHome, isTrue);
    expect(emptyUnknownSync.reconcileEnabled, isTrue);
    expect(emptyUnknownSync.syncAllowed, isNull);
    expect(emptyUnknownSync.planRevision, 4);
    expect(emptyUnknownSync.confirmedRevision, 3);
    expect(emptyUnknownSync.moves, isEmpty);

    final pending = PlannerPendingLocationMoves.fromJson(const {
      'isCurrentHome': true,
      'reconcileEnabled': true,
      'syncAllowed': true,
      'planRevision': 5,
      'moves': [
        {
          'assetInstanceId': 'asset-1',
          'assetName': 'Microwave',
          'itemId': 'it-1',
          'itemName': 'Breville Microwave',
          'fromLocationId': 'loc-kitchen',
          'fromLocationName': 'Kitchen',
          'toLocationId': 'loc-utility',
          'toLocationName': 'Utility Room',
          'expectedRevision': 2,
          'expectedItemCreatedAt': '2026-12-01T10:00:00Z',
          'overlapRatio': 0.92,
        },
      ],
    });
    expect(pending.syncAllowed, isTrue);
    expect(pending.moves, hasLength(1));
    expect(pending.moves.single.itemId, 'it-1');
    expect(pending.moves.single.expectedRevision, 2);
    expect(pending.moves.single.overlapRatio, closeTo(0.92, 1e-6));

    expect(
      () => PlannerPendingLocationMove.fromJson(const {
        'assetInstanceId': 'asset-1',
        'assetName': 'Microwave',
        'itemId': 'it-1',
        'itemName': 'Breville Microwave',
        'toLocationId': 'loc-utility',
        'toLocationName': 'Utility Room',
        'expectedRevision': 0,
        'expectedItemCreatedAt': '2026-12-01T10:00:00Z',
        'overlapRatio': 0.92,
      }),
      throwsA(isA<AccountException>()),
    );

    // Fractional numeric revisions (e.g. 5.9) must never silently truncate.
    expect(
      () => PlannerPendingLocationMove.fromJson(const {
        'assetInstanceId': 'asset-1',
        'assetName': 'Microwave',
        'itemId': 'it-1',
        'itemName': 'Breville Microwave',
        'toLocationId': 'loc-utility',
        'toLocationName': 'Utility Room',
        'expectedRevision': 2.7,
        'expectedItemCreatedAt': '2026-12-01T10:00:00Z',
        'overlapRatio': 0.92,
      }),
      throwsA(isA<AccountException>()),
    );
    expect(
      () => PlannerPendingLocationMoves.fromJson(const {
        'isCurrentHome': true,
        'reconcileEnabled': true,
        'planRevision': 5.9,
        'moves': <Object?>[],
      }),
      throwsA(isA<AccountException>()),
    );
    expect(
      () => PlannerReconcileLocationMovesResult.fromJson(const {
        'requestId': '00000000-0000-4000-8000-000000000001',
        'planRevision': 5.9,
        'results': <Object?>[],
      }),
      throwsA(isA<AccountException>()),
    );
    expect(
      () => PlannerReconcileItemOutcome.fromJson(const {
        'itemId': 'it-1',
        'status': 'applied',
        'revision': 3.5,
      }),
      throwsA(isA<AccountException>()),
    );

    final outcome = PlannerReconcileLocationMovesResult.fromJson(const {
      'requestId': '00000000-0000-4000-8000-000000000001',
      'planRevision': 5,
      'results': [
        {
          'itemId': 'it-1',
          'status': 'applied',
          'locationId': 'loc-utility',
          'revision': 3,
        },
        {
          'itemId': 'it-2',
          'status': 'conflict',
          'currentLocationId': 'loc-garage',
          'currentRevision': 9,
        },
      ],
    });
    expect(outcome.results[0].isSettled, isTrue);
    expect(outcome.results[1].isSettled, isFalse);
    expect(outcome.results[1].currentLocationId, 'loc-garage');
  });
}
