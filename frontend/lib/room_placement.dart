import 'dart:convert';
import 'dart:typed_data';
import 'dart:ui';

/// Maximum byte size accepted for a RoomFragment JSON payload (512 KiB).
/// Mirrors `MAX_FRAGMENT_JSON_BYTES` in `domowik-edit`.
const int maxRoomFragmentBytes = 512 * 1024;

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

  /// The digests of the models this fragment's items name, in first-use
  /// order, without the placeholder or malformed values.
  List<String> get modelDigests {
    final items = json['items'];
    if (items is! List) return const [];
    final digests = <String>{};
    for (final item in items) {
      if (item is! Map) continue;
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

class GhostWallSegment {
  const GhostWallSegment({
    required this.id,
    required this.startMm,
    required this.endMm,
    required this.thicknessMm,
    required this.isNew,
  });

  final String id;
  final Offset startMm;
  final Offset endMm;
  final double thicknessMm;
  final bool isNew;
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
