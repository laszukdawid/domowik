import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/asset_item_card.dart';
import 'package:domowik_editor/asset_library.dart';
import 'package:domowik_editor/plan_painter.dart';
import 'package:domowik_editor/planner_theme.dart';
import 'package:domowik_editor/property_planner.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

const _session = AccountSession(token: 'csrf');

class _FakePropertyClient extends Fake implements PropertyPlannerClient {
  final calls = <String>[];
  final cardsByAsset = <String, PlannerAssetItemCard>{};
  final items = <PlannerAssetItemDetail>[];
  PlannerPlanContext? planContext;

  @override
  Future<PlannerPlanContext> planPropertyContext(
    AccountSession session,
    String planId,
  ) async {
    calls.add('context:$planId');
    return planContext ??
        PlannerPlanContext(
          plan: PlannerPlanSummary(id: planId, title: 'Main Floor'),
          property: const PlannerNamedId(id: 'prop-1', name: 'Maple House'),
          locations: const [
            PlannerNamedId(id: 'loc-kitchen', name: 'Kitchen'),
            PlannerNamedId(id: 'loc-living', name: 'Living Room'),
          ],
          roomLinks: const [
            PlannerRoomLink(roomId: 'room-k', locationId: 'loc-kitchen'),
          ],
        );
  }

  Object? fetchError;
  Object? linkError;
  PlannerAssetItemCard? nextLinkResponse;

  @override
  Future<PlannerAssetItemCard> fetchAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async {
    calls.add('fetch:$planId:$assetInstanceId');
    if (fetchError != null) throw fetchError!;
    return cardsByAsset[assetInstanceId] ??
        PlannerAssetItemCard(linked: false, assetInstanceId: assetInstanceId);
  }

  @override
  Future<PlannerAssetItemCard> linkAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
    String itemId,
  ) async {
    calls.add('link:$planId:$assetInstanceId:$itemId');
    if (linkError != null) throw linkError!;
    final item = items.where((candidate) => candidate.id == itemId).firstOrNull;
    final card =
        nextLinkResponse ??
        PlannerAssetItemCard(
          linked: true,
          assetInstanceId: assetInstanceId,
          itemId: itemId,
          item: item,
        );
    cardsByAsset[assetInstanceId] = card;
    return card;
  }

  @override
  Future<void> unlinkAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async {
    calls.add('unlink:$planId:$assetInstanceId');
    cardsByAsset[assetInstanceId] = PlannerAssetItemCard(
      linked: false,
      assetInstanceId: assetInstanceId,
    );
  }

  @override
  Future<List<PlannerAssetItemDetail>> fetchPropertyItems(
    AccountSession session,
    String planId, {
    String? locationId,
  }) async {
    calls.add('items:$planId:${locationId ?? ''}');
    if (locationId == null || locationId.isEmpty) return List.of(items);
    return items.where((item) => item.locationId == locationId).toList();
  }

  @override
  Future<bool> openItemUri(Uri uri) async {
    calls.add('open:${uri.toString()}');
    return true;
  }
}

Widget _app(Widget child) => MaterialApp(
  theme: buildPlannerTheme(),
  home: Scaffold(body: Center(child: SizedBox(width: 340, child: child))),
);

const _dishwasher = PlannerAssetItemDetail(
  id: 'item-dw',
  name: 'Dishwasher',
  locationId: 'loc-kitchen',
  locationName: 'Kitchen',
  brand: 'Bosch',
  model: 'Serie 6 SMV6',
  warrantyStatus: 'active',
  warrantyLabel: 'Warranty until Dec 2027',
  attachmentCount: 2,
  hasPdf: true,
  nextTaskTitle: 'Clean filter and run descaler',
  nextTaskDueAt: '2026-05-15',
  detailsUrl: 'https://console.homehero.pro/view/item-dw',
);

const _sofa = PlannerAssetItemDetail(
  id: 'item-sofa',
  name: 'Sectional Sofa',
  locationId: 'loc-living',
  locationName: 'Living Room',
  brand: 'Kivik',
  model: '3-Seat',
  warrantyStatus: 'expired',
  warrantyLabel: 'Warranty expired Jan 2025',
  attachmentCount: 1,
  hasPdf: true,
  detailsUrl: 'https://console.homehero.pro/view/item-sofa',
);

const _fridge = PlannerAssetItemDetail(
  id: 'item-fridge',
  name: 'Refrigerator',
  locationId: 'loc-kitchen',
  locationName: 'Kitchen',
  brand: 'Liebherr',
  model: 'BioFresh 400',
  warrantyStatus: 'recorded',
  warrantyLabel: 'Warranty on file',
  attachmentCount: 1,
  hasPdf: false,
  detailsUrl: 'https://console.homehero.pro/view/item-fridge',
);

void main() {
  group('JSON parsing', () {
    test('PlannerPlanContext parses assetLinks and stays backward-compatible when absent', () {
      final withoutLinks = PlannerPlanContext.fromJson({
        'plan': {'id': 'plan-1', 'title': 'Ground'},
        'property': {'id': 'prop-1', 'name': 'Home'},
        'locations': [
          {'id': 'loc-1', 'name': 'Kitchen'},
        ],
        'roomLinks': [
          {'roomId': 'room-1', 'locationId': 'loc-1'},
        ],
      });
      expect(withoutLinks.assetLinks, isEmpty);

      final withLinks = PlannerPlanContext.fromJson({
        'plan': {'id': 'plan-1', 'title': 'Ground'},
        'property': {'id': 'prop-1', 'name': 'Home'},
        'locations': [
          {'id': 'loc-1', 'name': 'Kitchen'},
        ],
        'roomLinks': [
          {'roomId': 'room-1', 'locationId': 'loc-1'},
        ],
        'assetLinks': [
          {'assetInstanceId': 'asset-1', 'itemId': 'item-dw'},
          {'assetInstanceId': 'asset-2', 'itemId': 'item-sofa'},
        ],
      });
      expect(withLinks.assetLinks, hasLength(2));
      expect(withLinks.assetLinks.first.assetInstanceId, 'asset-1');
      expect(withLinks.assetLinks.first.itemId, 'item-dw');
      expect(withLinks.assetLinks.last.assetInstanceId, 'asset-2');
    });

    test('PlannerAssetItemDetail parses full and minimal payloads and list wrappers', () {
      final full = PlannerAssetItemDetail.fromJson({
        'id': 'item-dw',
        'name': 'Dishwasher',
        'locationId': 'loc-kitchen',
        'locationName': 'Kitchen',
        'brand': 'Bosch',
        'model': 'Serie 6',
        'warrantyStatus': 'active',
        'warrantyLabel': 'Active until 2027',
        'attachmentCount': 3,
        'hasPdf': true,
        'nextTaskTitle': 'Clean filter',
        'nextTaskDueAt': '2026-05-15T00:00:00Z',
        'detailsUrl': 'https://console.homehero.pro/view/item-dw',
      });
      expect(full.id, 'item-dw');
      expect(full.brand, 'Bosch');
      expect(full.model, 'Serie 6');
      expect(full.warrantyStatus, 'active');
      expect(full.attachmentCount, 3);
      expect(full.hasPdf, isTrue);
      expect(full.nextTaskTitle, 'Clean filter');
      expect(formatAssetItemDueDate(full.nextTaskDueAt!), 'May 15, 2026');

      final minimal = PlannerAssetItemDetail.fromJson({
        'id': 'item-min',
        'name': 'Chair',
        'detailsUrl': 'https://console.homehero.pro/view/item-min',
      });
      expect(minimal.brand, isNull);
      expect(minimal.model, isNull);
      expect(minimal.attachmentCount, 0);
      expect(minimal.hasPdf, isFalse);

      final fromArray = PlannerAssetItemDetail.listFromJson([
        {
          'id': 'item-1',
          'name': 'Lamp',
          'detailsUrl': 'https://console.homehero.pro/view/item-1',
        },
      ]);
      expect(fromArray.single.id, 'item-1');

      final fromObject = PlannerAssetItemDetail.listFromJson({
        'items': [
          {
            'id': 'item-2',
            'name': 'Oven',
            'detailsUrl': 'https://console.homehero.pro/view/item-2',
          },
        ],
      });
      expect(fromObject.single.id, 'item-2');
    });

    test('PlannerAssetItemCard parses linked, stale, and unlinked shapes', () {
      final linked = PlannerAssetItemCard.fromJson({
        'linked': true,
        'assetInstanceId': 'asset-1',
        'itemId': 'item-dw',
        'stale': false,
        'item': {
          'id': 'item-dw',
          'name': 'Dishwasher',
          'detailsUrl': 'https://console.homehero.pro/view/item-dw',
        },
      });
      expect(linked.linked, isTrue);
      expect(linked.stale, isFalse);
      expect(linked.item?.name, 'Dishwasher');

      final stale = PlannerAssetItemCard.fromJson({
        'linked': true,
        'assetInstanceId': 'asset-1',
        'itemId': 'item-gone',
        'stale': true,
        'item': null,
      });
      expect(stale.linked, isTrue);
      expect(stale.stale, isTrue);
      expect(stale.item, isNull);

      final unlinked = PlannerAssetItemCard.fromJson({
        'linked': false,
        'assetInstanceId': 'asset-2',
      });
      expect(unlinked.linked, isFalse);
      expect(unlinked.itemId, isNull);
      expect(unlinked.stale, isFalse);
    });
  });

  group('Enclosing room resolution', () {
    test('detects room containing asset and excludes holes', () {
      const kitchen = Ring(
        [
          Offset(0, 0),
          Offset(4000, 0),
          Offset(4000, 4000),
          Offset(0, 4000),
        ],
        [
          [
            Offset(1500, 1500),
            Offset(2500, 1500),
            Offset(2500, 2500),
            Offset(1500, 2500),
          ],
        ],
        15000000,
        recordId: 'room-k',
        label: 'Kitchen',
      );
      expect(
        findEnclosingRoomRecordId(const Offset(500, 500), const [kitchen]),
        'room-k',
      );
      expect(
        findEnclosingRoomRecordId(const Offset(2000, 2000), const [kitchen]),
        isNull,
      );
      expect(
        findEnclosingRoomRecordId(const Offset(5000, 500), const [kitchen]),
        isNull,
      );

      final asset = AssetFootprint.fromJson({
        'id': 'asset-1',
        'levelId': 'lvl-1',
        'digest': 'abc',
        'name': 'Dishwasher',
        'positionMm': [600, 600],
        'dimensionsMm': [600, 600],
        'rotationDeg': 0,
        'cornersMm': [
          [300, 300],
          [900, 300],
          [900, 900],
          [300, 900],
        ],
      });
      expect(findAssetEnclosingRoomRecordId(asset, const [kitchen]), 'room-k');
    });
  });

  group('HomeHeroAssetItemCard widget', () {
    testWidgets(
      'renders linked item with brand/model, active warranty, PDF attachments, next task, Open in HomeHero and Unlink',
      (tester) async {
        final opened = <PlannerAssetItemDetail>[];
        var unlinked = 0;

        await tester.pumpWidget(
          _app(
            HomeHeroAssetItemCard(
              card: const PlannerAssetItemCard(
                linked: true,
                assetInstanceId: 'asset-1',
                itemId: 'item-dw',
                item: _dishwasher,
              ),
              onOpenItem: (item) async => opened.add(item),
              onUnlink: () => unlinked++,
            ),
          ),
        );

        expect(find.byKey(const ValueKey('asset-item-card-linked')), findsOneWidget);
        expect(find.text('HomeHero'), findsOneWidget);
        expect(find.text('Dishwasher'), findsOneWidget);
        expect(find.text('Bosch · Serie 6 SMV6'), findsOneWidget);
        expect(find.text('Warranty until Dec 2027'), findsOneWidget);
        expect(find.text('2 files · PDF'), findsOneWidget);
        expect(find.text('Clean filter and run descaler'), findsOneWidget);
        expect(find.text('Due May 15, 2026'), findsOneWidget);

        await tester.tap(find.byKey(const ValueKey('asset-item-open-homehero')));
        await tester.pump();
        expect(opened, hasLength(1));
        expect(opened.single.id, 'item-dw');

        await tester.tap(find.byKey(const ValueKey('asset-item-unlink')));
        await tester.pump();
        expect(unlinked, 1);
      },
    );

    testWidgets(
      'renders expired warranty badge and single PDF manual/receipt label',
      (tester) async {
        await tester.pumpWidget(
          _app(
            const HomeHeroAssetItemCard(
              card: PlannerAssetItemCard(
                linked: true,
                assetInstanceId: 'asset-2',
                itemId: 'item-sofa',
                item: _sofa,
              ),
            ),
          ),
        );

        expect(find.text('Sectional Sofa'), findsOneWidget);
        expect(find.text('Kivik · 3-Seat'), findsOneWidget);
        expect(find.text('Warranty expired Jan 2025'), findsOneWidget);
        expect(find.text('Manual / Receipt PDF'), findsOneWidget);
        expect(find.byIcon(Icons.gpp_maybe_outlined), findsOneWidget);
        expect(find.byIcon(Icons.picture_as_pdf_outlined), findsOneWidget);
      },
    );

    testWidgets('renders stale item notice with 1-click Unlink and Relink', (
      tester,
    ) async {
      var unlinked = 0;
      var relinked = 0;

      await tester.pumpWidget(
        _app(
          HomeHeroAssetItemCard(
            card: const PlannerAssetItemCard(
              linked: true,
              assetInstanceId: 'asset-1',
              itemId: 'item-deleted',
              stale: true,
            ),
            onUnlink: () => unlinked++,
            onLink: () => relinked++,
          ),
        ),
      );

      expect(find.byKey(const ValueKey('asset-item-card-stale')), findsOneWidget);
      expect(find.text('Linked HomeHero item was removed'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('asset-item-stale-unlink')));
      await tester.pump();
      expect(unlinked, 1);

      await tester.tap(find.byKey(const ValueKey('asset-item-stale-relink')));
      await tester.pump();
      expect(relinked, 1);
    });
  });

  group('End-to-end linking, room prioritization, search, and unlinking', () {
    testWidgets(
      'unlinked -> picker prioritizes enclosing room -> search -> link PUT updates card -> unlink DELETE clears card',
      (tester) async {
        final client = _FakePropertyClient()
          ..items.addAll(const [_sofa, _dishwasher, _fridge]);
        final controller = AssetItemCardController();
        addTearDown(controller.dispose);
        final sessionChanges = ValueNotifier<int>(0);
        addTearDown(sessionChanges.dispose);
        final contextChanges = ValueNotifier<int>(0);
        addTearDown(contextChanges.dispose);

        await controller.loadAssetCard(
          client: client,
          session: _session,
          planId: 'plan-1',
          assetInstanceId: 'asset-1',
        );
        await controller.ensurePlanContext(
          client: client,
          session: _session,
          planId: 'plan-1',
        );

        await tester.pumpWidget(
          _app(
            Builder(
              builder: (context) => ListenableBuilder(
                listenable: controller,
                builder: (context, _) => HomeHeroAssetItemCard(
                  card: controller.cardFor('asset-1'),
                  loading: controller.isLoading('asset-1'),
                  working: controller.isWorking('asset-1'),
                  error: controller.errorFor('asset-1'),
                  onOpenItem: (item) async {
                    await controller.openItem(
                      client: client,
                      assetInstanceId: 'asset-1',
                      item: item,
                    );
                  },
                  onLink: () async {
                    final picked = await showAssetItemLinkPickerDialog(
                      context,
                      client: client,
                      session: _session,
                      planId: 'plan-1',
                      assetName: 'Dishwasher 60cm',
                      preferredLocationId: 'loc-kitchen',
                      preferredLocationName: 'Kitchen',
                      isContextCurrent: () => true,
                      sessionChanges: sessionChanges,
                      contextChanges: contextChanges,
                    );
                    if (picked != null) {
                      await controller.linkAsset(
                        client: client,
                        session: _session,
                        planId: 'plan-1',
                        assetInstanceId: 'asset-1',
                        item: picked,
                      );
                    }
                  },
                  onUnlink: () => controller.unlinkAsset(
                    client: client,
                    session: _session,
                    planId: 'plan-1',
                    assetInstanceId: 'asset-1',
                  ),
                ),
              ),
            ),
          ),
        );

        expect(
          find.byKey(const ValueKey('asset-item-link-button')),
          findsOneWidget,
        );
        expect(find.text('Link to HomeHero item…'), findsOneWidget);

        await tester.tap(find.byKey(const ValueKey('asset-item-link-button')));
        await tester.pumpAndSettle();

        expect(
          find.byKey(const ValueKey('asset-item-picker-dialog')),
          findsOneWidget,
        );
        expect(find.text('In this room — Kitchen'), findsOneWidget);
        expect(find.text('Other items in property'), findsOneWidget);

        // Verify kitchen items appear above other property items.
        final kitchenHeaderY = tester
            .getTopLeft(
              find.byKey(const ValueKey('asset-item-picker-room-header')),
            )
            .dy;
        final dishwasherY = tester
            .getTopLeft(
              find.byKey(const ValueKey('asset-item-picker-option-item-dw')),
            )
            .dy;
        final otherHeaderY = tester
            .getTopLeft(
              find.byKey(const ValueKey('asset-item-picker-other-header')),
            )
            .dy;
        final sofaY = tester
            .getTopLeft(
              find.byKey(const ValueKey('asset-item-picker-option-item-sofa')),
            )
            .dy;
        expect(kitchenHeaderY, lessThan(dishwasherY));
        expect(dishwasherY, lessThan(otherHeaderY));
        expect(otherHeaderY, lessThan(sofaY));

        // Search by brand/model filters down to Bosch Dishwasher.
        await tester.enterText(
          find.byKey(const ValueKey('asset-item-picker-search')),
          'Serie 6',
        );
        await tester.pump();
        expect(
          find.byKey(const ValueKey('asset-item-picker-option-item-dw')),
          findsOneWidget,
        );
        expect(
          find.byKey(const ValueKey('asset-item-picker-option-item-sofa')),
          findsNothing,
        );
        expect(
          find.byKey(const ValueKey('asset-item-picker-option-item-fridge')),
          findsNothing,
        );

        // Tap item to link via PUT and update card.
        await tester.tap(
          find.byKey(const ValueKey('asset-item-picker-option-item-dw')),
        );
        await tester.pumpAndSettle();

        expect(client.calls, contains('link:plan-1:asset-1:item-dw'));
        expect(
          find.byKey(const ValueKey('asset-item-card-linked')),
          findsOneWidget,
        );
        expect(find.text('Dishwasher'), findsOneWidget);
        expect(find.text('Bosch · Serie 6 SMV6'), findsOneWidget);

        // Open in HomeHero validates URL and invokes client.openItemUri.
        await tester.tap(find.byKey(const ValueKey('asset-item-open-homehero')));
        await tester.pump();
        expect(
          client.calls,
          contains('open:https://console.homehero.pro/view/item-dw'),
        );

        // Unlink invokes DELETE and returns to unlinked CTA.
        await tester.tap(find.byKey(const ValueKey('asset-item-unlink')));
        await tester.pumpAndSettle();
        expect(client.calls, contains('unlink:plan-1:asset-1'));
        expect(
          find.byKey(const ValueKey('asset-item-link-button')),
          findsOneWidget,
        );
      },
    );

    testWidgets('rejects unsafe and item-mismatched detailsUrl when opening in HomeHero', (
      tester,
    ) async {
      final client = _FakePropertyClient();
      final controller = AssetItemCardController();
      addTearDown(controller.dispose);
      const unsafeItem = PlannerAssetItemDetail(
        id: 'item-evil',
        name: 'Bad Link',
        detailsUrl: 'https://evil.example/view/item-evil',
      );

      final opened = await controller.openItem(
        client: client,
        assetInstanceId: 'asset-1',
        item: unsafeItem,
      );
      expect(opened, isFalse);
      expect(client.calls, isEmpty);
      expect(
        controller.errorFor('asset-1'),
        'HomeHero returned an unsafe item link.',
      );

      // Valid console origin, but points to a DIFFERENT item ID -> must reject!
      const mismatchedItem = PlannerAssetItemDetail(
        id: 'item-dw',
        name: 'Dishwasher',
        detailsUrl: 'https://console.homehero.pro/view/item-other',
      );
      final openedMismatch = await controller.openItem(
        client: client,
        assetInstanceId: 'asset-1',
        item: mismatchedItem,
      );
      expect(openedMismatch, isFalse);
      expect(client.calls, isEmpty);

      // Percent-encoded slash ID matching item.id -> allowed!
      const encodedItem = PlannerAssetItemDetail(
        id: 'item/samsung-fridge',
        name: 'Samsung Fridge',
        detailsUrl: 'https://console.homehero.pro/view/item%2Fsamsung-fridge',
      );
      final openedEncoded = await controller.openItem(
        client: client,
        assetInstanceId: 'asset-1',
        item: encodedItem,
      );
      expect(openedEncoded, isTrue);
      expect(
        client.calls,
        contains('open:https://console.homehero.pro/view/item%2Fsamsung-fridge'),
      );
    });

    test('linkAsset consumes authoritative PUT card directly and surfaces refresh errors explicitly', () async {
      const authoritativeDishwasher = PlannerAssetItemDetail(
        id: 'item-dw',
        name: 'Dishwasher (Server Authoritative)',
        brand: 'Bosch',
        model: 'Updated 2026',
        detailsUrl: 'https://console.homehero.pro/view/item-dw',
      );
      final client = _FakePropertyClient()
        ..nextLinkResponse = const PlannerAssetItemCard(
          linked: true,
          assetInstanceId: 'asset-1',
          itemId: 'item-dw',
          item: authoritativeDishwasher,
        );
      final controller = AssetItemCardController();
      addTearDown(controller.dispose);

      final ok = await controller.linkAsset(
        client: client,
        session: _session,
        planId: 'plan-1',
        assetInstanceId: 'asset-1',
        item: _dishwasher,
      );
      expect(ok, isTrue);
      // Must NOT issue a redundant GET after PUT.
      expect(client.calls, ['link:plan-1:asset-1:item-dw']);
      expect(
        controller.cardFor('asset-1')?.item?.name,
        'Dishwasher (Server Authoritative)',
      );

      // Explicit refresh failure must surface a clear stale-details error.
      client.fetchError = const AccountException(
        'Upstream denied',
        code: 'property-upstream-denied',
      );
      await controller.loadAssetCard(
        client: client,
        session: _session,
        planId: 'plan-1',
        assetInstanceId: 'asset-1',
      );
      expect(
        controller.errorFor('asset-1'),
        contains('displayed details may be stale'),
      );

      // Failed PUT must NOT fabricate a linked card from stale picker item.
      client.linkError = const AccountException('Link failed');
      final failed = await controller.linkAsset(
        client: client,
        session: _session,
        planId: 'plan-1',
        assetInstanceId: 'asset-2',
        item: _fridge,
      );
      expect(failed, isFalse);
      expect(controller.cardFor('asset-2'), isNull);
      expect(controller.errorFor('asset-2'), 'Link failed');
    });
  });

  group('HomeHero3dAssetPill', () {
    testWidgets('shows linked item summary and open action, hides when unlinked', (
      tester,
    ) async {
      final opened = <PlannerAssetItemDetail>[];
      await tester.pumpWidget(
        _app(
          HomeHero3dAssetPill(
            card: const PlannerAssetItemCard(
              linked: true,
              assetInstanceId: 'asset-1',
              itemId: 'item-dw',
              item: _dishwasher,
            ),
            onOpenItem: (item) async => opened.add(item),
          ),
        ),
      );

      expect(
        find.byKey(const ValueKey('homehero-3d-asset-pill')),
        findsOneWidget,
      );
      expect(find.text('Dishwasher'), findsOneWidget);
      expect(find.text('PDF'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('homehero-3d-pill-open')));
      await tester.pump();
      expect(opened.single.id, 'item-dw');

      await tester.pumpWidget(
        _app(
          const HomeHero3dAssetPill(
            card: PlannerAssetItemCard(
              linked: false,
              assetInstanceId: 'asset-1',
            ),
          ),
        ),
      );
      expect(find.byKey(const ValueKey('homehero-3d-asset-pill')), findsNothing);
    });
  });
}
