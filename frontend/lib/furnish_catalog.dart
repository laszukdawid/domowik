import 'asset_library.dart';
import 'studio_rail.dart' show FurnishBucket;
import 'user_config.dart' show SavedParametricPreset;

/// First-party static catalog identifier and version whose superseded size-variant
/// entries are replaced in the default Furnish presentation by parametric cards.
const String firstPartyCatalogId = 'domowik-common-furniture-v1';
const int firstPartyCatalogVersion = 1;

/// Exact mapping of the 99 first-party `catalog/v1` static model IDs to their
/// superseding parametric archetype IDs.
const Map<String, String> legacyCatalogIdToArchetype = {
  // Storage (20)
  'single-wardrobe': 'wardrobe',
  'double-wardrobe': 'wardrobe',
  'triple-wardrobe': 'wardrobe',
  'low-wardrobe': 'wardrobe',
  'compact-sideboard': 'sideboard',
  'wide-sideboard': 'sideboard',
  'shoe-cabinet': 'sideboard',
  'compact-tv-stand': 'sideboard',
  'wide-tv-stand': 'sideboard',
  'three-drawer-dresser': 'dresser',
  'wide-dresser': 'dresser',
  'tall-drawer-chest': 'dresser',
  'small-nightstand': 'nightstand',
  'wide-nightstand': 'nightstand',
  'two-shelf-bookcase': 'bookcase',
  'three-shelf-bookcase': 'bookcase',
  'tall-bookcase': 'bookcase',
  'low-bookcase': 'bookcase',
  'four-cube-shelf': 'cube-shelf',
  'six-cube-shelf': 'cube-shelf',
  // Tables (16)
  'small-dining-table': 'table',
  'four-person-table': 'table',
  'six-person-table': 'table',
  'eight-person-table': 'table',
  'counter-table': 'table',
  'coffee-table': 'table',
  'square-coffee-table': 'table',
  'low-coffee-table': 'table',
  'side-table': 'table',
  'tall-side-table': 'table',
  'console-table': 'table',
  'narrow-console': 'table',
  'child-table': 'table',
  'utility-table': 'table',
  'large-work-table': 'table',
  'meeting-table': 'table',
  // Office Desks (6)
  'compact-desk': 'desk',
  'standard-desk': 'desk',
  'wide-desk': 'desk',
  'left-corner-desk': 'desk',
  'right-corner-desk': 'desk',
  'standing-desk': 'desk',
  // Beds (9; crib stays static)
  'child-bed': 'bed',
  'single-bed': 'bed',
  'long-single-bed': 'bed',
  'double-bed': 'bed',
  'queen-bed': 'bed',
  'king-bed': 'bed',
  'super-king-bed': 'bed',
  'daybed': 'bed',
  'bunk-bed': 'bed',
  // Sofas & Sectionals (10)
  'compact-loveseat': 'sofa',
  'two-seat-sofa': 'sofa',
  'wide-two-seat-sofa': 'sofa',
  'three-seat-sofa': 'sofa',
  'four-seat-sofa': 'sofa',
  'high-back-sofa': 'sofa',
  'low-sofa': 'sofa',
  'left-sectional': 'sofa',
  'right-sectional': 'sofa',
  'chaise-lounge': 'sofa',
  // Seating (21)
  'dining-chair': 'chair',
  'slat-back-chair': 'chair',
  'upholstered-chair': 'chair',
  'dining-armchair': 'chair',
  'lounge-chair': 'chair',
  'low-lounge-chair': 'chair',
  'bar-chair': 'chair',
  'desk-chair': 'chair',
  'task-armchair': 'chair',
  'visitor-chair': 'chair',
  'child-chair': 'chair',
  'two-seat-bench': 'bench',
  'three-seat-bench': 'bench',
  'entry-bench': 'bench',
  'garden-bench': 'bench',
  'kitchen-stool': 'stool',
  'counter-stool': 'stool',
  'footstool': 'stool',
  'square-ottoman': 'ottoman',
  'wide-ottoman': 'ottoman',
  'floor-pouf': 'ottoman',
  // Textiles & decor (6)
  'rectangular-area-rug': 'rug',
  'large-area-rug': 'rug',
  'round-area-rug': 'rug',
  'window-curtains': 'curtain',
  'wall-mirror': 'wall-decor',
  'framed-wall-art': 'wall-decor',
  // Electrical wall switches & receptacles (6)
  'decora-light-switch': 'light-switch',
  'us-light-switch': 'light-switch',
  'eu-light-switch': 'light-switch',
  'us-duplex-receptacle': 'receptacle',
  'gfci-receptacle': 'receptacle',
  'eu-wall-receptacle': 'receptacle',
  // Kitchen cabinetry (5)
  'kitchen-base-cabinet': 'kitchen-cabinet',
  'kitchen-wall-cabinet': 'kitchen-cabinet',
  'pantry-cabinet': 'kitchen-cabinet',
  'sink-cabinet': 'kitchen-cabinet',
  'kitchen-island': 'kitchen-cabinet',
};

/// Returns true iff a v2/v3 `RoomFragment` item JSON entry will be placed as
/// parametric furniture by Rust (either via explicit v3 `parametric` spec or
/// via `resolve_parametric_fragment_item` when `preferParametric: true`), so
/// Flutter can skip downloading GLBs that Rust would discard before committing.
bool isRoomFragmentItemConvertibleToParametric(Map<Object?, Object?> item) {
  if (item['parametric'] is Map) return true;
  final catalogId = item['catalogId'];
  if (catalogId is! String) return false;
  final archetype = legacyCatalogIdToArchetype[catalogId];
  if (archetype == null) return false;
  final meta = parametricArchetypeMeta[archetype];
  if (meta == null) return false;

  final dims = item['dimensionsMm'];
  if (dims is! List || dims.length != 3) return false;
  final wRaw = dims[0];
  final dRaw = dims[1];
  final hRaw = dims[2];
  if (wRaw is! num || dRaw is! num || hRaw is! num) return false;
  final w = wRaw.toDouble();
  final d = dRaw.toDouble();
  var h = hRaw.toDouble();
  if (!w.isFinite || !d.isFinite || !h.isFinite || w <= 0 || d <= 0 || h <= 0) {
    return false;
  }

  final placement = item['placement'];
  if (placement is Map) {
    final kind = placement['kind'];
    if (kind == 'ceiling') return false;
    if (kind == 'floorSurface') {
      if (archetype != 'rug') return false;
      final tRaw = placement['thicknessMm'];
      if (tRaw == null) {
        // Matches Rust `default_floor_surface_thickness_mm()` (8 mm).
        h = 8.0;
      } else if (tRaw is num) {
        h = tRaw.toDouble();
      } else {
        return false;
      }
      if (!h.isFinite || h <= 0) return false;
    } else if (kind == 'wall' && archetype == 'rug') {
      return false;
    }
  }

  var minW = meta.minWidthMm;
  var maxW = meta.maxWidthMm;
  var minD = meta.minDepthMm;
  var maxD = meta.maxDepthMm;
  var minH = meta.minHeightMm;
  var maxH = meta.maxHeightMm;
  if (catalogId == 'left-corner-desk' || catalogId == 'right-corner-desk') {
    minW = 1100;
    minD = 900;
  } else if (catalogId == 'left-sectional' || catalogId == 'right-sectional') {
    minW = 1600;
    minD = 1200;
  } else if (catalogId == 'bunk-bed') {
    minH = 1400;
  } else if (catalogId == 'kitchen-base-cabinet') {
    minW = 250;
    maxW = 2400;
    minD = 400;
    maxD = 900;
    minH = 600;
    maxH = 1100;
  } else if (catalogId == 'kitchen-wall-cabinet') {
    minW = 250;
    maxW = 2400;
    minD = 250;
    maxD = 600;
    minH = 350;
    maxH = 1300;
  } else if (catalogId == 'pantry-cabinet') {
    minW = 300;
    maxW = 1800;
    minD = 400;
    maxD = 900;
    minH = 1400;
    maxH = 2600;
  } else if (catalogId == 'sink-cabinet') {
    minW = 450;
    maxW = 2000;
    minD = 450;
    maxD = 900;
    minH = 650;
    maxH = 1100;
  } else if (catalogId == 'kitchen-island') {
    minW = 800;
    maxW = 3600;
    minD = 600;
    maxD = 1400;
    minH = 700;
    maxH = 1150;
  }

  return w >= minW &&
      w <= maxW &&
      d >= minD &&
      d <= maxD &&
      h >= minH &&
      h <= maxH;
}

/// Exact 99 first-party catalog/v1 static model IDs superseded by parametric
/// archetypes across Storage (20), Tables (16), Office Desks (6), Beds (9),
/// Sofas & Sectionals (10), Seating (21), Textiles & Decor (6), Electrical
/// switches & receptacles (6), and Kitchen cabinetry (5).
/// All catalog/v1 entries remain intact in the catalog manifest and Plan
/// Asset Library; only the default Furnish list hides these duplicates unless
/// the user enables "Show classic models".
const Set<String> hiddenFirstPartyCatalogAliasIds = {
  // Storage (20)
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
  // Tables (16)
  'small-dining-table',
  'four-person-table',
  'six-person-table',
  'eight-person-table',
  'counter-table',
  'coffee-table',
  'square-coffee-table',
  'low-coffee-table',
  'side-table',
  'tall-side-table',
  'console-table',
  'narrow-console',
  'child-table',
  'utility-table',
  'large-work-table',
  'meeting-table',
  // Office Desks (6)
  'compact-desk',
  'standard-desk',
  'wide-desk',
  'left-corner-desk',
  'right-corner-desk',
  'standing-desk',
  // Beds (9; crib stays static)
  'child-bed',
  'single-bed',
  'long-single-bed',
  'double-bed',
  'queen-bed',
  'king-bed',
  'super-king-bed',
  'daybed',
  'bunk-bed',
  // Sofas & Sectionals (10)
  'compact-loveseat',
  'two-seat-sofa',
  'wide-two-seat-sofa',
  'three-seat-sofa',
  'four-seat-sofa',
  'high-back-sofa',
  'low-sofa',
  'left-sectional',
  'right-sectional',
  'chaise-lounge',
  // Seating (21)
  'dining-chair',
  'slat-back-chair',
  'upholstered-chair',
  'dining-armchair',
  'lounge-chair',
  'low-lounge-chair',
  'bar-chair',
  'desk-chair',
  'task-armchair',
  'visitor-chair',
  'child-chair',
  'two-seat-bench',
  'three-seat-bench',
  'entry-bench',
  'garden-bench',
  'kitchen-stool',
  'counter-stool',
  'footstool',
  'square-ottoman',
  'wide-ottoman',
  'floor-pouf',
  // Textiles & decor (6)
  'rectangular-area-rug',
  'large-area-rug',
  'round-area-rug',
  'window-curtains',
  'wall-mirror',
  'framed-wall-art',
  // Electrical wall switches & receptacles (6)
  'decora-light-switch',
  'us-light-switch',
  'eu-light-switch',
  'us-duplex-receptacle',
  'gfci-receptacle',
  'eu-wall-receptacle',
  // Kitchen cabinetry (5)
  'kitchen-base-cabinet',
  'kitchen-wall-cabinet',
  'pantry-cabinet',
  'sink-cabinet',
  'kitchen-island',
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

Map<String, Object?> tableSpec({
  String? preset,
  double widthMm = 1200,
  double depthMm = 800,
  double heightMm = 750,
  String shape = 'rectangular',
  String legStyle = 'tapered',
  bool lowerShelf = false,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'table',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'shape': shape,
  'legStyle': legStyle,
  'lowerShelf': lowerShelf,
  'detail': detail,
};

Map<String, Object?> deskSpec({
  String? preset,
  double widthMm = 1200,
  double depthMm = 600,
  double heightMm = 740,
  String style = 'straight',
  String handing = 'left',
  bool pedestalDrawers = true,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'desk',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'handing': handing,
  'pedestalDrawers': pedestalDrawers,
  'detail': detail,
};

Map<String, Object?> bedSpec({
  String? preset,
  double widthMm = 1650,
  double depthMm = 2150,
  double heightMm = 1000,
  String style = 'standard',
  String headboard = 'upholstered',
  bool storageDrawers = false,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'bed',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'headboard': headboard,
  'storageDrawers': storageDrawers,
  'detail': detail,
};

Map<String, Object?> sofaSpec({
  String? preset,
  double widthMm = 2200,
  double depthMm = 900,
  double heightMm = 850,
  Object seats = 'auto',
  String chaise = 'none',
  String armStyle = 'track',
  String baseStyle = 'legs',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'sofa',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'seats': seats,
  'chaise': chaise,
  'armStyle': armStyle,
  'baseStyle': baseStyle,
  'detail': detail,
};

Map<String, Object?> chairSpec({
  String? preset,
  double widthMm = 450,
  double depthMm = 500,
  double heightMm = 850,
  String style = 'dining',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'chair',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'detail': detail,
};

Map<String, Object?> benchSpec({
  String? preset,
  double widthMm = 1100,
  double depthMm = 400,
  double heightMm = 450,
  String style = 'plain',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'bench',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'detail': detail,
};

Map<String, Object?> stoolSpec({
  String? preset,
  double widthMm = 380,
  double depthMm = 380,
  double heightMm = 450,
  String style = 'wood',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'stool',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'detail': detail,
};

Map<String, Object?> ottomanSpec({
  String? preset,
  double widthMm = 600,
  double depthMm = 600,
  double heightMm = 420,
  String shape = 'rectangular',
  bool tufted = true,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'ottoman',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'shape': shape,
  'tufted': tufted,
  'detail': detail,
};

Map<String, Object?> rugSpec({
  String? preset,
  double widthMm = 2000,
  double depthMm = 1400,
  double heightMm = 12,
  String shape = 'rectangular',
  bool border = true,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'rug',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'shape': shape,
  'border': border,
  'detail': detail,
};

Map<String, Object?> curtainSpec({
  String? preset,
  double widthMm = 1800,
  double depthMm = 120,
  double heightMm = 2200,
  String panels = 'double',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'curtain',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'panels': panels,
  'detail': detail,
};

Map<String, Object?> wallDecorSpec({
  String? preset,
  double widthMm = 800,
  double depthMm = 40,
  double heightMm = 600,
  String style = 'framedArt',
  String shape = 'rectangular',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'wall-decor',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'shape': shape,
  'detail': detail,
};

Map<String, Object?> lightSwitchSpec({
  String? preset,
  double widthMm = 70,
  double depthMm = 20,
  double heightMm = 115,
  String style = 'decora',
  Object gangs = 'auto',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'light-switch',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'gangs': gangs,
  'detail': detail,
};

Map<String, Object?> receptacleSpec({
  String? preset,
  double widthMm = 70,
  double depthMm = 18,
  double heightMm = 115,
  String style = 'duplexNa',
  Object gangs = 'auto',
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'receptacle',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'gangs': gangs,
  'detail': detail,
};

Map<String, Object?> kitchenCabinetSpec({
  String? preset,
  double widthMm = 600,
  double depthMm = 600,
  double heightMm = 900,
  String variant = 'base',
  String frontStyle = 'shaker',
  Object doorCount = 'auto',
  Object drawerCount = 'auto',
  double toeKickHeightMm = 100,
  double toeKickInsetMm = 70,
  String handleStyle = 'bar',
  bool? hasWorktop,
  String? sinkBowls,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'kitchen-cabinet',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'variant': variant,
  'frontStyle': frontStyle,
  'doorCount': doorCount,
  'drawerCount': drawerCount,
  'toeKickHeightMm': toeKickHeightMm,
  'toeKickInsetMm': toeKickInsetMm,
  'handleStyle': handleStyle,
  if (hasWorktop != null) 'hasWorktop': hasWorktop,
  if (sinkBowls != null) 'sinkBowls': sinkBowls,
  'detail': detail,
};

Map<String, Object?> cornerCabinetSpec({
  String? preset,
  double widthMm = 900,
  double depthMm = 900,
  double heightMm = 900,
  String style = 'lCorner',
  String mount = 'base',
  String handing = 'left',
  double? runDepthMm,
  String frontStyle = 'shaker',
  String handleStyle = 'bar',
  double toeKickHeightMm = 100,
  double toeKickInsetMm = 70,
  bool? hasWorktop,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'corner-cabinet',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'style': style,
  'mount': mount,
  'handing': handing,
  if (runDepthMm != null) 'runDepthMm': runDepthMm,
  'frontStyle': frontStyle,
  'handleStyle': handleStyle,
  'toeKickHeightMm': toeKickHeightMm,
  'toeKickInsetMm': toeKickInsetMm,
  if (hasWorktop != null) 'hasWorktop': hasWorktop,
  'detail': detail,
};

Map<String, Object?> countertopSpec({
  String? preset,
  double widthMm = 1800,
  double depthMm = 620,
  double heightMm = 40,
  List<List<double>>? outlineMm,
  String edgeProfile = 'square',
  List<Map<String, Object?>> cutouts = const [],
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'countertop',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  if (outlineMm != null) 'outlineMm': outlineMm,
  'edgeProfile': edgeProfile,
  if (cutouts.isNotEmpty) 'cutouts': cutouts,
  'detail': detail,
};

Map<String, Object?> kitchenSinkSpec({
  String? preset,
  double widthMm = 600,
  double depthMm = 500,
  double heightMm = 420,
  String bowls = 'single',
  String mountStyle = 'topMount',
  String faucetStyle = 'gooseneck',
  bool drainboard = false,
  String detail = 'standard',
}) => {
  'revision': 1,
  if (preset != null) 'preset': preset,
  'archetype': 'kitchen-sink',
  'widthMm': widthMm,
  'depthMm': depthMm,
  'heightMm': heightMm,
  'bowls': bowls,
  'mountStyle': mountStyle,
  'faucetStyle': faucetStyle,
  'drainboard': drainboard,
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

final List<ParametricPresetOption> tablePresets = [
  ParametricPresetOption(
    id: 'four-person-table',
    label: '4-seat dining',
    spec: tableSpec(
      preset: 'four-person-table',
      widthMm: 1200,
      depthMm: 800,
      heightMm: 750,
    ),
  ),
  ParametricPresetOption(
    id: 'six-person-table',
    label: '6-seat dining',
    spec: tableSpec(
      preset: 'six-person-table',
      widthMm: 1800,
      depthMm: 900,
      heightMm: 750,
    ),
  ),
  ParametricPresetOption(
    id: 'eight-person-table',
    label: '8-seat dining',
    spec: tableSpec(
      preset: 'eight-person-table',
      widthMm: 2400,
      depthMm: 1000,
      heightMm: 750,
      legStyle: 'trestle',
    ),
  ),
  ParametricPresetOption(
    id: 'round-dining-table',
    label: 'Round dining',
    spec: tableSpec(
      preset: 'round-dining-table',
      widthMm: 1200,
      depthMm: 1200,
      heightMm: 750,
      shape: 'round',
      legStyle: 'pedestal',
    ),
  ),
  ParametricPresetOption(
    id: 'coffee-table',
    label: 'Coffee',
    spec: tableSpec(
      preset: 'coffee-table',
      widthMm: 1100,
      depthMm: 600,
      heightMm: 420,
      lowerShelf: true,
    ),
  ),
  ParametricPresetOption(
    id: 'side-table',
    label: 'Side table',
    spec: tableSpec(
      preset: 'side-table',
      widthMm: 450,
      depthMm: 450,
      heightMm: 520,
      shape: 'round',
      lowerShelf: true,
    ),
  ),
  ParametricPresetOption(
    id: 'console-table',
    label: 'Console',
    spec: tableSpec(
      preset: 'console-table',
      widthMm: 1200,
      depthMm: 350,
      heightMm: 800,
      lowerShelf: true,
    ),
  ),
  ParametricPresetOption(
    id: 'meeting-table',
    label: 'Meeting',
    spec: tableSpec(
      preset: 'meeting-table',
      widthMm: 2200,
      depthMm: 1000,
      heightMm: 740,
      legStyle: 'trestle',
    ),
  ),
];

final List<ParametricPresetOption> deskPresets = [
  ParametricPresetOption(
    id: 'compact-desk',
    label: 'Compact',
    spec: deskSpec(
      preset: 'compact-desk',
      widthMm: 900,
      depthMm: 500,
      heightMm: 740,
      pedestalDrawers: false,
    ),
  ),
  ParametricPresetOption(
    id: 'standard-desk',
    label: 'Standard',
    spec: deskSpec(
      preset: 'standard-desk',
      widthMm: 1200,
      depthMm: 600,
      heightMm: 740,
    ),
  ),
  ParametricPresetOption(
    id: 'wide-desk',
    label: 'Wide',
    spec: deskSpec(
      preset: 'wide-desk',
      widthMm: 1600,
      depthMm: 750,
      heightMm: 750,
    ),
  ),
  ParametricPresetOption(
    id: 'left-corner-desk',
    label: 'Left L-desk',
    spec: deskSpec(
      preset: 'left-corner-desk',
      widthMm: 1600,
      depthMm: 1200,
      heightMm: 750,
      style: 'lReturn',
      handing: 'left',
    ),
  ),
  ParametricPresetOption(
    id: 'right-corner-desk',
    label: 'Right L-desk',
    spec: deskSpec(
      preset: 'right-corner-desk',
      widthMm: 1600,
      depthMm: 1200,
      heightMm: 750,
      style: 'lReturn',
      handing: 'right',
    ),
  ),
  ParametricPresetOption(
    id: 'standing-desk',
    label: 'Standing',
    spec: deskSpec(
      preset: 'standing-desk',
      widthMm: 1400,
      depthMm: 700,
      heightMm: 1100,
      style: 'standing',
      pedestalDrawers: false,
    ),
  ),
];

final List<ParametricPresetOption> bedPresets = [
  ParametricPresetOption(
    id: 'single-bed',
    label: 'Single',
    spec: bedSpec(
      preset: 'single-bed',
      widthMm: 950,
      depthMm: 2100,
      heightMm: 900,
      headboard: 'panel',
    ),
  ),
  ParametricPresetOption(
    id: 'double-bed',
    label: 'Double',
    spec: bedSpec(
      preset: 'double-bed',
      widthMm: 1450,
      depthMm: 2100,
      heightMm: 950,
      headboard: 'panel',
    ),
  ),
  ParametricPresetOption(
    id: 'queen-bed',
    label: 'Queen',
    spec: bedSpec(
      preset: 'queen-bed',
      widthMm: 1650,
      depthMm: 2150,
      heightMm: 1000,
    ),
  ),
  ParametricPresetOption(
    id: 'king-bed',
    label: 'King',
    spec: bedSpec(
      preset: 'king-bed',
      widthMm: 1850,
      depthMm: 2150,
      heightMm: 1000,
    ),
  ),
  ParametricPresetOption(
    id: 'super-king-bed',
    label: 'Super king',
    spec: bedSpec(
      preset: 'super-king-bed',
      widthMm: 2050,
      depthMm: 2150,
      heightMm: 1100,
    ),
  ),
  ParametricPresetOption(
    id: 'daybed',
    label: 'Daybed',
    spec: bedSpec(
      preset: 'daybed',
      widthMm: 950,
      depthMm: 2100,
      heightMm: 800,
      style: 'daybed',
      headboard: 'slatted',
    ),
  ),
  ParametricPresetOption(
    id: 'bunk-bed',
    label: 'Bunk',
    spec: bedSpec(
      preset: 'bunk-bed',
      widthMm: 1000,
      depthMm: 2150,
      heightMm: 1750,
      style: 'bunk',
      headboard: 'slatted',
    ),
  ),
];

final List<ParametricPresetOption> sofaPresets = [
  ParametricPresetOption(
    id: 'compact-loveseat',
    label: 'Loveseat',
    spec: sofaSpec(
      preset: 'compact-loveseat',
      widthMm: 1400,
      depthMm: 800,
      heightMm: 800,
    ),
  ),
  ParametricPresetOption(
    id: 'two-seat-sofa',
    label: '2-seat',
    spec: sofaSpec(
      preset: 'two-seat-sofa',
      widthMm: 1700,
      depthMm: 900,
      heightMm: 850,
    ),
  ),
  ParametricPresetOption(
    id: 'three-seat-sofa',
    label: '3-seat',
    spec: sofaSpec(
      preset: 'three-seat-sofa',
      widthMm: 2200,
      depthMm: 900,
      heightMm: 850,
    ),
  ),
  ParametricPresetOption(
    id: 'four-seat-sofa',
    label: '4-seat',
    spec: sofaSpec(
      preset: 'four-seat-sofa',
      widthMm: 2800,
      depthMm: 950,
      heightMm: 850,
    ),
  ),
  ParametricPresetOption(
    id: 'left-sectional',
    label: 'Left sectional',
    spec: sofaSpec(
      preset: 'left-sectional',
      widthMm: 2600,
      depthMm: 1600,
      heightMm: 850,
      chaise: 'left',
    ),
  ),
  ParametricPresetOption(
    id: 'right-sectional',
    label: 'Right sectional',
    spec: sofaSpec(
      preset: 'right-sectional',
      widthMm: 2600,
      depthMm: 1600,
      heightMm: 850,
      chaise: 'right',
    ),
  ),
  ParametricPresetOption(
    id: 'chaise-lounge',
    label: 'Chaise',
    spec: sofaSpec(
      preset: 'chaise-lounge',
      widthMm: 800,
      depthMm: 1650,
      heightMm: 800,
      seats: 1,
      armStyle: 'armless',
    ),
  ),
];

final List<ParametricPresetOption> chairPresets = [
  ParametricPresetOption(
    id: 'dining-chair',
    label: 'Dining',
    spec: chairSpec(
      preset: 'dining-chair',
      widthMm: 450,
      depthMm: 500,
      heightMm: 850,
      style: 'dining',
    ),
  ),
  ParametricPresetOption(
    id: 'slat-back-chair',
    label: 'Slat back',
    spec: chairSpec(
      preset: 'slat-back-chair',
      widthMm: 460,
      depthMm: 520,
      heightMm: 900,
      style: 'slatBack',
    ),
  ),
  ParametricPresetOption(
    id: 'upholstered-chair',
    label: 'Upholstered',
    spec: chairSpec(
      preset: 'upholstered-chair',
      widthMm: 500,
      depthMm: 550,
      heightMm: 880,
      style: 'upholstered',
    ),
  ),
  ParametricPresetOption(
    id: 'dining-armchair',
    label: 'Armchair',
    spec: chairSpec(
      preset: 'dining-armchair',
      widthMm: 580,
      depthMm: 560,
      heightMm: 900,
      style: 'armchair',
    ),
  ),
  ParametricPresetOption(
    id: 'lounge-chair',
    label: 'Lounge',
    spec: chairSpec(
      preset: 'lounge-chair',
      widthMm: 780,
      depthMm: 820,
      heightMm: 850,
      style: 'lounge',
    ),
  ),
  ParametricPresetOption(
    id: 'bar-chair',
    label: 'Bar chair',
    spec: chairSpec(
      preset: 'bar-chair',
      widthMm: 440,
      depthMm: 480,
      heightMm: 1050,
      style: 'bar',
    ),
  ),
  ParametricPresetOption(
    id: 'desk-chair',
    label: 'Desk chair',
    spec: chairSpec(
      preset: 'desk-chair',
      widthMm: 520,
      depthMm: 550,
      heightMm: 900,
      style: 'task',
    ),
  ),
];

final List<ParametricPresetOption> benchPresets = [
  ParametricPresetOption(
    id: 'two-seat-bench',
    label: '2-seat',
    spec: benchSpec(
      preset: 'two-seat-bench',
      widthMm: 1100,
      depthMm: 400,
      heightMm: 450,
      style: 'plain',
    ),
  ),
  ParametricPresetOption(
    id: 'three-seat-bench',
    label: '3-seat',
    spec: benchSpec(
      preset: 'three-seat-bench',
      widthMm: 1600,
      depthMm: 420,
      heightMm: 450,
      style: 'plain',
    ),
  ),
  ParametricPresetOption(
    id: 'entry-bench',
    label: 'Entry',
    spec: benchSpec(
      preset: 'entry-bench',
      widthMm: 1000,
      depthMm: 420,
      heightMm: 480,
      style: 'upholstered',
    ),
  ),
  ParametricPresetOption(
    id: 'garden-bench',
    label: 'Backrest',
    spec: benchSpec(
      preset: 'garden-bench',
      widthMm: 1500,
      depthMm: 500,
      heightMm: 800,
      style: 'backrest',
    ),
  ),
];

final List<ParametricPresetOption> stoolPresets = [
  ParametricPresetOption(
    id: 'kitchen-stool',
    label: 'Kitchen',
    spec: stoolSpec(
      preset: 'kitchen-stool',
      widthMm: 380,
      depthMm: 380,
      heightMm: 450,
      style: 'wood',
    ),
  ),
  ParametricPresetOption(
    id: 'counter-stool',
    label: 'Counter',
    spec: stoolSpec(
      preset: 'counter-stool',
      widthMm: 400,
      depthMm: 400,
      heightMm: 650,
      style: 'counter',
    ),
  ),
  ParametricPresetOption(
    id: 'footstool',
    label: 'Footstool',
    spec: stoolSpec(
      preset: 'footstool',
      widthMm: 450,
      depthMm: 350,
      heightMm: 300,
      style: 'footstool',
    ),
  ),
];

final List<ParametricPresetOption> ottomanPresets = [
  ParametricPresetOption(
    id: 'square-ottoman',
    label: 'Square',
    spec: ottomanSpec(
      preset: 'square-ottoman',
      widthMm: 600,
      depthMm: 600,
      heightMm: 420,
    ),
  ),
  ParametricPresetOption(
    id: 'wide-ottoman',
    label: 'Wide',
    spec: ottomanSpec(
      preset: 'wide-ottoman',
      widthMm: 1000,
      depthMm: 600,
      heightMm: 420,
    ),
  ),
  ParametricPresetOption(
    id: 'floor-pouf',
    label: 'Round pouf',
    spec: ottomanSpec(
      preset: 'floor-pouf',
      widthMm: 550,
      depthMm: 550,
      heightMm: 320,
      shape: 'round',
      tufted: false,
    ),
  ),
];

final List<ParametricPresetOption> rugPresets = [
  ParametricPresetOption(
    id: 'rectangular-area-rug',
    label: 'Medium',
    spec: rugSpec(
      preset: 'rectangular-area-rug',
      widthMm: 2000,
      depthMm: 1400,
      heightMm: 12,
    ),
  ),
  ParametricPresetOption(
    id: 'large-area-rug',
    label: 'Large',
    spec: rugSpec(
      preset: 'large-area-rug',
      widthMm: 3000,
      depthMm: 2000,
      heightMm: 12,
    ),
  ),
  ParametricPresetOption(
    id: 'round-area-rug',
    label: 'Round',
    spec: rugSpec(
      preset: 'round-area-rug',
      widthMm: 1600,
      depthMm: 1600,
      heightMm: 12,
      shape: 'round',
    ),
  ),
];

final List<ParametricPresetOption> curtainPresets = [
  ParametricPresetOption(
    id: 'window-curtains',
    label: 'Double panel',
    spec: curtainSpec(
      preset: 'window-curtains',
      widthMm: 1800,
      depthMm: 120,
      heightMm: 2200,
      panels: 'double',
    ),
  ),
  ParametricPresetOption(
    id: 'single-curtain',
    label: 'Single panel',
    spec: curtainSpec(
      preset: 'single-curtain',
      widthMm: 1100,
      depthMm: 120,
      heightMm: 2200,
      panels: 'single',
    ),
  ),
];

final List<ParametricPresetOption> wallDecorPresets = [
  ParametricPresetOption(
    id: 'framed-wall-art',
    label: 'Framed art',
    spec: wallDecorSpec(
      preset: 'framed-wall-art',
      widthMm: 800,
      depthMm: 40,
      heightMm: 600,
      style: 'framedArt',
    ),
  ),
  ParametricPresetOption(
    id: 'wall-mirror',
    label: 'Wall mirror',
    spec: wallDecorSpec(
      preset: 'wall-mirror',
      widthMm: 700,
      depthMm: 40,
      heightMm: 1000,
      style: 'mirror',
    ),
  ),
  ParametricPresetOption(
    id: 'round-mirror',
    label: 'Round mirror',
    spec: wallDecorSpec(
      preset: 'round-mirror',
      widthMm: 800,
      depthMm: 35,
      heightMm: 800,
      style: 'mirror',
      shape: 'round',
    ),
  ),
];

final List<ParametricPresetOption> lightSwitchPresets = [
  ParametricPresetOption(
    id: 'decora-light-switch',
    label: 'Decora (NA)',
    spec: lightSwitchSpec(
      preset: 'decora-light-switch',
      widthMm: 70,
      depthMm: 20,
      heightMm: 115,
      style: 'decora',
    ),
  ),
  ParametricPresetOption(
    id: 'us-light-switch',
    label: 'Toggle (NA)',
    spec: lightSwitchSpec(
      preset: 'us-light-switch',
      widthMm: 70,
      depthMm: 24,
      heightMm: 115,
      style: 'toggle',
    ),
  ),
  ParametricPresetOption(
    id: 'eu-light-switch',
    label: 'Rocker (EU)',
    spec: lightSwitchSpec(
      preset: 'eu-light-switch',
      widthMm: 86,
      depthMm: 22,
      heightMm: 86,
      style: 'euRocker',
    ),
  ),
  ParametricPresetOption(
    id: 'dimmer-switch',
    label: 'Dimmer',
    spec: lightSwitchSpec(
      preset: 'dimmer-switch',
      widthMm: 70,
      depthMm: 24,
      heightMm: 115,
      style: 'dimmer',
    ),
  ),
  ParametricPresetOption(
    id: 'double-light-switch',
    label: '2-Gang',
    spec: lightSwitchSpec(
      preset: 'double-light-switch',
      widthMm: 115,
      depthMm: 20,
      heightMm: 115,
      style: 'decora',
      gangs: 2,
    ),
  ),
];

final List<ParametricPresetOption> receptaclePresets = [
  ParametricPresetOption(
    id: 'us-duplex-receptacle',
    label: 'Standard (NA)',
    spec: receptacleSpec(
      preset: 'us-duplex-receptacle',
      widthMm: 70,
      depthMm: 18,
      heightMm: 115,
      style: 'duplexNa',
    ),
  ),
  ParametricPresetOption(
    id: 'gfci-receptacle',
    label: 'GFCI (NA)',
    spec: receptacleSpec(
      preset: 'gfci-receptacle',
      widthMm: 70,
      depthMm: 20,
      heightMm: 115,
      style: 'gfciNa',
    ),
  ),
  ParametricPresetOption(
    id: 'eu-wall-receptacle',
    label: 'Schuko (EU)',
    spec: receptacleSpec(
      preset: 'eu-wall-receptacle',
      widthMm: 86,
      depthMm: 20,
      heightMm: 86,
      style: 'schukoEu',
    ),
  ),
  ParametricPresetOption(
    id: 'usb-receptacle',
    label: 'USB',
    spec: receptacleSpec(
      preset: 'usb-receptacle',
      widthMm: 70,
      depthMm: 20,
      heightMm: 115,
      style: 'usbNa',
    ),
  ),
  ParametricPresetOption(
    id: 'double-receptacle',
    label: '2-Gang',
    spec: receptacleSpec(
      preset: 'double-receptacle',
      widthMm: 115,
      depthMm: 18,
      heightMm: 115,
      style: 'duplexNa',
      gangs: 2,
    ),
  ),
];

final List<ParametricPresetOption> kitchenCabinetPresets = [
  ParametricPresetOption(
    id: 'kitchen-base-cabinet',
    label: 'Base',
    spec: kitchenCabinetSpec(
      preset: 'kitchen-base-cabinet',
      widthMm: 600,
      depthMm: 600,
      heightMm: 900,
      variant: 'base',
    ),
  ),
  ParametricPresetOption(
    id: 'kitchen-wall-cabinet',
    label: 'Upper',
    spec: kitchenCabinetSpec(
      preset: 'kitchen-wall-cabinet',
      widthMm: 800,
      depthMm: 350,
      heightMm: 700,
      variant: 'upper',
      toeKickHeightMm: 0,
      toeKickInsetMm: 0,
    ),
  ),
  ParametricPresetOption(
    id: 'pantry-cabinet',
    label: 'Tall Pantry',
    spec: kitchenCabinetSpec(
      preset: 'pantry-cabinet',
      widthMm: 600,
      depthMm: 600,
      heightMm: 2100,
      variant: 'tall',
    ),
  ),
  ParametricPresetOption(
    id: 'sink-cabinet',
    label: 'Sink Base',
    spec: kitchenCabinetSpec(
      preset: 'sink-cabinet',
      widthMm: 900,
      depthMm: 600,
      heightMm: 900,
      variant: 'sinkBase',
      sinkBowls: 'single',
    ),
  ),
  ParametricPresetOption(
    id: 'kitchen-island',
    label: 'Island',
    spec: kitchenCabinetSpec(
      preset: 'kitchen-island',
      widthMm: 1600,
      depthMm: 800,
      heightMm: 900,
      variant: 'island',
    ),
  ),
];

final List<ParametricPresetOption> cornerCabinetPresets = [
  ParametricPresetOption(
    id: 'l-corner-cabinet',
    label: 'L-Corner (L)',
    spec: cornerCabinetSpec(
      preset: 'l-corner-cabinet',
      widthMm: 900,
      depthMm: 900,
      heightMm: 900,
      style: 'lCorner',
      mount: 'base',
      handing: 'left',
    ),
  ),
  ParametricPresetOption(
    id: 'l-corner-cabinet-right',
    label: 'L-Corner (R)',
    spec: cornerCabinetSpec(
      preset: 'l-corner-cabinet-right',
      widthMm: 900,
      depthMm: 900,
      heightMm: 900,
      style: 'lCorner',
      mount: 'base',
      handing: 'right',
    ),
  ),
  ParametricPresetOption(
    id: 'diagonal-corner-cabinet',
    label: 'Diagonal',
    spec: cornerCabinetSpec(
      preset: 'diagonal-corner-cabinet',
      widthMm: 900,
      depthMm: 900,
      heightMm: 900,
      style: 'diagonal',
      mount: 'base',
      handing: 'left',
    ),
  ),
  ParametricPresetOption(
    id: 'upper-corner-cabinet',
    label: 'Upper Corner',
    spec: cornerCabinetSpec(
      preset: 'upper-corner-cabinet',
      widthMm: 600,
      depthMm: 600,
      heightMm: 700,
      style: 'diagonal',
      mount: 'upper',
      handing: 'left',
      toeKickHeightMm: 0,
      toeKickInsetMm: 0,
    ),
  ),
];

final List<ParametricPresetOption> countertopPresets = [
  ParametricPresetOption(
    id: 'straight-countertop',
    label: 'Straight',
    spec: countertopSpec(
      preset: 'straight-countertop',
      widthMm: 1800,
      depthMm: 620,
      heightMm: 40,
      edgeProfile: 'square',
    ),
  ),
  ParametricPresetOption(
    id: 'sink-cutout-countertop',
    label: 'Sink Cutout',
    spec: countertopSpec(
      preset: 'sink-cutout-countertop',
      widthMm: 1800,
      depthMm: 620,
      heightMm: 40,
      edgeProfile: 'beveled',
      cutouts: const [
        {
          'kind': 'sink',
          'centerXMm': 0.0,
          'centerYMm': 0.0,
          'widthMm': 760.0,
          'depthMm': 450.0,
          'cornerRadiusMm': 30.0,
        },
      ],
    ),
  ),
  ParametricPresetOption(
    id: 'cooktop-cutout-countertop',
    label: 'Cooktop Cutout',
    spec: countertopSpec(
      preset: 'cooktop-cutout-countertop',
      widthMm: 1800,
      depthMm: 620,
      heightMm: 40,
      edgeProfile: 'square',
      cutouts: const [
        {
          'kind': 'cooktop',
          'centerXMm': 0.0,
          'centerYMm': 0.0,
          'widthMm': 560.0,
          'depthMm': 490.0,
          'cornerRadiusMm': 0.0,
        },
      ],
    ),
  ),
  ParametricPresetOption(
    id: 'island-countertop',
    label: 'Island Top',
    spec: countertopSpec(
      preset: 'island-countertop',
      widthMm: 1600,
      depthMm: 900,
      heightMm: 40,
      edgeProfile: 'bullnose',
    ),
  ),
];

final List<ParametricPresetOption> kitchenSinkPresets = [
  ParametricPresetOption(
    id: 'single-bowl-sink',
    label: 'Single Bowl',
    spec: kitchenSinkSpec(
      preset: 'single-bowl-sink',
      widthMm: 600,
      depthMm: 500,
      heightMm: 420,
      bowls: 'single',
      mountStyle: 'topMount',
      faucetStyle: 'gooseneck',
    ),
  ),
  ParametricPresetOption(
    id: 'double-bowl-sink',
    label: 'Double Bowl',
    spec: kitchenSinkSpec(
      preset: 'double-bowl-sink',
      widthMm: 860,
      depthMm: 500,
      heightMm: 450,
      bowls: 'double',
      mountStyle: 'topMount',
      faucetStyle: 'gooseneck',
    ),
  ),
  ParametricPresetOption(
    id: 'undermount-sink',
    label: 'Undermount',
    spec: kitchenSinkSpec(
      preset: 'undermount-sink',
      widthMm: 760,
      depthMm: 480,
      heightMm: 420,
      bowls: 'single',
      mountStyle: 'undermount',
      faucetStyle: 'gooseneck',
    ),
  ),
  ParametricPresetOption(
    id: 'farmhouse-sink',
    label: 'Farmhouse',
    spec: kitchenSinkSpec(
      preset: 'farmhouse-sink',
      widthMm: 840,
      depthMm: 520,
      heightMm: 450,
      bowls: 'single',
      mountStyle: 'apronFront',
      faucetStyle: 'gooseneck',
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
  'table': ParametricArchetypeUiMeta(
    id: 'table',
    name: 'Table',
    category: 'Tables',
    minWidthMm: 300,
    maxWidthMm: 4000,
    minDepthMm: 250,
    maxDepthMm: 2000,
    minHeightMm: 250,
    maxHeightMm: 1200,
    defaultSpec: tableSpec(preset: 'four-person-table'),
    presets: tablePresets,
  ),
  'desk': ParametricArchetypeUiMeta(
    id: 'desk',
    name: 'Desk',
    category: 'Office',
    minWidthMm: 700,
    maxWidthMm: 3200,
    minDepthMm: 450,
    maxDepthMm: 2200,
    minHeightMm: 600,
    maxHeightMm: 1300,
    defaultSpec: deskSpec(preset: 'standard-desk'),
    presets: deskPresets,
  ),
  'bed': ParametricArchetypeUiMeta(
    id: 'bed',
    name: 'Bed',
    category: 'Beds',
    minWidthMm: 700,
    maxWidthMm: 2600,
    minDepthMm: 1400,
    maxDepthMm: 2500,
    minHeightMm: 550,
    maxHeightMm: 2100,
    defaultSpec: bedSpec(preset: 'queen-bed'),
    presets: bedPresets,
  ),
  'sofa': ParametricArchetypeUiMeta(
    id: 'sofa',
    name: 'Sofa & sectional',
    category: 'Sofas',
    minWidthMm: 700,
    maxWidthMm: 4200,
    minDepthMm: 700,
    maxDepthMm: 2600,
    minHeightMm: 550,
    maxHeightMm: 1300,
    defaultSpec: sofaSpec(preset: 'three-seat-sofa'),
    presets: sofaPresets,
  ),
  'chair': ParametricArchetypeUiMeta(
    id: 'chair',
    name: 'Chair',
    category: 'Seating',
    minWidthMm: 300,
    maxWidthMm: 1200,
    minDepthMm: 300,
    maxDepthMm: 1200,
    minHeightMm: 500,
    maxHeightMm: 1300,
    defaultSpec: chairSpec(preset: 'dining-chair'),
    presets: chairPresets,
  ),
  'bench': ParametricArchetypeUiMeta(
    id: 'bench',
    name: 'Bench',
    category: 'Seating',
    minWidthMm: 600,
    maxWidthMm: 2800,
    minDepthMm: 300,
    maxDepthMm: 750,
    minHeightMm: 350,
    maxHeightMm: 1000,
    defaultSpec: benchSpec(preset: 'two-seat-bench'),
    presets: benchPresets,
  ),
  'stool': ParametricArchetypeUiMeta(
    id: 'stool',
    name: 'Stool',
    category: 'Seating',
    minWidthMm: 280,
    maxWidthMm: 700,
    minDepthMm: 280,
    maxDepthMm: 650,
    minHeightMm: 240,
    maxHeightMm: 900,
    defaultSpec: stoolSpec(preset: 'kitchen-stool'),
    presets: stoolPresets,
  ),
  'ottoman': ParametricArchetypeUiMeta(
    id: 'ottoman',
    name: 'Ottoman & pouf',
    category: 'Seating',
    minWidthMm: 350,
    maxWidthMm: 1600,
    minDepthMm: 350,
    maxDepthMm: 1200,
    minHeightMm: 250,
    maxHeightMm: 600,
    defaultSpec: ottomanSpec(preset: 'square-ottoman'),
    presets: ottomanPresets,
  ),
  'rug': ParametricArchetypeUiMeta(
    id: 'rug',
    name: 'Area rug',
    category: 'Textiles and decor',
    minWidthMm: 500,
    maxWidthMm: 6000,
    minDepthMm: 500,
    maxDepthMm: 6000,
    minHeightMm: 5,
    maxHeightMm: 40,
    defaultSpec: rugSpec(preset: 'rectangular-area-rug'),
    presets: rugPresets,
  ),
  'curtain': ParametricArchetypeUiMeta(
    id: 'curtain',
    name: 'Curtains',
    category: 'Textiles and decor',
    minWidthMm: 600,
    maxWidthMm: 5000,
    minDepthMm: 60,
    maxDepthMm: 300,
    minHeightMm: 800,
    maxHeightMm: 3500,
    defaultSpec: curtainSpec(preset: 'window-curtains'),
    presets: curtainPresets,
  ),
  'wall-decor': ParametricArchetypeUiMeta(
    id: 'wall-decor',
    name: 'Mirror & wall art',
    category: 'Textiles and decor',
    minWidthMm: 200,
    maxWidthMm: 2800,
    minDepthMm: 15,
    maxDepthMm: 120,
    minHeightMm: 200,
    maxHeightMm: 2400,
    defaultSpec: wallDecorSpec(preset: 'framed-wall-art'),
    presets: wallDecorPresets,
  ),
  'light-switch': ParametricArchetypeUiMeta(
    id: 'light-switch',
    name: 'Light switch',
    category: 'Electrical and HVAC',
    minWidthMm: 55,
    maxWidthMm: 320,
    minDepthMm: 10,
    maxDepthMm: 45,
    minHeightMm: 55,
    maxHeightMm: 160,
    defaultSpec: lightSwitchSpec(preset: 'decora-light-switch'),
    presets: lightSwitchPresets,
  ),
  'receptacle': ParametricArchetypeUiMeta(
    id: 'receptacle',
    name: 'Receptacle',
    category: 'Electrical and HVAC',
    minWidthMm: 55,
    maxWidthMm: 320,
    minDepthMm: 10,
    maxDepthMm: 45,
    minHeightMm: 55,
    maxHeightMm: 160,
    defaultSpec: receptacleSpec(preset: 'us-duplex-receptacle'),
    presets: receptaclePresets,
  ),
  'kitchen-cabinet': ParametricArchetypeUiMeta(
    id: 'kitchen-cabinet',
    name: 'Kitchen cabinet',
    category: 'Kitchen and bathroom',
    minWidthMm: 250,
    maxWidthMm: 3600,
    minDepthMm: 250,
    maxDepthMm: 1400,
    minHeightMm: 350,
    maxHeightMm: 2600,
    defaultSpec: kitchenCabinetSpec(preset: 'kitchen-base-cabinet'),
    presets: kitchenCabinetPresets,
  ),
  'corner-cabinet': ParametricArchetypeUiMeta(
    id: 'corner-cabinet',
    name: 'Corner cabinet',
    category: 'Kitchen and bathroom',
    minWidthMm: 550,
    maxWidthMm: 1500,
    minDepthMm: 550,
    maxDepthMm: 1500,
    minHeightMm: 350,
    maxHeightMm: 2600,
    defaultSpec: cornerCabinetSpec(preset: 'l-corner-cabinet'),
    presets: cornerCabinetPresets,
  ),
  'countertop': ParametricArchetypeUiMeta(
    id: 'countertop',
    name: 'Countertop',
    category: 'Kitchen and bathroom',
    minWidthMm: 300,
    maxWidthMm: 6000,
    minDepthMm: 300,
    maxDepthMm: 2400,
    minHeightMm: 15,
    maxHeightMm: 120,
    defaultSpec: countertopSpec(preset: 'straight-countertop'),
    presets: countertopPresets,
  ),
  'kitchen-sink': ParametricArchetypeUiMeta(
    id: 'kitchen-sink',
    name: 'Kitchen sink',
    category: 'Kitchen and bathroom',
    minWidthMm: 350,
    maxWidthMm: 1500,
    minDepthMm: 350,
    maxDepthMm: 750,
    minHeightMm: 150,
    maxHeightMm: 700,
    defaultSpec: kitchenSinkSpec(preset: 'single-bowl-sink'),
    presets: kitchenSinkPresets,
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
  LibraryModel(
    name: 'Table',
    sourceDescription:
        'Parametric · Dining, coffee, side, console & round tables',
    parametricArchetype: 'table',
    parametricPreset: 'four-person-table',
    parametricSpec: tableSpec(preset: 'four-person-table'),
    parametricDimensionsMm: const [1200, 800, 750],
    parametricCategory: 'Tables',
    searchTerms: const [
      'table',
      'dining table',
      'coffee table',
      'side table',
      'end table',
      'console table',
      'round table',
      'counter table',
      'meeting table',
      'work table',
      'utility table',
      'tables',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Desk',
    sourceDescription:
        'Parametric · Straight, standing & left/right L-return desks',
    parametricArchetype: 'desk',
    parametricPreset: 'standard-desk',
    parametricSpec: deskSpec(preset: 'standard-desk'),
    parametricDimensionsMm: const [1200, 600, 740],
    parametricCategory: 'Office',
    searchTerms: const [
      'desk',
      'office desk',
      'writing desk',
      'computer desk',
      'corner desk',
      'l desk',
      'l-shaped desk',
      'standing desk',
      'sit stand',
      'office',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Bed',
    sourceDescription:
        'Parametric · Single to super king, daybed, bunk & storage',
    parametricArchetype: 'bed',
    parametricPreset: 'queen-bed',
    parametricSpec: bedSpec(preset: 'queen-bed'),
    parametricDimensionsMm: const [1650, 2150, 1000],
    parametricCategory: 'Beds',
    searchTerms: const [
      'bed',
      'single bed',
      'twin bed',
      'double bed',
      'queen bed',
      'king bed',
      'super king',
      'daybed',
      'bunk bed',
      'child bed',
      'beds',
      'bedroom',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Sofa & sectional',
    sourceDescription:
        'Parametric · Loveseat to 4-seat, left/right L-sectional & chaise',
    parametricArchetype: 'sofa',
    parametricPreset: 'three-seat-sofa',
    parametricSpec: sofaSpec(preset: 'three-seat-sofa'),
    parametricDimensionsMm: const [2200, 900, 850],
    parametricCategory: 'Sofas',
    searchTerms: const [
      'sofa',
      'couch',
      'loveseat',
      'sectional',
      'l sofa',
      'corner sofa',
      'settee',
      'chaise',
      'chaise lounge',
      'living room',
      'seating',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Chair',
    sourceDescription:
        'Parametric · Dining, armchair, lounge, bar & swivel desk chairs',
    parametricArchetype: 'chair',
    parametricPreset: 'dining-chair',
    parametricSpec: chairSpec(preset: 'dining-chair'),
    parametricDimensionsMm: const [450, 500, 850],
    parametricCategory: 'Seating',
    searchTerms: const [
      'chair',
      'dining chair',
      'armchair',
      'lounge chair',
      'accent chair',
      'bar chair',
      'desk chair',
      'office chair',
      'task chair',
      'seating',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Bench',
    sourceDescription:
        'Parametric · Dining, upholstered entry & backrest benches',
    parametricArchetype: 'bench',
    parametricPreset: 'two-seat-bench',
    parametricSpec: benchSpec(preset: 'two-seat-bench'),
    parametricDimensionsMm: const [1100, 400, 450],
    parametricCategory: 'Seating',
    searchTerms: const [
      'bench',
      'entry bench',
      'dining bench',
      'hallway bench',
      'garden bench',
      'seating',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Stool',
    sourceDescription:
        'Parametric · Kitchen, counter bar & upholstered footstools',
    parametricArchetype: 'stool',
    parametricPreset: 'kitchen-stool',
    parametricSpec: stoolSpec(preset: 'kitchen-stool'),
    parametricDimensionsMm: const [380, 380, 450],
    parametricCategory: 'Seating',
    searchTerms: const [
      'stool',
      'bar stool',
      'counter stool',
      'kitchen stool',
      'footstool',
      'seating',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Ottoman & pouf',
    sourceDescription:
        'Parametric · Square, wide tufted ottoman & round floor pouf',
    parametricArchetype: 'ottoman',
    parametricPreset: 'square-ottoman',
    parametricSpec: ottomanSpec(preset: 'square-ottoman'),
    parametricDimensionsMm: const [600, 600, 420],
    parametricCategory: 'Seating',
    searchTerms: const [
      'ottoman',
      'pouf',
      'floor pouf',
      'footrest',
      'hassock',
      'seating',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Area rug',
    sourceDescription: 'Parametric · Rectangular or round rug in any room size',
    parametricArchetype: 'rug',
    parametricPreset: 'rectangular-area-rug',
    parametricSpec: rugSpec(preset: 'rectangular-area-rug'),
    parametricDimensionsMm: const [2000, 1400, 12],
    parametricCategory: 'Textiles and decor',
    searchTerms: const [
      'rug',
      'area rug',
      'carpet',
      'mat',
      'runner',
      'round rug',
      'decor',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Curtains',
    sourceDescription: 'Parametric · Double or single window drapery with rod',
    parametricArchetype: 'curtain',
    parametricPreset: 'window-curtains',
    parametricSpec: curtainSpec(preset: 'window-curtains'),
    parametricDimensionsMm: const [1800, 120, 2200],
    parametricCategory: 'Textiles and decor',
    searchTerms: const [
      'curtain',
      'curtains',
      'drapes',
      'drapery',
      'window curtains',
      'decor',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Mirror & wall art',
    sourceDescription:
        'Parametric · Rectangular or round framed art & wall mirrors',
    parametricArchetype: 'wall-decor',
    parametricPreset: 'framed-wall-art',
    parametricSpec: wallDecorSpec(preset: 'framed-wall-art'),
    parametricDimensionsMm: const [800, 40, 600],
    parametricCategory: 'Textiles and decor',
    searchTerms: const [
      'mirror',
      'wall mirror',
      'round mirror',
      'wall art',
      'framed art',
      'painting',
      'poster',
      'picture frame',
      'decor',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Light switch',
    sourceDescription:
        'Parametric · Decora, toggle, EU rocker, dimmer & multi-gang',
    parametricArchetype: 'light-switch',
    parametricPreset: 'decora-light-switch',
    parametricSpec: lightSwitchSpec(preset: 'decora-light-switch'),
    parametricDimensionsMm: const [70, 20, 115],
    parametricCategory: 'Electrical and HVAC',
    searchTerms: const [
      'light switch',
      'switch',
      'wall switch',
      'decora',
      'toggle switch',
      'rocker switch',
      'dimmer',
      'eu switch',
      'na switch',
      '2-gang',
      'electrical',
      'lighting',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Receptacle',
    sourceDescription: 'Parametric · Standard, GFCI, EU Schuko, USB & 2-gang',
    parametricArchetype: 'receptacle',
    parametricPreset: 'us-duplex-receptacle',
    parametricSpec: receptacleSpec(preset: 'us-duplex-receptacle'),
    parametricDimensionsMm: const [70, 18, 115],
    parametricCategory: 'Electrical and HVAC',
    searchTerms: const [
      'receptacle',
      'outlet',
      'wall outlet',
      'socket',
      'plug',
      'power outlet',
      'duplex',
      'gfci',
      'gfi',
      'schuko',
      'eu outlet',
      'usb outlet',
      '2-gang',
      'electrical',
      'lighting',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Kitchen cabinet',
    sourceDescription:
        'Parametric · Base, upper wall, tall pantry, sink base & island',
    parametricArchetype: 'kitchen-cabinet',
    parametricPreset: 'kitchen-base-cabinet',
    parametricSpec: kitchenCabinetSpec(preset: 'kitchen-base-cabinet'),
    parametricDimensionsMm: const [600, 600, 900],
    parametricCategory: 'Kitchen and bathroom',
    searchTerms: const [
      'kitchen cabinet',
      'base cabinet',
      'kitchen base cabinet',
      'wall cabinet',
      'upper cabinet',
      'kitchen wall cabinet',
      'pantry',
      'pantry cabinet',
      'tall cabinet',
      'sink cabinet',
      'sink base',
      'kitchen island',
      'island',
      'cabinetry',
      'kitchen',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Corner cabinet',
    sourceDescription:
        'Parametric · Left/right L-corner & diagonal base or upper units',
    parametricArchetype: 'corner-cabinet',
    parametricPreset: 'l-corner-cabinet',
    parametricSpec: cornerCabinetSpec(preset: 'l-corner-cabinet'),
    parametricDimensionsMm: const [900, 900, 900],
    parametricCategory: 'Kitchen and bathroom',
    searchTerms: const [
      'corner cabinet',
      'kitchen corner cabinet',
      'l corner cabinet',
      'lazy susan',
      'diagonal corner cabinet',
      'upper corner cabinet',
      'kitchen',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Countertop',
    sourceDescription:
        'Parametric · Slab with edge profiles & sink or cooktop cutouts',
    parametricArchetype: 'countertop',
    parametricPreset: 'straight-countertop',
    parametricSpec: countertopSpec(preset: 'straight-countertop'),
    parametricDimensionsMm: const [1800, 620, 40],
    parametricCategory: 'Kitchen and bathroom',
    searchTerms: const [
      'countertop',
      'worktop',
      'kitchen counter',
      'counter slab',
      'sink cutout',
      'cooktop cutout',
      'island top',
      'butcher block',
      'quartz',
      'granite',
      'kitchen',
      'parametric',
    ],
  ),
  LibraryModel(
    name: 'Kitchen sink',
    sourceDescription:
        'Parametric · Single or double recessed bowl, rim & gooseneck faucet',
    parametricArchetype: 'kitchen-sink',
    parametricPreset: 'single-bowl-sink',
    parametricSpec: kitchenSinkSpec(preset: 'single-bowl-sink'),
    parametricDimensionsMm: const [600, 500, 420],
    parametricCategory: 'Kitchen and bathroom',
    searchTerms: const [
      'kitchen sink',
      'sink',
      'basin',
      'single bowl sink',
      'double bowl sink',
      'undermount sink',
      'farmhouse sink',
      'apron sink',
      'faucet',
      'kitchen',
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
