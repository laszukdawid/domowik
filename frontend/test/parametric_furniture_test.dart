import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:domowik_editor/asset_library.dart';
import 'package:domowik_editor/catalog.dart';
import 'package:domowik_editor/furnish_catalog.dart';
import 'package:domowik_editor/furniture_resize.dart';
import 'package:domowik_editor/measurement_units.dart';
import 'package:domowik_editor/parametric_inspector.dart';
import 'package:domowik_editor/plan_viewport.dart';
import 'package:domowik_editor/platform/model_drop.dart';
import 'package:domowik_editor/room_placement.dart';
import 'package:domowik_editor/studio_rail.dart';
import 'package:domowik_editor/user_config.dart';

void main() {
  AssetFootprint sampleParametricWardrobe({
    String preset = 'double',
    double widthMm = 1200,
    double depthMm = 600,
    double heightMm = 2100,
    int resolvedDoors = 2,
    Map<String, String> colors = const {},
  }) {
    final spec = wardrobeSpec(
      preset: preset,
      widthMm: widthMm,
      depthMm: depthMm,
      heightMm: heightMm,
    );
    return AssetFootprint.fromJson({
      'id': '01950000-0000-7000-8000-000000000001',
      'levelId': '01950000-0000-7000-8000-000000000002',
      'digest': null,
      'sourceKind': 'parametric',
      'renderKey': 'parametric:v1:wardrobe:$widthMm:$depthMm:$heightMm',
      'parametric': spec,
      'parametricSummary': {'resolvedDoors': resolvedDoors},
      'planSymbol': {
        'lines': [
          [
            [0.0, -0.5],
            [0.0, 0.5],
          ],
        ],
      },
      'materialColors': colors,
      'name': 'Wardrobe',
      'positionMm': [1500.0, 1000.0],
      'dimensionsMm': [widthMm, depthMm],
      'scaleUniform': 1.0,
      'heightMm': heightMm,
      'rotationDeg': 0.0,
      'pose3d': [0.0, 0.0, 0.0],
      'cornersMm': [
        [900.0, 700.0],
        [2100.0, 700.0],
        [2100.0, 1300.0],
        [900.0, 1300.0],
      ],
    });
  }

  test('AssetFootprint parses null digest and keys previews by renderKey', () {
    final a = sampleParametricWardrobe(widthMm: 1200);
    final b = sampleParametricWardrobe(widthMm: 1800);
    final colored = sampleParametricWardrobe(
      widthMm: 1200,
      colors: const {'doors': '#704E36'},
    );
    expect(a.digest, isNull);
    expect(a.isParametric, isTrue);
    expect(a.previewKey, isNot(equals(b.previewKey)));
    expect(a.previewKey, isNot(equals(colored.previewKey)));
  });

  testWidgets(
    'ParametricInspectorPanel supports presets, dimensions, finish, and progressive customize',
    (tester) async {
      Map<String, Object?>? lastSpec;
      Map<String, String>? lastFinish;
      var replacePressed = false;
      var customColorsPressed = false;

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: SizedBox(
                width: 300,
                child: ParametricInspectorPanel(
                  asset: sampleParametricWardrobe(),
                  units: UnitSystem.metric,
                  disabled: false,
                  onUpdateSpec: (spec) => lastSpec = spec,
                  onApplyFinish: (colors) => lastFinish = colors,
                  onEditCustomColors: () => customColorsPressed = true,
                  onReplaceModel: () => replacePressed = true,
                ),
              ),
            ),
          ),
        ),
      );

      expect(find.text('Parametric'), findsOneWidget);
      expect(find.textContaining('2 doors'), findsOneWidget);

      // Clicking Sliding preset emits sliding wardrobe spec.
      await tester.tap(
        find.byKey(const ValueKey('parametric-preset-sliding-wardrobe')),
      );
      await tester.pump();
      expect(lastSpec, isNotNull);
      expect(lastSpec!['preset'], 'sliding-wardrobe');
      expect(lastSpec!['doorMechanism'], 'sliding');

      // Editing width submits updated spec.
      await tester.enterText(
        find.byKey(const ValueKey('parametric-width')),
        '2000',
      );
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(lastSpec!['widthMm'], 2000.0);

      // Clicking Walnut finish swatch applies curated material colors.
      await tester.tap(find.byKey(const ValueKey('parametric-finish-walnut')));
      await tester.pump();
      expect(lastFinish, isNotNull);
      expect(lastFinish!['doors'], isNotEmpty);

      // Expanding Customize reveals progressive controls.
      expect(find.text('Door style'), findsNothing);
      await tester.tap(
        find.byKey(const ValueKey('parametric-customize-toggle')),
      );
      await tester.pumpAndSettle();
      expect(find.text('Door style'), findsOneWidget);
      expect(find.text('Handles'), findsOneWidget);
      expect(find.text('Bottom drawers'), findsOneWidget);

      // Custom colors and Replace model actions wire cleanly.
      await tester.ensureVisible(
        find.byKey(const ValueKey('parametric-custom-colors')),
      );
      await tester.tap(find.byKey(const ValueKey('parametric-custom-colors')));
      await tester.ensureVisible(
        find.byKey(const ValueKey('replace-asset-model')),
      );
      await tester.tap(find.byKey(const ValueKey('replace-asset-model')));
      expect(customColorsPressed, isTrue);
      expect(replacePressed, isTrue);
    },
  );

  testWidgets(
    'ReplaceAssetDialog stages picked 3D model without mutating on cancel',
    (tester) async {
      ReplaceAssetRequest? result;
      final sampleBytes = Uint8List.fromList([0x67, 0x6c, 0x54, 0x46]);

      await tester.pumpWidget(
        MaterialApp(
          home: Builder(
            builder: (context) => Scaffold(
              body: TextButton(
                onPressed: () async {
                  result = await showDialog<ReplaceAssetRequest>(
                    context: context,
                    builder: (_) => ReplaceAssetDialog(
                      asset: sampleParametricWardrobe(),
                      units: UnitSystem.metric,
                      embeddedModels: const [],
                      onPickModelFile: () async =>
                          ('Imported Cabinet.glb', sampleBytes),
                    ),
                  );
                },
                child: const Text('Open'),
              ),
            ),
          ),
        ),
      );

      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();

      await tester.tap(find.byKey(const ValueKey('replace-upload-model')));
      await tester.pumpAndSettle();
      expect(find.textContaining('Imported Cabinet.glb'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('confirm-replace-asset')));
      await tester.pumpAndSettle();

      expect(result, isNotNull);
      expect(result!.targetKind, 'model');
      expect(result!.stagedFileName, 'Imported Cabinet.glb');
      expect(result!.stagedBytes, sampleBytes);
      expect(result!.sizing, 'keepCurrent');
      expect(jsonEncode(Uint8List.fromList([1])), isNotEmpty);
    },
  );

  test('Furnish presentation exposes all 23 parametric cards (6 Storage, 4 Kitchen, 2 Lighting & power), hides only first-party v1 aliases, and supports synonym search', () {
    final paramModels = parametricCatalogModels();
    expect(paramModels.length, 23);
    expect(hiddenFirstPartyCatalogAliasIds.length, 99);
    expect(legacyCatalogIdToArchetype.length, 99);
    expect(
      paramModels
          .where((m) => m.parametricCategory == 'Storage')
          .map((m) => m.parametricArchetype)
          .toList(),
      const [
        'wardrobe',
        'sideboard',
        'dresser',
        'nightstand',
        'bookcase',
        'cube-shelf',
      ],
    );
    expect(
      paramModels
          .where((m) => m.parametricCategory == 'Kitchen and bathroom')
          .map((m) => m.parametricArchetype)
          .toList(),
      const ['kitchen-cabinet', 'corner-cabinet', 'countertop', 'kitchen-sink'],
    );

    CatalogModel fakeCatalogEntry({
      required String id,
      required String name,
      required String catalogId,
      required int catalogVersion,
    }) => CatalogModel(
      id: id,
      name: name,
      category: 'Storage',
      dimensionsMm: const [1200, 400, 450],
      model: CatalogFile('models/$id.${'a' * 64}.glb', 'a' * 64, 1024),
      thumbnail: CatalogFile('thumbnails/$id.${'b' * 64}.png', 'b' * 64, 512),
      catalogId: catalogId,
      catalogVersion: catalogVersion,
    );

    final firstPartyAlias = LibraryModel(
      name: 'Compact TV stand',
      digest: 'sha256:${'a' * 64}',
      catalog: fakeCatalogEntry(
        id: 'compact-tv-stand',
        name: 'Compact TV stand',
        catalogId: firstPartyCatalogId,
        catalogVersion: 1,
      ),
    );
    final thirdPartySameId = LibraryModel(
      name: 'Partner TV stand',
      digest: 'sha256:${'c' * 64}',
      catalog: fakeCatalogEntry(
        id: 'compact-tv-stand',
        name: 'Partner TV stand',
        catalogId: 'acme-partner-catalog',
        catalogVersion: 1,
      ),
    );
    final userImport = LibraryModel(
      name: 'My Custom Shelf',
      digest: 'sha256:${'d' * 64}',
      sourceDescription: 'Imported GLB',
    );

    final hiddenView = buildFurnishPresentation(
      embedded: [userImport],
      catalogModels: [...paramModels, firstPartyAlias, thirdPartySameId],
      bucket: furnishBucketById('storage'),
      rawQuery: '',
      recentKeys: const [],
      showClassicModels: false,
    );
    expect(hiddenView.hiddenClassicCount, 1);
    expect(
      hiddenView.filteredModels.any((m) => m.name == 'Compact TV stand'),
      isFalse,
    );
    expect(
      hiddenView.filteredModels.any((m) => m.name == 'Partner TV stand'),
      isTrue,
    );

    final classicView = buildFurnishPresentation(
      embedded: [userImport],
      catalogModels: [...paramModels, firstPartyAlias, thirdPartySameId],
      bucket: furnishBucketById('storage'),
      rawQuery: '',
      recentKeys: const [],
      showClassicModels: true,
    );
    expect(classicView.hiddenClassicCount, 0);
    expect(
      classicView.filteredModels.any((m) => m.name == 'Compact TV stand'),
      isTrue,
    );

    // Search synonyms find the right parametric card cleanly.
    final tvSearch = buildFurnishPresentation(
      embedded: const [],
      catalogModels: paramModels,
      bucket: furnishBucketById('all'),
      rawQuery: 'tv stand',
      recentKeys: const [],
      showClassicModels: false,
    );
    expect(tvSearch.filteredModels.map((m) => m.parametricArchetype), [
      'sideboard',
    ]);

    final kallaxSearch = buildFurnishPresentation(
      embedded: const [],
      catalogModels: paramModels,
      bucket: furnishBucketById('all'),
      rawQuery: 'kallax',
      recentKeys: const [],
      showClassicModels: false,
    );
    expect(kallaxSearch.filteredModels.map((m) => m.parametricArchetype), [
      'cube-shelf',
    ]);
  });

  testWidgets(
    'ParametricInspectorPanel renders archetype-specific controls for sideboard and bookcase',
    (tester) async {
      Map<String, Object?>? lastSpec;
      final bookcaseAsset = AssetFootprint.fromJson({
        'id': '01950000-0000-7000-8000-000000000010',
        'levelId': '01950000-0000-7000-8000-000000000002',
        'digest': null,
        'sourceKind': 'parametric',
        'renderKey': 'parametric:v1:bookcase:800:320:2000',
        'parametric': bookcaseSpec(preset: 'tall-bookcase'),
        'parametricSummary': {'resolvedShelves': 5, 'resolvedBays': 1},
        'planSymbol': {'lines': []},
        'materialColors': const <String, String>{},
        'name': 'Bookcase',
        'positionMm': [1000.0, 1000.0],
        'dimensionsMm': [800.0, 320.0],
        'scaleUniform': 1.0,
        'heightMm': 2000.0,
        'rotationDeg': 0.0,
        'pose3d': [0.0, 0.0, 0.0],
        'cornersMm': [
          [600.0, 840.0],
          [1400.0, 840.0],
          [1400.0, 1160.0],
          [600.0, 1160.0],
        ],
      });

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: SizedBox(
                width: 300,
                child: ParametricInspectorPanel(
                  asset: bookcaseAsset,
                  units: UnitSystem.metric,
                  disabled: false,
                  onUpdateSpec: (spec) => lastSpec = spec,
                  onApplyFinish: (_) {},
                  onEditCustomColors: () {},
                  onReplaceModel: () {},
                ),
              ),
            ),
          ),
        ),
      );

      expect(find.textContaining('5 shelves'), findsOneWidget);
      await tester.tap(
        find.byKey(const ValueKey('parametric-preset-low-bookcase')),
      );
      await tester.pump();
      expect(lastSpec!['preset'], 'low-bookcase');
      expect(lastSpec!['widthMm'], 1400.0);

      await tester.tap(
        find.byKey(const ValueKey('parametric-customize-toggle')),
      );
      await tester.pumpAndSettle();
      expect(find.text('Shelves'), findsOneWidget);
      expect(find.text('Back panel'), findsOneWidget);
      expect(find.text('Decorative books'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('parametric-back-panel')));
      await tester.pump();
      expect(lastSpec!['backPanel'], isFalse);
    },
  );

  test('furnitureResizeHandles omits back edge for wall-attached parametric furniture', () {
    final view = PlanViewport(origin: Offset.zero, zoom: 0.1);
    final freeWardrobe = sampleParametricWardrobe();
    final freeHandles = furnitureResizeHandles(freeWardrobe, view);
    expect(freeHandles.map((h) => h.edge).toList(), const [
      'left',
      'right',
      'front',
      'back',
    ]);

    final wallWardrobe = AssetFootprint.fromJson({
      'id': '01950000-0000-7000-8000-000000000011',
      'levelId': '01950000-0000-7000-8000-000000000002',
      'digest': null,
      'sourceKind': 'parametric',
      'renderKey': 'parametric:v1:wardrobe:1200:600:2100',
      'parametric': wardrobeSpec(preset: 'double-wardrobe'),
      'attachment': {
        'kind': 'wall',
        'hostWallId': '01950000-0000-7000-8000-000000000099',
        'side': 'left',
        'u': 0.5,
      },
      'name': 'Wall Wardrobe',
      'positionMm': [1500.0, 400.0],
      'dimensionsMm': [1200.0, 600.0],
      'scaleUniform': 1.0,
      'heightMm': 2100.0,
      'rotationDeg': 0.0,
      'pose3d': [0.0, 0.0, 0.0],
      'cornersMm': [
        [900.0, 100.0],
        [2100.0, 100.0],
        [2100.0, 700.0],
        [900.0, 700.0],
      ],
    });
    final wallHandles = furnitureResizeHandles(wallWardrobe, view);
    expect(wallHandles.map((h) => h.edge).toList(), const [
      'left',
      'right',
      'front',
    ]);
  });

  test('modelImportSizePreflightWarning flags models over 16 MiB without blocking supported formats', () {
    expect(isSupportedModelFileName('chair.glb'), isTrue);
    expect(isSupportedModelFileName('cabinet.USDZ'), isTrue);
    expect(isSupportedModelFileName('table.obj'), isTrue);
    expect(isSupportedModelFileName('scene.zip'), isTrue);
    expect(isSupportedModelFileName('notes.pdf'), isFalse);

    expect(
      modelImportSizePreflightWarning('ok.glb', hostedSyncRecommendedMaxBytes),
      isNull,
    );
    final warning = modelImportSizePreflightWarning(
      'huge.glb',
      hostedSyncRecommendedMaxBytes + 2 * 1024 * 1024,
    );
    expect(warning, isNotNull);
    expect(warning, contains('18.0 MiB'));
    expect(warning, contains('Imported locally'));

    final placedWarning = modelImportSizePreflightWarning(
      'huge.glb',
      hostedSyncRecommendedMaxBytes + 2 * 1024 * 1024,
      placed: true,
    );
    expect(placedWarning, contains('Placed locally'));
  });

  test('SavedParametricPreset validation rejects malformed specs, bad colors, and duplicate IDs', () async {
    expect(
      SavedParametricPreset.fromJson({
        'id': 'bad-width',
        'name': 'Bad',
        'archetype': 'wardrobe',
        'spec': {
          'revision': 1,
          'archetype': 'wardrobe',
          'widthMm': '1200',
          'depthMm': 600,
          'heightMm': 2100,
        },
      }),
      isNull,
    );
    expect(
      SavedParametricPreset.fromJson({
        'id': 'bad-color',
        'name': 'Bad color',
        'archetype': 'wardrobe',
        'spec': wardrobeSpec(),
        'materialColors': {'doors': 'not-a-hex'},
      }),
      isNull,
    );

    final store = UserConfigStore.inMemory();
    final preset = SavedParametricPreset(
      id: 'dup-id',
      name: 'First',
      archetype: 'wardrobe',
      spec: wardrobeSpec(),
    );
    await store.saveParametricPreset(preset);
    await expectLater(
      store.saveParametricPreset(preset),
      throwsA(isA<FormatException>()),
    );
  });

  test(
    'furnitureResizeHandles omits handles for tilted 3D parametric furniture',
    () {
      final view = PlanViewport(origin: Offset.zero, zoom: 0.1);
      final tilted = AssetFootprint.fromJson({
        'id': '01950000-0000-7000-8000-000000000012',
        'levelId': '01950000-0000-7000-8000-000000000002',
        'digest': null,
        'sourceKind': 'parametric',
        'renderKey': 'parametric:v1:wardrobe:1200:600:2100',
        'parametric': wardrobeSpec(preset: 'double-wardrobe'),
        'name': 'Tilted Wardrobe',
        'positionMm': [1500.0, 400.0],
        'dimensionsMm': [1200.0, 600.0],
        'scaleUniform': 1.0,
        'heightMm': 2100.0,
        'rotationDeg': 0.0,
        'pose3d': [0.0, 15.0, 0.0],
        'cornersMm': [
          [900.0, 100.0],
          [2100.0, 100.0],
          [2100.0, 700.0],
          [900.0, 700.0],
        ],
      });
      expect(furnitureResizeHandles(tilted, view), isEmpty);
    },
  );

  test('UserConfigStore persists device-local saved parametric presets and surfaces them in Furnish', () async {
    final store = UserConfigStore.inMemory();
    final preset = SavedParametricPreset(
      id: 'p1',
      name: 'Hallway Walnut Wardrobe',
      archetype: 'wardrobe',
      spec: wardrobeSpec(widthMm: 1650, doorMechanism: 'sliding'),
      materialColors: const {'doors': '#704E36'},
    );
    await store.saveParametricPreset(preset);
    expect(store.savedParametricPresets.length, 1);
    expect(store.savedParametricPresets.first.name, 'Hallway Walnut Wardrobe');

    final cards = savedPresetLibraryModels(store.savedParametricPresets);
    expect(cards.length, 1);
    expect(cards.first.name, 'Hallway Walnut Wardrobe');
    expect(cards.first.parametricPreset, 'saved:p1');

    await store.deleteParametricPreset('p1');
    expect(store.savedParametricPresets, isEmpty);
  });

  testWidgets(
    'ParametricInspectorPanel supports saving, applying, and deleting user presets',
    (tester) async {
      String? savedName;
      SavedParametricPreset? applied;
      String? deletedId;
      final existingPreset = SavedParametricPreset(
        id: 'custom-1',
        name: 'My Walnut Closet',
        archetype: 'wardrobe',
        spec: wardrobeSpec(widthMm: 1600, doorMechanism: 'sliding'),
        materialColors: const {'doors': '#704E36'},
      );

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: SizedBox(
                width: 320,
                child: ParametricInspectorPanel(
                  asset: sampleParametricWardrobe(),
                  units: UnitSystem.metric,
                  disabled: false,
                  savedPresets: [existingPreset],
                  onUpdateSpec: (_) {},
                  onApplyFinish: (_) {},
                  onApplySavedPreset: (p) => applied = p,
                  onSavePreset: (name) => savedName = name,
                  onDeletePreset: (id) => deletedId = id,
                  onEditCustomColors: () {},
                  onReplaceModel: () {},
                ),
              ),
            ),
          ),
        ),
      );

      await tester.tap(find.byKey(const ValueKey('saved-preset-custom-1')));
      await tester.pump();
      expect(applied?.id, 'custom-1');

      await tester.tap(find.byKey(const ValueKey('parametric-save-preset')));
      await tester.pumpAndSettle();
      await tester.enterText(
        find.byKey(const ValueKey('save-preset-name-input')),
        'Bedroom Custom',
      );
      await tester.tap(find.byKey(const ValueKey('confirm-save-preset')));
      await tester.pumpAndSettle();
      expect(savedName, 'Bedroom Custom');

      await tester.tap(
        find.descendant(
          of: find.byKey(const ValueKey('saved-preset-custom-1')),
          matching: find.byIcon(Icons.close),
        ),
      );
      await tester.pump();
      expect(deletedId, 'custom-1');
    },
  );

  testWidgets(
    'ParametricInspectorPanel renders Phase 3 controls for sofa sectional and L-desk',
    (tester) async {
      Map<String, Object?>? lastSpec;
      final sofaAsset = AssetFootprint.fromJson({
        'id': '01950000-0000-7000-8000-000000000021',
        'levelId': '01950000-0000-7000-8000-000000000002',
        'digest': null,
        'sourceKind': 'parametric',
        'renderKey': 'parametric:v1:sofa:2600:1600:850',
        'parametric': sofaSpec(
          preset: 'left-sectional',
          widthMm: 2600,
          depthMm: 1600,
          heightMm: 850,
          chaise: 'left',
        ),
        'parametricSummary': {'resolvedSeats': 3},
        'planSymbol': {'lines': []},
        'materialColors': const <String, String>{},
        'name': 'Sectional Sofa',
        'positionMm': [2000.0, 2000.0],
        'dimensionsMm': [2600.0, 1600.0],
        'scaleUniform': 1.0,
        'heightMm': 850.0,
        'rotationDeg': 0.0,
        'pose3d': [0.0, 0.0, 0.0],
        'cornersMm': [
          [700.0, 1200.0],
          [3300.0, 1200.0],
          [3300.0, 2800.0],
          [700.0, 2800.0],
        ],
      });

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: SizedBox(
                width: 320,
                child: ParametricInspectorPanel(
                  asset: sofaAsset,
                  units: UnitSystem.metric,
                  disabled: false,
                  onUpdateSpec: (spec) => lastSpec = spec,
                  onApplyFinish: (_) {},
                  onEditCustomColors: () {},
                  onReplaceModel: () {},
                ),
              ),
            ),
          ),
        ),
      );

      expect(find.textContaining('3 seats · Left chaise'), findsOneWidget);
      await tester.tap(
        find.byKey(const ValueKey('parametric-preset-right-sectional')),
      );
      await tester.pump();
      expect(lastSpec!['chaise'], 'right');

      await tester.tap(
        find.byKey(const ValueKey('parametric-customize-toggle')),
      );
      await tester.pumpAndSettle();
      expect(find.text('Seats'), findsOneWidget);
      expect(find.text('Left chaise'), findsOneWidget);
      expect(find.text('Arms'), findsOneWidget);
    },
  );

  test('RoomFragmentSource.modelDigestsExcluding skips convertible parametric GLBs and retains private/shared/out-of-range GLBs', () {
    const sofaDigest =
        'sha256:1111111111111111111111111111111111111111111111111111111111111111';
    const privateDigest =
        'sha256:2222222222222222222222222222222222222222222222222222222222222222';
    const oversizedDigest =
        'sha256:3333333333333333333333333333333333333333333333333333333333333333';
    const surfaceTableDigest =
        'sha256:4444444444444444444444444444444444444444444444444444444444444444';
    const thickRugDigest =
        'sha256:5555555555555555555555555555555555555555555555555555555555555555';
    const validRugDigest =
        'sha256:6666666666666666666666666666666666666666666666666666666666666666';
    const sharedDigest =
        'sha256:7777777777777777777777777777777777777777777777777777777777777777';

    final fragment = RoomFragmentSource(
      fileName: 'living.domo-room.json',
      name: 'Living',
      vertexCount: 4,
      openingCount: 1,
      itemCount: 8,
      json: {
        'schemaVersion': 2,
        'items': [
          // Convertible sectional -> SKIP
          {
            'catalogId': 'left-sectional',
            'digest': sofaDigest,
            'dimensionsMm': [2400, 1500, 850],
            'placement': {'kind': 'floor'},
          },
          // Private GLB (no catalogId) -> KEEP
          {
            'digest': privateDigest,
            'dimensionsMm': [800, 800, 900],
            'placement': {'kind': 'floor'},
          },
          // Out-of-bounds L-desk (depth 600 < 900) -> KEEP
          {
            'catalogId': 'left-corner-desk',
            'digest': oversizedDigest,
            'dimensionsMm': [1400, 600, 740],
            'placement': {'kind': 'floor'},
          },
          // FloorSurface side-table -> KEEP (non-rug surface must not convert)
          {
            'catalogId': 'side-table',
            'digest': surfaceTableDigest,
            'dimensionsMm': [500, 500, 500],
            'placement': {'kind': 'floorSurface', 'thicknessMm': 8},
          },
          // FloorSurface rug > 40 mm -> KEEP
          {
            'catalogId': 'rectangular-area-rug',
            'digest': thickRugDigest,
            'dimensionsMm': [2000, 1400, 10],
            'placement': {'kind': 'floorSurface', 'thicknessMm': 100},
          },
          // Valid FloorSurface rug -> SKIP
          {
            'catalogId': 'rectangular-area-rug',
            'digest': validRugDigest,
            'dimensionsMm': [2000, 1400, 12],
            'placement': {'kind': 'floorSurface', 'thicknessMm': 15},
          },
          // Valid FloorSurface rug omitting thicknessMm (defaults to 8 mm in Rust) -> SKIP
          {
            'catalogId': 'round-area-rug',
            'digest': 'sha256:8888888888888888888888888888888888888888888888888888888888888888',
            'dimensionsMm': [1800, 1800, 12],
            'placement': {'kind': 'floorSurface'},
          },
          // Shared digest: one convertible item + one private item -> KEEP!
          {
            'catalogId': 'dining-chair',
            'digest': sharedDigest,
            'dimensionsMm': [450, 500, 850],
            'placement': {'kind': 'floor'},
          },
          {
            'digest': sharedDigest,
            'dimensionsMm': [450, 500, 850],
            'placement': {'kind': 'floor'},
          },
        ],
      },
    );

    final toFetch = fragment.modelDigestsExcluding(
      isRoomFragmentItemConvertibleToParametric,
    );
    expect(
      toFetch,
      equals([
        privateDigest,
        oversizedDigest,
        surfaceTableDigest,
        thickRugDigest,
        sharedDigest,
      ]),
    );
  });

  testWidgets(
    'ParametricInspectorPanel enforces mode-specific bounds and preserves untouched fractional dimensions',
    (tester) async {
      Map<String, Object?>? lastSpec;
      final bunkAsset = AssetFootprint.fromJson({
        'id': '01950000-0000-7000-8000-000000000022',
        'levelId': '01950000-0000-7000-8000-000000000002',
        'digest': null,
        'sourceKind': 'parametric',
        'renderKey': 'parametric:v1:bed:1012.3:2154.7:1750',
        'parametric': bedSpec(
          widthMm: 1012.3,
          depthMm: 2154.7,
          heightMm: 1750,
          style: 'bunk',
        ),
        'parametricSummary': const <String, Object?>{},
        'planSymbol': {'lines': []},
        'materialColors': const <String, String>{},
        'name': 'Scanned Bunk',
        'positionMm': [2000.0, 2000.0],
        'dimensionsMm': [1012.3, 2154.7],
        'scaleUniform': 1.0,
        'heightMm': 1750.0,
        'rotationDeg': 0.0,
        'pose3d': [0.0, 0.0, 0.0],
        'cornersMm': [
          [1493.85, 922.65],
          [2506.15, 922.65],
          [2506.15, 3077.35],
          [1493.85, 3077.35],
        ],
      });

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: SizedBox(
                width: 320,
                child: ParametricInspectorPanel(
                  asset: bunkAsset,
                  units: UnitSystem.metric,
                  disabled: false,
                  onUpdateSpec: (spec) => lastSpec = spec,
                  onApplyFinish: (_) {},
                  onEditCustomColors: () {},
                  onReplaceModel: () {},
                ),
              ),
            ),
          ),
        ),
      );

      // Metric uses mm: 1000 mm height must be rejected locally for a bunk bed (min 1400 mm)!
      await tester.enterText(
        find.byKey(const ValueKey('parametric-height')),
        '1000',
      );
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(lastSpec, isNull);
      expect(find.textContaining('H 1400'), findsOneWidget);

      // Valid height edit (1800 mm) commits height without rounding untouched width/depth!
      await tester.enterText(
        find.byKey(const ValueKey('parametric-height')),
        '1800',
      );
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(lastSpec, isNotNull);
      expect(lastSpec!['heightMm'], 1800.0);
      expect(lastSpec!['widthMm'], 1012.3);
      expect(lastSpec!['depthMm'], 2154.7);

      // Dependent L-desk bounds: 1600 mm L-desk with 800.1 mm return requires rounded W >= 1251 mm!
      lastSpec = null;
      final lDeskSpec = deskSpec(
        widthMm: 1600,
        depthMm: 1200,
        heightMm: 740,
        style: 'lReturn',
      );
      lDeskSpec['returnWidthMm'] = 800.1;
      final lDeskAsset = AssetFootprint.fromJson({
        'id': '01950000-0000-7000-8000-000000000023',
        'levelId': '01950000-0000-7000-8000-000000000002',
        'digest': null,
        'sourceKind': 'parametric',
        'renderKey': 'parametric:v1:desk:1600:1200:740',
        'parametric': lDeskSpec,
        'parametricSummary': const <String, Object?>{},
        'planSymbol': {'lines': []},
        'materialColors': const <String, String>{},
        'name': 'L Desk',
        'positionMm': [2000.0, 2000.0],
        'dimensionsMm': [1600.0, 1200.0],
        'scaleUniform': 1.0,
        'heightMm': 740.0,
        'rotationDeg': 0.0,
        'pose3d': [0.0, 0.0, 0.0],
        'cornersMm': [
          [1200.0, 1400.0],
          [2800.0, 1400.0],
          [2800.0, 2600.0],
          [1200.0, 2600.0],
        ],
      });
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: SizedBox(
                width: 320,
                child: ParametricInspectorPanel(
                  asset: lDeskAsset,
                  units: UnitSystem.metric,
                  disabled: false,
                  onUpdateSpec: (spec) => lastSpec = spec,
                  onApplyFinish: (_) {},
                  onEditCustomColors: () {},
                  onReplaceModel: () {},
                ),
              ),
            ),
          ),
        ),
      );
      await tester.enterText(
        find.byKey(const ValueKey('parametric-width')),
        '1250.2',
      );
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(lastSpec, isNull);
      expect(find.textContaining('W 1251'), findsOneWidget);
    },
  );

  test('RoomFragmentSource.withResolvedCatalogDigests hydrates non-parametric catalogId-only items without touching parametric items', () {
    const lampDigest =
        'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa';
    const sofaDigest =
        'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb';
    final fragment = RoomFragmentSource(
      fileName: 'living.domo-room.json',
      name: 'Living Room',
      vertexCount: 4,
      openingCount: 1,
      itemCount: 2,
      json: {
        'schemaVersion': 2,
        'items': [
          {
            'name': 'Three Seat Sofa',
            'catalogId': 'three-seat-sofa',
            'dimensionsMm': [2200, 900, 850],
            'placement': {'kind': 'floor'},
          },
          {
            'name': 'Arc Floor Lamp',
            'catalogId': 'floor-lamp',
            'dimensionsMm': [360, 360, 1600],
            'placement': {'kind': 'floor'},
          },
        ],
      },
    );

    final hydrated = fragment.withResolvedCatalogDigests({
      'three-seat-sofa': sofaDigest,
      'floor-lamp': lampDigest,
    }, skip: isRoomFragmentItemConvertibleToParametric);
    expect(
      hydrated.modelDigestsExcluding(isRoomFragmentItemConvertibleToParametric),
      equals([lampDigest]),
    );
    // Original fragment JSON remains unmutated and parametric sofa stays undigested.
    final origItems = fragment.json['items'] as List;
    expect((origItems[1] as Map)['digest'], isNull);
    final nextItems = hydrated.json['items'] as List;
    expect((nextItems[0] as Map)['digest'], isNull);
    expect((nextItems[1] as Map)['digest'], lampDigest);
  });

  testWidgets(
    'Unified Light switch and Receptacle cards surface in Lighting & power, expose GFCI/EU presets, and omit 2D resize handles',
    (tester) async {
      final paramModels = parametricCatalogModels();
      final lightingView = buildFurnishPresentation(
        embedded: const [],
        catalogModels: paramModels,
        bucket: furnishBucketById('lighting'),
        rawQuery: '',
        recentKeys: const [],
        showClassicModels: false,
      );
      expect(
        lightingView.filteredModels.map((m) => m.parametricArchetype).toList(),
        equals(const ['light-switch', 'receptacle']),
      );

      // Searching "gfci" finds the unified Receptacle card.
      final gfciSearch = buildFurnishPresentation(
        embedded: const [],
        catalogModels: paramModels,
        bucket: furnishBucketById('all'),
        rawQuery: 'gfci',
        recentKeys: const [],
        showClassicModels: false,
      );
      expect(
        gfciSearch.filteredModels.map((m) => m.parametricArchetype),
        equals(const ['receptacle']),
      );

      // Symbolic switch & receptacle assets must not expose overlapping 2D resize handles.
      final view = PlanViewport(origin: Offset.zero, zoom: 0.1);
      final receptacleAsset = AssetFootprint.fromJson({
        'id': '01950000-0000-7000-8000-000000000031',
        'levelId': '01950000-0000-7000-8000-000000000002',
        'digest': null,
        'sourceKind': 'parametric',
        'renderKey': 'parametric:v1:receptacle:70:18:115',
        'parametric': receptacleSpec(preset: 'us-duplex-receptacle'),
        'parametricSummary': {'resolvedGangs': 1},
        'role': 'receptacle',
        'attachment': {
          'kind': 'wall',
          'hostWallId': '01950000-0000-7000-8000-000000000099',
          'side': 'left',
          'u': 0.5,
          'elevationMm': 350.0,
        },
        'planSymbol': {'lines': []},
        'materialColors': const <String, String>{},
        'name': 'Receptacle',
        'positionMm': [1500.0, 100.0],
        'dimensionsMm': [70.0, 18.0],
        'scaleUniform': 1.0,
        'heightMm': 115.0,
        'rotationDeg': 0.0,
        'pose3d': [0.0, 0.0, 0.0],
        'cornersMm': [
          [1465.0, 91.0],
          [1535.0, 91.0],
          [1535.0, 109.0],
          [1465.0, 109.0],
        ],
      });
      expect(furnitureResizeHandles(receptacleAsset, view), isEmpty);

      // Switching Receptacle from Standard (NA) to GFCI (NA) preset works in one click.
      Map<String, Object?>? lastSpec;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: SizedBox(
                width: 320,
                child: ParametricInspectorPanel(
                  asset: receptacleAsset,
                  units: UnitSystem.metric,
                  disabled: false,
                  onUpdateSpec: (spec) => lastSpec = spec,
                  onApplyFinish: (_) {},
                  onEditCustomColors: () {},
                  onReplaceModel: () {},
                ),
              ),
            ),
          ),
        ),
      );
      expect(find.textContaining('Standard (NA)'), findsAtLeastNWidgets(1));
      await tester.tap(
        find.byKey(const ValueKey('parametric-preset-gfci-receptacle')),
      );
      await tester.pump();
      expect(lastSpec, isNotNull);
      expect(lastSpec!['preset'], 'gfci-receptacle');
      expect(lastSpec!['style'], 'gfciNa');

      // RoomFragment v2 wall-mounted GFCI & EU light switch convert to parametric cleanly.
      const gfciDigest =
          'sha256:9999999999999999999999999999999999999999999999999999999999999999';
      const euSwitchDigest =
          'sha256:8888888888888888888888888888888888888888888888888888888888888888';
      final frag = RoomFragmentSource(
        fileName: 'bath.domo-room.json',
        name: 'Bath',
        vertexCount: 4,
        openingCount: 1,
        itemCount: 2,
        json: {
          'schemaVersion': 2,
          'items': [
            {
              'catalogId': 'gfci-receptacle',
              'digest': gfciDigest,
              'dimensionsMm': [70, 20, 115],
              'placement': {'kind': 'wall'},
            },
            {
              'catalogId': 'eu-light-switch',
              'digest': euSwitchDigest,
              'dimensionsMm': [86, 22, 86],
              'placement': {'kind': 'wall'},
            },
          ],
        },
      );
      expect(
        frag.modelDigestsExcluding(isRoomFragmentItemConvertibleToParametric),
        isEmpty,
      );
    },
  );

  testWidgets(
    'Kitchen parametric cards, RoomFragment v2 parity bounds, and inspector controls stay in sync with Rust',
    (tester) async {
      final paramModels = parametricCatalogModels();
      final kitchenView = buildFurnishPresentation(
        embedded: const [],
        catalogModels: paramModels,
        bucket: furnishBucketById('appliances'),
        rawQuery: '',
        recentKeys: const [],
        showClassicModels: false,
      );
      expect(
        kitchenView.filteredModels.map((m) => m.parametricArchetype).toList(),
        equals(const [
          'kitchen-cabinet',
          'corner-cabinet',
          'countertop',
          'kitchen-sink',
        ]),
      );

      // Exact 5 kitchen legacy catalog IDs map to kitchen-cabinet; wrong/static slugs do not.
      for (final slug in const [
        'kitchen-base-cabinet',
        'kitchen-wall-cabinet',
        'pantry-cabinet',
        'sink-cabinet',
        'kitchen-island',
      ]) {
        expect(legacyCatalogIdToArchetype[slug], 'kitchen-cabinet');
        expect(hiddenFirstPartyCatalogAliasIds.contains(slug), isTrue);
      }
      for (final nonParam in const [
        'kitchen-upper-cabinet',
        'refrigerator',
        'oven',
        'washing-machine',
        'bathroom-vanity',
      ]) {
        expect(legacyCatalogIdToArchetype.containsKey(nonParam), isFalse);
        expect(hiddenFirstPartyCatalogAliasIds.contains(nonParam), isFalse);
      }

      // Per-variant RoomFragment v2 conversion parity with Rust.
      const baseDigest =
          'sha256:1010101010101010101010101010101010101010101010101010101010101010';
      const wallDigest =
          'sha256:2020202020202020202020202020202020202020202020202020202020202020';
      const pantryDigest =
          'sha256:3030303030303030303030303030303030303030303030303030303030303030';
      const sinkDigest =
          'sha256:4040404040404040404040404040404040404040404040404040404040404040';
      const islandDigest =
          'sha256:5050505050505050505050505050505050505050505050505050505050505050';
      const ambiguousPrivateDigest =
          'sha256:6060606060606060606060606060606060606060606060606060606060606060';
      const deepWallDigest =
          'sha256:7070707070707070707070707070707070707070707070707070707070707070';
      const shortPantryDigest =
          'sha256:8080808080808080808080808080808080808080808080808080808080808080';
      const narrowSinkDigest =
          'sha256:9090909090909090909090909090909090909090909090909090909090909090';
      const tinyIslandDigest =
          'sha256:a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1';
      const tallBaseDigest =
          'sha256:b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2';

      final kitchenFrag = RoomFragmentSource(
        fileName: 'kitchen.domo-room.json',
        name: 'Kitchen',
        vertexCount: 4,
        openingCount: 1,
        itemCount: 11,
        json: {
          'schemaVersion': 2,
          'items': [
            // All 5 valid exact kitchen catalog items -> SKIP GLB fetch
            {
              'catalogId': 'kitchen-base-cabinet',
              'digest': baseDigest,
              'dimensionsMm': [620, 610, 905],
              'placement': {'kind': 'floor'},
            },
            {
              'catalogId': 'kitchen-wall-cabinet',
              'digest': wallDigest,
              'dimensionsMm': [840, 360, 720],
              'placement': {'kind': 'wall'},
            },
            {
              'catalogId': 'pantry-cabinet',
              'digest': pantryDigest,
              'dimensionsMm': [650, 600, 2150],
              'placement': {'kind': 'floor'},
            },
            {
              'catalogId': 'sink-cabinet',
              'digest': sinkDigest,
              'dimensionsMm': [920, 610, 900],
              'placement': {'kind': 'floor'},
            },
            {
              'catalogId': 'kitchen-island',
              'digest': islandDigest,
              'dimensionsMm': [1800, 900, 910],
              'placement': {'kind': 'floor'},
            },
            // Ambiguous catalogId + private digest -> KEEP
            {
              'catalogId': 'kitchen-upper-cabinet',
              'digest': ambiguousPrivateDigest,
              'dimensionsMm': [800, 350, 700],
              'placement': {'kind': 'wall'},
            },
            // Out-of-bounds per-variant dimensions -> KEEP (no silent clamping!)
            {
              'catalogId': 'kitchen-wall-cabinet',
              'digest': deepWallDigest,
              'dimensionsMm': [800, 700, 700], // depth > 600 max for Upper
              'placement': {'kind': 'wall'},
            },
            {
              'catalogId': 'pantry-cabinet',
              'digest': shortPantryDigest,
              'dimensionsMm': [600, 600, 900], // height < 1400 min for Tall
              'placement': {'kind': 'floor'},
            },
            {
              'catalogId': 'sink-cabinet',
              'digest': narrowSinkDigest,
              'dimensionsMm': [380, 600, 900], // width < 450 min for SinkBase
              'placement': {'kind': 'floor'},
            },
            {
              'catalogId': 'kitchen-island',
              'digest': tinyIslandDigest,
              'dimensionsMm': [700, 800, 900], // width < 800 min for Island
              'placement': {'kind': 'floor'},
            },
            {
              'catalogId': 'kitchen-base-cabinet',
              'digest': tallBaseDigest,
              'dimensionsMm': [600, 600, 1800], // height > 1100 max for Base
              'placement': {'kind': 'floor'},
            },
          ],
        },
      );

      expect(
        kitchenFrag.modelDigestsExcluding(
          isRoomFragmentItemConvertibleToParametric,
        ),
        equals([
          ambiguousPrivateDigest,
          deepWallDigest,
          shortPantryDigest,
          narrowSinkDigest,
          tinyIslandDigest,
          tallBaseDigest,
        ]),
      );

      // Inspector enforces per-variant bounds on Upper kitchen wall cabinet (max depth 600 mm).
      Map<String, Object?>? lastSpec;
      final upperCab = AssetFootprint.fromJson({
        'id': '01950000-0000-7000-8000-000000000041',
        'levelId': '01950000-0000-7000-8000-000000000002',
        'digest': null,
        'sourceKind': 'parametric',
        'renderKey': 'parametric:v1:kitchen-cabinet:800:350:700',
        'parametric': kitchenCabinetSpec(
          preset: 'kitchen-wall-cabinet',
          widthMm: 800,
          depthMm: 350,
          heightMm: 700,
          variant: 'upper',
          toeKickHeightMm: 0,
          toeKickInsetMm: 0,
        ),
        'parametricSummary': const {
          'resolvedDoorCount': 2,
          'resolvedDrawerCount': 0,
        },
        'planSymbol': {'lines': []},
        'materialColors': const <String, String>{},
        'name': 'Kitchen Wall Cabinet',
        'positionMm': [1200.0, 400.0],
        'dimensionsMm': [800.0, 350.0],
        'scaleUniform': 1.0,
        'heightMm': 700.0,
        'rotationDeg': 0.0,
        'pose3d': [0.0, 0.0, 0.0],
        'cornersMm': [
          [800.0, 225.0],
          [1600.0, 225.0],
          [1600.0, 575.0],
          [800.0, 575.0],
        ],
      });

      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: SingleChildScrollView(
              child: SizedBox(
                width: 320,
                child: ParametricInspectorPanel(
                  asset: upperCab,
                  units: UnitSystem.metric,
                  disabled: false,
                  onUpdateSpec: (spec) => lastSpec = spec,
                  onApplyFinish: (_) {},
                  onEditCustomColors: () {},
                  onReplaceModel: () {},
                ),
              ),
            ),
          ),
        ),
      );

      expect(find.textContaining('Upper · 2 doors'), findsOneWidget);
      await tester.enterText(
        find.byKey(const ValueKey('parametric-depth')),
        '700',
      );
      await tester.testTextInput.receiveAction(TextInputAction.done);
      await tester.pump();
      expect(lastSpec, isNull);
      expect(find.textContaining('D 250–600'), findsOneWidget);

      await tester.tap(
        find.byKey(const ValueKey('parametric-preset-sink-cabinet')),
      );
      await tester.pump();
      expect(lastSpec, isNotNull);
      expect(lastSpec!['preset'], 'sink-cabinet');
      expect(lastSpec!['variant'], 'sinkBase');
    },
  );
}
