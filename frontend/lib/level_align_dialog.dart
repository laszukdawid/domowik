import 'dart:convert';

import 'package:flutter/material.dart';

import 'core/domowik_core.dart';
import 'plan_painter.dart';

/// Decoded read-only response from `domowik_plan_align_level_preview` (ABI 30).
@immutable
class AlignLevelPreviewModel {
  const AlignLevelPreviewModel({
    required this.valid,
    required this.movingLevelId,
    required this.referenceLevelId,
    required this.dxMm,
    required this.dyMm,
    required this.rotationDeg,
    required this.anchorAResidualMm,
    required this.anchorBResidualMm,
    required this.maxAnchorResidualMm,
    required this.movingSpanMm,
    required this.referenceSpanMm,
    required this.spanDiffMm,
    required this.spanDiffPct,
    required this.currentElevationMm,
    required this.referenceElevationMm,
    required this.suggestedElevationDeltaMm,
    required this.appliedElevationMm,
    required this.affectedWalls,
    required this.affectedAssets,
    this.scaleMismatchWarning,
    this.stairClearanceWarnings = const [],
    this.joinPreservationNote,
    this.error,
  });

  final bool valid;
  final String movingLevelId;
  final String referenceLevelId;
  final double dxMm;
  final double dyMm;
  final double rotationDeg;
  final double anchorAResidualMm;
  final double anchorBResidualMm;
  final double maxAnchorResidualMm;
  final double movingSpanMm;
  final double referenceSpanMm;
  final double spanDiffMm;
  final double spanDiffPct;
  final double currentElevationMm;
  final double referenceElevationMm;
  final double suggestedElevationDeltaMm;
  final double appliedElevationMm;
  final int affectedWalls;
  final int affectedAssets;
  final String? scaleMismatchWarning;
  final List<String> stairClearanceWarnings;
  final String? joinPreservationNote;
  final String? error;

  static AlignLevelPreviewModel fromJson(Map<String, Object?> j) {
    final counts = j['affectedCounts'];
    final walls = counts is Map && counts['walls'] is num
        ? (counts['walls'] as num).toInt()
        : 0;
    final assets = counts is Map && counts['assetInstances'] is num
        ? (counts['assetInstances'] as num).toInt()
        : 0;
    final stairWarns = <String>[];
    if (j['stairClearanceWarnings'] is List) {
      for (final w in j['stairClearanceWarnings'] as List) {
        if (w is String && w.trim().isNotEmpty) stairWarns.add(w);
      }
    }
    return AlignLevelPreviewModel(
      valid: j['valid'] == true,
      movingLevelId: (j['movingLevelId'] as String?) ?? '',
      referenceLevelId: (j['referenceLevelId'] as String?) ?? '',
      dxMm: ((j['dxMm'] as num?) ?? 0).toDouble(),
      dyMm: ((j['dyMm'] as num?) ?? 0).toDouble(),
      rotationDeg: ((j['rotationDeg'] as num?) ?? 0).toDouble(),
      anchorAResidualMm: ((j['anchorAResidualMm'] as num?) ?? 0).toDouble(),
      anchorBResidualMm: ((j['anchorBResidualMm'] as num?) ?? 0).toDouble(),
      maxAnchorResidualMm: ((j['maxAnchorResidualMm'] as num?) ?? 0).toDouble(),
      movingSpanMm: ((j['movingSpanMm'] as num?) ?? 0).toDouble(),
      referenceSpanMm: ((j['referenceSpanMm'] as num?) ?? 0).toDouble(),
      spanDiffMm: ((j['spanDiffMm'] as num?) ?? 0).toDouble(),
      spanDiffPct: ((j['spanDiffPct'] as num?) ?? 0).toDouble(),
      currentElevationMm: ((j['currentElevationMm'] as num?) ?? 0).toDouble(),
      referenceElevationMm: ((j['referenceElevationMm'] as num?) ?? 0)
          .toDouble(),
      suggestedElevationDeltaMm:
          ((j['suggestedElevationDeltaMm'] as num?) ?? 2700).toDouble(),
      appliedElevationMm: ((j['appliedElevationMm'] as num?) ?? 0).toDouble(),
      affectedWalls: walls,
      affectedAssets: assets,
      scaleMismatchWarning: j['scaleMismatchWarning'] as String?,
      stairClearanceWarnings: stairWarns,
      joinPreservationNote: j['joinPreservationNote'] as String?,
      error: j['error'] as String?,
    );
  }
}

/// Level option passed to [AlignFloorDialog].
@immutable
class AlignFloorLevelOption {
  const AlignFloorLevelOption({
    required this.id,
    required this.name,
    required this.elevationMm,
    required this.walls,
  });

  final String id;
  final String name;
  final double elevationMm;
  final List<Wall> walls;
}

/// Dialog letting the homeowner align the active floor rigidly against a
/// reference floor (with live Rust anchor residual, heading, scale-consistency,
/// and stair-clearance diagnostics).
class AlignFloorDialog extends StatefulWidget {
  const AlignFloorDialog({
    super.key,
    required this.movingLevel,
    required this.referenceLevels,
    required this.initialReferenceId,
    required this.previewBuilder,
    required this.onReferenceChanged,
  });

  final AlignFloorLevelOption movingLevel;
  final List<AlignFloorLevelOption> referenceLevels;
  final String initialReferenceId;
  final AlignLevelPreviewModel? Function(Map<String, Object?> request)
  previewBuilder;
  final void Function(String referenceLevelId) onReferenceChanged;

  @override
  State<AlignFloorDialog> createState() => _AlignFloorDialogState();
}

class _AlignFloorDialogState extends State<AlignFloorDialog> {
  late String _refId = widget.initialReferenceId;
  int _movingWallIndex = 0;
  int _refWallIndex = 0;
  bool _flipDirection = false;
  bool _updateElevation = false;
  late final TextEditingController _elevDeltaCtrl = TextEditingController();
  AlignLevelPreviewModel? _preview;
  Map<String, Object?>? _lastPreviewRequest;
  String? _previewError;

  AlignFloorLevelOption get _refLevel => widget.referenceLevels.firstWhere(
    (l) => l.id == _refId,
    orElse: () => widget.referenceLevels.first,
  );

  @override
  void initState() {
    super.initState();
    _recomputePreview(seedElevationField: true);
  }

  @override
  void dispose() {
    _elevDeltaCtrl.dispose();
    super.dispose();
  }

  double? _parsedFiniteElevationDelta() {
    final parsed = double.tryParse(_elevDeltaCtrl.text.trim());
    if (parsed == null || !parsed.isFinite) return null;
    return parsed;
  }

  Map<String, Object?>? _buildRequest({required bool includeElevation}) {
    final mWalls = widget.movingLevel.walls;
    final rWalls = _refLevel.walls;
    if (mWalls.isEmpty || rWalls.isEmpty) return null;
    final mw = mWalls[_movingWallIndex.clamp(0, mWalls.length - 1)];
    final rw = rWalls[_refWallIndex.clamp(0, rWalls.length - 1)];
    final rA = _flipDirection ? rw.end : rw.start;
    final rB = _flipDirection ? rw.start : rw.end;
    double? elevDelta;
    if (includeElevation && _updateElevation) {
      elevDelta = _parsedFiniteElevationDelta();
      if (elevDelta == null) return null;
    }
    return {
      'movingLevelId': widget.movingLevel.id,
      'referenceLevelId': _refLevel.id,
      'correspondence': {
        'kind': 'twoPoint',
        'movingAMm': [mw.start.dx, mw.start.dy],
        'movingBMm': [mw.end.dx, mw.end.dy],
        'referenceAMm': [rA.dx, rA.dy],
        'referenceBMm': [rB.dx, rB.dy],
      },
      if (elevDelta != null) 'elevationDeltaMm': elevDelta,
    };
  }

  void _recomputePreview({bool seedElevationField = false}) {
    final mWalls = widget.movingLevel.walls;
    final rWalls = _refLevel.walls;
    if (mWalls.isEmpty || rWalls.isEmpty) {
      setState(() {
        _preview = null;
        _lastPreviewRequest = null;
        _previewError =
            'Both floors need at least one wall to align horizontally.';
      });
      return;
    }
    if (seedElevationField) {
      final seedReq = _buildRequest(includeElevation: false);
      if (seedReq == null) {
        setState(() {
          _preview = null;
          _lastPreviewRequest = null;
          _previewError =
              'Both floors need at least one wall to align horizontally.';
        });
        return;
      }
      final seedRes = widget.previewBuilder(seedReq);
      if (seedRes != null) {
        _elevDeltaCtrl.text = seedRes.suggestedElevationDeltaMm
            .round()
            .toString();
      }
      if (!_updateElevation) {
        setState(() {
          _preview = seedRes;
          _lastPreviewRequest = (seedRes != null && seedRes.valid)
              ? seedReq
              : null;
          _previewError = seedRes == null
              ? 'Could not compute alignment preview.'
              : (seedRes.valid ? null : (seedRes.error ?? 'Alignment rejected.'));
        });
        return;
      }
    }
    if (_updateElevation && _parsedFiniteElevationDelta() == null) {
      setState(() {
        _preview = null;
        _lastPreviewRequest = null;
        _previewError = 'Enter a finite vertical rise in millimetres.';
      });
      return;
    }
    final req = _buildRequest(includeElevation: true);
    if (req == null) {
      setState(() {
        _preview = null;
        _lastPreviewRequest = null;
        _previewError =
            'Both floors need at least one wall to align horizontally.';
      });
      return;
    }
    final res = widget.previewBuilder(req);
    setState(() {
      _preview = res;
      _lastPreviewRequest = (res != null && res.valid) ? req : null;
      _previewError = res == null
          ? 'Could not compute alignment preview.'
          : (res.valid ? null : (res.error ?? 'Alignment rejected.'));
    });
  }

  String _wallLabel(Wall wall, int idx) {
    final lenM = wall.lengthMm / 1000.0;
    return 'Wall ${idx + 1} (${lenM.toStringAsFixed(2)} m)';
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final mWalls = widget.movingLevel.walls;
    final rWalls = _refLevel.walls;
    final preview = _preview;
    final canApply =
        preview != null &&
        preview.valid &&
        _lastPreviewRequest != null &&
        (!_updateElevation || _parsedFiniteElevationDelta() != null);

    return AlertDialog(
      key: const ValueKey('align-floor-dialog'),
      title: Text('Align ${widget.movingLevel.name}'),
      content: SizedBox(
        width: 440,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                'Match one shared exterior or stair wall between floors. '
                'Geometry stays rigidly unstretched (translation + rotation only).',
                style: theme.textTheme.bodySmall,
              ),
              const SizedBox(height: 12),
              DropdownButtonFormField<String>(
                key: const ValueKey('align-floor-reference-dropdown'),
                initialValue: _refLevel.id,
                decoration: const InputDecoration(
                  labelText: 'Reference floor (shown as ghost)',
                  isDense: true,
                ),
                items: [
                  for (final lvl in widget.referenceLevels)
                    DropdownMenuItem(value: lvl.id, child: Text(lvl.name)),
                ],
                onChanged: (next) {
                  if (next == null) return;
                  setState(() {
                    _refId = next;
                    _refWallIndex = 0;
                  });
                  widget.onReferenceChanged(next);
                  _recomputePreview(seedElevationField: true);
                },
              ),
              const SizedBox(height: 10),
              if (mWalls.isNotEmpty)
                DropdownButtonFormField<int>(
                  key: const ValueKey('align-floor-moving-wall'),
                  initialValue: _movingWallIndex.clamp(0, mWalls.length - 1),
                  decoration: InputDecoration(
                    labelText: 'Wall on ${widget.movingLevel.name}',
                    isDense: true,
                  ),
                  items: [
                    for (var i = 0; i < mWalls.length; i++)
                      DropdownMenuItem(
                        value: i,
                        child: Text(_wallLabel(mWalls[i], i)),
                      ),
                  ],
                  onChanged: (idx) {
                    if (idx == null) return;
                    setState(() => _movingWallIndex = idx);
                    _recomputePreview();
                  },
                ),
              const SizedBox(height: 10),
              if (rWalls.isNotEmpty)
                DropdownButtonFormField<int>(
                  key: ValueKey('align-floor-ref-wall-${_refLevel.id}'),
                  initialValue: _refWallIndex.clamp(0, rWalls.length - 1),
                  decoration: InputDecoration(
                    labelText: 'Matching wall on ${_refLevel.name}',
                    isDense: true,
                  ),
                  items: [
                    for (var i = 0; i < rWalls.length; i++)
                      DropdownMenuItem(
                        value: i,
                        child: Text(_wallLabel(rWalls[i], i)),
                      ),
                  ],
                  onChanged: (idx) {
                    if (idx == null) return;
                    setState(() => _refWallIndex = idx);
                    _recomputePreview();
                  },
                ),
              const SizedBox(height: 6),
              CheckboxListTile(
                key: const ValueKey('align-floor-flip-direction'),
                dense: true,
                contentPadding: EdgeInsets.zero,
                value: _flipDirection,
                title: const Text('Flip wall direction (180°)'),
                onChanged: (v) {
                  setState(() => _flipDirection = v ?? false);
                  _recomputePreview();
                },
              ),
              CheckboxListTile(
                key: const ValueKey('align-floor-update-elevation'),
                dense: true,
                contentPadding: EdgeInsets.zero,
                value: _updateElevation,
                title: const Text('Update floor-to-floor vertical rise'),
                onChanged: (v) {
                  setState(() => _updateElevation = v ?? false);
                  _recomputePreview();
                },
              ),
              if (_updateElevation) ...[
                const SizedBox(height: 4),
                TextField(
                  key: const ValueKey('align-floor-elevation-input'),
                  controller: _elevDeltaCtrl,
                  keyboardType: const TextInputType.numberWithOptions(
                    signed: true,
                    decimal: true,
                  ),
                  decoration: const InputDecoration(
                    labelText: 'Vertical rise above reference floor (mm)',
                    isDense: true,
                  ),
                  onChanged: (_) => _recomputePreview(),
                ),
              ],
              const SizedBox(height: 12),
              if (_previewError != null)
                Text(
                  _previewError!,
                  key: const ValueKey('align-floor-error'),
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: theme.colorScheme.error,
                  ),
                ),
              if (preview != null)
                Container(
                  key: const ValueKey('align-floor-preview-card'),
                  width: double.infinity,
                  padding: const EdgeInsets.all(10),
                  decoration: BoxDecoration(
                    color: theme.colorScheme.surfaceContainerHighest.withValues(
                      alpha: 0.6,
                    ),
                    borderRadius: BorderRadius.circular(8),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Anchor residual: ±${preview.maxAnchorResidualMm.toStringAsFixed(0)} mm · '
                        'Heading: ${preview.rotationDeg >= 0 ? '+' : ''}${preview.rotationDeg.toStringAsFixed(1)}°',
                        style: theme.textTheme.labelMedium?.copyWith(
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      const SizedBox(height: 2),
                      Text(
                        'Shift: (${preview.dxMm.round()} mm, ${preview.dyMm.round()} mm) · '
                        '${preview.affectedWalls} walls, ${preview.affectedAssets} items',
                        style: theme.textTheme.bodySmall,
                      ),
                      if (preview.scaleMismatchWarning != null) ...[
                        const SizedBox(height: 6),
                        Text(
                          preview.scaleMismatchWarning!,
                          key: const ValueKey('align-floor-scale-warning'),
                          style: theme.textTheme.bodySmall?.copyWith(
                            color: Colors.amber.shade900,
                            fontWeight: FontWeight.w500,
                          ),
                        ),
                      ],
                      for (final warn in preview.stairClearanceWarnings) ...[
                        const SizedBox(height: 6),
                        Text(
                          warn,
                          style: theme.textTheme.bodySmall?.copyWith(
                            color: Colors.amber.shade900,
                          ),
                        ),
                      ],
                      if (preview.joinPreservationNote != null) ...[
                        const SizedBox(height: 6),
                        Text(
                          preview.joinPreservationNote!,
                          key: const ValueKey('align-floor-join-note'),
                          style: theme.textTheme.bodySmall?.copyWith(
                            color: theme.colorScheme.onSurfaceVariant,
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          key: const ValueKey('align-floor-cancel'),
          onPressed: () => Navigator.of(context).pop(null),
          child: const Text('Cancel'),
        ),
        FilledButton(
          key: const ValueKey('align-floor-apply'),
          onPressed: canApply
              ? () => Navigator.of(context).pop(_lastPreviewRequest)
              : null,
          child: const Text('Apply'),
        ),
      ],
    );
  }
}

/// Convenience helper invoking `DomowikCore.alignLevelPreview` and decoding
/// [AlignLevelPreviewModel], returning null on failure.
AlignLevelPreviewModel? queryAlignLevelPreview(
  DomowikCore core,
  int handle,
  Map<String, Object?> request,
) {
  final reply = core.alignLevelPreview(handle, jsonEncode(request));
  if (!reply.succeeded || reply.text == null) return null;
  try {
    final decoded = jsonDecode(reply.text!);
    if (decoded is Map<String, Object?>) {
      return AlignLevelPreviewModel.fromJson(decoded);
    }
  } on FormatException {
    return null;
  }
  return null;
}
