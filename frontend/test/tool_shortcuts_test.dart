import 'package:domowik_editor/asset_library.dart';
import 'package:domowik_editor/plan_painter.dart';
import 'package:domowik_editor/plan_viewport.dart';
import 'package:domowik_editor/studio_rail.dart';
import 'package:domowik_editor/tool_shortcuts.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('ToolShortcutMatcher', () {
    test('S selects immediately when no prefix is active', () {
      final res = ToolShortcutMatcher.match(
        key: LogicalKeyboardKey.keyS,
        activePrefix: null,
        hasModifier: false,
      );
      expect(res.handled, isTrue);
      expect(res.nextPrefix, isNull);
      expect(res.action, const ToolShortcutAction(ToolShortcutKind.select));
    });

    test('modifiers like Ctrl+S are ignored by bare tool shortcuts', () {
      final res = ToolShortcutMatcher.match(
        key: LogicalKeyboardKey.keyS,
        activePrefix: null,
        hasModifier: true,
      );
      expect(res.handled, isFalse);
      expect(res.action, isNull);
    });

    test('B chord resolves Build actions (BW, BD, BI, BS, BR)', () {
      final start = ToolShortcutMatcher.match(
        key: LogicalKeyboardKey.keyB,
        activePrefix: null,
        hasModifier: false,
      );
      expect(start.handled, isTrue);
      expect(start.nextPrefix, ChordPrefix.build);
      expect(start.action, isNull);

      final expected = <(LogicalKeyboardKey, ToolShortcutKind)>[
        (LogicalKeyboardKey.keyW, ToolShortcutKind.buildWalls),
        (LogicalKeyboardKey.keyD, ToolShortcutKind.buildDoors),
        (LogicalKeyboardKey.keyI, ToolShortcutKind.buildWindows),
        (LogicalKeyboardKey.keyS, ToolShortcutKind.buildStairs),
        (LogicalKeyboardKey.keyR, ToolShortcutKind.buildScanRoom),
      ];
      for (final (key, kind) in expected) {
        final step = ToolShortcutMatcher.match(
          key: key,
          activePrefix: ChordPrefix.build,
          hasModifier: false,
        );
        expect(step.handled, isTrue, reason: '$key');
        expect(step.nextPrefix, isNull);
        expect(step.action, ToolShortcutAction(kind));
      }
    });

    test(
      'F chord resolves Furnish categories (FA, FS, FO, FT, FB, FL, FD, FF)',
      () {
        final start = ToolShortcutMatcher.match(
          key: LogicalKeyboardKey.keyF,
          activePrefix: null,
          hasModifier: false,
        );
        expect(start.handled, isTrue);
        expect(start.nextPrefix, ChordPrefix.furnish);

        final buckets = <(LogicalKeyboardKey, String)>[
          (LogicalKeyboardKey.keyA, 'appliances'),
          (LogicalKeyboardKey.keyS, 'seating'),
          (LogicalKeyboardKey.keyO, 'storage'),
          (LogicalKeyboardKey.keyT, 'tables'),
          (LogicalKeyboardKey.keyB, 'beds'),
          (LogicalKeyboardKey.keyL, 'lighting'),
          (LogicalKeyboardKey.keyD, 'decor'),
        ];
        for (final (key, bucketId) in buckets) {
          final step = ToolShortcutMatcher.match(
            key: key,
            activePrefix: ChordPrefix.furnish,
            hasModifier: false,
          );
          expect(step.handled, isTrue, reason: bucketId);
          expect(step.nextPrefix, isNull);
          expect(
            step.action,
            ToolShortcutAction(
              ToolShortcutKind.furnishBucket,
              bucketId: bucketId,
            ),
          );
        }

        final search = ToolShortcutMatcher.match(
          key: LogicalKeyboardKey.keyF,
          activePrefix: ChordPrefix.furnish,
          hasModifier: false,
        );
        expect(
          search.action,
          const ToolShortcutAction(ToolShortcutKind.furnishSearch),
        );
      },
    );

    test('Escape cancels an active chord prefix without firing an action', () {
      final res = ToolShortcutMatcher.match(
        key: LogicalKeyboardKey.escape,
        activePrefix: ChordPrefix.furnish,
        hasModifier: false,
      );
      expect(res.handled, isTrue);
      expect(res.nextPrefix, isNull);
      expect(res.action, isNull);
    });
  });

  testWidgets('StudioToolRail highlights chord keycaps and dispatches clicks', (
    tester,
  ) async {
    final calls = <String>[];
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: StudioToolRail(
            activeTool: 'select',
            canAddStairs: true,
            doorMechanism: 'doorHinged',
            windowMechanism: 'windowSideHung',
            drawerOpen: false,
            activeBucketId: 'storage',
            activeChord: ChordPrefix.furnish,
            onSelect: () => calls.add('select'),
            onWalls: () => calls.add('walls'),
            onDoors: () => calls.add('doors'),
            onDoorMechanismChanged: (v) => calls.add('door:$v'),
            onWindows: () => calls.add('windows'),
            onWindowMechanismChanged: (v) => calls.add('window:$v'),
            onStairs: () => calls.add('stairs'),
            onBucketTap: (id) => calls.add('bucket:$id'),
            onOpenLibrary: () => calls.add('library'),
          ),
        ),
      ),
    );

    // Furnish chord badges A (Appliances) and S (Seating) appear on the rail.
    expect(find.text('A'), findsOneWidget);
    expect(find.text('S'), findsOneWidget);

    await tester.tap(find.byKey(const ValueKey('rail-bucket-appliances')));
    await tester.tap(find.byKey(const ValueKey('rail-bucket-seating')));
    await tester.tap(find.byKey(const ValueKey('wall-chain-tool')));
    await tester.tap(find.byKey(const ValueKey('asset-library')));

    expect(calls, ['bucket:appliances', 'bucket:seating', 'walls', 'library']);
  });

  testWidgets(
    'PlanPainter paints asset, opening and wall-start hover previews cleanly',
    (tester) async {
      final view = PlanViewport(origin: const Offset(200, 200), zoom: 0.08);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SizedBox(
              width: 600,
              height: 400,
              child: CustomPaint(
                painter: PlanPainter(
                  const [Wall('w1', Offset(0, 0), Offset(4000, 0), 200, 2500)],
                  Derived.empty,
                  null,
                  null,
                  view: view,
                  wallStartPreview: const Offset(1000, 1000),
                  openingPlacementPreview: const OpeningPlacementPreview(
                    kind: 'door',
                    mechanism: 'doorHinged',
                    cursorMm: Offset(2000, 0),
                    widthMm: 900,
                    startMm: Offset(1550, 0),
                    endMm: Offset(2450, 0),
                    thicknessMm: 200,
                  ),
                  assetPlacementPreview: const AssetPlacementPreview(
                    centerMm: Offset(1500, 1500),
                    widthMm: 1100,
                    depthMm: 600,
                    name: 'Coffee table',
                  ),
                ),
              ),
            ),
          ),
        ),
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'PlanPainter paints unmeasured asset reticle and blocked opening preview cleanly',
    (tester) async {
      final view = PlanViewport(origin: const Offset(200, 200), zoom: 0.08);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SizedBox(
              width: 600,
              height: 400,
              child: CustomPaint(
                painter: PlanPainter(
                  const [Wall('w1', Offset(0, 0), Offset(600, 0), 200, 2500)],
                  Derived.empty,
                  null,
                  null,
                  view: view,
                  openingPlacementPreview: const OpeningPlacementPreview(
                    kind: 'door',
                    mechanism: 'doorHinged',
                    cursorMm: Offset(300, 0),
                    widthMm: 900,
                    startMm: Offset(0, 0),
                    endMm: Offset(600, 0),
                    thicknessMm: 200,
                    fits: false,
                    blockedReason: 'Wall too short for door',
                  ),
                  assetPlacementPreview: const AssetPlacementPreview(
                    centerMm: Offset(1500, 1500),
                    name: 'Custom chair',
                  ),
                ),
              ),
            ),
          ),
        ),
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'StudioCatalogDrawer keeps catalog error and Retry visible alongside embedded models',
    (tester) async {
      final controller = TextEditingController();
      final focus = FocusNode();
      addTearDown(controller.dispose);
      addTearDown(focus.dispose);
      var retries = 0;

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StudioCatalogDrawer(
              activeBucketId: 'all',
              onBucketChanged: (_) {},
              searchController: controller,
              searchFocusNode: focus,
              onSearchChanged: (_) {},
              embedded: const [
                LibraryModel(name: 'My custom lamp', digest: 'sha256:abc'),
              ],
              catalogModels: const [],
              catalogLoading: false,
              catalogError: 'Online catalog unavailable.',
              onRetryDiscover: () => retries++,
              onPreview: (_) async => Uint8List(0),
              recentDigests: const [],
              activeDigest: null,
              onSelectModel: (_) {},
              onClose: () {},
            ),
          ),
        ),
      );

      expect(
        find.byKey(const ValueKey('drawer-catalog-error')),
        findsOneWidget,
      );
      expect(
        find.byKey(const ValueKey('drawer-catalog-retry')),
        findsOneWidget,
      );
      expect(find.text('My custom lamp'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('drawer-catalog-retry')));
      expect(retries, 1);
      expect(tester.takeException(), isNull);
    },
  );
}
