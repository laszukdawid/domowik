import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';

import 'asset_library.dart';
import 'catalog.dart';
import 'furnish_catalog.dart';
import 'measurement_units.dart';
import 'planner_theme.dart';
import 'user_config.dart' show SavedParametricPreset;

export 'furnish_catalog.dart'
    show
        ParametricArchetypeUiMeta,
        ParametricPresetOption,
        bookcasePresets,
        bookcaseSpec,
        cubeShelfPresets,
        cubeShelfSpec,
        dresserPresets,
        dresserSpec,
        nightstandPresets,
        nightstandSpec,
        parametricArchetypeMeta,
        parametricCatalogModels,
        sideboardPresets,
        sideboardSpec,
        wardrobePresets,
        wardrobeSpec;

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
      'shelves': '#C49A6A',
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
      'shelves': '#684730',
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
      'shelves': '#F2EFE9',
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
      'shelves': '#B3AEA4',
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
      'shelves': '#3E4248',
      'handles': '#C4A267',
    },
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
    this.savedPresets = const [],
    this.onApplySavedPreset,
    this.onSavePreset,
    this.onDeletePreset,
  });

  final AssetFootprint asset;
  final UnitSystem units;
  final bool disabled;
  final ValueChanged<Map<String, Object?>> onUpdateSpec;
  final ValueChanged<Map<String, String>> onApplyFinish;
  final VoidCallback onEditCustomColors;
  final VoidCallback onReplaceModel;
  final List<SavedParametricPreset> savedPresets;
  final ValueChanged<SavedParametricPreset>? onApplySavedPreset;
  final ValueChanged<String>? onSavePreset;
  final ValueChanged<String>? onDeletePreset;

  @override
  State<ParametricInspectorPanel> createState() =>
      _ParametricInspectorPanelState();
}

class _ParametricInspectorPanelState extends State<ParametricInspectorPanel> {
  final _widthController = TextEditingController();
  final _depthController = TextEditingController();
  final _heightController = TextEditingController();
  bool _customizeExpanded = false;
  int _dropdownRevision = 0;
  String? _dimError;

  Map<String, Object?> get _spec =>
      Map<String, Object?>.from(widget.asset.parametric ?? const {});

  String get _archetype => (_spec['archetype'] as String?) ?? 'wardrobe';

  ParametricArchetypeUiMeta get _meta =>
      parametricArchetypeMeta[_archetype] ??
      parametricArchetypeMeta['wardrobe']!;

  double _numField(String key, double fallback) =>
      (_spec[key] as num?)?.toDouble() ?? fallback;

  int _summaryInt(String key, int fallback) =>
      (widget.asset.parametricSummary?[key] as num?)?.toInt() ?? fallback;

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
      _numField('heightMm', widget.asset.heightMm ?? 1000),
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
    final meta = _meta;
    final curW = _numField('widthMm', widget.asset.widthMm);
    final curD = _numField('depthMm', widget.asset.depthMm);
    final curH = _numField('heightMm', widget.asset.heightMm ?? 1000);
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
    if (w < meta.minWidthMm ||
        w > meta.maxWidthMm ||
        d < meta.minDepthMm ||
        d > meta.maxDepthMm ||
        h < meta.minHeightMm ||
        h > meta.maxHeightMm) {
      setState(
        () => _dimError =
            'Bounds: W ${meta.minWidthMm.toInt()}–${meta.maxWidthMm.toInt()}, '
            'D ${meta.minDepthMm.toInt()}–${meta.maxDepthMm.toInt()}, '
            'H ${meta.minHeightMm.toInt()}–${meta.maxHeightMm.toInt()} mm.',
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
    // Force dropdown form fields to rebuild from authoritative persisted state
    // if the backend rejects this mutation (e.g. narrow sliding wardrobe).
    setState(() => _dropdownRevision++);
  }

  Future<void> _promptSavePreset() async {
    final onSave = widget.onSavePreset;
    if (onSave == null || widget.disabled) return;
    final initialName = widget.asset.name.trim().isNotEmpty
        ? widget.asset.name.trim()
        : _meta.name;
    final name = await showDialog<String>(
      context: context,
      builder: (_) => _SavePresetNameDialog(initialName: initialName),
    );
    if (name != null && name.isNotEmpty) {
      onSave(name);
    }
  }

  String _summaryLine() {
    switch (_archetype) {
      case 'wardrobe':
        final doors = widget.asset.parametricSummary?['resolvedDoors'];
        final mech = _spec['doorMechanism'] == 'sliding' ? 'Sliding' : 'Hinged';
        final drawers = (_spec['bottomDrawers'] as num?)?.toInt() ?? 0;
        return [
          if (doors != null) '$doors ${doors == 1 ? 'door' : 'doors'}',
          mech,
          if (drawers > 0) '$drawers ${drawers == 1 ? 'drawer' : 'drawers'}',
        ].join(' · ');
      case 'sideboard':
        final bays = _summaryInt('resolvedBays', 3);
        final layout = switch (_spec['layout']) {
          'centerOpen' => 'Center open',
          'drawersAndDoors' => 'Drawers & doors',
          _ => 'Doors',
        };
        return '$bays bays · $layout';
      case 'dresser':
        final rows = _summaryInt('resolvedRows', 3);
        final cols = _summaryInt('resolvedColumns', 1);
        final total = rows * cols;
        return '$total ${total == 1 ? 'drawer' : 'drawers'} ($rows × $cols)';
      case 'nightstand':
        final drawers = _summaryInt('resolvedDrawers', 1);
        final openShelf = (_spec['openShelf'] as bool?) ?? true;
        return [
          '$drawers ${drawers == 1 ? 'drawer' : 'drawers'}',
          if (openShelf) 'Open shelf',
        ].join(' · ');
      case 'bookcase':
        final shelves = _summaryInt('resolvedShelves', 5);
        final bays = _summaryInt('resolvedBays', 1);
        return '$shelves shelves · $bays ${bays == 1 ? 'bay' : 'bays'}';
      case 'cube-shelf':
        final cols = _summaryInt('resolvedColumns', 3);
        final rows = _summaryInt('resolvedRows', 2);
        return '$cols × $rows cubes';
      default:
        return _meta.name;
    }
  }

  List<Widget> _buildArchetypeControls() {
    final frontStyle = (_spec['frontStyle'] as String?) ?? 'shaker';
    final handleStyle = (_spec['handleStyle'] as String?) ?? 'bar';
    final baseStyle = (_spec['baseStyle'] as String?) ?? 'plinth';
    final detail = (_spec['detail'] as String?) ?? 'standard';

    Widget frontDropdown() => _dropdownRow<String>(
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
    );

    Widget handleDropdown() => _dropdownRow<String>(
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
    );

    Widget baseDropdown() => _dropdownRow<String>(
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
    );

    Widget detailDropdown() => _dropdownRow<String>(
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
    );

    Widget autoCountDropdown({
      required String field,
      required String label,
      required int resolved,
      required int min,
      required int max,
      required String singular,
      required String plural,
    }) {
      final raw = _spec[field] ?? 'auto';
      final Object value = raw is num ? raw.toInt().clamp(min, max) : 'auto';
      return _dropdownRow<Object>(
        label: label,
        value: value,
        disabled: widget.disabled,
        items: [
          DropdownMenuItem<Object>(
            value: 'auto',
            child: Text('Auto ($resolved)'),
          ),
          for (var n = min; n <= max; n++)
            DropdownMenuItem<Object>(
              value: n,
              child: Text('$n ${n == 1 ? singular : plural}'),
            ),
        ],
        onChanged: (v) {
          if (v != null) _patchSpec({field: v});
        },
      );
    }

    Widget toggleRow({
      required String keyName,
      required String label,
      required bool value,
      required ValueChanged<bool> onChanged,
    }) {
      return SwitchListTile(
        key: ValueKey(keyName),
        contentPadding: EdgeInsets.zero,
        dense: true,
        visualDensity: VisualDensity.compact,
        title: Text(label, style: const TextStyle(fontSize: 12.5)),
        value: value,
        onChanged: widget.disabled ? null : onChanged,
      );
    }

    switch (_archetype) {
      case 'wardrobe':
        final doorsRaw = _spec['doors'] ?? 'auto';
        final doorMechanism = (_spec['doorMechanism'] as String?) ?? 'hinged';
        final bottomDrawers = (_spec['bottomDrawers'] as num?)?.toInt() ?? 0;
        return [
          autoCountDropdown(
            field: 'doors',
            label: 'Doors',
            resolved: _summaryInt('resolvedDoors', 2),
            min: doorMechanism == 'sliding' ? 2 : 1,
            max: doorMechanism == 'sliding' ? 4 : 6,
            singular: 'door',
            plural: 'doors',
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
              if (v == 'sliding' &&
                  doorsRaw is num &&
                  (doorsRaw.toInt() < 2 || doorsRaw.toInt() > 4)) {
                patch['doors'] = 'auto';
              }
              _patchSpec(patch);
            },
          ),
          const SizedBox(height: 6),
          frontDropdown(),
          const SizedBox(height: 6),
          handleDropdown(),
          const SizedBox(height: 6),
          baseDropdown(),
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
          detailDropdown(),
        ];
      case 'sideboard':
        final layout = (_spec['layout'] as String?) ?? 'doors';
        return [
          autoCountDropdown(
            field: 'bays',
            label: 'Bays',
            resolved: _summaryInt('resolvedBays', 3),
            min: 2,
            max: 5,
            singular: 'bay',
            plural: 'bays',
          ),
          const SizedBox(height: 6),
          _dropdownRow<String>(
            label: 'Layout',
            value: layout,
            disabled: widget.disabled,
            items: const [
              DropdownMenuItem(value: 'doors', child: Text('All doors')),
              DropdownMenuItem(
                value: 'centerOpen',
                child: Text('Open media center'),
              ),
              DropdownMenuItem(
                value: 'drawersAndDoors',
                child: Text('Drawers & doors'),
              ),
            ],
            onChanged: (v) {
              if (v != null) _patchSpec({'layout': v});
            },
          ),
          const SizedBox(height: 6),
          frontDropdown(),
          const SizedBox(height: 6),
          handleDropdown(),
          const SizedBox(height: 6),
          baseDropdown(),
          const SizedBox(height: 6),
          detailDropdown(),
        ];
      case 'dresser':
        return [
          autoCountDropdown(
            field: 'rows',
            label: 'Drawer rows',
            resolved: _summaryInt('resolvedRows', 3),
            min: 1,
            max: 6,
            singular: 'row',
            plural: 'rows',
          ),
          const SizedBox(height: 6),
          autoCountDropdown(
            field: 'columns',
            label: 'Columns',
            resolved: _summaryInt('resolvedColumns', 1),
            min: 1,
            max: 3,
            singular: 'column',
            plural: 'columns',
          ),
          const SizedBox(height: 6),
          frontDropdown(),
          const SizedBox(height: 6),
          handleDropdown(),
          const SizedBox(height: 6),
          baseDropdown(),
          const SizedBox(height: 6),
          detailDropdown(),
        ];
      case 'nightstand':
        final openShelf = (_spec['openShelf'] as bool?) ?? true;
        return [
          autoCountDropdown(
            field: 'drawers',
            label: 'Drawers',
            resolved: _summaryInt('resolvedDrawers', 1),
            min: 1,
            max: 3,
            singular: 'drawer',
            plural: 'drawers',
          ),
          toggleRow(
            keyName: 'parametric-open-shelf',
            label: 'Open top shelf',
            value: openShelf,
            onChanged: (v) => _patchSpec({'openShelf': v}),
          ),
          const SizedBox(height: 4),
          frontDropdown(),
          const SizedBox(height: 6),
          handleDropdown(),
          const SizedBox(height: 6),
          baseDropdown(),
          const SizedBox(height: 6),
          detailDropdown(),
        ];
      case 'bookcase':
        final backPanel = (_spec['backPanel'] as bool?) ?? true;
        final decor = (_spec['decor'] as bool?) ?? true;
        return [
          autoCountDropdown(
            field: 'shelves',
            label: 'Shelves',
            resolved: _summaryInt('resolvedShelves', 5),
            min: 2,
            max: 8,
            singular: 'shelf',
            plural: 'shelves',
          ),
          const SizedBox(height: 6),
          autoCountDropdown(
            field: 'bays',
            label: 'Vertical bays',
            resolved: _summaryInt('resolvedBays', 1),
            min: 1,
            max: 4,
            singular: 'bay',
            plural: 'bays',
          ),
          toggleRow(
            keyName: 'parametric-back-panel',
            label: 'Back panel',
            value: backPanel,
            onChanged: (v) => _patchSpec({'backPanel': v}),
          ),
          toggleRow(
            keyName: 'parametric-decor',
            label: 'Decorative books',
            value: decor,
            onChanged: (v) => _patchSpec({'decor': v}),
          ),
          const SizedBox(height: 4),
          baseDropdown(),
          const SizedBox(height: 6),
          detailDropdown(),
        ];
      case 'cube-shelf':
        final backPanel = (_spec['backPanel'] as bool?) ?? false;
        return [
          autoCountDropdown(
            field: 'columns',
            label: 'Columns',
            resolved: _summaryInt('resolvedColumns', 3),
            min: 1,
            max: 6,
            singular: 'column',
            plural: 'columns',
          ),
          const SizedBox(height: 6),
          autoCountDropdown(
            field: 'rows',
            label: 'Rows',
            resolved: _summaryInt('resolvedRows', 2),
            min: 1,
            max: 6,
            singular: 'row',
            plural: 'rows',
          ),
          toggleRow(
            keyName: 'parametric-back-panel',
            label: 'Back panel',
            value: backPanel,
            onChanged: (v) => _patchSpec({'backPanel': v}),
          ),
          const SizedBox(height: 4),
          baseDropdown(),
          const SizedBox(height: 6),
          detailDropdown(),
        ];
      default:
        return [detailDropdown()];
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final preset = _spec['preset'] as String?;
    final unitSym = widget.units.lengthSymbol;
    final meta = _meta;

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
        Row(
          children: [
            Text('Presets', style: theme.textTheme.labelMedium),
            const Spacer(),
            if (widget.onSavePreset != null)
              TextButton.icon(
                key: const ValueKey('parametric-save-preset'),
                onPressed: widget.disabled ? null : _promptSavePreset,
                icon: const Icon(Icons.bookmark_add_outlined, size: 14),
                label: const Text('Save…', style: TextStyle(fontSize: 11.5)),
                style: TextButton.styleFrom(
                  visualDensity: VisualDensity.compact,
                  padding: const EdgeInsets.symmetric(horizontal: 6),
                ),
              ),
          ],
        ),
        const SizedBox(height: 4),
        Wrap(
          spacing: 4,
          runSpacing: 4,
          children: [
            for (final p in meta.presets)
              ChoiceChip(
                key: ValueKey('parametric-preset-${p.id}'),
                label: Text(p.label, style: const TextStyle(fontSize: 11.5)),
                selected: preset == p.id,
                visualDensity: VisualDensity.compact,
                onSelected: widget.disabled
                    ? null
                    : (_) => widget.onUpdateSpec(
                        Map<String, Object?>.from(p.spec),
                      ),
              ),
          ],
        ),
        if (widget.savedPresets
            .where((p) => p.archetype == _archetype)
            .isNotEmpty) ...[
          const SizedBox(height: 6),
          Text('Saved presets', style: theme.textTheme.labelSmall),
          const SizedBox(height: 4),
          Wrap(
            spacing: 4,
            runSpacing: 4,
            children: [
              for (final saved in widget.savedPresets.where(
                (p) => p.archetype == _archetype,
              ))
                InputChip(
                  key: ValueKey('saved-preset-${saved.id}'),
                  label: Text(
                    saved.name,
                    style: const TextStyle(fontSize: 11.5),
                  ),
                  deleteIcon: const Icon(Icons.close, size: 15),
                  visualDensity: VisualDensity.compact,
                  onPressed: widget.disabled
                      ? null
                      : () {
                          if (widget.onApplySavedPreset != null) {
                            widget.onApplySavedPreset!(saved);
                          } else {
                            widget.onUpdateSpec(
                              Map<String, Object?>.from(saved.spec),
                            );
                          }
                        },
                  onDeleted: widget.disabled || widget.onDeletePreset == null
                      ? null
                      : () => widget.onDeletePreset!(saved.id),
                ),
            ],
          ),
        ],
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
          onTap: () => setState(() => _customizeExpanded = !_customizeExpanded),
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 6),
            child: Row(
              children: [
                Icon(
                  _customizeExpanded ? Icons.expand_less : Icons.expand_more,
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
          ..._buildArchetypeControls(),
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
    final safeValue = items.any((item) => item.value == value)
        ? value
        : items.first.value;
    return DropdownButtonFormField<T>(
      key: ValueKey(
        'parametric-dropdown-$_archetype-$label-$safeValue-$_dropdownRevision',
      ),
      initialValue: safeValue,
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

class _SavePresetNameDialog extends StatefulWidget {
  const _SavePresetNameDialog({required this.initialName});

  final String initialName;

  @override
  State<_SavePresetNameDialog> createState() => _SavePresetNameDialogState();
}

class _SavePresetNameDialogState extends State<_SavePresetNameDialog> {
  late final TextEditingController _controller = TextEditingController(
    text: widget.initialName,
  );

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: const Text('Save custom preset'),
      content: TextField(
        key: const ValueKey('save-preset-name-input'),
        controller: _controller,
        autofocus: true,
        maxLength: 80,
        decoration: const InputDecoration(
          labelText: 'Preset name',
          hintText: 'e.g. Hallway Walnut Wardrobe',
          border: OutlineInputBorder(),
        ),
        onSubmitted: (v) => Navigator.pop(context, v.trim()),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('Cancel'),
        ),
        FilledButton(
          key: const ValueKey('confirm-save-preset'),
          onPressed: () => Navigator.pop(context, _controller.text.trim()),
          child: const Text('Save'),
        ),
      ],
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
  String _selectedArchetype = 'wardrobe';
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
    final currentArchetype = widget.asset.parametric?['archetype'] as String?;
    if (currentArchetype != null &&
        parametricArchetypeMeta.containsKey(currentArchetype)) {
      _selectedArchetype = currentArchetype;
    }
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

  ParametricArchetypeUiMeta get _selectedMeta =>
      parametricArchetypeMeta[_selectedArchetype] ??
      parametricArchetypeMeta['wardrobe']!;

  Map<String, Object?> _matchedParametricSpec() {
    final meta = _selectedMeta;
    return meta.specMatchedToDimensions(
      widget.asset.widthMm,
      widget.asset.depthMm,
      widget.asset.heightMm ??
          ((meta.defaultSpec['heightMm'] as num?)?.toDouble() ?? 1000.0),
    );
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
    final matchedSpec = _matchedParametricSpec();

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
                DropdownButtonFormField<String>(
                  key: const ValueKey('replace-parametric-archetype'),
                  initialValue: _selectedArchetype,
                  isExpanded: true,
                  decoration: const InputDecoration(
                    labelText: 'Parametric type',
                    isDense: true,
                    border: OutlineInputBorder(),
                  ),
                  items: [
                    for (final meta in parametricArchetypeMeta.values)
                      DropdownMenuItem(value: meta.id, child: Text(meta.name)),
                  ],
                  onChanged: (v) {
                    if (v != null) setState(() => _selectedArchetype = v);
                  },
                ),
                const SizedBox(height: 8),
                Text(
                  'Pre-sized to '
                  '${units.length((matchedSpec['widthMm'] as num).toDouble())} × '
                  '${units.length((matchedSpec['depthMm'] as num).toDouble())} × '
                  '${units.length((matchedSpec['heightMm'] as num).toDouble())}',
                  style: Theme.of(context).textTheme.bodySmall,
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
                        spec: matchedSpec,
                        rotationDeltaDeg: rot,
                        displayName: _selectedMeta.name,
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
