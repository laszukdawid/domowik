import 'asset_library.dart';
import 'studio_rail.dart' show FurnishBucket;
import 'user_config.dart' show SavedParametricPreset;

/// First-party static catalog identifier and version whose superseded size-variant
/// entries are replaced in the default Furnish presentation by parametric cards.
const String firstPartyCatalogId = 'domowik-common-furniture-v1';
const int firstPartyCatalogVersion = 1;

/// Exact 20 first-party catalog/v1 Storage static model IDs superseded by Phase 1B
/// parametric Storage archetypes. All 128 catalog/v1 entries remain intact in the
/// catalog manifest and Plan Asset Library; only the default Furnish list hides
/// these duplicates unless the user enables "Show classic models".
const Set<String> hiddenFirstPartyCatalogAliasIds = {
  'single-wardrobe',
  'double-wardrobe',
  'triple-wardrobe',
  'low-wardrobe',
  'compact-sideboard',
  'wide-sideboard',
  'shoe-cabinet',
  'compact-tv-stand',
  'wide-tv-stand',
  'three-drawer-dresser',
  'wide-dresser',
  'tall-drawer-chest',
  'small-nightstand',
  'wide-nightstand',
  'two-shelf-bookcase',
  'three-shelf-bookcase',
  'tall-bookcase',
  'low-bookcase',
  'four-cube-shelf',
  'six-cube-shelf',
};

/// Named preset definition for a parametric furniture archetype.
class ParametricPresetOption {
  const ParametricPresetOption({
    required this.id,
    required this.label,
    required this.spec,
  });

  final String id;
  final String label;
  final Map<String, Object?> spec;
}

/// Dimension bounds and metadata for a parametric archetype in the UI.
class ParametricArchetypeUiMeta {
  const ParametricArchetypeUiMeta({
    required this.id,
    required this.name,
    required this.category,
    required this.minWidthMm,
    required this.maxWidthMm,
    required this.minDepthMm,
    required this.maxDepthMm,
    required this.minHeightMm,
    required this.maxHeightMm,
    required this.defaultSpec,
    required this.presets,
  });

  final String id;
  final String name;
  final String category;
  final double minWidthMm;
  final double maxWidthMm;
  final double minDepthMm;
  final double maxDepthMm;
  final double minHeightMm;
  final double maxHeightMm;
  final Map<String, Object?> defaultSpec;
  final List<ParametricPresetOption> presets;

  Map<String, Object?> specMatchedToDimensions(
    double widthMm,
    double depthMm,
    double heightMm,
  ) {
    final spec = Map<String, Object?>.from(defaultSpec);
    spec.remove('preset');
    spec['widthMm'] = widthMm.clamp(minWidthMm, maxWidthMm).roundToDouble();
    spec['depthMm'] = depthMm.clamp(minDepthMm, maxDepthMm).roundToDouble();
    spec['heightMm'] = heightMm.clamp(minHeightMm, maxHeightMm).roundToDouble();
    return spec;
  }
}

Map<String, Object?> wardrobeSpec({
  String? preset,
  double widthMm = 1200,
  double depthMm = 600,
  double heightMm = 2100,
  Object doors = 'auto',
  String doorMechanism = 'hinged',
  String frontStyle = 'shaker',
  String handleStyle = 'bar',
  String baseStyle = 'plinth',
  int bottomDrawers = 0,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'wardrobe',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'doors': doors,
  'doorMechanism': doorMechanism,
  'frontStyle': frontStyle,
  'handleStyle': handleStyle,
  'baseStyle': baseStyle,
  'bottomDrawers': bottomDrawers,
  'detail': detail,
};

Map<String, Object?> sideboardSpec({
  String? preset,
  double widthMm = 1800,
  double depthMm = 450,
  double heightMm = 850,
  Object bays = 'auto',
  String layout = 'drawersAndDoors',
  String frontStyle = 'shaker',
  String handleStyle = 'bar',
  String baseStyle = 'legs',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'sideboard',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'bays': bays,
  'layout': layout,
  'frontStyle': frontStyle,
  'handleStyle': handleStyle,
  'baseStyle': baseStyle,
  'detail': detail,
};

Map<String, Object?> dresserSpec({
  String? preset,
  double widthMm = 900,
  double depthMm = 450,
  double heightMm = 800,
  Object rows = 'auto',
  Object columns = 'auto',
  String frontStyle = 'shaker',
  String handleStyle = 'knob',
  String baseStyle = 'legs',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'dresser',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'rows': rows,
  'columns': columns,
  'frontStyle': frontStyle,
  'handleStyle': handleStyle,
  'baseStyle': baseStyle,
  'detail': detail,
};

Map<String, Object?> nightstandSpec({
  String? preset,
  double widthMm = 400,
  double depthMm = 350,
  double heightMm = 500,
  Object drawers = 'auto',
  bool openShelf = true,
  String frontStyle = 'flat',
  String handleStyle = 'knob',
  String baseStyle = 'legs',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'nightstand',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'drawers': drawers,
  'openShelf': openShelf,
  'frontStyle': frontStyle,
  'handleStyle': handleStyle,
  'baseStyle': baseStyle,
  'detail': detail,
};

Map<String, Object?> bookcaseSpec({
  String? preset,
  double widthMm = 800,
  double depthMm = 320,
  double heightMm = 2000,
  Object shelves = 'auto',
  Object bays = 'auto',
  bool backPanel = true,
  String baseStyle = 'plinth',
  bool decor = true,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'bookcase',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'shelves': shelves,
  'bays': bays,
  'backPanel': backPanel,
  'baseStyle': baseStyle,
  'decor': decor,
  'detail': detail,
};

Map<String, Object?> cubeShelfSpec({
  String? preset,
  double widthMm = 1100,
  double depthMm = 360,
  double heightMm = 760,
  Object columns = 'auto',
  Object rows = 'auto',
  bool backPanel = false,
  String baseStyle = 'floor',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'cube-shelf',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'columns': columns,
  'rows': rows,
  'backPanel': backPanel,
  'baseStyle': baseStyle,
  'detail': detail,
};

final List<ParametricPresetOption> wardrobePresets = [
  ParametricPresetOption(
    id: 'single-wardrobe',
    label: 'Single',
    spec: wardrobeSpec(
      preset: 'single-wardrobe',
      widthMm: 600,
      depthMm: 600,
      heightMm: 2000,
    ),
  ),
  ParametricPresetOption(
    id: 'double-wardrobe',
    label: 'Double',
    spec: wardrobeSpec(
      preset: 'double-wardrobe',
      widthMm: 1200,
      depthMm: 600,
      heightMm: 2100,
    ),
  ),
  ParametricPresetOption(
    id: 'triple-wardrobe',
    label: 'Triple',
    spec: wardrobeSpec(
      preset: 'triple-wardrobe',
      widthMm: 1800,
      depthMm: 600,
      heightMm: 2100,
    ),
  ),
  ParametricPresetOption(
    id: 'low-wardrobe',
    label: 'Low',
    spec: wardrobeSpec(
      preset: 'low-wardrobe',
      widthMm: 1000,
      depthMm: 550,
      heightMm: 1500,
    ),
  ),
  ParametricPresetOption(
    id: 'sliding-wardrobe',
    label: 'Sliding',
    spec: wardrobeSpec(
      preset: 'sliding-wardrobe',
      widthMm: 1800,
      depthMm: 620,
      heightMm: 2150,
      doorMechanism: 'sliding',
      frontStyle: 'shaker',
      handleStyle: 'recessed',
    ),
  ),
];

final List<ParametricPresetOption> sideboardPresets = [
  ParametricPresetOption(
    id: 'compact-sideboard',
    label: 'Compact',
    spec: sideboardSpec(
      preset: 'compact-sideboard',
      widthMm: 1200,
      depthMm: 420,
      heightMm: 800,
      layout: 'doors',
    ),
  ),
  ParametricPresetOption(
    id: 'wide-sideboard',
    label: 'Wide',
    spec: sideboardSpec(
      preset: 'wide-sideboard',
      widthMm: 1800,
      depthMm: 450,
      heightMm: 850,
      layout: 'drawersAndDoors',
    ),
  ),
  ParametricPresetOption(
    id: 'compact-tv-stand',
    label: 'TV stand',
    spec: sideboardSpec(
      preset: 'compact-tv-stand',
      widthMm: 1200,
      depthMm: 400,
      heightMm: 450,
      layout: 'centerOpen',
      frontStyle: 'flat',
    ),
  ),
  ParametricPresetOption(
    id: 'wide-tv-stand',
    label: 'Wide TV',
    spec: sideboardSpec(
      preset: 'wide-tv-stand',
      widthMm: 1800,
      depthMm: 450,
      heightMm: 500,
      layout: 'centerOpen',
      frontStyle: 'flat',
    ),
  ),
  ParametricPresetOption(
    id: 'shoe-cabinet',
    label: 'Shoe cabinet',
    spec: sideboardSpec(
      preset: 'shoe-cabinet',
      widthMm: 800,
      depthMm: 250,
      heightMm: 1000,
      layout: 'drawersAndDoors',
      baseStyle: 'plinth',
    ),
  ),
];

final List<ParametricPresetOption> dresserPresets = [
  ParametricPresetOption(
    id: 'three-drawer-dresser',
    label: '3-drawer',
    spec: dresserSpec(
      preset: 'three-drawer-dresser',
      widthMm: 900,
      depthMm: 450,
      heightMm: 800,
    ),
  ),
  ParametricPresetOption(
    id: 'wide-dresser',
    label: 'Wide',
    spec: dresserSpec(
      preset: 'wide-dresser',
      widthMm: 1400,
      depthMm: 450,
      heightMm: 850,
    ),
  ),
  ParametricPresetOption(
    id: 'tall-drawer-chest',
    label: 'Tall chest',
    spec: dresserSpec(
      preset: 'tall-drawer-chest',
      widthMm: 650,
      depthMm: 450,
      heightMm: 1200,
    ),
  ),
];

final List<ParametricPresetOption> nightstandPresets = [
  ParametricPresetOption(
    id: 'small-nightstand',
    label: 'Small',
    spec: nightstandSpec(
      preset: 'small-nightstand',
      widthMm: 400,
      depthMm: 350,
      heightMm: 500,
      openShelf: true,
    ),
  ),
  ParametricPresetOption(
    id: 'wide-nightstand',
    label: 'Wide',
    spec: nightstandSpec(
      preset: 'wide-nightstand',
      widthMm: 550,
      depthMm: 400,
      heightMm: 550,
      openShelf: false,
    ),
  ),
];

final List<ParametricPresetOption> bookcasePresets = [
  ParametricPresetOption(
    id: 'two-shelf-bookcase',
    label: '2-shelf',
    spec: bookcaseSpec(
      preset: 'two-shelf-bookcase',
      widthMm: 700,
      depthMm: 300,
      heightMm: 800,
    ),
  ),
  ParametricPresetOption(
    id: 'three-shelf-bookcase',
    label: '3-shelf',
    spec: bookcaseSpec(
      preset: 'three-shelf-bookcase',
      widthMm: 800,
      depthMm: 300,
      heightMm: 1200,
    ),
  ),
  ParametricPresetOption(
    id: 'tall-bookcase',
    label: 'Tall',
    spec: bookcaseSpec(
      preset: 'tall-bookcase',
      widthMm: 800,
      depthMm: 320,
      heightMm: 2000,
    ),
  ),
  ParametricPresetOption(
    id: 'low-bookcase',
    label: 'Low wide',
    spec: bookcaseSpec(
      preset: 'low-bookcase',
      widthMm: 1400,
      depthMm: 300,
      heightMm: 750,
    ),
  ),
];

final List<ParametricPresetOption> cubeShelfPresets = [
  ParametricPresetOption(
    id: 'four-cube-shelf',
    label: '2 x 2',
    spec: cubeShelfSpec(
      preset: 'four-cube-shelf',
      widthMm: 760,
      depthMm: 360,
      heightMm: 760,
    ),
  ),
  ParametricPresetOption(
    id: 'six-cube-shelf',
    label: '2 x 3',
    spec: cubeShelfSpec(
      preset: 'six-cube-shelf',
      widthMm: 1100,
      depthMm: 360,
      heightMm: 760,
    ),
  ),
  ParametricPresetOption(
    id: 'eight-cube-shelf',
    label: '2 x 4',
    spec: cubeShelfSpec(
      preset: 'eight-cube-shelf',
      widthMm: 1470,
      depthMm: 390,
      heightMm: 770,
    ),
  ),
  ParametricPresetOption(
    id: 'tall-cube-shelf',
    label: '4 x 2 tall',
    spec: cubeShelfSpec(
      preset: 'tall-cube-shelf',
      widthMm: 770,
      depthMm: 390,
      heightMm: 1470,
    ),
  ),
];

final Map<String, ParametricArchetypeUiMeta> parametricArchetypeMeta = {
  'wardrobe': ParametricArchetypeUiMeta(
    id: 'wardrobe',
    name: 'Wardrobe',
    category: 'Storage',
    minWidthMm: 350,
    maxWidthMm: 4200,
    minDepthMm: 300,
    maxDepthMm: 900,
    minHeightMm: 900,
    maxHeightMm: 3000,
    defaultSpec: wardrobeSpec(preset: 'double-wardrobe'),
    presets: wardrobePresets,
  ),
  'sideboard': ParametricArchetypeUiMeta(
    id: 'sideboard',
    name: 'Sideboard & TV unit',
    category: 'Storage',
    minWidthMm: 500,
    maxWidthMm: 3200,
    minDepthMm: 220,
    maxDepthMm: 650,
    minHeightMm: 350,
    maxHeightMm: 1200,
    defaultSpec: sideboardSpec(preset: 'wide-sideboard'),
    presets: sideboardPresets,
  ),
  'dresser': ParametricArchetypeUiMeta(
    id: 'dresser',
    name: 'Dresser',
    category: 'Storage',
    minWidthMm: 450,
    maxWidthMm: 2200,
    minDepthMm: 320,
    maxDepthMm: 650,
    minHeightMm: 500,
    maxHeightMm: 1500,
    defaultSpec: dresserSpec(preset: 'three-drawer-dresser'),
    presets: dresserPresets,
  ),
  'nightstand': ParametricArchetypeUiMeta(
    id: 'nightstand',
    name: 'Nightstand',
    category: 'Storage',
    minWidthMm: 300,
    maxWidthMm: 800,
    minDepthMm: 260,
    maxDepthMm: 550,
    minHeightMm: 360,
    maxHeightMm: 750,
    defaultSpec: nightstandSpec(preset: 'small-nightstand'),
    presets: nightstandPresets,
  ),
  'bookcase': ParametricArchetypeUiMeta(
    id: 'bookcase',
    name: 'Bookcase',
    category: 'Storage',
    minWidthMm: 400,
    maxWidthMm: 2600,
    minDepthMm: 200,
    maxDepthMm: 520,
    minHeightMm: 550,
    maxHeightMm: 2600,
    defaultSpec: bookcaseSpec(preset: 'tall-bookcase'),
    presets: bookcasePresets,
  ),
  'cube-shelf': ParametricArchetypeUiMeta(
    id: 'cube-shelf',
    name: 'Cube shelf',
    category: 'Storage',
    minWidthMm: 350,
    maxWidthMm: 2400,
    minDepthMm: 240,
    maxDepthMm: 480,
    minHeightMm: 350,
    maxHeightMm: 2200,
    defaultSpec: cubeShelfSpec(preset: 'six-cube-shelf'),
    presets: cubeShelfPresets,
  ),
};

/// Curated parametric furniture cards shown in the Furnish catalog.
List<LibraryModel> parametricCatalogModels() => [
  LibraryModel(
    name: 'Wardrobe',
    sourceDescription: 'Parametric · Adjustable size, doors, drawers & style',
    parametricArchetype: 'wardrobe',
    parametricPreset: 'double-wardrobe',
    parametricSpec: wardrobeSpec(preset: 'double-wardrobe'),
    parametricDimensionsMm: const [1200, 600, 2100],
    parametricCategory: 'Storage',
    searchTerms: const [
      'wardrobe',
      'closet',
      'armoire',
      'cupboard',
      'single wardrobe',
      'double wardrobe',
      'triple wardrobe',
      'low wardrobe',
      'sliding wardrobe',
      'storage',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Sideboard & TV unit',
    sourceDescription: 'Parametric · Sideboard, media console or shoe cabinet',
    parametricArchetype: 'sideboard',
    parametricPreset: 'wide-sideboard',
    parametricSpec: sideboardSpec(preset: 'wide-sideboard'),
    parametricDimensionsMm: const [1800, 450, 850],
    parametricCategory: 'Storage',
    searchTerms: const [
      'sideboard',
      'credenza',
      'buffet',
      'tv stand',
      'tv unit',
      'media console',
      'entertainment center',
      'shoe cabinet',
      'console',
      'storage',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Dresser',
    sourceDescription: 'Parametric · Adjustable drawer rows, columns & handles',
    parametricArchetype: 'dresser',
    parametricPreset: 'three-drawer-dresser',
    parametricSpec: dresserSpec(preset: 'three-drawer-dresser'),
    parametricDimensionsMm: const [900, 450, 800],
    parametricCategory: 'Storage',
    searchTerms: const [
      'dresser',
      'chest of drawers',
      'chest',
      'commode',
      'tallboy',
      'three drawer dresser',
      'wide dresser',
      'tall drawer chest',
      'storage',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Nightstand',
    sourceDescription: 'Parametric · Bedside cabinet with drawers & open shelf',
    parametricArchetype: 'nightstand',
    parametricPreset: 'small-nightstand',
    parametricSpec: nightstandSpec(preset: 'small-nightstand'),
    parametricDimensionsMm: const [400, 350, 500],
    parametricCategory: 'Storage',
    searchTerms: const [
      'nightstand',
      'bedside table',
      'bedside cabinet',
      'bedside',
      'end table',
      'small nightstand',
      'wide nightstand',
      'storage',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Bookcase',
    sourceDescription: 'Parametric · Adjustable shelves, bays & back panel',
    parametricArchetype: 'bookcase',
    parametricPreset: 'tall-bookcase',
    parametricSpec: bookcaseSpec(preset: 'tall-bookcase'),
    parametricDimensionsMm: const [800, 320, 2000],
    parametricCategory: 'Storage',
    searchTerms: const [
      'bookcase',
      'bookshelf',
      'shelving',
      'shelves',
      'library',
      'two shelf bookcase',
      'three shelf bookcase',
      'tall bookcase',
      'low bookcase',
      'storage',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Cube shelf',
    sourceDescription: 'Parametric · Modular cube organizer grid (2x2 to 4x4+)',
    parametricArchetype: 'cube-shelf',
    parametricPreset: 'six-cube-shelf',
    parametricSpec: cubeShelfSpec(preset: 'six-cube-shelf'),
    parametricDimensionsMm: const [1100, 360, 760],
    parametricCategory: 'Storage',
    searchTerms: const [
      'cube shelf',
      'cube unit',
      'kallax',
      'cubby',
      'modular shelf',
      'organizer',
      'four cube shelf',
      'six cube shelf',
      '2x2',
      '2x3',
      '2x4',
      '4x4',
      'storage',
      'parametric',
    ],
  ),
];

/// Converts device-local user-saved parametric presets into searchable Furnish
/// library cards so reusable homeowner setups are one click away.
List<LibraryModel> savedPresetLibraryModels(
  List<SavedParametricPreset> presets,
) {
  final out = <LibraryModel>[];
  for (final saved in presets) {
    final meta = parametricArchetypeMeta[saved.archetype];
    if (meta == null) continue;
    final rawW = saved.spec['widthMm'];
    final rawD = saved.spec['depthMm'];
    final rawH = saved.spec['heightMm'];
    if (rawW is! num || rawD is! num || rawH is! num) continue;
    final w = rawW.toDouble();
    final d = rawD.toDouble();
    final h = rawH.toDouble();
    if (!w.isFinite ||
        !d.isFinite ||
        !h.isFinite ||
        w <= 0 ||
        d <= 0 ||
        h <= 0) {
      continue;
    }
    out.add(
      LibraryModel(
        name: saved.name,
        sourceDescription: 'Saved preset · ${meta.name}',
        parametricArchetype: saved.archetype,
        parametricPreset: 'saved:${saved.id}',
        parametricSpec: Map<String, Object?>.from(saved.spec),
        parametricDimensionsMm: [w, d, h],
        parametricCategory: meta.category,
        searchTerms: [
          saved.name,
          meta.name,
          saved.archetype,
          'saved',
          'preset',
          'parametric',
        ],
      ),
    );
  }
  return out;
}

/// Returns true only when [model] is a first-party catalog/v1 static entry that
/// has been superseded by a parametric card in the default Furnish view.
/// Custom/third-party catalogs and user-imported models are never hidden.
bool isHiddenLegacyCatalogAlias(LibraryModel model) {
  final entry = model.catalog;
  if (entry == null) return false;
  return entry.catalogId == firstPartyCatalogId &&
      entry.catalogVersion == firstPartyCatalogVersion &&
      hiddenFirstPartyCatalogAliasIds.contains(entry.id);
}

/// Result of preparing the unified Furnish presentation list shared by both
/// desktop [StudioCatalogDrawer] and mobile [MobileFurnishSheet].
class FurnishPresentation {
  const FurnishPresentation({
    required this.allModels,
    required this.filteredModels,
    required this.recentModels,
    required this.hiddenClassicCount,
    required this.classicInViewCount,
  });

  final List<LibraryModel> allModels;
  final List<LibraryModel> filteredModels;
  final List<LibraryModel> recentModels;
  final int hiddenClassicCount;
  final int classicInViewCount;
}

/// Builds the unified Furnish presentation shared by desktop and mobile views.
FurnishPresentation buildFurnishPresentation({
  required List<LibraryModel> embedded,
  required List<LibraryModel> catalogModels,
  required FurnishBucket bucket,
  required String rawQuery,
  required List<String> recentKeys,
  required bool showClassicModels,
}) {
  bool isCatalogProvenance(LibraryModel m) =>
      m.sourceDescription?.startsWith('Domowik catalog') ?? false;

  final catalogByDigest = {
    for (final m in catalogModels)
      if (m.digest != null) m.digest!: m,
  };
  final embeddedCatalogDigests = <String>{};
  final userImportedDigests = <String>{};
  for (final m in embedded) {
    final dig = m.digest;
    if (dig == null) continue;
    if (isCatalogProvenance(m) && catalogByDigest.containsKey(dig)) {
      embeddedCatalogDigests.add(dig);
    } else {
      userImportedDigests.add(dig);
    }
  }

  final merged = <LibraryModel>[
    // Always preserve user-imported embedded models untouched even if their
    // bytes happen to match a first-party catalog asset.
    for (final m in embedded)
      if (m.digest == null || !embeddedCatalogDigests.contains(m.digest)) m,
    for (final m in catalogModels)
      if (m.digest == null || !userImportedDigests.contains(m.digest))
        (m.digest != null && embeddedCatalogDigests.contains(m.digest))
            ? LibraryModel(
                name: m.name,
                digest: m.digest,
                sourceDescription: m.sourceDescription,
                catalog: m.catalog,
              )
            : m,
  ];

  final query = rawQuery.trim().toLowerCase();
  bool matchesQueryAndBucket(LibraryModel m) =>
      (query.isNotEmpty || bucket.matches(m)) &&
      (query.isEmpty ||
          m.name.toLowerCase().contains(query) ||
          (m.parametricCategory?.toLowerCase().contains(query) ?? false) ||
          (m.catalog?.category.toLowerCase().contains(query) ?? false) ||
          m.searchTerms.any((t) => t.toLowerCase().contains(query)));

  var hiddenCount = 0;
  var classicInViewCount = 0;
  final visibleAll = <LibraryModel>[];
  final filtered = <LibraryModel>[];
  for (final m in merged) {
    final isClassicAlias = isHiddenLegacyCatalogAlias(m);
    final matches = matchesQueryAndBucket(m);
    if (isClassicAlias && matches) {
      classicInViewCount++;
    }
    if (!showClassicModels && isClassicAlias) {
      if (matches) hiddenCount++;
      continue;
    }
    visibleAll.add(m);
    if (matches) {
      filtered.add(m);
    }
  }

  final byKey = {for (final m in visibleAll) m.selectionKey: m};
  final recents = [
    for (final key in recentKeys)
      if (byKey[key] != null) byKey[key]!,
  ];

  return FurnishPresentation(
    allModels: visibleAll,
    filteredModels: filtered,
    recentModels: recents,
    hiddenClassicCount: hiddenCount,
    classicInViewCount: classicInViewCount,
  );
}

/// Shared concise dimensions subtitle for Furnish cards.
String formatFurnishDimsLabel(LibraryModel model) {
  final pDims = model.parametricDimensionsMm;
  if (pDims != null && pDims.length >= 2) {
    return 'Parametric · ${(pDims[0] / 1000).toStringAsFixed(2)} × ${(pDims[1] / 1000).toStringAsFixed(2)} m';
  }
  final dims = model.catalog?.dimensionsMm;
  if (dims == null || dims.length < 2) return 'Custom model';
  return '${(dims[0] / 1000).toStringAsFixed(2)} × ${(dims[1] / 1000).toStringAsFixed(2)} m';
}
