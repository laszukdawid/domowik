import 'dart:convert';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui';

import 'package:flutter/foundation.dart' show immutable, listEquals;

/// Maximum byte size accepted for a RoomFragment JSON payload (512 KiB).
/// Mirrors `MAX_FRAGMENT_JSON_BYTES` in `domowik-edit`.
const int maxRoomFragmentBytes = 512 * 1024;

/// Duration of the transient post-commit fusion highlight pulse rendered on
/// the 2D canvas around a newly snapped doorway or shared wall.
const Duration roomCommitPulseDuration = Duration(milliseconds: 650);

/// A loaded `.domo-room.json` fragment ready for Rust preview and placement.
///
/// Dart performs only transport/size/envelope framing here; Rust owns all
/// authoritative geometric and schema validation.
class RoomFragmentSource {
  const RoomFragmentSource({
    required this.fileName,
    required this.json,
    required this.name,
    required this.vertexCount,
    required this.openingCount,
    this.itemCount = 0,
    this.models = const {},
  });

  final String fileName;
  final Map<String, Object?> json;
  final String name;
  final int vertexCount;
  final int openingCount;
  final int itemCount;

  /// Item model bytes by `sha256:<hex>` digest, sent with `placeRoom`. Held
  /// in memory only: cancelling placement stores nothing.
  final Map<String, Uint8List> models;

  /// This fragment with [models] attached.
  RoomFragmentSource withModels(Map<String, Uint8List> models) =>
      RoomFragmentSource(
        fileName: fileName,
        json: json,
        name: name,
        vertexCount: vertexCount,
        openingCount: openingCount,
        itemCount: itemCount,
        models: Map.unmodifiable(models),
      );

  /// Returns a copy of this fragment where non-skipped items with a missing or
  /// placeholder digest whose `catalogId` appears in [digestByCatalogId] are
  /// hydrated with their catalog model digest so their real GLB bytes can be
  /// downloaded and embedded on placement.
  RoomFragmentSource withResolvedCatalogDigests(
    Map<String, String> digestByCatalogId, {
    bool Function(Map<Object?, Object?> item)? skip,
  }) {
    if (digestByCatalogId.isEmpty) return this;
    final rawItems = json['items'];
    if (rawItems is! List || rawItems.isEmpty) return this;
    var changed = false;
    final nextItems = <Object?>[];
    for (final raw in rawItems) {
      if (raw is! Map) {
        nextItems.add(raw);
        continue;
      }
      final existing = raw['digest'];
      final needsDigest =
          existing == null ||
          (existing is String &&
              (existing.isEmpty || existing == placeholderModelDigest));
      final catalogId = raw['catalogId'];
      final resolvedDigest = catalogId is String
          ? digestByCatalogId[catalogId]
          : null;
      if (needsDigest &&
          resolvedDigest != null &&
          _digestPattern.hasMatch(resolvedDigest) &&
          raw.keys.every((k) => k is String) &&
          !(skip?.call(raw) ?? false)) {
        final cloned = <String, Object?>{
          for (final entry in raw.entries) entry.key as String: entry.value,
        };
        cloned['digest'] = resolvedDigest;
        nextItems.add(cloned);
        changed = true;
      } else {
        nextItems.add(raw);
      }
    }
    if (!changed) return this;
    final nextJson = Map<String, Object?>.from(json);
    nextJson['items'] = nextItems;
    return RoomFragmentSource(
      fileName: fileName,
      json: nextJson,
      name: name,
      vertexCount: vertexCount,
      openingCount: openingCount,
      itemCount: itemCount,
      models: models,
    );
  }

  /// The digests of the models this fragment's items name, in first-use
  /// order, without the placeholder or malformed values.
  List<String> get modelDigests => modelDigestsExcluding((_) => false);

  /// Like [modelDigests], skipping items for which [skip] returns true (for
  /// example items that will be converted to parametric furniture on commit).
  /// If a digest is shared between a skipped item and a non-skipped item, the
  /// digest is still retained so the non-skipped item receives its GLB bytes.
  List<String> modelDigestsExcluding(
    bool Function(Map<Object?, Object?> item) skip,
  ) {
    final items = json['items'];
    if (items is! List) return const [];
    final digests = <String>{};
    for (final item in items) {
      if (item is! Map) continue;
      if (skip(item)) continue;
      final digest = item['digest'];
      if (digest is String &&
          digest != placeholderModelDigest &&
          _digestPattern.hasMatch(digest)) {
        digests.add(digest);
      }
    }
    return digests.toList();
  }

  static final _digestPattern = RegExp(r'^sha256:[0-9a-f]{64}$');

  static RoomFragmentSource parseBytes(String fileName, Uint8List bytes) {
    if (bytes.isEmpty) {
      throw const FormatException('Room fragment file is empty');
    }
    if (bytes.length > maxRoomFragmentBytes) {
      throw const FormatException(
        'Room fragment exceeds the 512 KiB size limit',
      );
    }
    final decoded = jsonDecode(utf8.decode(bytes));
    if (decoded is! Map<String, Object?>) {
      throw const FormatException('Room fragment must be a JSON object');
    }
    final version = decoded['schemaVersion'];
    if (version is! int || (version != 1 && version != 2)) {
      throw FormatException(
        'Unsupported room fragment schemaVersion: $version (expected integer 1 or 2)',
      );
    }
    final rawName = decoded['name'];
    final name = rawName is String && rawName.trim().isNotEmpty
        ? rawName.trim()
        : _stem(fileName);
    final verts = decoded['verticesMm'];
    final openings = decoded['openings'];
    final items = decoded['items'];
    return RoomFragmentSource(
      fileName: fileName,
      json: decoded,
      name: name,
      vertexCount: verts is List ? verts.length : 0,
      openingCount: openings is List ? openings.length : 0,
      itemCount: items is List ? items.length : 0,
    );
  }

  static String _stem(String fileName) {
    final base = fileName.split(RegExp(r'[/\\]')).last;
    for (final suffix in const ['.domo-room.json', '.json']) {
      if (base.toLowerCase().endsWith(suffix) && base.length > suffix.length) {
        return base.substring(0, base.length - suffix.length);
      }
    }
    return base.isEmpty ? 'Room' : base;
  }
}

/// The reserved digest of a parametric placeholder box; never fetched.
const placeholderModelDigest =
    'sha256:0000000000000000000000000000000000000000000000000000000000000000';

/// Most model bytes fetched for one fragment; the core refuses more.
const maxRoomModelBytes = 8 * 1024 * 1024;

/// How long placement waits for item models; any still missing are boxes.
const roomModelFetchBudget = Duration(seconds: 30);

/// Fetches the item models [digests] name, for `placeRoom`.
///
/// Each digest tries [hosted] (given the 64-hex part; null means 404) and,
/// only on 404 or with no hosted source, [catalog]. A digest neither
/// supplies, or whose fetch fails, is left out, and the core places that
/// item as a placeholder. Never throws. Stops adding models once their total
/// would pass [maxRoomModelBytes], and waits at most [budget] for them all.
/// The core verifies every byte it is sent.
Future<Map<String, Uint8List>> fetchRoomModels(
  List<String> digests, {
  Future<Uint8List?> Function(String hex)? hosted,
  Future<Uint8List?> Function(String digest)? catalog,
  Duration budget = roomModelFetchBudget,
}) async {
  Future<Uint8List?> one(String digest) async {
    try {
      if (hosted != null) {
        final bytes = await hosted(digest.substring('sha256:'.length));
        if (bytes != null) return bytes;
      }
      return catalog == null ? null : await catalog(digest);
    } on Object {
      return null;
    }
  }

  final models = <String, Uint8List>{};
  var total = 0;
  final clock = Stopwatch()..start();
  // A few requests at a time: browsers queue past ~6 per host anyway.
  for (var start = 0; start < digests.length; start += 4) {
    final left = budget - clock.elapsed;
    if (left <= Duration.zero) break;
    final batch = digests.skip(start).take(4).toList();
    final fetched = await Future.wait(
      batch.map((d) => one(d).timeout(left, onTimeout: () => null)),
    );
    for (var i = 0; i < batch.length; i++) {
      final bytes = fetched[i];
      if (bytes == null || total + bytes.length > maxRoomModelBytes) continue;
      total += bytes.length;
      models[batch[i]] = bytes;
    }
  }
  return models;
}

enum RoomSnapTarget { none, wall, opening }

/// Visual classification of a live room-placement preview for high-contrast
/// canvas styling, alignment indicators, and status pill badges.
enum RoomSnapVisualState {
  doorwaySnap,
  wallFaceSnap,
  freeWithWarning,
  free,
  invalid,
}

/// Kind of architectural fusion highlighted during live snapping and in the
/// post-commit highlight pulse.
enum RoomFusionKind { doorway, sharedWall }

/// A world-space (plan mm) join segment highlighted for live snapping or a
/// commit-time fusion pulse.
@immutable
class RoomJoinSegment {
  const RoomJoinSegment({
    required this.startMm,
    required this.endMm,
    this.thicknessMm = 140.0,
    this.inwardNormalMm,
  });

  final Offset startMm;
  final Offset endMm;
  final double thicknessMm;

  /// Unit normal pointing from this join segment into the placed room's
  /// interior (in plan Y-up mm), or `null` when undetermined.
  final Offset? inwardNormalMm;

  Offset get midpointMm =>
      Offset((startMm.dx + endMm.dx) * 0.5, (startMm.dy + endMm.dy) * 0.5);

  double get lengthMm => (endMm - startMm).distance;

  @override
  bool operator ==(Object other) =>
      other is RoomJoinSegment &&
      other.startMm == startMm &&
      other.endMm == endMm &&
      other.thicknessMm == thicknessMm &&
      other.inwardNormalMm == inwardNormalMm;

  @override
  int get hashCode => Object.hash(startMm, endMm, thicknessMm, inwardNormalMm);
}

/// Presentation-only join overlay geometry derived directly from a snapped
/// [RoomPreviewState].
@immutable
class RoomSnapJoinVisual {
  const RoomSnapJoinVisual({
    required this.kind,
    required this.primarySegment,
    this.sharedWallSegments = const [],
  });

  final RoomFusionKind kind;

  /// Primary matched doorway opening span (for [RoomFusionKind.doorway]) or
  /// primary shared-wall attachment span (for [RoomFusionKind.sharedWall]).
  final RoomJoinSegment primarySegment;

  /// Highlighted reused host wall segment(s) involved in this join.
  final List<RoomJoinSegment> sharedWallSegments;

  @override
  bool operator ==(Object other) =>
      other is RoomSnapJoinVisual &&
      other.kind == kind &&
      other.primarySegment == primarySegment &&
      listEquals(other.sharedWallSegments, sharedWallSegments);

  @override
  int get hashCode =>
      Object.hash(kind, primarySegment, Object.hashAll(sharedWallSegments));
}

/// Transient, plan-space highlight pulse rendered immediately after committing
/// a snapped room placement so viewers see exactly where the rooms fused.
@immutable
class RoomCommitPulse {
  const RoomCommitPulse({
    required this.kind,
    required this.primarySegment,
    this.sharedWallSegments = const [],
    required this.progress,
  });

  final RoomFusionKind kind;
  final RoomJoinSegment primarySegment;
  final List<RoomJoinSegment> sharedWallSegments;

  /// Normalized animation progress in `[0.0, 1.0]`.
  final double progress;

  /// Builds an initial commit pulse from [preview], or `null` when [preview]
  /// was not snapped (free placement or invalid).
  static RoomCommitPulse? fromCommittedPreview(
    RoomPreviewState preview, {
    double progress = 0.0,
  }) {
    final join = preview.resolveSnapJoinVisual();
    if (join == null) return null;
    return RoomCommitPulse(
      kind: join.kind,
      primarySegment: join.primarySegment,
      sharedWallSegments: join.sharedWallSegments,
      progress: progress.clamp(0.0, 1.0),
    );
  }

  RoomCommitPulse copyWithProgress(double nextProgress) => RoomCommitPulse(
    kind: kind,
    primarySegment: primarySegment,
    sharedWallSegments: sharedWallSegments,
    progress: nextProgress.clamp(0.0, 1.0),
  );

  @override
  bool operator ==(Object other) =>
      other is RoomCommitPulse &&
      other.kind == kind &&
      other.primarySegment == primarySegment &&
      other.progress == progress &&
      listEquals(other.sharedWallSegments, sharedWallSegments);

  @override
  int get hashCode => Object.hash(
    kind,
    primarySegment,
    progress,
    Object.hashAll(sharedWallSegments),
  );
}

class GhostWallSegment {
  const GhostWallSegment({
    required this.id,
    required this.startMm,
    required this.endMm,
    required this.thicknessMm,
    required this.isNew,
    this.originWallId,
    this.fragmentWallIndex,
  });

  final String id;
  final Offset startMm;
  final Offset endMm;
  final double thicknessMm;
  final bool isNew;
  final String? originWallId;
  final int? fragmentWallIndex;
}

class GhostOpeningSegment {
  const GhostOpeningSegment({
    required this.fragmentOpeningIndex,
    required this.kind,
    required this.startMm,
    required this.endMm,
    required this.matchedExisting,
    this.startJambResidualMm,
    this.endJambResidualMm,
    this.widthDiffMm,
  });

  final int fragmentOpeningIndex;
  final String kind;
  final Offset startMm;
  final Offset endMm;
  final bool matchedExisting;
  final double? startJambResidualMm;
  final double? endJambResidualMm;
  final double? widthDiffMm;
}

/// Read-only preview returned by `domowik_plan_room_preview` (ABI 26).
class RoomPreviewState {
  const RoomPreviewState({
    required this.valid,
    required this.snappedTo,
    required this.resolvedPlacement,
    required this.clearRingMm,
    required this.finalFaceOuterMm,
    required this.finalWalls,
    required this.ghostOpenings,
    required this.reusedHostWallIds,
    required this.roomName,
    this.roomRecordId,
    this.roomSeedMm,
    this.enclosedAreaM2,
    this.matchedOpeningsCount = 0,
    this.createdOpeningsCount = 0,
    this.placedItemsCount = 0,
    this.error,
    this.snapWarning,
    this.warnings = const [],
  });

  final bool valid;
  final RoomSnapTarget snappedTo;
  final Map<String, Object?> resolvedPlacement;
  final List<Offset> clearRingMm;
  final List<Offset> finalFaceOuterMm;
  final List<GhostWallSegment> finalWalls;
  final List<GhostOpeningSegment> ghostOpenings;
  final Set<String> reusedHostWallIds;
  final String roomName;
  final String? roomRecordId;
  final Offset? roomSeedMm;
  final double? enclosedAreaM2;
  final int matchedOpeningsCount;
  final int createdOpeningsCount;
  final int placedItemsCount;
  final String? error;
  final String? snapWarning;
  final List<String> warnings;

  List<Offset> get displayRingMm =>
      finalFaceOuterMm.isNotEmpty ? finalFaceOuterMm : clearRingMm;

  Offset? get labelAnchorMm {
    if (roomSeedMm != null) return roomSeedMm;
    final ring = displayRingMm;
    if (ring.isEmpty) return null;
    double sx = 0;
    double sy = 0;
    for (final p in ring) {
      sx += p.dx;
      sy += p.dy;
    }
    return Offset(sx / ring.length, sy / ring.length);
  }

  String get snapLabel => switch (snappedTo) {
    RoomSnapTarget.opening => 'Snapped to opening',
    RoomSnapTarget.wall => 'Snapped to wall',
    RoomSnapTarget.none => 'Free placement',
  };

  bool get isSnapped => valid && snappedTo != RoomSnapTarget.none;

  /// Concise, user-facing version of [snapWarning] suitable for a compact
  /// floating canvas badge, or `null` when no snap warning is present.
  String? get conciseSnapWarning {
    final raw = snapWarning?.trim();
    if (raw == null || raw.isEmpty) return null;
    final colon = raw.indexOf(':');
    var clean = (colon > 0 && colon + 1 < raw.length)
        ? raw.substring(colon + 1).trim()
        : raw;
    if (clean.isEmpty) clean = raw;
    clean = clean.replaceAll(RegExp(r'\s+'), ' ');
    clean = clean[0].toUpperCase() + clean.substring(1);
    const maxChars = 44;
    if (clean.length > maxChars) {
      clean = '${clean.substring(0, maxChars - 1).trimRight()}…';
    }
    return clean;
  }

  /// High-level visual state for rendering snapped vs free/warning/invalid
  /// ghost styling and indicators on the 2D canvas.
  RoomSnapVisualState get snapVisualState {
    if (!valid) return RoomSnapVisualState.invalid;
    return switch (snappedTo) {
      RoomSnapTarget.opening => RoomSnapVisualState.doorwaySnap,
      RoomSnapTarget.wall => RoomSnapVisualState.wallFaceSnap,
      RoomSnapTarget.none =>
        conciseSnapWarning != null
            ? RoomSnapVisualState.freeWithWarning
            : RoomSnapVisualState.free,
    };
  }

  /// Floating canvas pill badge text for the current preview state.
  ///
  /// The paired checkmark/warning/error glyph is drawn as a crisp vector icon
  /// inside the pill so it never relies on missing web font glyphs.
  String get canvasSnapBadgeLabel {
    switch (snapVisualState) {
      case RoomSnapVisualState.doorwaySnap:
        final matched = ghostOpenings
            .where((o) => o.matchedExisting)
            .toList(growable: false);
        if (matched.isNotEmpty && matched.every((o) => o.kind == 'window')) {
          return 'Openings aligned';
        }
        return 'Doorways aligned';
      case RoomSnapVisualState.wallFaceSnap:
        return 'Shared wall aligned';
      case RoomSnapVisualState.freeWithWarning:
        return conciseSnapWarning!;
      case RoomSnapVisualState.free:
        return 'Free placement';
      case RoomSnapVisualState.invalid:
        return shortError;
    }
  }

  /// Resolves the presentation-only doorway or shared-wall join indicator
  /// geometry from the core-supplied preview payload, or `null` when the
  /// preview is not snapped.
  RoomSnapJoinVisual? resolveSnapJoinVisual() {
    if (!isSnapped) return null;
    final interior = labelAnchorMm;
    final reusedWalls = _reusedHostWallSegments();

    if (snappedTo == RoomSnapTarget.opening) {
      final targetIdx = (resolvedPlacement['fragmentOpeningIndex'] as num?)
          ?.toInt();
      GhostOpeningSegment? primaryOpening;
      for (final op in ghostOpenings) {
        if (op.matchedExisting &&
            (targetIdx == null || op.fragmentOpeningIndex == targetIdx)) {
          primaryOpening = op;
          break;
        }
      }
      primaryOpening ??= ghostOpenings
          .where((op) => op.matchedExisting)
          .firstOrNull;
      if (primaryOpening == null && targetIdx != null) {
        primaryOpening = ghostOpenings
            .where((op) => op.fragmentOpeningIndex == targetIdx)
            .firstOrNull;
      }
      primaryOpening ??= ghostOpenings.firstOrNull;

      final sharedSegments = <RoomJoinSegment>[
        for (final w in reusedWalls)
          if (_segmentLength(w.startMm, w.endMm) > 1e-3)
            RoomJoinSegment(
              startMm: w.startMm,
              endMm: w.endMm,
              thicknessMm: w.thicknessMm,
              inwardNormalMm: _inwardNormalFor(w.startMm, w.endMm, interior),
            ),
      ];

      if (primaryOpening != null &&
          _segmentLength(primaryOpening.startMm, primaryOpening.endMm) > 1e-3) {
        final nearestWall = _nearestParallelWall(
          primaryOpening.startMm,
          primaryOpening.endMm,
          reusedWalls,
        );
        final (segA, segB, thickness) = nearestWall != null
            ? (
                _projectPointOntoLine(
                  primaryOpening.startMm,
                  nearestWall.startMm,
                  nearestWall.endMm,
                ),
                _projectPointOntoLine(
                  primaryOpening.endMm,
                  nearestWall.startMm,
                  nearestWall.endMm,
                ),
                nearestWall.thicknessMm,
              )
            : (primaryOpening.startMm, primaryOpening.endMm, 160.0);
        return RoomSnapJoinVisual(
          kind: RoomFusionKind.doorway,
          primarySegment: RoomJoinSegment(
            startMm: segA,
            endMm: segB,
            thicknessMm: thickness,
            inwardNormalMm: _inwardNormalFor(segA, segB, interior),
          ),
          sharedWallSegments: sharedSegments,
        );
      }

      if (sharedSegments.isNotEmpty) {
        return RoomSnapJoinVisual(
          kind: RoomFusionKind.doorway,
          primarySegment: sharedSegments.first,
          sharedWallSegments: sharedSegments,
        );
      }
      return null;
    }

    // Wall-face snap: highlight the exact shared wall attachment overlap.
    final wallIdx = (resolvedPlacement['fragmentWallIndex'] as num?)?.toInt();
    final hostWallId = resolvedPlacement['hostWallId'] as String?;
    final ring = clearRingMm.length >= 2 ? clearRingMm : displayRingMm;
    Offset? edgeA;
    Offset? edgeB;
    if (wallIdx != null && wallIdx >= 0 && wallIdx < ring.length) {
      edgeA = ring[wallIdx];
      edgeB = ring[(wallIdx + 1) % ring.length];
    }

    var hostCandidates = reusedWalls;
    if (hostWallId != null && hostWallId.isNotEmpty) {
      final matching = reusedWalls
          .where((w) => w.originWallId == hostWallId || w.id == hostWallId)
          .toList(growable: false);
      if (matching.isNotEmpty) hostCandidates = matching;
    }

    if (edgeA != null && edgeB != null && _segmentLength(edgeA, edgeB) > 1e-3) {
      final clipped = <RoomJoinSegment>[];
      for (final w in hostCandidates) {
        final seg = _clipWallToReferenceSpan(w, edgeA, edgeB, interior);
        if (seg != null) clipped.add(seg);
      }
      if (clipped.isEmpty) return null;
      final intervals = _mergeTouchingCollinearIntervals(clipped, interior);
      final primary = intervals.reduce(
        (best, cur) => cur.lengthMm > best.lengthMm ? cur : best,
      );
      return RoomSnapJoinVisual(
        kind: RoomFusionKind.sharedWall,
        primarySegment: primary,
        sharedWallSegments: intervals,
      );
    }

    final wallSegments = <RoomJoinSegment>[
      for (final w in hostCandidates)
        if (_segmentLength(w.startMm, w.endMm) > 1e-3)
          RoomJoinSegment(
            startMm: w.startMm,
            endMm: w.endMm,
            thicknessMm: w.thicknessMm,
            inwardNormalMm: _inwardNormalFor(w.startMm, w.endMm, interior),
          ),
    ];
    if (wallSegments.isNotEmpty) {
      final intervals = _mergeTouchingCollinearIntervals(
        wallSegments,
        interior,
      );
      final longest = intervals.reduce(
        (best, cur) => cur.lengthMm > best.lengthMm ? cur : best,
      );
      return RoomSnapJoinVisual(
        kind: RoomFusionKind.sharedWall,
        primarySegment: longest,
        sharedWallSegments: intervals,
      );
    }

    return null;
  }

  List<GhostWallSegment> _reusedHostWallSegments() {
    final nonNew = finalWalls.where((w) => !w.isNew).toList(growable: false);
    if (reusedHostWallIds.isEmpty) return nonNew;
    final matchedOrigin = nonNew
        .where(
          (w) =>
              (w.originWallId != null &&
                  reusedHostWallIds.contains(w.originWallId)) ||
              reusedHostWallIds.contains(w.id),
        )
        .toList(growable: false);
    return matchedOrigin.isNotEmpty ? matchedOrigin : nonNew;
  }

  static double _segmentLength(Offset a, Offset b) {
    final dx = b.dx - a.dx;
    final dy = b.dy - a.dy;
    if (!dx.isFinite || !dy.isFinite) return 0.0;
    return math.sqrt(dx * dx + dy * dy);
  }

  static Offset? _inwardNormalFor(Offset a, Offset b, Offset? interiorAnchor) {
    final len = _segmentLength(a, b);
    if (len < 1e-3) return null;
    final tx = (b.dx - a.dx) / len;
    final ty = (b.dy - a.dy) / len;
    var nx = -ty;
    var ny = tx;
    if (interiorAnchor != null) {
      final mx = (a.dx + b.dx) * 0.5;
      final my = (a.dy + b.dy) * 0.5;
      final dot = (interiorAnchor.dx - mx) * nx + (interiorAnchor.dy - my) * ny;
      if (dot < 0) {
        nx = -nx;
        ny = -ny;
      }
    }
    return Offset(nx, ny);
  }

  static GhostWallSegment? _nearestParallelWall(
    Offset segA,
    Offset segB,
    List<GhostWallSegment> walls,
  ) {
    final segLen = _segmentLength(segA, segB);
    if (segLen < 1e-3 || walls.isEmpty) return null;
    final stx = (segB.dx - segA.dx) / segLen;
    final sty = (segB.dy - segA.dy) / segLen;
    final mid = Offset((segA.dx + segB.dx) * 0.5, (segA.dy + segB.dy) * 0.5);

    GhostWallSegment? best;
    double bestDist = double.infinity;
    for (final w in walls) {
      final wLen = _segmentLength(w.startMm, w.endMm);
      if (wLen < 1e-3) continue;
      final wtx = (w.endMm.dx - w.startMm.dx) / wLen;
      final wty = (w.endMm.dy - w.startMm.dy) / wLen;
      if ((stx * wtx + sty * wty).abs() < 0.85) continue;
      final relX = mid.dx - w.startMm.dx;
      final relY = mid.dy - w.startMm.dy;
      final along = relX * wtx + relY * wty;
      if (along < -w.thicknessMm || along > wLen + w.thicknessMm) continue;
      final perp = (relX * (-wty) + relY * wtx).abs();
      if (perp <= w.thicknessMm + 60.0 && perp < bestDist) {
        bestDist = perp;
        best = w;
      }
    }
    return best;
  }

  static Offset _projectPointOntoLine(Offset p, Offset lineA, Offset lineB) {
    final len = _segmentLength(lineA, lineB);
    if (len < 1e-3) return p;
    final ux = (lineB.dx - lineA.dx) / len;
    final uy = (lineB.dy - lineA.dy) / len;
    final t = (p.dx - lineA.dx) * ux + (p.dy - lineA.dy) * uy;
    return Offset(lineA.dx + ux * t, lineA.dy + uy * t);
  }

  static RoomJoinSegment? _clipWallToReferenceSpan(
    GhostWallSegment wall,
    Offset refA,
    Offset refB,
    Offset? interior,
  ) {
    final wLen = _segmentLength(wall.startMm, wall.endMm);
    final rLen = _segmentLength(refA, refB);
    if (wLen < 1e-3 || rLen < 1e-3) return null;
    final ux = (wall.endMm.dx - wall.startMm.dx) / wLen;
    final uy = (wall.endMm.dy - wall.startMm.dy) / wLen;
    final rx = (refB.dx - refA.dx) / rLen;
    final ry = (refB.dy - refA.dy) / rLen;
    if ((ux * rx + uy * ry).abs() < 0.85) return null;

    final refMid = Offset((refA.dx + refB.dx) * 0.5, (refA.dy + refB.dy) * 0.5);
    final perp =
        ((refMid.dx - wall.startMm.dx) * (-uy) +
                (refMid.dy - wall.startMm.dy) * ux)
            .abs();
    if (perp > wall.thicknessMm + 80.0) return null;

    final tA =
        (refA.dx - wall.startMm.dx) * ux + (refA.dy - wall.startMm.dy) * uy;
    final tB =
        (refB.dx - wall.startMm.dx) * ux + (refB.dy - wall.startMm.dy) * uy;
    final lo = math.max(0.0, math.min(tA, tB));
    final hi = math.min(wLen, math.max(tA, tB));
    if (hi - lo <= 1.0) return null;
    final a = Offset(wall.startMm.dx + ux * lo, wall.startMm.dy + uy * lo);
    final b = Offset(wall.startMm.dx + ux * hi, wall.startMm.dy + uy * hi);
    return RoomJoinSegment(
      startMm: a,
      endMm: b,
      thicknessMm: wall.thicknessMm,
      inwardNormalMm: _inwardNormalFor(a, b, interior),
    );
  }

  /// Maximum gap (mm) between two collinear clipped wall intervals that still
  /// merges them into one continuous attachment bar. Larger gaps stay disjoint.
  static const double _collinearMergeGapToleranceMm = 2.0;

  /// Maximum perpendicular offset (mm) for two parallel clipped wall intervals
  /// to be considered collinear for interval merging.
  static const double _collinearPerpToleranceMm = 2.0;

  /// Merges only overlapping or touching collinear intervals within
  /// [_collinearMergeGapToleranceMm] / [_collinearPerpToleranceMm], preserving
  /// disjoint attachment spans as separate segments.
  static List<RoomJoinSegment> _mergeTouchingCollinearIntervals(
    List<RoomJoinSegment> segments,
    Offset? interior,
  ) {
    if (segments.length <= 1)
      return List<RoomJoinSegment>.unmodifiable(segments);

    final groups = <List<RoomJoinSegment>>[];
    for (final seg in segments) {
      final segLen = _segmentLength(seg.startMm, seg.endMm);
      if (segLen < 1e-3) continue;
      final sx = (seg.endMm.dx - seg.startMm.dx) / segLen;
      final sy = (seg.endMm.dy - seg.startMm.dy) / segLen;
      var placed = false;
      for (final group in groups) {
        final ref = group.first;
        final refLen = _segmentLength(ref.startMm, ref.endMm);
        if (refLen < 1e-3) continue;
        final rx = (ref.endMm.dx - ref.startMm.dx) / refLen;
        final ry = (ref.endMm.dy - ref.startMm.dy) / refLen;
        if ((sx * rx + sy * ry).abs() < 0.999) continue;
        final perpA =
            ((seg.startMm.dx - ref.startMm.dx) * (-ry) +
                    (seg.startMm.dy - ref.startMm.dy) * rx)
                .abs();
        final perpB =
            ((seg.endMm.dx - ref.startMm.dx) * (-ry) +
                    (seg.endMm.dy - ref.startMm.dy) * rx)
                .abs();
        if (perpA <= _collinearPerpToleranceMm &&
            perpB <= _collinearPerpToleranceMm) {
          group.add(seg);
          placed = true;
          break;
        }
      }
      if (!placed) groups.add([seg]);
    }

    final mergedAll = <RoomJoinSegment>[];
    for (final group in groups) {
      if (group.length == 1) {
        mergedAll.add(group.first);
        continue;
      }
      final base = group.first;
      final len = _segmentLength(base.startMm, base.endMm);
      final ux = (base.endMm.dx - base.startMm.dx) / len;
      final uy = (base.endMm.dy - base.startMm.dy) / len;
      final intervals = <({double lo, double hi, double thickness})>[];
      for (final s in group) {
        final tA =
            (s.startMm.dx - base.startMm.dx) * ux +
            (s.startMm.dy - base.startMm.dy) * uy;
        final tB =
            (s.endMm.dx - base.startMm.dx) * ux +
            (s.endMm.dy - base.startMm.dy) * uy;
        intervals.add((
          lo: math.min(tA, tB),
          hi: math.max(tA, tB),
          thickness: s.thicknessMm,
        ));
      }
      intervals.sort((a, b) {
        final c = a.lo.compareTo(b.lo);
        return c != 0 ? c : a.hi.compareTo(b.hi);
      });
      var curLo = intervals.first.lo;
      var curHi = intervals.first.hi;
      var curThick = intervals.first.thickness;
      for (final next in intervals.skip(1)) {
        if (next.lo <= curHi + _collinearMergeGapToleranceMm) {
          curHi = math.max(curHi, next.hi);
          curThick = math.max(curThick, next.thickness);
        } else {
          final a = Offset(
            base.startMm.dx + ux * curLo,
            base.startMm.dy + uy * curLo,
          );
          final b = Offset(
            base.startMm.dx + ux * curHi,
            base.startMm.dy + uy * curHi,
          );
          mergedAll.add(
            RoomJoinSegment(
              startMm: a,
              endMm: b,
              thicknessMm: curThick,
              inwardNormalMm: _inwardNormalFor(a, b, interior),
            ),
          );
          curLo = next.lo;
          curHi = next.hi;
          curThick = next.thickness;
        }
      }
      final a = Offset(
        base.startMm.dx + ux * curLo,
        base.startMm.dy + uy * curLo,
      );
      final b = Offset(
        base.startMm.dx + ux * curHi,
        base.startMm.dy + uy * curHi,
      );
      mergedAll.add(
        RoomJoinSegment(
          startMm: a,
          endMm: b,
          thicknessMm: curThick,
          inwardNormalMm: _inwardNormalFor(a, b, interior),
        ),
      );
    }
    return List<RoomJoinSegment>.unmodifiable(mergedAll);
  }

  String get shortError {
    final msg = error;
    if (msg == null || msg.isEmpty) return 'Cannot place here';
    final colon = msg.indexOf(':');
    if (colon > 0 && colon + 1 < msg.length) {
      return msg.substring(colon + 1).trim();
    }
    return msg;
  }

  String? get apertureResidualsSummary {
    final parts = <String>[];
    for (final op in ghostOpenings) {
      if (!op.matchedExisting) continue;
      final sr = op.startJambResidualMm ?? 0.0;
      final er = op.endJambResidualMm ?? 0.0;
      final wd = op.widthDiffMm ?? 0.0;
      final maxJamb = sr.abs() > er.abs() ? sr.abs() : er.abs();
      if (maxJamb >= 0.5 || wd.abs() >= 0.5) {
        final label = op.kind == 'window' ? 'window' : 'door';
        final bits = <String>[
          if (maxJamb >= 0.5) 'jamb ${maxJamb.round()} mm',
          if (wd.abs() >= 0.5) 'width ${wd > 0 ? '+' : ''}${wd.round()} mm',
        ];
        parts.add('Matched $label (${bits.join(', ')})');
      }
    }
    return parts.isEmpty ? null : parts.join(' · ');
  }

  String? get primaryWarning {
    if (warnings.isNotEmpty) return warnings.first;
    final sw = snapWarning;
    if (sw == null || sw.isEmpty) return null;
    final colon = sw.indexOf(':');
    final clean = (colon > 0 && colon + 1 < sw.length)
        ? sw.substring(colon + 1).trim()
        : sw;
    return 'Snap skipped: $clean';
  }

  bool sameResolvedPlacement(RoomPreviewState? other) {
    if (other == null) return false;
    if (valid != other.valid || snappedTo != other.snappedTo) return false;
    return _jsonValuesClose(resolvedPlacement, other.resolvedPlacement);
  }

  static bool _jsonValuesClose(Object? a, Object? b) {
    if (identical(a, b)) return true;
    if (a is num && b is num) {
      return (a.toDouble() - b.toDouble()).abs() <= 1e-3;
    }
    if (a is List && b is List) {
      if (a.length != b.length) return false;
      for (var i = 0; i < a.length; i++) {
        if (!_jsonValuesClose(a[i], b[i])) return false;
      }
      return true;
    }
    if (a is Map && b is Map) {
      if (a.length != b.length) return false;
      for (final entry in a.entries) {
        if (!b.containsKey(entry.key)) return false;
        if (!_jsonValuesClose(entry.value, b[entry.key])) return false;
      }
      return true;
    }
    return a == b;
  }

  String get commitStatusSummary {
    final area = enclosedAreaM2 != null
        ? '${enclosedAreaM2!.toStringAsFixed(2)} m²'
        : '';
    final parts = <String>[
      if (area.isNotEmpty) area,
      if (reusedHostWallIds.isNotEmpty)
        '${reusedHostWallIds.length} shared ${reusedHostWallIds.length == 1 ? 'wall' : 'walls'}',
      if (matchedOpeningsCount > 0)
        '$matchedOpeningsCount matched ${matchedOpeningsCount == 1 ? 'opening' : 'openings'}',
      if (placedItemsCount > 0)
        '$placedItemsCount ${placedItemsCount == 1 ? 'item' : 'items'}',
    ];
    return parts.isEmpty
        ? 'Placed $roomName'
        : 'Placed $roomName (${parts.join(' · ')})';
  }

  static RoomPreviewState fromJson(
    Map<String, Object?> raw, {
    required String roomName,
  }) {
    final valid = raw['valid'] == true;
    final snappedTo = switch (raw['snappedTo']) {
      'opening' => RoomSnapTarget.opening,
      'wall' => RoomSnapTarget.wall,
      _ => RoomSnapTarget.none,
    };
    final resolvedPlacement = raw['resolvedPlacement'] is Map
        ? Map<String, Object?>.from(raw['resolvedPlacement'] as Map)
        : const <String, Object?>{};
    final clearRing = _parsePoints(raw['clearRingMm']);
    final ghostOpenings = <GhostOpeningSegment>[];
    if (raw['ghostOpenings'] is List) {
      for (final item in raw['ghostOpenings'] as List) {
        if (item is! Map) continue;
        final start = _parsePoint(item['startMm']);
        final end = _parsePoint(item['endMm']);
        if (start == null || end == null) continue;
        ghostOpenings.add(
          GhostOpeningSegment(
            fragmentOpeningIndex:
                (item['fragmentOpeningIndex'] as num?)?.toInt() ?? 0,
            kind: (item['kind'] as String?) ?? 'door',
            startMm: start,
            endMm: end,
            matchedExisting: item['matchedExisting'] == true,
            startJambResidualMm: (item['startJambResidualMm'] as num?)
                ?.toDouble(),
            endJambResidualMm: (item['endJambResidualMm'] as num?)?.toDouble(),
            widthDiffMm: (item['widthDiffMm'] as num?)?.toDouble(),
          ),
        );
      }
    }

    final report = raw['report'] is Map
        ? Map<String, Object?>.from(raw['report'] as Map)
        : null;
    final finalFaceOuter = report != null && report['finalFace'] is Map
        ? _parsePoints((report['finalFace'] as Map)['outerMm'])
        : const <Offset>[];
    final finalWalls = <GhostWallSegment>[];
    if (report != null && report['finalWalls'] is List) {
      for (final item in report['finalWalls'] as List) {
        if (item is! Map) continue;
        final start = _parsePoint(item['startMm']);
        final end = _parsePoint(item['endMm']);
        if (start == null || end == null) continue;
        finalWalls.add(
          GhostWallSegment(
            id: (item['id'] as String?) ?? '',
            startMm: start,
            endMm: end,
            thicknessMm: (item['thicknessMm'] as num?)?.toDouble() ?? 120.0,
            isNew: item['isNew'] == true,
            originWallId: item['originWallId'] as String?,
            fragmentWallIndex: (item['fragmentWallIndex'] as num?)?.toInt(),
          ),
        );
      }
    }
    final reusedHosts = <String>{};
    if (report != null && report['reusedHostWallIds'] is List) {
      for (final id in report['reusedHostWallIds'] as List) {
        if (id is String) reusedHosts.add(id);
      }
    }
    int matchedOps = 0;
    int createdOps = 0;
    if (report != null && report['openings'] is List) {
      for (final item in report['openings'] as List) {
        if (item is! Map) continue;
        if (item['status'] == 'matchedExisting') {
          matchedOps++;
        } else if (item['status'] == 'created') {
          createdOps++;
        }
      }
    }
    final placedItems = report != null && report['placedItemIds'] is List
        ? (report['placedItemIds'] as List).length
        : 0;
    final warnings = <String>[];
    if (report != null && report['warnings'] is List) {
      for (final w in report['warnings'] as List) {
        if (w is String) warnings.add(w);
      }
    }

    return RoomPreviewState(
      valid: valid,
      snappedTo: snappedTo,
      resolvedPlacement: resolvedPlacement,
      clearRingMm: clearRing,
      finalFaceOuterMm: finalFaceOuter,
      finalWalls: finalWalls,
      ghostOpenings: ghostOpenings,
      reusedHostWallIds: reusedHosts,
      roomName: roomName,
      roomRecordId: report?['roomRecordId'] as String?,
      roomSeedMm: _parsePoint(report?['roomSeedMm']),
      enclosedAreaM2: (report?['enclosedAreaM2'] as num?)?.toDouble(),
      matchedOpeningsCount: matchedOps,
      createdOpeningsCount: createdOps,
      placedItemsCount: placedItems,
      error: raw['error'] as String?,
      snapWarning: raw['snapWarning'] as String?,
      warnings: warnings,
    );
  }

  static Offset? _parsePoint(Object? value) {
    if (value is List && value.length >= 2) {
      final x = (value[0] as num?)?.toDouble();
      final y = (value[1] as num?)?.toDouble();
      if (x != null && y != null && x.isFinite && y.isFinite) {
        return Offset(x, y);
      }
    }
    return null;
  }

  static List<Offset> _parsePoints(Object? value) {
    if (value is! List) return const [];
    final out = <Offset>[];
    for (final item in value) {
      final pt = _parsePoint(item);
      if (pt != null) out.add(pt);
    }
    return out;
  }
}

/// Normalizes a CCW room rotation angle in degrees into `[0, 360)`.
double normalizeRoomRotationDeg(double deg) {
  if (!deg.isFinite) return 0.0;
  final m = deg % 360.0;
  return m < 0 ? m + 360.0 : m;
}
