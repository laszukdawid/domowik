import 'dart:async';
import 'dart:ffi' hide Size;
import 'dart:io';

import 'package:domowik_bridge_plugin/domowik_bridge_plugin.dart';
import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/core/ffi_core.dart';
import 'package:domowik_editor/main.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

const _testSession = AccountSession(token: 'csrf-token');

Map<String, Object?> _rectRoomFragment({
  required String name,
  double widthMm = 4000,
  double heightMm = 3200,
  double thicknessMm = 150,
}) => {
  'schemaVersion': 1,
  'name': name,
  'ceilingHeightMm': 2600.0,
  'verticesMm': [
    [0.0, 0.0],
    [widthMm, 0.0],
    [widthMm, heightMm],
    [0.0, heightMm],
  ],
  'walls': [
    {'thicknessMm': thicknessMm},
    {'thicknessMm': thicknessMm},
    {'thicknessMm': thicknessMm},
    {'thicknessMm': thicknessMm},
  ],
  'openings': [
    {
      'kind': 'door',
      'wallIndex': 0,
      'nearJambMm': 1000.0,
      'widthMm': 900.0,
      'heightMm': 2050.0,
      'sillMm': 0.0,
    },
  ],
};

class _FakeHostedScannerClient
    implements
        AccountClient,
        HostedCapabilitiesClient,
        HostedRoomDraftClient,
        RoomSourceLaunchCapability,
        RoomDraftEventSource,
        RoomDraftPlacementAcknowledger,
        SameOriginNavigationClient {
  _FakeHostedScannerClient({
    this.session,
    this.supportsSameOriginRoomLaunch = true,
    Map<String, (HostedRoomDraftSummary, Map<String, Object?>)>? drafts,
  }) : drafts = drafts ?? {};

  AccountSession? session;
  @override
  final bool supportsSameOriginRoomLaunch;
  final HostedCapabilities capabilities = const HostedCapabilities(
    roomDraftSource: HostedRoomDraftSource(
      enabled: true,
      kind: 'photoCapture',
      launchPath: '/capture-tool/',
      signInPath: '/auth/start?next=%2Fcapture-tool%2F',
      label: 'Scan a room from photos',
    ),
  );
  final Map<String, (HostedRoomDraftSummary, Map<String, Object?>)> drafts;

  int capabilityRequests = 0;
  final List<String> openedSources = [];
  final List<String> navigatedPaths = [];
  final List<Set<String>> removedQueryParams = [];
  final List<String> fetchedDraftIds = [];
  final List<
    (String draftId, String launchToken, RoomDraftPlacementHandoffState state)
  >
  handoffEvents = [];
  final List<void Function(RoomDraftPublishedEvent)> _eventListeners = [];
  Completer<void>? listRoomDraftsGate;

  @override
  void sendRoomDraftPlacementHandoff({
    required String draftId,
    required String launchToken,
    required RoomDraftPlacementHandoffState state,
  }) {
    handoffEvents.add((draftId, launchToken, state));
  }

  void emitDraftPublished(RoomDraftPublishedEvent event) {
    for (final listener in List.of(_eventListeners)) {
      listener(event);
    }
  }

  @override
  ServerEndpoint get server => ServerEndpoint('https://planner.example');

  @override
  bool get signInLeavesEditor => true;

  @override
  Future<AccountSession?> restore() async => session;

  @override
  Future<AccountSession?> signIn() async => session;

  @override
  Future<void> signOut(AccountSession session) async {
    this.session = null;
  }

  @override
  Future<AccountProfile> profile(AccountSession session) async =>
      const AccountProfile(email: 'architect@example.com', plans: []);

  @override
  Future<HostedCapabilities> getCapabilities() async {
    capabilityRequests++;
    return capabilities;
  }

  @override
  Future<HostedRoomDraftList> listRoomDrafts(AccountSession session) async {
    final gate = listRoomDraftsGate;
    if (gate != null) {
      await gate.future;
    }
    return HostedRoomDraftList(
      drafts: [for (final entry in drafts.values) entry.$1],
      source: capabilities.roomDraftSource,
    );
  }

  @override
  Future<HostedRoomDraftDetail> getRoomDraft(
    AccountSession session,
    String draftId,
  ) async {
    fetchedDraftIds.add(draftId);
    final entry = drafts[draftId];
    if (entry == null) {
      throw const AccountException('Room draft not found', statusCode: 404);
    }
    return HostedRoomDraftDetail(summary: entry.$1, fragment: entry.$2);
  }

  @override
  Future<void> deleteRoomDraft(AccountSession session, String draftId) async {
    drafts.remove(draftId);
  }

  @override
  Future<bool> openSameOriginRoomSource(String relativePath) async {
    final safe = validatedSameOriginRelativePath(relativePath);
    if (safe == null) return false;
    openedSources.add(safe);
    return true;
  }

  @override
  Future<bool> navigateSameOrigin(String relativePath) async {
    final safe = validatedSameOriginRelativePath(relativePath);
    if (safe == null) return false;
    navigatedPaths.add(safe);
    return true;
  }

  @override
  void replaceBrowserQueryParamRemoval(Set<String> paramNames) {
    removedQueryParams.add(Set<String>.of(paramNames));
  }

  @override
  void Function() subscribeRoomDraftEvents(
    void Function(RoomDraftPublishedEvent event) onEvent,
  ) {
    _eventListeners.add(onEvent);
    return () => _eventListeners.remove(onEvent);
  }
}

void main() {
  late Bridge bridge;

  setUp(() {
    final suffix = Platform.isMacOS ? 'dylib' : 'so';
    bridge = Bridge.fromLibrary(
      DynamicLibrary.open(
        File('target/release/libdomowik_bridge.$suffix').absolute.path,
      ),
    );
  });

  Future<void> pumpPlanner(
    WidgetTester tester, {
    AccountClient? accountClient,
    Uri? startupUri,
    String? propertyHint,
  }) async {
    await tester.binding.setSurfaceSize(const Size(1400, 900));
    addTearDown(() => tester.binding.setSurfaceSize(null));
    await tester.pumpWidget(
      MaterialApp(
        home: PlanPage(
          bridgeLoader: () => FfiCore(bridge),
          accountClient: accountClient,
          startupUri: startupUri,
          propertyHint: propertyHint,
        ),
      ),
    );
    await tester.pumpAndSettle();
    addTearDown(() async {
      await tester.pumpWidget(const SizedBox.shrink());
      expect(bridge.openPlans(), 0);
      expect(bridge.outstandingBuffers(), 0);
    });
  }

  Finder canvasFinder() => find.byWidgetPredicate(
    (widget) => widget is CustomPaint && widget.painter is PlanPainter,
  );

  PlanPainter painter(WidgetTester tester) =>
      tester.widget<CustomPaint>(canvasFinder()).painter! as PlanPainter;

  testWidgets(
    'signed-out capability discovery shows Scan CTA with Sign in to scan helper and navigates same-origin',
    (tester) async {
      final client = _FakeHostedScannerClient(session: null);
      await pumpPlanner(
        tester,
        accountClient: client,
        startupUri: Uri.parse('https://planner.example/?property=home-42'),
      );

      expect(client.capabilityRequests, 1);
      expect(find.byKey(const ValueKey('editor-start-card')), findsOneWidget);
      expect(
        find.byKey(const ValueKey('start-card-scan-room')),
        findsOneWidget,
      );
      expect(find.text('Scan a room from photos'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('start-card-sign-in-hint')),
        findsOneWidget,
      );
      expect(find.text('Sign in to scan'), findsOneWidget);
      expect(find.byKey(const ValueKey('tool-scan-room')), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('start-card-scan-room')));
      await tester.pumpAndSettle();

      expect(client.navigatedPaths, [
        '/auth/start?next=%2Fcapture-tool%2F&property=home-42',
      ]);
      expect(client.openedSources, isEmpty);

      // Header Scan room button triggers the exact same signed-out navigation.
      await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
      await tester.pumpAndSettle();
      expect(client.navigatedPaths, hasLength(2));
    },
  );

  testWidgets(
    'standalone mode makes zero capability requests and leads with Draw manually',
    (tester) async {
      await pumpPlanner(tester, accountClient: null);

      expect(find.byKey(const ValueKey('editor-start-card')), findsOneWidget);
      expect(
        find.byKey(const ValueKey('start-card-draw-manually')),
        findsOneWidget,
      );
      expect(find.byKey(const ValueKey('start-card-scan-room')), findsNothing);
      expect(
        find.byKey(const ValueKey('start-card-sign-in-hint')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('tool-scan-room')), findsNothing);
      expect(find.byKey(const ValueKey('tool-import-room')), findsOneWidget);

      // Clicking Draw manually dismisses the Start Card and activates Walls.
      await tester.tap(find.byKey(const ValueKey('start-card-draw-manually')));
      await tester.pumpAndSettle();

      expect(find.byKey(const ValueKey('editor-start-card')), findsNothing);
      expect(
        tester
            .widget<ChoiceChip>(find.byKey(const ValueKey('wall-chain-tool')))
            .selected,
        isTrue,
      );
    },
  );

  testWidgets(
    'Start Card dismissal persists after drawing and undoing the first wall, and never reappears on an empty second level',
    (tester) async {
      await pumpPlanner(tester, accountClient: null);
      expect(find.byKey(const ValueKey('editor-start-card')), findsOneWidget);

      // Draw manually -> draws first wall -> undo back to 0 walls.
      await tester.tap(find.byKey(const ValueKey('start-card-draw-manually')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('editor-start-card')), findsNothing);

      final top = tester.getTopLeft(canvasFinder());
      await tester.dragFrom(top + const Offset(160, 220), const Offset(260, 0));
      await tester.pumpAndSettle();
      expect(painter(tester).walls, hasLength(1));

      await tester.tap(find.byTooltip('Undo'));
      await tester.pumpAndSettle();
      expect(painter(tester).walls, isEmpty);
      expect(
        find.byKey(const ValueKey('editor-start-card')),
        findsNothing,
        reason: 'Start Card must stay dismissed after undoing back to empty',
      );

      // Redo wall onto Level 1, then add and activate an empty Level 2.
      await tester.tap(find.byTooltip('Redo'));
      await tester.pumpAndSettle();
      expect(painter(tester).walls, hasLength(1));

      await tester.tap(find.byKey(const ValueKey('inspector-toggle')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('inspector-floor-tab')));
      await tester.pumpAndSettle();
      await tester.tap(find.byTooltip('Add a storey above'));
      await tester.pumpAndSettle();

      expect(painter(tester).walls, isEmpty);
      expect(
        find.byKey(const ValueKey('editor-start-card')),
        findsNothing,
        reason: 'switching to an empty second level must not show Start Card',
      );

      // Starting a genuinely new blank plan shows the Start Card again.
      await tester.tap(find.byKey(const ValueKey('plan-file-menu')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plan-menu-new')));
      await tester.pumpAndSettle();
      await tester.tap(find.text("Don't save"));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('editor-start-card')), findsOneWidget);
    },
  );

  testWidgets(
    'placeDraft query param auto-fetches draft, removes query param, dismisses Start Card, and enters room placement',
    (tester) async {
      final client = _FakeHostedScannerClient(
        session: _testSession,
        drafts: {
          'draft-99': (
            const HostedRoomDraftSummary(
              id: 'draft-99',
              name: 'Bright Living Room',
              vertexCount: 4,
              openingCount: 1,
              clearAreaM2: 12.8,
              createdAt: '2026-12-16T00:00:00Z',
              expiresAt: '2026-12-23T00:00:00Z',
            ),
            _rectRoomFragment(name: 'Bright Living Room'),
          ),
        },
      );

      await pumpPlanner(
        tester,
        accountClient: client,
        startupUri: Uri.parse('https://planner.example/?placeDraft=draft-99'),
      );

      expect(client.fetchedDraftIds, ['draft-99']);
      expect(client.removedQueryParams, [
        {'placeDraft'},
      ]);
      expect(find.byKey(const ValueKey('editor-start-card')), findsNothing);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsOneWidget);
      expect(
        find.textContaining('Click anywhere to place Bright Living Room'),
        findsOneWidget,
      );

      // Confirm placement places the room onto the live plan.
      await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(painter(tester).walls, isNotEmpty);
    },
  );

  testWidgets(
    'missing placeDraft query param cleans up URL and reports a calm non-blocking error',
    (tester) async {
      final client = _FakeHostedScannerClient(session: _testSession);
      await pumpPlanner(
        tester,
        accountClient: client,
        startupUri: Uri.parse('https://planner.example/?placeDraft=expired-1'),
      );

      expect(client.fetchedDraftIds, ['expired-1']);
      expect(client.removedQueryParams, [
        {'placeDraft'},
      ]);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(
        find.byKey(const ValueKey('floating-status-pill')),
        findsOneWidget,
      );
      expect(
        find.textContaining('Could not open scanned room'),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'correlated BroadcastChannel publish enters room placement while unmatched token only refreshes draft count',
    (tester) async {
      final client = _FakeHostedScannerClient(session: _testSession);
      await pumpPlanner(tester, accountClient: client);

      expect(find.byKey(const ValueKey('editor-start-card')), findsOneWidget);
      expect(find.byKey(const ValueKey('tool-ready-rooms')), findsNothing);

      // User starts scanning from the header Scan room button -> records launchToken.
      await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
      await tester.pumpAndSettle();
      expect(client.openedSources, hasLength(1));
      final launchedUri = Uri.parse(client.openedSources.single);
      final launchToken = launchedUri.queryParameters['launchToken'];
      expect(launchToken, isNotNull);
      expect(launchToken, isNotEmpty);

      // Unmatched launchToken only refreshes ready count without auto-placing.
      client.drafts['draft-other'] = (
        const HostedRoomDraftSummary(
          id: 'draft-other',
          name: 'Other Tab Kitchen',
          vertexCount: 4,
          openingCount: 1,
          clearAreaM2: 10.0,
          createdAt: '2026-12-16T00:00:00Z',
          expiresAt: '2026-12-23T00:00:00Z',
        ),
        _rectRoomFragment(name: 'Other Tab Kitchen'),
      );
      client.emitDraftPublished(
        const RoomDraftPublishedEvent(
          draftId: 'draft-other',
          name: 'Other Tab Kitchen',
          launchToken: 'unmatched-token',
        ),
      );
      await tester.pumpAndSettle();

      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(find.text('1 ready'), findsOneWidget);
      expect(client.fetchedDraftIds, isEmpty);

      // Matching launchToken auto-fetches draft, dismisses Start Card, and enters room placement.
      client.drafts['draft-matched'] = (
        const HostedRoomDraftSummary(
          id: 'draft-matched',
          name: 'Sunlit Studio',
          vertexCount: 4,
          openingCount: 1,
          clearAreaM2: 16.0,
          createdAt: '2026-12-16T00:00:00Z',
          expiresAt: '2026-12-23T00:00:00Z',
        ),
        _rectRoomFragment(name: 'Sunlit Studio'),
      );
      client.emitDraftPublished(
        RoomDraftPublishedEvent(
          draftId: 'draft-matched',
          name: 'Sunlit Studio',
          launchToken: launchToken,
        ),
      );
      await tester.pumpAndSettle();

      expect(client.fetchedDraftIds, ['draft-matched']);
      expect(client.handoffEvents, [
        (
          'draft-matched',
          launchToken!,
          RoomDraftPlacementHandoffState.claiming,
        ),
        ('draft-matched', launchToken, RoomDraftPlacementHandoffState.accepted),
      ]);
      expect(find.byKey(const ValueKey('editor-start-card')), findsNothing);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsOneWidget);
      expect(
        find.textContaining('Click anywhere to place Sunlit Studio'),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'client without same-origin room launch hides dead scan CTA even when capabilities advertise photoCapture',
    (tester) async {
      final nativeLikeClient = _FakeHostedScannerClient(
        session: _testSession,
        supportsSameOriginRoomLaunch: false,
      );
      await pumpPlanner(tester, accountClient: nativeLikeClient);

      expect(nativeLikeClient.capabilityRequests, 1);
      expect(find.byKey(const ValueKey('editor-start-card')), findsOneWidget);
      expect(find.byKey(const ValueKey('start-card-scan-room')), findsNothing);
      expect(find.byKey(const ValueKey('tool-scan-room')), findsNothing);
      expect(
        find.byKey(const ValueKey('start-card-draw-manually')),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'replacing the plan invalidates previous scan launch tokens so late publishes do not hijack the new plan',
    (tester) async {
      final client = _FakeHostedScannerClient(session: _testSession);
      await pumpPlanner(tester, accountClient: client);

      await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
      await tester.pumpAndSettle();
      final launchToken = Uri.parse(client.openedSources.single)
          .queryParameters['launchToken']!;

      // Replace the plan via New -> stale launch tokens must be cleared.
      await tester.tap(find.byKey(const ValueKey('plan-file-menu')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plan-menu-new')));
      await tester.pumpAndSettle();

      client.drafts['draft-stale'] = (
        const HostedRoomDraftSummary(
          id: 'draft-stale',
          name: 'Old Plan Room',
          vertexCount: 4,
          openingCount: 1,
          clearAreaM2: 14.0,
          createdAt: '2026-12-16T00:00:00Z',
          expiresAt: '2026-12-23T00:00:00Z',
        ),
        _rectRoomFragment(name: 'Old Plan Room'),
      );
      client.emitDraftPublished(
        RoomDraftPublishedEvent(
          draftId: 'draft-stale',
          name: 'Old Plan Room',
          launchToken: launchToken,
        ),
      );
      await tester.pumpAndSettle();

      expect(client.handoffEvents, isEmpty);
      expect(client.fetchedDraftIds, isEmpty);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(find.text('1 ready'), findsOneWidget);
    },
  );

  testWidgets(
    'failed draft fetch emits claiming then declined handoff, and expired claimDeadlineMs is ignored',
    (tester) async {
      final client = _FakeHostedScannerClient(session: _testSession);
      await pumpPlanner(tester, accountClient: client);

      // 1) Launch scan -> emit publish for missing draft -> claiming then declined!
      await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
      await tester.pumpAndSettle();
      final tok1 = Uri.parse(client.openedSources.single)
          .queryParameters['launchToken']!;

      client.emitDraftPublished(
        RoomDraftPublishedEvent(
          draftId: 'missing-draft',
          name: 'Gone Room',
          launchToken: tok1,
          claimDeadlineMs: DateTime.now().millisecondsSinceEpoch + 5000,
        ),
      );
      await tester.pumpAndSettle();

      expect(client.handoffEvents, [
        ('missing-draft', tok1, RoomDraftPlacementHandoffState.claiming),
        ('missing-draft', tok1, RoomDraftPlacementHandoffState.declined),
      ]);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);

      // 2) Expired deadline (e.g., throttled background tab waking late) is NOT claimed!
      await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
      await tester.pumpAndSettle();
      final tok2 = Uri.parse(client.openedSources.last)
          .queryParameters['launchToken']!;
      client.handoffEvents.clear();
      client.fetchedDraftIds.clear();

      client.drafts['draft-late'] = (
        const HostedRoomDraftSummary(
          id: 'draft-late',
          name: 'Late Room',
          vertexCount: 4,
          openingCount: 1,
          clearAreaM2: 12.0,
          createdAt: '2026-12-16T00:00:00Z',
          expiresAt: '2026-12-23T00:00:00Z',
        ),
        _rectRoomFragment(name: 'Late Room'),
      );
      client.emitDraftPublished(
        RoomDraftPublishedEvent(
          draftId: 'draft-late',
          name: 'Late Room',
          launchToken: tok2,
          claimDeadlineMs: DateTime.now().millisecondsSinceEpoch - 1000,
        ),
      );
      await tester.pumpAndSettle();

      expect(client.handoffEvents, isEmpty);
      expect(client.fetchedDraftIds, isEmpty);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
    },
  );

  testWidgets(
    'collapsible inspector auto-hides when empty, opens on selection, and toggles via inspector-toggle',
    (tester) async {
      await pumpPlanner(tester, accountClient: null);

      // Empty plan: inspector hidden, legacy status bar hidden, floating pill idle-hidden.
      expect(
        find.byKey(const ValueKey('editor-inspector-panel')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('editor-status-bar')), findsNothing);
      expect(find.byKey(const ValueKey('floating-status-pill')), findsNothing);

      // Draw a wall and switch to Select.
      await tester.tap(find.byKey(const ValueKey('start-card-draw-manually')));
      await tester.pumpAndSettle();
      final top = tester.getTopLeft(canvasFinder());
      await tester.dragFrom(top + const Offset(200, 240), const Offset(260, 0));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(ChoiceChip, 'Select'));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('editor-inspector-panel')),
        findsNothing,
      );

      // Clicking the wall selects it and auto-opens the inspector.
      final wall = painter(tester).walls.single;
      final midScreen =
          top + painter(tester).toScreen((wall.start + wall.end) / 2);
      final click = await tester.startGesture(
        midScreen,
        kind: PointerDeviceKind.mouse,
      );
      await click.up();
      await tester.pumpAndSettle();
      expect(painter(tester).selected, wall.id);
      expect(
        find.byKey(const ValueKey('editor-inspector-panel')),
        findsOneWidget,
      );

      // Clicking empty canvas clears selection and auto-hides the inspector.
      final clearClick = await tester.startGesture(
        top + const Offset(100, 100),
        kind: PointerDeviceKind.mouse,
      );
      await clearClick.up();
      await tester.pumpAndSettle();
      expect(painter(tester).selectedIds, isEmpty);
      expect(
        find.byKey(const ValueKey('editor-inspector-panel')),
        findsNothing,
      );

      // Manual toggle via inspector-toggle opens and closes the inspector.
      await tester.tap(find.byKey(const ValueKey('inspector-toggle')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('editor-inspector-panel')),
        findsOneWidget,
      );

      await tester.tap(find.byKey(const ValueKey('inspector-toggle')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('editor-inspector-panel')),
        findsNothing,
      );
    },
  );

  testWidgets(
    'guided multi-room & multi-floor capture loop hints open doorway, snaps adjacent room, and switches target level',
    (tester) async {
      final client = _FakeHostedScannerClient(
        session: _testSession,
        drafts: {
          'draft-room-1': (
            const HostedRoomDraftSummary(
              id: 'draft-room-1',
              name: 'Kitchen',
              vertexCount: 4,
              openingCount: 1,
              clearAreaM2: 12.8,
              createdAt: '2026-12-30T00:00:00Z',
              expiresAt: '2027-01-06T00:00:00Z',
            ),
            _rectRoomFragment(name: 'Kitchen'),
          ),
        },
      );

      // 1) Start by placing Room 1 via placeDraft.
      await pumpPlanner(
        tester,
        accountClient: client,
        startupUri: Uri.parse(
          'https://planner.example/?placeDraft=draft-room-1',
        ),
      );
      expect(find.byKey(const ValueKey('room-placement-hud')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
      await tester.pumpAndSettle();

      // Non-blocking post-placement prompt appears with both guided actions.
      expect(
        find.byKey(const ValueKey('post-placement-scan-prompt')),
        findsOneWidget,
      );
      expect(
        find.byKey(const ValueKey('post-placement-scan-adjacent')),
        findsOneWidget,
      );
      expect(
        find.byKey(const ValueKey('post-placement-scan-floor')),
        findsOneWidget,
      );

      // 2) Tap "Scan adjacent room" -> carries targetLevelId + open hintDoorwayId.
      await tester.tap(
        find.byKey(const ValueKey('post-placement-scan-adjacent')),
      );
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('post-placement-scan-prompt')),
        findsNothing,
      );
      expect(client.openedSources, hasLength(1));
      final adjacentLaunch = Uri.parse(client.openedSources.single);
      final token2 = adjacentLaunch.queryParameters['launchToken'];
      final level1Id = adjacentLaunch.queryParameters['targetLevelId'];
      final hintDoorId = adjacentLaunch.queryParameters['hintDoorwayId'];
      expect(token2, isNotNull);
      expect(level1Id, isNotNull);
      expect(hintDoorId, isNotNull);

      // Publish Room 2 (Hallway) with echoed context -> immediately snaps to hinted doorway!
      client.drafts['draft-room-2'] = (
        const HostedRoomDraftSummary(
          id: 'draft-room-2',
          name: 'Hallway',
          vertexCount: 4,
          openingCount: 1,
          clearAreaM2: 12.8,
          createdAt: '2026-12-30T00:01:00Z',
          expiresAt: '2027-01-06T00:01:00Z',
        ),
        _rectRoomFragment(name: 'Hallway'),
      );
      client.emitDraftPublished(
        RoomDraftPublishedEvent(
          draftId: 'draft-room-2',
          name: 'Hallway',
          launchToken: token2,
          targetLevelId: level1Id,
          hintDoorwayId: hintDoorId,
        ),
      );
      await tester.pumpAndSettle();

      expect(find.byKey(const ValueKey('room-placement-hud')), findsOneWidget);
      expect(
        find.textContaining('Snapped to opening'),
        findsOneWidget,
        reason: 'hintDoorwayId must bias initial placement onto doorway snap',
      );
      await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
      await tester.pumpAndSettle();
      expect(painter(tester).derived.rooms.length, 2);

      // 3) Tap "Scan another floor" -> creates Level 2 and carries its targetLevelId.
      expect(
        find.byKey(const ValueKey('post-placement-scan-floor')),
        findsOneWidget,
      );
      await tester.tap(find.byKey(const ValueKey('post-placement-scan-floor')));
      await tester.pumpAndSettle();
      expect(client.openedSources, hasLength(2));
      final floorLaunch = Uri.parse(client.openedSources.last);
      final token3 = floorLaunch.queryParameters['launchToken'];
      final level2Id = floorLaunch.queryParameters['targetLevelId'];
      expect(token3, isNotNull);
      expect(level2Id, isNotNull);
      expect(level2Id, isNot(equals(level1Id)));
      expect(floorLaunch.queryParameters['hintDoorwayId'], isNull);

      // Switch back to Level 1 while waiting so the inbound BroadcastChannel
      // event genuinely exercises switching back to Level 2!
      await tester.tap(find.byKey(const ValueKey('inspector-toggle')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('inspector-floor-tab')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Level 1'));
      await tester.pumpAndSettle();
      expect(painter(tester).derived.rooms.length, 2);

      // Publish Room 3 (Bedroom) for Level 2 -> switches to Level 2, enters
      // placement on Level 2, and commits cleanly.
      client.drafts['draft-room-3'] = (
        const HostedRoomDraftSummary(
          id: 'draft-room-3',
          name: 'Bedroom',
          vertexCount: 4,
          openingCount: 1,
          clearAreaM2: 12.8,
          createdAt: '2026-12-30T00:02:00Z',
          expiresAt: '2027-01-06T00:02:00Z',
        ),
        _rectRoomFragment(name: 'Bedroom'),
      );
      client.emitDraftPublished(
        RoomDraftPublishedEvent(
          draftId: 'draft-room-3',
          name: 'Bedroom',
          launchToken: token3,
          targetLevelId: level2Id,
        ),
      );
      await tester.pumpAndSettle();

      expect(find.byKey(const ValueKey('room-placement-hud')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('room-placement-confirm')));
      await tester.pumpAndSettle();
      expect(painter(tester).derived.rooms.length, 1);

      // Dismissing the post-placement bar leaves normal editing undisturbed.
      expect(
        find.byKey(const ValueKey('post-placement-scan-prompt')),
        findsOneWidget,
      );
      await tester.tap(
        find.byKey(const ValueKey('post-placement-scan-dismiss')),
      );
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('post-placement-scan-prompt')),
        findsNothing,
      );
    },
  );

  testWidgets(
    'startup placeDraft refuses silent misplacement when returnToPlanId or targetLevelId does not match',
    (tester) async {
      // 1) Missing target plan (e.g., original tab holds lease or plan absent)
      final clientPlanMismatch = _FakeHostedScannerClient(
        session: _testSession,
        drafts: {
          'draft-55': (
            const HostedRoomDraftSummary(
              id: 'draft-55',
              name: 'Office',
              vertexCount: 4,
              openingCount: 1,
              clearAreaM2: 12.8,
              createdAt: '2026-12-30T00:00:00Z',
              expiresAt: '2027-01-06T00:00:00Z',
            ),
            _rectRoomFragment(name: 'Office'),
          ),
        },
      );

      await pumpPlanner(
        tester,
        accountClient: clientPlanMismatch,
        startupUri: Uri.parse(
          'https://planner.example/?placeDraft=draft-55&targetLevelId=lvl-x&hintDoorwayId=door-y&returnToPlanId=plan-z',
        ),
      );

      expect(clientPlanMismatch.fetchedDraftIds, isEmpty);
      expect(clientPlanMismatch.removedQueryParams, [
        {'placeDraft', 'targetLevelId', 'hintDoorwayId', 'returnToPlanId'},
      ]);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(
        find.textContaining('original plan could not be opened'),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'startup placeDraft refuses silent misplacement when targetLevelId is absent from the loaded plan',
    (tester) async {
      final clientLevelMismatch = _FakeHostedScannerClient(
        session: _testSession,
        drafts: {
          'draft-56': (
            const HostedRoomDraftSummary(
              id: 'draft-56',
              name: 'Upstairs Bath',
              vertexCount: 4,
              openingCount: 1,
              clearAreaM2: 8.0,
              createdAt: '2026-12-30T00:00:00Z',
              expiresAt: '2027-01-06T00:00:00Z',
            ),
            _rectRoomFragment(name: 'Upstairs Bath'),
          ),
        },
      );

      await pumpPlanner(
        tester,
        accountClient: clientLevelMismatch,
        startupUri: Uri.parse(
          'https://planner.example/?placeDraft=draft-56&targetLevelId=unsaved-floor-2',
        ),
      );

      expect(clientLevelMismatch.fetchedDraftIds, isEmpty);
      expect(clientLevelMismatch.removedQueryParams, [
        {'placeDraft', 'targetLevelId'},
      ]);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(
        find.textContaining('target floor is not in this saved plan'),
        findsOneWidget,
      );
    },
  );

  testWidgets(
    'claimed BroadcastChannel handoff declines if user replaces plan while draft refresh is in flight',
    (tester) async {
      final client = _FakeHostedScannerClient(session: _testSession);
      await pumpPlanner(tester, accountClient: client);

      await tester.tap(find.byKey(const ValueKey('tool-scan-room')));
      await tester.pumpAndSettle();
      final launchToken = Uri.parse(client.openedSources.single)
          .queryParameters['launchToken']!;

      client.drafts['draft-race'] = (
        const HostedRoomDraftSummary(
          id: 'draft-race',
          name: 'Race Kitchen',
          vertexCount: 4,
          openingCount: 1,
          clearAreaM2: 12.8,
          createdAt: '2026-12-30T00:00:00Z',
          expiresAt: '2027-01-06T00:00:00Z',
        ),
        _rectRoomFragment(name: 'Race Kitchen'),
      );

      // Pause listRoomDrafts after synchronous claim so user can switch plans mid-await.
      final gate = Completer<void>();
      client.listRoomDraftsGate = gate;

      client.emitDraftPublished(
        RoomDraftPublishedEvent(
          draftId: 'draft-race',
          name: 'Race Kitchen',
          launchToken: launchToken,
        ),
      );
      await tester.pump();

      expect(client.handoffEvents, [
        ('draft-race', launchToken, RoomDraftPlacementHandoffState.claiming),
      ]);

      // User replaces the plan via File -> New while the handoff awaits listRoomDrafts.
      await tester.tap(find.byKey(const ValueKey('plan-file-menu')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plan-menu-new')));
      await tester.pumpAndSettle();

      gate.complete();
      await tester.pumpAndSettle();

      expect(client.fetchedDraftIds, isEmpty);
      expect(find.byKey(const ValueKey('room-placement-hud')), findsNothing);
      expect(client.handoffEvents, [
        ('draft-race', launchToken, RoomDraftPlacementHandoffState.claiming),
        ('draft-race', launchToken, RoomDraftPlacementHandoffState.declined),
      ]);
    },
  );
}
