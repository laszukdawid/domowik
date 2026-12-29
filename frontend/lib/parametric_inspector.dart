import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';

import 'asset_library.dart';
import 'catalog.dart';
import 'measurement_units.dart';
import 'planner_theme.dart';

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

/// Curated one-click finish swatch for parametric furniture.
class ParametricFinishSwatch {
  const ParametricFinishSwatch({
    required this.id,
    required this.label,
    required this.swatchColor,
    required this.materialColors,
  });

  final String id;
  final String label;
  final Color swatchColor;
  final Map<String, String> materialColors;
}

const List<ParametricFinishSwatch> parametricFinishSwatches = [
  ParametricFinishSwatch(
    id: 'oak',
    label: 'Oak',
    swatchColor: Color(0xFFC29B6B),
    materialColors: {
      'frame': '#B88D5C',
      'doors': '#C9A172',
      'drawers': '#C49A6A',
      'handles': '#423E3B',
    },
  ),
  ParametricFinishSwatch(
    id: 'walnut',
    label: 'Walnut',
    swatchColor: Color(0xFF6B4C35),
    materialColors: {
      'frame': '#5D402C',
      'doors': '#704E36',
      'drawers': '#684730',
      'handles': '#B69358',
    },
  ),
  ParametricFinishSwatch(
    id: 'white',
    label: 'White',
    swatchColor: Color(0xFFF2F0EA),
    materialColors: {
      'frame': '#EFECE6',
      'doors': '#F5F3EE',
      'drawers': '#F2EFE9',
      'handles': '#565A60',
    },
  ),
  ParametricFinishSwatch(
    id: 'warm-gray',
    label: 'Warm Gray',
    swatchColor: Color(0xFFB5B0A6),
    materialColors: {
      'frame': '#A8A298',
      'doors': '#BDB8AE',
      'drawers': '#B3AEA4',
      'handles': '#3F4247',
    },
  ),
  ParametricFinishSwatch(
    id: 'charcoal',
    label: 'Charcoal',
    swatchColor: Color(0xFF3E4248),
    materialColors: {
      'frame': '#35383E',
      'doors': '#43474E',
      'drawers': '#3E4248',
      'handles': '#C4A267',
    },
  ),
];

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

/// Built-in parametric cards shown in the Furnish catalog.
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
      'sliding wardrobe',
      'storage',
      'parametric',
    ],
  ),
];

/// Progressive-disclosure inspector for a selected parametric furniture item.
class ParametricInspectorPanel extends StatefulWidget {
  const ParametricInspectorPanel({
    super.key,
    required this.asset,
    required this.units,
    required this.disabled,
    required this.onUpdateSpec,
    required this.onApplyFinish,
    required this.onEditCustomColors,
    required this.onReplaceModel,
  });

  final AssetFootprint asset;
  final UnitSystem units;
  final bool disabled;
  final ValueChanged<Map<String, Object?>> onUpdateSpec;
  final ValueChanged<Map<String, String>> onApplyFinish;
  final VoidCallback onEditCustomColors;
  final VoidCallback onReplaceModel;

  @override
  State<ParametricInspectorPanel> createState() =>
      _ParametricInspectorPanelState();
}

class _ParametricInspectorPanelState extends State<ParametricInspectorPanel> {
  final _widthController = TextEditingController();
  final _depthController = TextEditingController();
  final _heightController = TextEditingController();
  bool _customizeExpanded = false;
  String? _dimError;

  Map<String, Object?> get _spec =>
      Map<String, Object?>.from(widget.asset.parametric ?? const {});

  double _numField(String key, double fallback) =>
      (_spec[key] as num?)?.toDouble() ?? fallback;

  @override
  void initState() {
    super.initState();
    _syncControllers();
  }

  @override
  void didUpdateWidget(covariant ParametricInspectorPanel oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.asset.id != widget.asset.id ||
        oldWidget.asset.renderKey != widget.asset.renderKey ||
        oldWidget.units != widget.units) {
      _syncControllers();
    }
  }

  void _syncControllers() {
    _widthController.text = widget.units.editLength(
      _numField('widthMm', widget.asset.widthMm),
    );
    _depthController.text = widget.units.editLength(
      _numField('depthMm', widget.asset.depthMm),
    );
    _heightController.text = widget.units.editLength(
      _numField('heightMm', widget.asset.heightMm ?? 2100),
    );
    _dimError = null;
  }

  @override
  void dispose() {
    _widthController.dispose();
    _depthController.dispose();
    _heightController.dispose();
    super.dispose();
  }

  void _commitDimensions() {
    final curW = _numField('widthMm', widget.asset.widthMm);
    final curD = _numField('depthMm', widget.asset.depthMm);
    final curH = _numField('heightMm', widget.asset.heightMm ?? 2100);
    final w = widget.units.parseLength(_widthController.text, originalMm: curW);
    final d = widget.units.parseLength(_depthController.text, originalMm: curD);
    final h = widget.units.parseLength(
      _heightController.text,
      originalMm: curH,
    );
    if (w == null || d == null || h == null) {
      setState(() => _dimError = 'Enter numeric dimensions.');
      return;
    }
    if (w < 350 || w > 4200 || d < 300 || d > 900 || h < 900 || h > 3000) {
      setState(
        () => _dimError =
            'Bounds: W 350–4200, D 300–900, H 900–3000 mm.',
      );
      return;
    }
    setState(() => _dimError = null);
    if ((w - curW).abs() < 0.01 &&
        (d - curD).abs() < 0.01 &&
        (h - curH).abs() < 0.01) {
      return;
    }
    final next = _spec;
    next['widthMm'] = w.roundToDouble();
    next['depthMm'] = d.roundToDouble();
    next['heightMm'] = h.roundToDouble();
    next.remove('preset');
    widget.onUpdateSpec(next);
  }

  void _patchSpec(Map<String, Object?> changes, {bool clearPreset = true}) {
    final next = _spec;
    if (clearPreset) next.remove('preset');
    next.addAll(changes);
    widget.onUpdateSpec(next);
  }

  String _summaryLine() {
    final summary = widget.asset.parametricSummary;
    final doors = summary?['resolvedDoors'];
    final mech = _spec['doorMechanism'] == 'sliding' ? 'Sliding' : 'Hinged';
    final drawers = (_spec['bottomDrawers'] as num?)?.toInt() ?? 0;
    final parts = <String>[
      if (doors != null) '$doors ${doors == 1 ? 'door' : 'doors'}',
      mech,
      if (drawers > 0) '$drawers ${drawers == 1 ? 'drawer' : 'drawers'}',
    ];
    return parts.join(' · ');
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final preset = _spec['preset'] as String?;
    final resolvedDoors =
        (widget.asset.parametricSummary?['resolvedDoors'] as num?)?.toInt() ??
        2;
    final doorsRaw = _spec['doors'] ?? 'auto';
    final doorMechanism = (_spec['doorMechanism'] as String?) ?? 'hinged';
    final frontStyle = (_spec['frontStyle'] as String?) ?? 'shaker';
    final handleStyle = (_spec['handleStyle'] as String?) ?? 'bar';
    final baseStyle = (_spec['baseStyle'] as String?) ?? 'plinth';
    final bottomDrawers = (_spec['bottomDrawers'] as num?)?.toInt() ?? 0;
    final detail = (_spec['detail'] as String?) ?? 'standard';
    final unitSym = widget.units.lengthSymbol;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
              decoration: BoxDecoration(
                color: PlannerColors.primarySubtle,
                borderRadius: BorderRadius.circular(999),
              ),
              child: const Text(
                'Parametric',
                style: TextStyle(
                  fontSize: 10.5,
                  fontWeight: FontWeight.w700,
                  color: PlannerColors.primarySubtleInk,
                ),
              ),
            ),
            const SizedBox(width: 6),
            Expanded(
              child: Text(
                _summaryLine(),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: theme.textTheme.bodySmall,
              ),
            ),
          ],
        ),
        const SizedBox(height: 8),
        Text('Presets', style: theme.textTheme.labelMedium),
        const SizedBox(height: 4),
        Wrap(
          spacing: 4,
          runSpacing: 4,
          children: [
            for (final p in wardrobePresets)
              ChoiceChip(
                key: ValueKey('parametric-preset-${p.id}'),
                label: Text(p.label, style: const TextStyle(fontSize: 11.5)),
                selected: preset == p.id,
                visualDensity: VisualDensity.compact,
                onSelected: widget.disabled
                    ? null
                    : (_) => widget.onUpdateSpec(Map<String, Object?>.from(p.spec)),
              ),
          ],
        ),
        const SizedBox(height: 10),
        Text('Dimensions ($unitSym)', style: theme.textTheme.labelMedium),
        const SizedBox(height: 4),
        Row(
          children: [
            Expanded(
              child: _dimField(
                key: const ValueKey('parametric-width'),
                controller: _widthController,
                label: 'W',
                enabled: !widget.disabled,
                onCommit: _commitDimensions,
              ),
            ),
            const SizedBox(width: 6),
            Expanded(
              child: _dimField(
                key: const ValueKey('parametric-depth'),
                controller: _depthController,
                label: 'D',
                enabled: !widget.disabled,
                onCommit: _commitDimensions,
              ),
            ),
            const SizedBox(width: 6),
            Expanded(
              child: _dimField(
                key: const ValueKey('parametric-height'),
                controller: _heightController,
                label: 'H',
                enabled: !widget.disabled,
                onCommit: _commitDimensions,
              ),
            ),
          ],
        ),
        if (_dimError != null) ...[
          const SizedBox(height: 4),
          Text(
            _dimError!,
            style: theme.textTheme.bodySmall?.copyWith(
              color: theme.colorScheme.error,
            ),
          ),
        ],
        const SizedBox(height: 10),
        Row(
          children: [
            Text('Finish', style: theme.textTheme.labelMedium),
            const Spacer(),
            TextButton(
              key: const ValueKey('parametric-custom-colors'),
              onPressed: widget.disabled ? null : widget.onEditCustomColors,
              style: TextButton.styleFrom(
                visualDensity: VisualDensity.compact,
                padding: const EdgeInsets.symmetric(horizontal: 6),
              ),
              child: const Text('Custom…', style: TextStyle(fontSize: 11.5)),
            ),
          ],
        ),
        Wrap(
          spacing: 6,
          runSpacing: 6,
          children: [
            for (final swatch in parametricFinishSwatches)
              Tooltip(
                message: swatch.label,
                child: InkWell(
                  key: ValueKey('parametric-finish-${swatch.id}'),
                  borderRadius: BorderRadius.circular(999),
                  onTap: widget.disabled
                      ? null
                      : () => widget.onApplyFinish(swatch.materialColors),
                  child: Container(
                    width: 24,
                    height: 24,
                    decoration: BoxDecoration(
                      color: swatch.swatchColor,
                      shape: BoxShape.circle,
                      border: Border.all(color: Colors.black26, width: 1.2),
                    ),
                  ),
                ),
              ),
            if (widget.asset.materialColors.isNotEmpty)
              Tooltip(
                message: 'Reset to default finish',
                child: InkWell(
                  key: const ValueKey('parametric-finish-reset'),
                  borderRadius: BorderRadius.circular(999),
                  onTap: widget.disabled
                      ? null
                      : () => widget.onApplyFinish(const {}),
                  child: const SizedBox(
                    width: 24,
                    height: 24,
                    child: Icon(Icons.refresh, size: 16),
                  ),
                ),
              ),
          ],
        ),
        const SizedBox(height: 8),
        InkWell(
          key: const ValueKey('parametric-customize-toggle'),
          borderRadius: BorderRadius.circular(6),
          onTap: () =>
              setState(() => _customizeExpanded = !_customizeExpanded),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 6),
            child: Row(
              children: [
                Icon(
                  _customizeExpanded
                      ? Icons.expand_less
                      : Icons.expand_more,
                  size: 18,
                ),
                const SizedBox(width: 4),
                Text(
                  'Customize details',
                  style: theme.textTheme.labelMedium?.copyWith(
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ],
            ),
          ),
        ),
        if (_customizeExpanded) ...[
          const SizedBox(height: 4),
          _dropdownRow<Object>(
            label: 'Doors',
            value: doorsRaw is num ? doorsRaw.toInt() : 'auto',
            disabled: widget.disabled,
            items: [
              DropdownMenuItem<Object>(
                value: 'auto',
                child: Text('Auto ($resolvedDoors)'),
              ),
              for (var n = 1; n <= 6; n++)
                DropdownMenuItem<Object>(
                  value: n,
                  child: Text('$n ${n == 1 ? 'door' : 'doors'}'),
                ),
            ],
            onChanged: (v) {
              if (v != null) _patchSpec({'doors': v});
            },
          ),
          const SizedBox(height: 6),
          _dropdownRow<String>(
            label: 'Door style',
            value: doorMechanism,
            disabled: widget.disabled,
            items: const [
              DropdownMenuItem(value: 'hinged', child: Text('Hinged')),
              DropdownMenuItem(value: 'sliding', child: Text('Sliding')),
            ],
            onChanged: (v) {
              if (v == null) return;
              final patch = <String, Object?>{'doorMechanism': v};
              if (v == 'sliding' && doorsRaw is num && doorsRaw.toInt() < 2) {
                patch['doors'] = 'auto';
              }
              _patchSpec(patch);
            },
          ),
          const SizedBox(height: 6),
          _dropdownRow<String>(
            label: 'Front style',
            value: frontStyle,
            disabled: widget.disabled,
            items: const [
              DropdownMenuItem(value: 'shaker', child: Text('Shaker')),
              DropdownMenuItem(value: 'flat', child: Text('Flat')),
              DropdownMenuItem(value: 'louvered', child: Text('Louvered')),
            ],
            onChanged: (v) {
              if (v != null) _patchSpec({'frontStyle': v});
            },
          ),
          const SizedBox(height: 6),
          _dropdownRow<String>(
            label: 'Handles',
            value: handleStyle,
            disabled: widget.disabled,
            items: const [
              DropdownMenuItem(value: 'bar', child: Text('Bar')),
              DropdownMenuItem(value: 'knob', child: Text('Knob')),
              DropdownMenuItem(value: 'recessed', child: Text('Recessed')),
              DropdownMenuItem(value: 'none', child: Text('None')),
            ],
            onChanged: (v) {
              if (v != null) _patchSpec({'handleStyle': v});
            },
          ),
          const SizedBox(height: 6),
          _dropdownRow<String>(
            label: 'Base',
            value: baseStyle,
            disabled: widget.disabled,
            items: const [
              DropdownMenuItem(value: 'plinth', child: Text('Plinth')),
              DropdownMenuItem(value: 'legs', child: Text('Legs')),
              DropdownMenuItem(value: 'floor', child: Text('Floor')),
            ],
            onChanged: (v) {
              if (v != null) _patchSpec({'baseStyle': v});
            },
          ),
          const SizedBox(height: 6),
          _dropdownRow<int>(
            label: 'Bottom drawers',
            value: bottomDrawers,
            disabled: widget.disabled,
            items: const [
              DropdownMenuItem(value: 0, child: Text('None')),
              DropdownMenuItem(value: 1, child: Text('1 drawer')),
              DropdownMenuItem(value: 2, child: Text('2 drawers')),
              DropdownMenuItem(value: 3, child: Text('3 drawers')),
            ],
            onChanged: (v) {
              if (v != null) _patchSpec({'bottomDrawers': v});
            },
          ),
          const SizedBox(height: 6),
          _dropdownRow<String>(
            label: 'Detail',
            value: detail,
            disabled: widget.disabled,
            items: const [
              DropdownMenuItem(value: 'simple', child: Text('Simple')),
              DropdownMenuItem(value: 'standard', child: Text('Standard')),
              DropdownMenuItem(value: 'detailed', child: Text('Detailed')),
            ],
            onChanged: (v) {
              if (v != null) _patchSpec({'detail': v});
            },
          ),
        ],
        const SizedBox(height: 8),
        OutlinedButton.icon(
          key: const ValueKey('replace-asset-model'),
          onPressed: widget.disabled ? null : widget.onReplaceModel,
          icon: const Icon(Icons.swap_horiz, size: 18),
          label: const Text('Replace model…'),
        ),
      ],
    );
  }

  Widget _dimField({
    required Key key,
    required TextEditingController controller,
    required String label,
    required bool enabled,
    required VoidCallback onCommit,
  }) {
    return TextField(
      key: key,
      controller: controller,
      enabled: enabled,
      keyboardType: const TextInputType.numberWithOptions(decimal: true),
      style: const TextStyle(fontSize: 12),
      decoration: InputDecoration(
        labelText: label,
        isDense: true,
        contentPadding: const EdgeInsets.symmetric(horizontal: 8, vertical: 8),
        border: const OutlineInputBorder(),
      ),
      onSubmitted: (_) => onCommit(),
      onEditingComplete: onCommit,
    );
  }

  Widget _dropdownRow<T>({
    required String label,
    required T value,
    required bool disabled,
    required List<DropdownMenuItem<T>> items,
    required ValueChanged<T?> onChanged,
  }) {
    return DropdownButtonFormField<T>(
      initialValue: value,
      isExpanded: true,
      decoration: InputDecoration(
        labelText: label,
        isDense: true,
        contentPadding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
        border: const OutlineInputBorder(),
      ),
      items: items,
      onChanged: disabled ? null : onChanged,
    );
  }
}

/// Choice returned by [ReplaceAssetDialog] for atomic source replacement.
///
/// Any newly picked model bytes are staged here rather than imported into the
/// plan while the dialog is open, so cancelling never mutates or dirties the plan.
class ReplaceAssetRequest {
  const ReplaceAssetRequest({
    required this.targetKind,
    this.digest,
    this.file,
    this.sourceDirectory,
    this.stagedFileName,
    this.stagedBytes,
    this.catalogModel,
    this.spec,
    this.sizing = 'keepCurrent',
    this.rotationDeltaDeg = 0.0,
    this.displayName,
  });

  /// `'model'` or `'parametric'`.
  final String targetKind;
  final String? digest;
  final String? file;
  final String? sourceDirectory;
  final String? stagedFileName;
  final Uint8List? stagedBytes;
  final CatalogModel? catalogModel;
  final Map<String, Object?>? spec;
  final String sizing;
  final double rotationDeltaDeg;
  final String? displayName;
}

/// Modal dialog for replacing an asset's source atomically between parametric and GLB/USD/OBJ models.
class ReplaceAssetDialog extends StatefulWidget {
  const ReplaceAssetDialog({
    super.key,
    required this.asset,
    required this.units,
    required this.embeddedModels,
    this.catalogModels = const [],
    this.directories = const [],
    this.onPickModelFile,
  });

  final AssetFootprint asset;
  final UnitSystem units;
  final List<LibraryModel> embeddedModels;
  final List<LibraryModel> catalogModels;
  final List<String> directories;

  /// Picks a single 3D model file without mutating the plan. Null on hosts
  /// that use attached directories instead of single-file upload pickers.
  final Future<(String, Uint8List)?> Function()? onPickModelFile;

  @override
  State<ReplaceAssetDialog> createState() => _ReplaceAssetDialogState();
}

class _ReplaceAssetDialogState extends State<ReplaceAssetDialog> {
  late String _tab;
  List<LibraryModel> _directoryModels = const [];
  bool _scanningDirs = false;
  LibraryModel? _selectedModel;
  String? _stagedFileName;
  Uint8List? _stagedBytes;
  String _sizing = 'keepCurrent';
  double _rotationDeltaDeg = 0.0;
  bool _picking = false;
  String? _error;

  bool get _isWallAttached => widget.asset.attachment?['kind'] == 'wall';

  List<LibraryModel> get _availableModels {
    final seenDigests = <String>{};
    final list = <LibraryModel>[];
    for (final m in widget.embeddedModels) {
      if (m.digest != null) seenDigests.add(m.digest!);
      list.add(m);
    }
    list.addAll(_directoryModels);
    for (final m in widget.catalogModels) {
      if (m.isParametric) continue;
      if (m.digest != null && seenDigests.contains(m.digest)) continue;
      list.add(m);
    }
    return list;
  }

  @override
  void initState() {
    super.initState();
    _tab = widget.asset.isParametric ? 'model' : 'parametric';
    final initial = _availableModels;
    if (initial.isNotEmpty) {
      _selectedModel = initial.first;
    }
    if (widget.directories.isNotEmpty) {
      _scanDirectories();
    }
  }

  Future<void> _scanDirectories() async {
    setState(() => _scanningDirs = true);
    try {
      final result = await scanAssetDirectories(widget.directories);
      if (!mounted) return;
      setState(() {
        _directoryModels = result.models;
        _selectedModel ??= _availableModels.firstOrNull;
      });
    } catch (_) {
      // Directory scan errors are non-fatal; embedded/catalog models remain usable.
    } finally {
      if (mounted) setState(() => _scanningDirs = false);
    }
  }

  Future<void> _pickFile() async {
    final picker = widget.onPickModelFile;
    if (picker == null || _picking) return;
    setState(() {
      _picking = true;
      _error = null;
    });
    try {
      final picked = await picker();
      if (!mounted || picked == null) return;
      final (name, bytes) = picked;
      setState(() {
        _stagedFileName = name;
        _stagedBytes = bytes;
        _selectedModel = null;
      });
    } catch (e) {
      if (mounted) setState(() => _error = 'Could not read model file: $e');
    } finally {
      if (mounted) setState(() => _picking = false);
    }
  }

  Map<String, Object?> _matchedWardrobeSpec() {
    final w = widget.asset.widthMm.clamp(350.0, 4200.0).roundToDouble();
    final d = widget.asset.depthMm.clamp(300.0, 900.0).roundToDouble();
    final h = (widget.asset.heightMm ?? 2100.0)
        .clamp(900.0, 3000.0)
        .roundToDouble();
    return wardrobeSpec(widthMm: w, depthMm: d, heightMm: h);
  }

  @override
  Widget build(BuildContext context) {
    final units = widget.units;
    final models = _availableModels;
    final hasModelSelection = _stagedBytes != null || _selectedModel != null;
    final canSubmit = _tab == 'parametric' || hasModelSelection;
    final currentSize =
        '${units.length(widget.asset.widthMm)} × ${units.length(widget.asset.depthMm)}'
        '${widget.asset.heightMm != null ? ' × ${units.length(widget.asset.heightMm!)}' : ''}';

    return AlertDialog(
      title: Text('Replace ${widget.asset.name}'),
      content: SizedBox(
        width: 460,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text(
                'Keep position, level, and wall attachment while swapping the 3D source in one undoable step. Current size: $currentSize.',
                style: Theme.of(context).textTheme.bodySmall,
              ),
              const SizedBox(height: 12),
              SegmentedButton<String>(
                segments: const [
                  ButtonSegment(
                    value: 'model',
                    icon: Icon(Icons.view_in_ar_outlined, size: 16),
                    label: Text('3D Model'),
                  ),
                  ButtonSegment(
                    value: 'parametric',
                    icon: Icon(Icons.tune, size: 16),
                    label: Text('Parametric'),
                  ),
                ],
                selected: {_tab},
                onSelectionChanged: (s) => setState(() => _tab = s.single),
              ),
              const SizedBox(height: 12),
              if (_tab == 'model') ...[
                if (widget.onPickModelFile != null)
                  FilledButton.tonalIcon(
                    key: const ValueKey('replace-upload-model'),
                    onPressed: _picking ? null : _pickFile,
                    icon: _picking
                        ? const SizedBox(
                            width: 14,
                            height: 14,
                            child: CircularProgressIndicator(strokeWidth: 2),
                          )
                        : const Icon(Icons.upload_file),
                    label: Text(
                      _stagedFileName != null
                          ? 'Selected: $_stagedFileName (change…)'
                          : 'Choose 3D model file…',
                    ),
                  ),
                if (_error != null) ...[
                  const SizedBox(height: 6),
                  Text(
                    _error!,
                    style: TextStyle(
                      fontSize: 12,
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ],
                const SizedBox(height: 10),
                if (_scanningDirs && models.isEmpty)
                  const Center(
                    child: Padding(
                      padding: EdgeInsets.all(12),
                      child: SizedBox(
                        width: 20,
                        height: 20,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      ),
                    ),
                  )
                else if (models.isEmpty && _stagedBytes == null)
                  Text(
                    widget.onPickModelFile != null
                        ? 'No 3D models embedded in this plan yet. Choose a GLB, USD/USDZ, OBJ, or ZIP file above.'
                        : 'No 3D models found in this plan or attached directories. Attach a model folder in Plan asset library first.',
                    style: Theme.of(context).textTheme.bodySmall,
                  )
                else if (models.isNotEmpty)
                  ConstrainedBox(
                    constraints: const BoxConstraints(maxHeight: 160),
                    child: ListView.builder(
                      shrinkWrap: true,
                      itemCount: models.length,
                      itemBuilder: (_, i) {
                        final m = models[i];
                        final selected =
                            _stagedBytes == null &&
                            identical(m, _selectedModel);
                        return ListTile(
                          dense: true,
                          selected: selected,
                          leading: Icon(
                            selected
                                ? Icons.radio_button_checked
                                : Icons.radio_button_unchecked,
                            size: 18,
                          ),
                          title: Text(
                            m.name,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                          ),
                          subtitle: m.file != null
                              ? Text(
                                  m.file!,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                )
                              : m.catalog != null
                              ? Text(
                                  'Catalog · ${m.catalog!.category}',
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                )
                              : const Text('Embedded in plan'),
                          onTap: () => setState(() {
                            _stagedFileName = null;
                            _stagedBytes = null;
                            _selectedModel = m;
                          }),
                        );
                      },
                    ),
                  ),
                const SizedBox(height: 10),
                DropdownButtonFormField<String>(
                  initialValue: _sizing,
                  isExpanded: true,
                  decoration: const InputDecoration(
                    labelText: 'Sizing mode',
                    isDense: true,
                    border: OutlineInputBorder(),
                  ),
                  items: const [
                    DropdownMenuItem(
                      value: 'keepCurrent',
                      child: Text('Keep current size'),
                    ),
                    DropdownMenuItem(
                      value: 'useModelSize',
                      child: Text('Use imported model size'),
                    ),
                    DropdownMenuItem(
                      value: 'fitWithinCurrent',
                      child: Text('Fit proportionally inside current size'),
                    ),
                  ],
                  onChanged: (v) {
                    if (v != null) setState(() => _sizing = v);
                  },
                ),
              ] else ...[
                ListTile(
                  dense: true,
                  leading: const Icon(Icons.door_sliding_outlined),
                  title: const Text('Parametric Wardrobe'),
                  subtitle: Text(
                    'Pre-sized to ${units.length(widget.asset.widthMm.clamp(350.0, 4200.0))} × '
                    '${units.length(widget.asset.depthMm.clamp(300.0, 900.0))} × '
                    '${units.length((widget.asset.heightMm ?? 2100.0).clamp(900.0, 3000.0))}',
                  ),
                ),
              ],
              if (!_isWallAttached) ...[
                const SizedBox(height: 10),
                Wrap(
                  crossAxisAlignment: WrapCrossAlignment.center,
                  spacing: 6,
                  runSpacing: 4,
                  children: [
                    Text(
                      'Front rotation adjust:',
                      style: Theme.of(context).textTheme.bodySmall,
                    ),
                    for (final deg in const [0.0, 90.0, 180.0, -90.0])
                      ChoiceChip(
                        label: Text(
                          deg == 0
                              ? '0°'
                              : '${deg > 0 ? '+' : ''}${deg.toInt()}°',
                          style: const TextStyle(fontSize: 11),
                        ),
                        selected: _rotationDeltaDeg == deg,
                        visualDensity: VisualDensity.compact,
                        onSelected: (_) =>
                            setState(() => _rotationDeltaDeg = deg),
                      ),
                  ],
                ),
              ],
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('Cancel'),
        ),
        FilledButton(
          key: const ValueKey('confirm-replace-asset'),
          onPressed: !canSubmit
              ? null
              : () {
                  final rot = _isWallAttached ? 0.0 : _rotationDeltaDeg;
                  if (_tab == 'model') {
                    if (_stagedBytes != null && _stagedFileName != null) {
                      Navigator.pop(
                        context,
                        ReplaceAssetRequest(
                          targetKind: 'model',
                          stagedFileName: _stagedFileName,
                          stagedBytes: _stagedBytes,
                          sizing: _sizing,
                          rotationDeltaDeg: rot,
                          displayName: _stagedFileName!.replaceFirst(
                            RegExp(r'\.[^./\\]+$'),
                            '',
                          ),
                        ),
                      );
                    } else if (_selectedModel case final m?) {
                      Navigator.pop(
                        context,
                        ReplaceAssetRequest(
                          targetKind: 'model',
                          digest: m.file == null ? m.digest : null,
                          file: m.file,
                          sourceDirectory: m.sourceDirectory,
                          catalogModel: m.catalog,
                          sizing: _sizing,
                          rotationDeltaDeg: rot,
                          displayName: m.name,
                        ),
                      );
                    }
                  } else {
                    Navigator.pop(
                      context,
                      ReplaceAssetRequest(
                        targetKind: 'parametric',
                        spec: _matchedWardrobeSpec(),
                        rotationDeltaDeg: rot,
                        displayName: 'Wardrobe',
                      ),
                    );
                  }
                },
          child: const Text('Replace'),
        ),
      ],
    );
  }
}
