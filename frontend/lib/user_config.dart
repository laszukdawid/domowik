import 'dart:convert';

import 'account.dart' show ServerEndpoint;
import 'measurement_units.dart';
import 'platform/config_storage.dart';
import 'render_quality.dart';

export 'platform/config_storage.dart' show ConfigStorage;

/// Orientation of the divider: vertical places 2D left and 3D right.
enum SplitOrientation { vertical, horizontal }

/// Visual presentation of the model chooser; never document state.
enum AssetLibraryView { list, grid }

/// A device-local user-saved parametric furniture preset (never persisted inside
/// `.domo` documents; stored in [UserConfigStore]).
class SavedParametricPreset {
  const SavedParametricPreset({
    required this.id,
    required this.name,
    required this.archetype,
    required this.spec,
    this.materialColors = const {},
  });

  final String id;
  final String name;
  final String archetype;
  final Map<String, Object?> spec;
  final Map<String, String> materialColors;

  Map<String, Object?> toJson() => {
    'id': id,
    'name': name,
    'archetype': archetype,
    'spec': spec,
    if (materialColors.isNotEmpty) 'materialColors': materialColors,
  };

  static final RegExp _hexColor = RegExp(r'^#[0-9A-Fa-f]{6}$');

  static bool _validDim(Object? v) =>
      v is num && v.isFinite && v >= 50.0 && v <= 20000.0;

  static SavedParametricPreset? fromJson(Object? raw) {
    if (raw is! Map) return null;
    final id = raw['id'];
    final name = raw['name'];
    final archetype = raw['archetype'];
    final spec = raw['spec'];
    if (id is! String ||
        id.isEmpty ||
        id.length > 80 ||
        name is! String ||
        name.trim().isEmpty ||
        name.length > 80 ||
        archetype is! String ||
        archetype.isEmpty ||
        archetype.length > 40 ||
        spec is! Map) {
      return null;
    }
    final cleanSpec = <String, Object?>{
      for (final e in spec.entries)
        if (e.key is String) e.key as String: e.value,
    };
    if (cleanSpec['archetype'] != archetype ||
        cleanSpec['revision'] != 1 ||
        !_validDim(cleanSpec['widthMm']) ||
        !_validDim(cleanSpec['depthMm']) ||
        !_validDim(cleanSpec['heightMm'])) {
      return null;
    }
    final colorsRaw = raw['materialColors'];
    final colors = <String, String>{};
    if (colorsRaw != null) {
      if (colorsRaw is! Map) return null;
      for (final e in colorsRaw.entries) {
        if (e.key is! String ||
            (e.key as String).isEmpty ||
            (e.key as String).length > 64 ||
            e.value is! String ||
            !_hexColor.hasMatch(e.value as String) ||
            colors.length >= 16) {
          return null;
        }
        colors[e.key as String] = (e.value as String).toUpperCase();
      }
    }
    return SavedParametricPreset(
      id: id,
      name: name.trim(),
      archetype: archetype,
      spec: Map<String, Object?>.unmodifiable(cleanSpec),
      materialColors: Map<String, String>.unmodifiable(colors),
    );
  }
}

/// Workspace modes shared by local preferences and the editor's view selector.
const planViewModes = {
  '2d': '2D plan',
  '3d': '3D view',
  'split': '2D + 3D split view',
};

/// Local user/device preferences. Unknown JSON keys survive updates. Reads are
/// bounded and unsupported/corrupt files are never silently overwritten.
class UserConfigStore {
  UserConfigStore(this.storage);
  UserConfigStore.inMemory() : storage = null;

  /// Where preferences persist; null keeps them in memory only.
  final ConfigStorage? storage;

  /// The largest preference document read or written, in bytes.
  static const int maxBytes = 1024 * 1024;

  /// The most documents' remembered active levels kept at once (issue 0117).
  /// The cap bounds the plan-key-to-level-ID map no matter how often the
  /// user switches between plans; once full, the least recently touched
  /// document's hint is dropped.
  static const int maxLastActiveLevels = 64;

  /// Bounds device-local, opt-in view-mode overrides independently of floors.
  static const int maxRememberedViewModes = 64;

  /// Bounds device-local reusable parametric furniture presets.
  static const int maxSavedParametricPresets = 64;
  Map<String, Object?> _data = {'version': 1, 'assetDirectories': <String>[]};
  Map<String, String> _lastActiveLevels = const {};
  Map<String, String> _rememberedViewModes = const {};
  List<SavedParametricPreset> _savedParametricPresets = const [];
  bool _writable = true;
  Future<void>? _pendingSave;
  UnitSystem get unitSystem => _data['unitSystem'] == 'imperial'
      ? UnitSystem.imperial
      : UnitSystem.metric;
  SplitOrientation get splitOrientation =>
      _data['splitOrientation'] == 'horizontal'
      ? SplitOrientation.horizontal
      : SplitOrientation.vertical;
  AssetLibraryView get assetLibraryView => _data['assetLibraryView'] == 'grid'
      ? AssetLibraryView.grid
      : AssetLibraryView.list;
  String get defaultViewMode => _data['defaultViewMode'] as String? ?? '2d';

  /// User-selected 3D graphics quality tier; defaults to
  /// [RenderQualityMode.standard] on unknown or missing keys. Stored per device
  /// only (never in `.domo`).
  RenderQualityMode get renderQualityMode =>
      RenderQualityMode.fromNameOrDefault(_data['renderQualityMode']);

  /// Whether 3D rendering automatically simplifies while moving; defaults to
  /// `true` when missing or non-boolean. Stored per device only (never in
  /// `.domo`).
  bool get adaptiveRendering => _data['adaptiveRendering'] is bool
      ? _data['adaptiveRendering'] as bool
      : true;

  /// The desktop Server preference: null when never set (the default
  /// server), empty when turned off, otherwise a server origin.
  String? get serverUrl => _data['serverUrl'] as String?;

  /// Presence opts a layout into remembering subsequent view-mode choices.
  /// Keys use the same document identity / legacy-file fallback as floors.
  Map<String, String> get rememberedViewModes =>
      Map.unmodifiable(_rememberedViewModes);

  /// A layout override wins; unnamed layouts without a key use the default.
  String viewModeFor(String? documentKey) =>
      _rememberedViewModes[documentKey] ?? defaultViewMode;
  List<String> get assetDirectories =>
      List.unmodifiable((_data['assetDirectories'] as List).cast<String>());

  /// The last active level per document identity or legacy-file key, never
  /// editable by any document command — it
  /// is device-local state that emerges nowhere in the document. Unmodifiable
  /// in insertion order, which is most-recent-update last.
  Map<String, String> get lastActiveLevels =>
      Map.unmodifiable(_lastActiveLevels);

  /// Device-local reusable parametric furniture presets, never stored in `.domo`.
  List<SavedParametricPreset> get savedParametricPresets =>
      List.unmodifiable(_savedParametricPresets);

  /// The platform's per-user store: a file on desktop, browser storage on
  /// the web (issue 0088).
  static UserConfigStore standard() => UserConfigStore(standardConfigStorage());

  /// Wait for already queued writes before a normal application close. Callers
  /// of each saver receive its errors; a failed optional hint never blocks exit.
  Future<void> flush() => _pendingSave ?? Future<void>.value();

  Future<void> load() async {
    final source = storage;
    if (source == null) return;
    try {
      final text = await source.read(maxBytes);
      if (text == null) return;
      if (text.length > maxBytes)
        throw const FormatException('User config exceeds 1 MiB');
      final data = jsonDecode(utf8.decode(text)) as Map<String, Object?>;
      if (data['version'] != 1)
        throw const FormatException('Unsupported user config version');
      final dirs = data['assetDirectories'] ?? <String>[];
      if (dirs is! List ||
          dirs.length > 64 ||
          dirs.any(
            (p) =>
                p is! String ||
                !p.startsWith('/') && !RegExp(r'^[A-Za-z]:[\\/]').hasMatch(p),
          )) {
        throw const FormatException('Invalid configured asset directories');
      }
      final split = data['splitOrientation'];
      if (data.containsKey('assetLibraryView') &&
          data['assetLibraryView'] != 'list' &&
          data['assetLibraryView'] != 'grid') {
        throw const FormatException('Invalid asset library view');
      }
      if (data.containsKey('unitSystem') &&
          data['unitSystem'] != 'metric' &&
          data['unitSystem'] != 'imperial') {
        throw const FormatException('Invalid unit system');
      }
      if (data.containsKey('splitOrientation') &&
          split != 'vertical' &&
          split != 'horizontal') {
        throw const FormatException('Invalid split orientation');
      }
      if (data.containsKey('serverUrl') && data['serverUrl'] is! String) {
        throw const FormatException('Invalid server URL');
      }
      if (data.containsKey('defaultViewMode') &&
          !planViewModes.containsKey(data['defaultViewMode'])) {
        throw const FormatException('Invalid default view mode');
      }
      // Optional layout hints cannot poison otherwise valid preferences.
      final rememberedViews = data.remove('rememberedViewModes');
      final validViews = <String, String>{};
      if (rememberedViews is Map) {
        for (final entry in rememberedViews.entries.toList().reversed) {
          if (entry.key is! String || (entry.key as String).isEmpty) continue;
          if (entry.value is! String || !planViewModes.containsKey(entry.value))
            continue;
          validViews[entry.key as String] = entry.value as String;
          if (validViews.length == maxRememberedViewModes) break;
        }
      }
      _rememberedViewModes = Map.fromEntries(
        validViews.entries.toList().reversed,
      );
      if (_rememberedViewModes.isNotEmpty) {
        data['rememberedViewModes'] = _rememberedViewModes;
      }
      // The remembered levels are a device hint, not user-authored data: any
      // entry that does not validate is DROPPED rather than rejected, so it
      // can never block the other preferences' saving — only this member is
      // pruned away. Kept entries are non-empty strings, at most
      // [maxLastActiveLevels] of them in most-recent-first order.
      final remembered = data.remove('lastActiveLevels');
      final valid = <String, String>{};
      if (remembered is Map) {
        final entries = remembered.entries.toList().reversed;
        for (final entry in entries) {
          final key = entry.key;
          if (key is! String || key.isEmpty) continue;
          final value = entry.value;
          if (value is! String || value.isEmpty) continue;
          valid[key] = value;
          if (valid.length == maxLastActiveLevels) break;
        }
      }
      final oldestFirst = Map<String, String>.fromEntries(
        valid.entries.toList().reversed,
      );
      if (oldestFirst.isNotEmpty) data['lastActiveLevels'] = oldestFirst;
      _lastActiveLevels = oldestFirst;
      final savedRaw = data.remove('savedParametricPresets');
      final validPresets = <SavedParametricPreset>[];
      final seenPresetIds = <String>{};
      if (savedRaw is List) {
        for (final item in savedRaw) {
          final parsed = SavedParametricPreset.fromJson(item);
          if (parsed == null || !seenPresetIds.add(parsed.id)) continue;
          validPresets.add(parsed);
          if (validPresets.length == maxSavedParametricPresets) break;
        }
      }
      _savedParametricPresets = List.unmodifiable(validPresets);
      if (_savedParametricPresets.isNotEmpty) {
        data['savedParametricPresets'] = [
          for (final p in _savedParametricPresets) p.toJson(),
        ];
      }
      _data = {...data, 'assetDirectories': dirs};
    } catch (_) {
      _writable = false;
      rethrow;
    }
  }

  Future<void> saveDirectories(List<String> directories) async {
    if (!_writable)
      throw const FormatException(
        'Repair the existing user config before saving preferences',
      );
    final unique = directories.toSet().toList();
    if (unique.any(
      (p) => !p.startsWith('/') && !RegExp(r'^[A-Za-z]:[\\/]').hasMatch(p),
    )) {
      throw const FormatException('Asset directory paths must be absolute');
    }
    if (unique.length > 64)
      throw const FormatException(
        'At most 64 global asset directories are supported',
      );
    await _save(() => {..._data, 'version': 1, 'assetDirectories': unique});
  }

  Future<void> saveSplitOrientation(SplitOrientation orientation) =>
      _save(() => {..._data, 'splitOrientation': orientation.name});

  Future<void> saveAssetLibraryView(AssetLibraryView view) =>
      _save(() => {..._data, 'assetLibraryView': view.name});

  Future<void> saveRenderQualityMode(RenderQualityMode mode) =>
      _save(() => {..._data, 'renderQualityMode': mode.name});

  Future<void> saveAdaptiveRendering(bool enabled) =>
      _save(() => {..._data, 'adaptiveRendering': enabled});

  /// Save the dialog's choices atomically; failed persistence applies none.
  /// Omitting [documentKey] preserves layout overrides. Providing a key sets
  /// its [rememberedViewMode], or clears its override when the mode is null.
  /// A non-null [serverUrl] sets the Server preference: empty turns it off,
  /// anything else must be a valid server and is stored as its origin.
  Future<void> savePreferences({
    required SplitOrientation splitOrientation,
    required UnitSystem unitSystem,
    String? defaultViewMode,
    String? documentKey,
    String? rememberedViewMode,
    String? serverUrl,
    RenderQualityMode? renderQualityMode,
    bool? adaptiveRendering,
  }) => _save(() {
    if (defaultViewMode != null &&
        !planViewModes.containsKey(defaultViewMode)) {
      throw const FormatException('Invalid default view mode');
    }
    final server = serverUrl?.trim();
    final data = {
      ..._data,
      'splitOrientation': splitOrientation.name,
      'unitSystem': unitSystem.name,
      if (defaultViewMode != null) 'defaultViewMode': defaultViewMode,
      if (server != null)
        'serverUrl': server.isEmpty ? '' : ServerEndpoint(server).canonical,
      if (renderQualityMode != null)
        'renderQualityMode': renderQualityMode.name,
      if (adaptiveRendering != null) 'adaptiveRendering': adaptiveRendering,
    };
    return documentKey == null || documentKey.isEmpty
        ? data
        : _withRememberedViewMode(data, documentKey, rememberedViewMode);
  });

  /// Sets or clears one layout's opt-in override. Null/empty keys do nothing;
  /// invalid modes throw. Updates share the ordered preference-write queue;
  /// failure leaves the prior value intact. Identical choices skip storage.
  Future<void> saveRememberedViewMode(String? documentKey, String? mode) async {
    if (documentKey == null || documentKey.isEmpty) return;
    await _save(() {
      if (mode != null && !planViewModes.containsKey(mode)) {
        throw const FormatException('Invalid remembered view mode');
      }
      if (_rememberedViewModes[documentKey] == mode) return null;
      return _withRememberedViewMode(_data, documentKey, mode);
    });
  }

  Map<String, Object?> _withRememberedViewMode(
    Map<String, Object?> data,
    String documentKey,
    String? mode,
  ) {
    if (mode != null && !planViewModes.containsKey(mode)) {
      throw const FormatException('Invalid remembered view mode');
    }
    final next = Map<String, String>.of(_rememberedViewModes)
      ..remove(documentKey);
    if (mode != null) next[documentKey] = mode;
    while (next.length > maxRememberedViewModes) {
      next.remove(next.keys.first);
    }
    return {...data, 'rememberedViewModes': next};
  }

  /// Remembers one document's last active level. The key is its document ID
  /// or the editor's local legacy-file key; null records nothing.
  /// Saving the same value again skips the write, so the hint must
  /// not churn the config file on every activation.
  ///
  /// Overwriting an entry moves it to the last (most recent) position; at
  /// [maxLastActiveLevels] entries the first (least recently touched)
  /// document's hint is dropped. This may throw exactly as the other savers
  /// do when the stored document is unwritable; the editor treats a failed
  /// hint as device-local and never fails the activation that triggered it.
  Future<void> saveParametricPreset(SavedParametricPreset preset) async {
    final normalized = SavedParametricPreset.fromJson(preset.toJson());
    if (normalized == null) {
      throw const FormatException('Invalid parametric preset');
    }
    await _save(() {
      if (_savedParametricPresets.any((p) => p.id == normalized.id)) {
        throw const FormatException('Duplicate parametric preset ID');
      }
      final next = [..._savedParametricPresets, normalized];
      while (next.length > maxSavedParametricPresets) {
        next.removeAt(0);
      }
      return {
        ..._data,
        'savedParametricPresets': [for (final p in next) p.toJson()],
      };
    });
  }

  Future<void> deleteParametricPreset(String presetId) async {
    await _save(() {
      final next = [
        for (final existing in _savedParametricPresets)
          if (existing.id != presetId) existing,
      ];
      if (next.length == _savedParametricPresets.length) return null;
      final copy = Map<String, Object?>.of(_data);
      if (next.isEmpty) {
        copy.remove('savedParametricPresets');
      } else {
        copy['savedParametricPresets'] = [for (final p in next) p.toJson()];
      }
      return copy;
    });
  }

  Future<void> saveLastActiveLevel(String? documentKey, String levelId) async {
    if (documentKey == null || documentKey.isEmpty || levelId.isEmpty) {
      return;
    }
    await _save(() {
      if (_lastActiveLevels[documentKey] == levelId) return null;
      final next = Map<String, String>.of(_lastActiveLevels)
        ..remove(documentKey)
        ..[documentKey] = levelId;
      while (next.length > maxLastActiveLevels) {
        next.remove(next.keys.first);
      }
      return {..._data, 'lastActiveLevels': next};
    });
  }

  // Build each update only after previous writes settle. Otherwise rapid
  // A -> B -> A activation or a simultaneous preference save loses updates.
  Future<void> _save(Map<String, Object?>? Function() update) {
    Future<void> writeUpdate() async {
      final data = update();
      if (data != null) await _write(data);
    }

    final previous = _pendingSave;
    final result = previous == null
        ? writeUpdate()
        : previous.then((_) => writeUpdate());
    late final Future<void> settled;
    void clearPending() {
      if (identical(_pendingSave, settled)) _pendingSave = null;
    }

    settled = result.then<void>(
      (_) => clearPending(),
      onError: (Object _) => clearPending(),
    );
    _pendingSave = settled;
    return result;
  }

  Future<void> _write(Map<String, Object?> data) async {
    if (!_writable) {
      throw const FormatException(
        'Repair the existing user config before saving preferences',
      );
    }
    final text = '${const JsonEncoder.withIndent('  ').convert(data)}\n';
    if (utf8.encode(text).length > 1024 * 1024)
      throw const FormatException('User config exceeds 1 MiB');
    await storage?.write(text);
    _data = data;
    final remembered = data['lastActiveLevels'];
    _lastActiveLevels = remembered is Map<String, String>
        ? Map<String, String>.of(remembered)
        : const {};
    final views = data['rememberedViewModes'];
    _rememberedViewModes = views is Map<String, String>
        ? Map<String, String>.of(views)
        : const {};
    final presetsRaw = data['savedParametricPresets'];
    if (presetsRaw is List) {
      final parsed = <SavedParametricPreset>[];
      for (final item in presetsRaw) {
        final p = SavedParametricPreset.fromJson(item);
        if (p != null) parsed.add(p);
      }
      _savedParametricPresets = List.unmodifiable(parsed);
    } else {
      _savedParametricPresets = const [];
    }
  }
}
