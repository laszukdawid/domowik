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

  test('Furnish presentation exposes 6 Storage cards, hides only first-party v1 aliases, and supports synonym search', () {
    final paramModels = parametricCatalogModels();
    expect(paramModels.length, 6);
    expect(paramModels.map((m) => m.parametricArchetype).toList(), const [
      'wardrobe',
      'sideboard',
      'dresser',
      'nightstand',
      'bookcase',
      'cube-shelf',
    ]);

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
}
