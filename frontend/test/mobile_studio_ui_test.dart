import 'dart:typed_data';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/account_button.dart';
import 'package:domowik_editor/asset_library.dart';
import 'package:domowik_editor/catalog.dart';
import 'package:domowik_editor/editor_shell.dart';
import 'package:domowik_editor/mobile_studio_dock.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

List<LibraryModel> _sampleModels() => [
  LibraryModel(
    name: 'Oak Bookcase',
    digest: 'sha256:${'a' * 64}',
    catalog: CatalogModel(
      id: 'bookcase',
      name: 'Oak Bookcase',
      category: 'Storage',
      dimensionsMm: const [900, 350, 2000],
      model: CatalogFile('models/bookcase.${'a' * 64}.glb', 'a' * 64, 1024),
      thumbnail: CatalogFile(
        'thumbnails/bookcase.${'a' * 64}.png',
        'a' * 64,
        512,
      ),
    ),
  ),
  LibraryModel(
    name: 'Stainless Fridge',
    digest: 'sha256:${'b' * 64}',
    catalog: CatalogModel(
      id: 'fridge',
      name: 'Stainless Fridge',
      category: 'Kitchen and bathroom',
      dimensionsMm: const [700, 700, 1900],
      model: CatalogFile('models/fridge.${'b' * 64}.glb', 'b' * 64, 1024),
      thumbnail: CatalogFile(
        'thumbnails/fridge.${'b' * 64}.png',
        'b' * 64,
        512,
      ),
    ),
  ),
  LibraryModel(
    name: 'Lounge Sofa',
    digest: 'sha256:${'c' * 64}',
    catalog: CatalogModel(
      id: 'sofa',
      name: 'Lounge Sofa',
      category: 'Sofas',
      dimensionsMm: const [2200, 950, 820],
      model: CatalogFile('models/sofa.${'c' * 64}.glb', 'c' * 64, 1024),
      thumbnail: CatalogFile('thumbnails/sofa.${'c' * 64}.png', 'c' * 64, 512),
    ),
  ),
];

final Uint8List _transparentPng = Uint8List.fromList([
  0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG header
  0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR
  0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
  0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
  0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, // IDAT
  0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
  0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
  0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, // IEND
  0x42, 0x60, 0x82,
]);

void main() {
  for (final size in const [Size(360, 640), Size(390, 700), Size(700, 900)]) {
    testWidgets(
      'mobile studio shell fits cleanly with single top bar and bottom dock (${size.width}x${size.height})',
      (tester) async {
        await tester.binding.setSurfaceSize(size);
        addTearDown(() => tester.binding.setSurfaceSize(null));

        await tester.pumpWidget(
          MaterialApp(
            home: EditorShell(
              fileName: 'Very long apartment renovation floor plan • Unsaved',
              editableTitle: 'Apartment renovation',
              isOnline: true,
              onNew: () {},
              onOpen: () {},
              onSave: () {},
              onSaveAs: () {},
              onPreferences: () {},
              onViewModeChanged: (_) {},
              account: IconButton(
                key: const ValueKey('account'),
                onPressed: () {},
                icon: const Icon(Icons.account_circle_outlined, size: 20),
              ),
              onUndo: () {},
              onRedo: () {},
              tools: const SizedBox(),
              inspector: const Text('Inspector details'),
              canvas: const SizedBox.expand(),
              status: 'Ready',
              statusIsError: false,
              showStatusBar: false,
              leftRail: const SizedBox(
                key: ValueKey('desktop-rail-stub'),
                width: 60,
              ),
              mobileBottomDock: MobileStudioDock(
                activeTool: 'select',
                openPanel: MobileStudioPanel.none,
                onSelect: () {},
                onToggleBuild: () {},
                onToggleFurnish: () {},
                onToggleView: () {},
              ),
            ),
          ),
        );

        expect(find.byKey(const ValueKey('header-top-row')), findsOneWidget);
        expect(find.byKey(const ValueKey('header-actions-row')), findsNothing);
        expect(find.byKey(const ValueKey('desktop-rail-stub')), findsNothing);
        expect(
          find.byKey(const ValueKey('mobile-bottom-dock')),
          findsOneWidget,
        );
        expect(find.byKey(const ValueKey('plan-file-menu')), findsOneWidget);
        expect(find.byKey(const ValueKey('new-action')), findsNothing);
        expect(find.byKey(const ValueKey('open-action')), findsNothing);
        expect(find.byKey(const ValueKey('save-action')), findsOneWidget);
        expect(find.byKey(const ValueKey('view-mode-menu')), findsOneWidget);
        expect(tester.takeException(), isNull);
      },
    );
  }

  testWidgets(
    'mobile overlay sheet does not resize canvas and Details opens endDrawer',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(390, 700));
      addTearDown(() => tester.binding.setSurfaceSize(null));

      var panel = MobileStudioPanel.none;
      await tester.pumpWidget(
        MaterialApp(
          home: StatefulBuilder(
            builder: (context, setState) => EditorShell(
              fileName: 'Kitchen',
              onNew: () {},
              onOpen: () {},
              onSave: () {},
              onSaveAs: () {},
              onUndo: null,
              onRedo: null,
              tools: const SizedBox(),
              inspector: const Text('Level details'),
              canvas: const SizedBox.expand(),
              status: 'Ready',
              statusIsError: false,
              showStatusBar: false,
              mobileBottomDock: MobileStudioDock(
                activeTool: 'select',
                openPanel: panel,
                onSelect: () => setState(() => panel = MobileStudioPanel.none),
                onToggleBuild: () => setState(
                  () => panel = panel == MobileStudioPanel.build
                      ? MobileStudioPanel.none
                      : MobileStudioPanel.build,
                ),
                onToggleFurnish: () => setState(
                  () => panel = panel == MobileStudioPanel.furnish
                      ? MobileStudioPanel.none
                      : MobileStudioPanel.furnish,
                ),
                onToggleView: () => setState(
                  () => panel = panel == MobileStudioPanel.view
                      ? MobileStudioPanel.none
                      : MobileStudioPanel.view,
                ),
              ),
              mobileOverlaySheet: panel == MobileStudioPanel.build
                  ? MobileBuildTray(
                      activeTool: 'select',
                      canAddStairs: true,
                      doorMechanism: 'doorHinged',
                      windowMechanism: 'windowSideHung',
                      onWalls: () {},
                      onDoors: () {},
                      onDoorMechanismChanged: (_) {},
                      onWindows: () {},
                      onWindowMechanismChanged: (_) {},
                      onStairs: () {},
                      onClose: () =>
                          setState(() => panel = MobileStudioPanel.none),
                    )
                  : null,
            ),
          ),
        ),
      );

      final before = tester.getSize(
        find.byKey(const ValueKey('editor-canvas-slot')),
      );
      await tester.tap(find.byKey(const ValueKey('mobile-dock-build')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('mobile-build-tray')), findsOneWidget);
      final after = tester.getSize(
        find.byKey(const ValueKey('editor-canvas-slot')),
      );
      expect(after, before);

      await tester.tap(find.byTooltip('Levels and plan details'));
      await tester.pumpAndSettle();
      expect(find.text('Level details'), findsOneWidget);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'resizing across 900px switches between mobile dock and desktop rail while keeping canvas mounted',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(390, 700));
      addTearDown(() => tester.binding.setSurfaceSize(null));

      await tester.pumpWidget(
        MaterialApp(
          home: EditorShell(
            fileName: 'Studio',
            onNew: () {},
            onOpen: () {},
            onSave: () {},
            onSaveAs: () {},
            onUndo: null,
            onRedo: null,
            tools: const SizedBox(),
            inspector: const SizedBox(),
            canvas: const _CanvasTapCounter(),
            status: 'Ready',
            statusIsError: false,
            showStatusBar: false,
            leftRail: const SizedBox(
              key: ValueKey('desktop-rail-stub'),
              width: 60,
            ),
            mobileBottomDock: MobileStudioDock(
              activeTool: 'select',
              openPanel: MobileStudioPanel.none,
              onSelect: () {},
              onToggleBuild: () {},
              onToggleFurnish: () {},
              onToggleView: () {},
            ),
          ),
        ),
      );

      expect(find.byKey(const ValueKey('mobile-bottom-dock')), findsOneWidget);
      expect(find.byKey(const ValueKey('desktop-rail-stub')), findsNothing);
      await tester.tap(find.text('Taps: 0'));
      await tester.pump();
      expect(find.text('Taps: 1'), findsOneWidget);

      await tester.binding.setSurfaceSize(const Size(1200, 800));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('mobile-bottom-dock')), findsNothing);
      expect(find.byKey(const ValueKey('desktop-rail-stub')), findsOneWidget);
      expect(find.text('Taps: 1'), findsOneWidget);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'MobileFurnishSheet filters categories, searches, retries errors, and selects models',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(390, 700));
      addTearDown(() => tester.binding.setSurfaceSize(null));

      final controller = TextEditingController();
      final focus = FocusNode();
      addTearDown(() {
        controller.dispose();
        focus.dispose();
      });

      var bucket = 'storage';
      var retried = 0;
      var libraryOpened = 0;
      LibraryModel? selected;

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Align(
              alignment: Alignment.bottomCenter,
              child: StatefulBuilder(
                builder: (context, setState) => MobileFurnishSheet(
                  activeBucketId: bucket,
                  onBucketChanged: (b) => setState(() => bucket = b),
                  searchController: controller,
                  searchFocusNode: focus,
                  onSearchChanged: (_) => setState(() {}),
                  embedded: const [],
                  catalogModels: _sampleModels(),
                  catalogLoading: false,
                  catalogError: 'Offline catalog error',
                  onRetryDiscover: () => retried++,
                  onPreview: (_) async => _transparentPng,
                  recentDigests: ['sha256:${'c' * 64}'],
                  activeDigest: null,
                  onSelectModel: (m) => selected = m,
                  onClose: () {},
                  onOpenFullLibrary: () => libraryOpened++,
                ),
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      // Storage bucket shows Oak Bookcase, not Stainless Fridge.
      expect(find.text('Oak Bookcase'), findsOneWidget);
      expect(find.text('Stainless Fridge'), findsNothing);
      // Recent strip surfaces Lounge Sofa.
      expect(find.text('Lounge Sofa'), findsOneWidget);

      // Catalog error + Retry works.
      expect(
        find.byKey(const ValueKey('drawer-catalog-error')),
        findsOneWidget,
      );
      await tester.tap(find.byKey(const ValueKey('drawer-catalog-retry')));
      expect(retried, 1);

      // Switch to Appliances bucket.
      await tester.tap(find.byKey(const ValueKey('mobile-bucket-appliances')));
      await tester.pumpAndSettle();
      expect(find.text('Stainless Fridge'), findsOneWidget);
      expect(find.text('Oak Bookcase'), findsNothing);

      // Search overrides bucket to match across all items.
      await tester.enterText(
        find.byKey(const ValueKey('mobile-catalog-search')),
        'bookcase',
      );
      await tester.pumpAndSettle();
      expect(find.text('Oak Bookcase'), findsOneWidget);
      await tester.tap(find.text('Oak Bookcase'));
      expect(selected?.digest, 'sha256:${'a' * 64}');

      // Library button opens full library dialog callback.
      await tester.tap(find.byKey(const ValueKey('asset-library')));
      expect(libraryOpened, 1);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('MobileViewTray toggles zoom and snap controls cleanly', (
    tester,
  ) async {
    await tester.binding.setSurfaceSize(const Size(390, 700));
    addTearDown(() => tester.binding.setSurfaceSize(null));

    final calls = <String>[];
    var snapGrid = true;
    var snapAngle = true;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: StatefulBuilder(
            builder: (context, setState) => MobileViewTray(
              showGrid: true,
              snapGrid: snapGrid,
              snapObject: true,
              snapAngle: snapAngle,
              onZoomOut: () => calls.add('out'),
              onFit: () => calls.add('fit'),
              onZoomIn: () => calls.add('in'),
              onToggleGrid: () => calls.add('grid'),
              onToggleSnapGrid: () => setState(() => snapGrid = !snapGrid),
              onToggleSnapObject: () => calls.add('obj'),
              onToggleSnapAngle: () => setState(() => snapAngle = !snapAngle),
              onClose: () => calls.add('close'),
            ),
          ),
        ),
      ),
    );

    await tester.tap(find.byTooltip('Zoom in'));
    await tester.tap(find.byTooltip('Fit plan'));
    await tester.tap(find.byKey(const ValueKey('snap-grid')));
    await tester.tap(find.byKey(const ValueKey('snap-angle')));
    await tester.pumpAndSettle();

    expect(calls, ['in', 'fit']);
    expect(
      tester
          .widget<IconButton>(find.byKey(const ValueKey('snap-grid')))
          .isSelected,
      isFalse,
    );
    expect(
      tester
          .widget<IconButton>(find.byKey(const ValueKey('snap-angle')))
          .isSelected,
      isFalse,
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'AccountButton compact mode signs in and renders compact avatar',
    (tester) async {
      final client = _FakeAccountClient();
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(body: AccountButton(client: client, compact: true)),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.byKey(const ValueKey('account')), findsOneWidget);
      expect(find.text('Sign in'), findsNothing);
      expect(find.byTooltip('Sign in'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('account')));
      await tester.pumpAndSettle();
      expect(find.text('D'), findsOneWidget);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'MobileFurnishSheet keeps search and close button inside canvas when soft keyboard shrinks viewport',
    (tester) async {
      await tester.binding.setSurfaceSize(const Size(390, 700));
      addTearDown(() => tester.binding.setSurfaceSize(null));

      final controller = TextEditingController();
      final focus = FocusNode();
      addTearDown(() {
        controller.dispose();
        focus.dispose();
      });

      await tester.pumpWidget(
        MaterialApp(
          home: MediaQuery(
            // Simulate a 360px soft keyboard reducing the Scaffold body.
            data: const MediaQueryData(
              size: Size(390, 700),
              viewInsets: EdgeInsets.only(bottom: 360),
            ),
            child: EditorShell(
              fileName: 'Kitchen',
              onNew: () {},
              onOpen: () {},
              onSave: () {},
              onSaveAs: () {},
              onUndo: null,
              onRedo: null,
              tools: const SizedBox(),
              inspector: const SizedBox(),
              canvas: const SizedBox.expand(),
              status: 'Ready',
              statusIsError: false,
              showStatusBar: false,
              mobileBottomDock: MobileStudioDock(
                activeTool: 'select',
                openPanel: MobileStudioPanel.furnish,
                onSelect: () {},
                onToggleBuild: () {},
                onToggleFurnish: () {},
                onToggleView: () {},
              ),
              mobileOverlaySheet: MobileFurnishSheet(
                activeBucketId: 'storage',
                onBucketChanged: (_) {},
                searchController: controller,
                searchFocusNode: focus,
                onSearchChanged: (_) {},
                embedded: const [],
                catalogModels: _sampleModels(),
                catalogLoading: false,
                catalogError: null,
                onRetryDiscover: () {},
                onPreview: (_) async => _transparentPng,
                recentDigests: const [],
                activeDigest: null,
                onSelectModel: (_) {},
                onClose: () {},
              ),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();

      final canvasRect = tester.getRect(
        find.byKey(const ValueKey('editor-canvas-slot')),
      );
      final searchRect = tester.getRect(
        find.byKey(const ValueKey('mobile-catalog-search')),
      );
      final closeRect = tester.getRect(
        find.byKey(const ValueKey('close-mobile-furnish-sheet')),
      );

      expect(searchRect.top, greaterThanOrEqualTo(canvasRect.top));
      expect(searchRect.bottom, lessThanOrEqualTo(canvasRect.bottom));
      expect(closeRect.top, greaterThanOrEqualTo(canvasRect.top));
      expect(closeRect.bottom, lessThanOrEqualTo(canvasRect.bottom));
      expect(tester.takeException(), isNull);
    },
  );
}

class _CanvasTapCounter extends StatefulWidget {
  const _CanvasTapCounter();

  @override
  State<_CanvasTapCounter> createState() => _CanvasTapCounterState();
}

class _CanvasTapCounterState extends State<_CanvasTapCounter> {
  int _taps = 0;

  @override
  Widget build(BuildContext context) => Center(
    child: TextButton(
      onPressed: () => setState(() => _taps++),
      child: Text('Taps: $_taps'),
    ),
  );
}

class _FakeAccountClient implements AccountClient {
  @override
  ServerEndpoint get server => ServerEndpoint('https://planner.example.test');

  @override
  bool get signInLeavesEditor => false;

  @override
  Future<AccountSession?> restore() async => null;

  @override
  Future<AccountSession?> signIn() async =>
      const AccountSession(token: 'tok', tokenId: 'tid');

  @override
  Future<AccountProfile> profile(AccountSession session) async =>
      const AccountProfile(
        email: 'dawid@example.test',
        plans: [],
        planLimit: 10,
      );

  @override
  Future<void> signOut(AccountSession session) async {}
}
