import 'dart:async';

import 'package:flutter/material.dart';

import 'account.dart';
import 'asset_library.dart';
import 'plan_painter.dart';
import 'planner_theme.dart';
import 'property_planner.dart';

/// Even-odd ray-casting point-in-polygon check used only as a UI hint to
/// pre-group the HomeHero item picker by the enclosing room's linked location.
bool pointInPolygon(Offset point, List<Offset> polygon) {
  if (polygon.length < 3) return false;
  var inside = false;
  for (var i = 0, j = polygon.length - 1; i < polygon.length; j = i++) {
    final xi = polygon[i].dx;
    final yi = polygon[i].dy;
    final xj = polygon[j].dx;
    final yj = polygon[j].dy;
    final intersects =
        ((yi > point.dy) != (yj > point.dy)) &&
        (point.dx < (xj - xi) * (point.dy - yi) / (yj - yi) + xi);
    if (intersects) inside = !inside;
  }
  return inside;
}

/// Returns whether [point] lies inside [room]'s outer ring and outside holes.
bool pointInRoomRing(Offset point, Ring room) {
  if (!pointInPolygon(point, room.outer)) return false;
  for (final hole in room.holes) {
    if (pointInPolygon(point, hole)) return false;
  }
  return true;
}

/// Returns the `recordId` of the room face enclosing [pointMm], if any.
String? findEnclosingRoomRecordId(Offset pointMm, List<Ring> rooms) {
  for (final room in rooms) {
    final recordId = room.recordId;
    if (recordId == null || recordId.isEmpty) continue;
    if (pointInRoomRing(pointMm, room)) return recordId;
  }
  return null;
}

/// Returns the enclosing room's `recordId` for a placed [asset], checking its
/// anchor position first and falling back to its footprint centroid/corners.
String? findAssetEnclosingRoomRecordId(
  AssetFootprint asset,
  List<Ring> rooms,
) {
  final direct = findEnclosingRoomRecordId(asset.position, rooms);
  if (direct != null) return direct;
  if (asset.corners.isNotEmpty) {
    var sumX = 0.0;
    var sumY = 0.0;
    for (final corner in asset.corners) {
      sumX += corner.dx;
      sumY += corner.dy;
    }
    final centroid = Offset(
      sumX / asset.corners.length,
      sumY / asset.corners.length,
    );
    final byCentroid = findEnclosingRoomRecordId(centroid, rooms);
    if (byCentroid != null) return byCentroid;
    for (final corner in asset.corners) {
      final byCorner = findEnclosingRoomRecordId(corner, rooms);
      if (byCorner != null) return byCorner;
    }
  }
  return null;
}

/// Formats an ISO-8601 date or timestamp string into a concise readable date
/// (for example `May 15, 2026`). Falls back to the trimmed raw string.
String formatAssetItemDueDate(String raw) {
  final trimmed = raw.trim();
  if (trimmed.isEmpty) return '';
  final parsed = DateTime.tryParse(trimmed);
  if (parsed == null) return trimmed;
  const months = [
    'Jan',
    'Feb',
    'Mar',
    'Apr',
    'May',
    'Jun',
    'Jul',
    'Aug',
    'Sep',
    'Oct',
    'Nov',
    'Dec',
  ];
  return '${months[parsed.month - 1]} ${parsed.day}, ${parsed.year}';
}

String assetItemErrorMessage(Object error) {
  if (error is AccountException) {
    return switch (error.code) {
      'property-unlinked' =>
        'Link this plan to a HomeHero property in Property plans first.',
      'item-not-found' =>
        'That HomeHero item is no longer available in this property.',
      'asset-not-found' =>
        'Save the online plan before linking a newly placed object.',
      'property-access-restricted' =>
        'The signed-in Planner account cannot access this HomeHero property.',
      'property-integration-disabled' =>
        'HomeHero property linking is not enabled on this Planner service.',
      'property-upstream-unavailable' || 'property-upstream-denied' =>
        'HomeHero could not confirm current access. Refresh and try again.',
      _ => error.message,
    };
  }
  return '$error';
}

/// Runtime-only in-memory state for 1:1 placed asset <-> HomeHero item cards.
///
/// No HomeHero identifiers or warranty metadata are ever persisted into `.domo`
/// files; all mappings live strictly on the hosted API and in this controller.
class AssetItemCardController extends ChangeNotifier {
  AccountSession? _session;
  String? _planId;
  PlannerPlanContext? _planContext;
  final Map<String, PlannerAssetItemCard> _cardsByAssetId = {};
  final Map<String, String> _errorsByAssetId = {};
  String? _loadingAssetId;
  String? _workingAssetId;
  (AccountSession, String, String)? _requestedKey;
  int _generation = 0;

  PlannerPlanContext? get planContext => _planContext;

  PlannerAssetItemCard? cardFor(String assetInstanceId) =>
      _cardsByAssetId[assetInstanceId];

  String? errorFor(String assetInstanceId) => _errorsByAssetId[assetInstanceId];

  bool isLoading(String assetInstanceId) => _loadingAssetId == assetInstanceId;

  bool isWorking(String assetInstanceId) => _workingAssetId == assetInstanceId;

  bool _matchesScope(AccountSession session, String planId) =>
      identical(_session, session) && _planId == planId;

  void _ensureScope(AccountSession session, String planId) {
    if (_matchesScope(session, planId)) return;
    _generation++;
    _session = session;
    _planId = planId;
    _planContext = null;
    _cardsByAssetId.clear();
    _errorsByAssetId.clear();
    _loadingAssetId = null;
    _workingAssetId = null;
    _requestedKey = null;
  }

  /// Clears all cached HomeHero card state when plan, account or server changes.
  void reset() {
    final hadState =
        _session != null ||
        _planId != null ||
        _planContext != null ||
        _cardsByAssetId.isNotEmpty ||
        _errorsByAssetId.isNotEmpty ||
        _loadingAssetId != null ||
        _workingAssetId != null ||
        _requestedKey != null;
    _generation++;
    _session = null;
    _planId = null;
    _planContext = null;
    _cardsByAssetId.clear();
    _errorsByAssetId.clear();
    _loadingAssetId = null;
    _workingAssetId = null;
    _requestedKey = null;
    if (hadState) notifyListeners();
  }

  /// Invalidates only the cached room-location context (for example after the
  /// user edits room-to-location links in the room inventory dialog).
  void invalidatePlanContext() {
    _planContext = null;
  }

  /// Seeds a [PlannerPlanContext] already fetched by the host workflow.
  void seedPlanContext(
    AccountSession session,
    String planId,
    PlannerPlanContext context,
  ) {
    _ensureScope(session, planId);
    _planContext = context;
  }

  /// Schedules a fetch for [assetInstanceId] if not yet loaded for this
  /// `(session, planId)` scope. Safe to invoke during `build()`.
  void ensureAssetLoaded({
    required PropertyPlannerClient client,
    required AccountSession session,
    required String planId,
    required String assetInstanceId,
  }) {
    final sameScope = _matchesScope(session, planId);
    if (sameScope &&
        (_cardsByAssetId.containsKey(assetInstanceId) ||
            _errorsByAssetId.containsKey(assetInstanceId) ||
            _requestedKey == (session, planId, assetInstanceId))) {
      return;
    }
    if (!sameScope) {
      _ensureScope(session, planId);
    }
    _requestedKey = (session, planId, assetInstanceId);
    final generation = _generation;
    scheduleMicrotask(() {
      if (generation != _generation || !_matchesScope(session, planId)) return;
      unawaited(
        loadAssetCard(
          client: client,
          session: session,
          planId: planId,
          assetInstanceId: assetInstanceId,
        ),
      );
    });
  }

  Future<void> loadAssetCard({
    required PropertyPlannerClient client,
    required AccountSession session,
    required String planId,
    required String assetInstanceId,
  }) async {
    _ensureScope(session, planId);
    final generation = _generation;
    _requestedKey = (session, planId, assetInstanceId);
    _loadingAssetId = assetInstanceId;
    _errorsByAssetId.remove(assetInstanceId);
    notifyListeners();
    try {
      final card = await client.fetchAssetItem(
        session,
        planId,
        assetInstanceId,
      );
      if (generation != _generation || !_matchesScope(session, planId)) return;
      _cardsByAssetId[assetInstanceId] = card;
      _errorsByAssetId.remove(assetInstanceId);
      if (_loadingAssetId == assetInstanceId) _loadingAssetId = null;
      notifyListeners();
    } on Object catch (error) {
      if (generation != _generation || !_matchesScope(session, planId)) return;
      final detail = assetItemErrorMessage(error);
      _errorsByAssetId[assetInstanceId] = _cardsByAssetId.containsKey(assetInstanceId)
          ? 'Could not refresh HomeHero item — displayed details may be stale. $detail'
          : detail;
      if (_loadingAssetId == assetInstanceId) _loadingAssetId = null;
      notifyListeners();
    }
  }

  Future<PlannerPlanContext?> ensurePlanContext({
    required PropertyPlannerClient client,
    required AccountSession session,
    required String planId,
  }) async {
    _ensureScope(session, planId);
    if (_planContext != null) return _planContext;
    final generation = _generation;
    try {
      final context = await client.planPropertyContext(session, planId);
      if (generation != _generation || !_matchesScope(session, planId)) {
        return null;
      }
      _planContext = context;
      return context;
    } on Object {
      return null;
    }
  }

  /// Resolves the HomeHero `(locationId, locationName)` linked to the room
  /// enclosing [asset], if a cached [PlannerPlanContext] is available.
  ({String? locationId, String? locationName}) enclosingRoomLocation(
    AssetFootprint asset,
    List<Ring> rooms,
  ) {
    final context = _planContext;
    if (context == null) return (locationId: null, locationName: null);
    final roomId = findAssetEnclosingRoomRecordId(asset, rooms);
    if (roomId == null) return (locationId: null, locationName: null);
    final roomLink = context.roomLinks
        .where((link) => link.roomId == roomId)
        .firstOrNull;
    if (roomLink == null) return (locationId: null, locationName: null);
    final location = context.locations
        .where((loc) => loc.id == roomLink.locationId)
        .firstOrNull;
    return (locationId: roomLink.locationId, locationName: location?.name);
  }

  Future<bool> linkAsset({
    required PropertyPlannerClient client,
    required AccountSession session,
    required String planId,
    required String assetInstanceId,
    required PlannerAssetItemDetail item,
  }) async {
    _ensureScope(session, planId);
    final generation = _generation;
    _workingAssetId = assetInstanceId;
    _errorsByAssetId.remove(assetInstanceId);
    notifyListeners();
    try {
      final linkedCard = await client.linkAssetItem(
        session,
        planId,
        assetInstanceId,
        item.id,
      );
      if (generation != _generation || !_matchesScope(session, planId)) {
        return false;
      }
      _cardsByAssetId[assetInstanceId] = linkedCard;
      _errorsByAssetId.remove(assetInstanceId);
      if (_workingAssetId == assetInstanceId) _workingAssetId = null;
      notifyListeners();
      return true;
    } on Object catch (error) {
      if (generation != _generation || !_matchesScope(session, planId)) {
        return false;
      }
      _errorsByAssetId[assetInstanceId] = assetItemErrorMessage(error);
      if (_workingAssetId == assetInstanceId) _workingAssetId = null;
      notifyListeners();
      return false;
    }
  }

  Future<bool> unlinkAsset({
    required PropertyPlannerClient client,
    required AccountSession session,
    required String planId,
    required String assetInstanceId,
  }) async {
    _ensureScope(session, planId);
    final generation = _generation;
    _workingAssetId = assetInstanceId;
    _errorsByAssetId.remove(assetInstanceId);
    notifyListeners();
    try {
      await client.unlinkAssetItem(session, planId, assetInstanceId);
      if (generation != _generation || !_matchesScope(session, planId)) {
        return false;
      }
      _cardsByAssetId[assetInstanceId] = PlannerAssetItemCard(
        linked: false,
        assetInstanceId: assetInstanceId,
      );
      _errorsByAssetId.remove(assetInstanceId);
      if (_workingAssetId == assetInstanceId) _workingAssetId = null;
      notifyListeners();
      return true;
    } on Object catch (error) {
      if (generation != _generation || !_matchesScope(session, planId)) {
        return false;
      }
      _errorsByAssetId[assetInstanceId] = assetItemErrorMessage(error);
      if (_workingAssetId == assetInstanceId) _workingAssetId = null;
      notifyListeners();
      return false;
    }
  }

  Future<bool> openItem({
    required PropertyPlannerClient client,
    required String assetInstanceId,
    required PlannerAssetItemDetail item,
  }) async {
    final uri = validatedHomeHeroItemUri(
      item.detailsUrl,
      expectedItemId: item.id,
    );
    if (uri == null) {
      _errorsByAssetId[assetInstanceId] =
          'HomeHero returned an unsafe item link.';
      notifyListeners();
      return false;
    }
    return client.openItemUri(uri);
  }
}

/// Inspector card showing the 1:1 HomeHero inventory item linked to a placed
/// 2D/3D object, a stale notice when the item was removed, or a quiet link CTA.
class HomeHeroAssetItemCard extends StatelessWidget {
  const HomeHeroAssetItemCard({
    super.key,
    required this.card,
    this.loading = false,
    this.working = false,
    this.error,
    this.onOpenItem,
    this.onLink,
    this.onUnlink,
    this.onRetry,
  });

  final PlannerAssetItemCard? card;
  final bool loading;
  final bool working;
  final String? error;
  final Future<void> Function(PlannerAssetItemDetail item)? onOpenItem;
  final VoidCallback? onLink;
  final VoidCallback? onUnlink;
  final VoidCallback? onRetry;

  @override
  Widget build(BuildContext context) {
    final current = card;
    if (loading && current == null) {
      return Container(
        key: const ValueKey('asset-item-card-loading'),
        margin: const EdgeInsets.only(bottom: 12),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        decoration: BoxDecoration(
          color: PlannerColors.surfaceMuted,
          borderRadius: BorderRadius.circular(12),
          border: Border.all(color: PlannerColors.hairline),
        ),
        child: const Row(
          children: [
            SizedBox(
              width: 14,
              height: 14,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
            SizedBox(width: 10),
            Expanded(
              child: Text(
                'Checking HomeHero item…',
                style: TextStyle(
                  fontSize: 12,
                  color: PlannerColors.inkSecondary,
                ),
              ),
            ),
          ],
        ),
      );
    }

    if (current != null && current.linked && current.item != null) {
      return _buildLinkedCard(context, current.item!);
    }

    if (current != null && current.linked && (current.stale || current.item == null)) {
      return _buildStaleCard(context);
    }

    return _buildUnlinkedControl(context);
  }

  Widget _buildLinkedCard(BuildContext context, PlannerAssetItemDetail item) {
    final subtitleParts = [
      if (item.brand != null) item.brand!,
      if (item.model != null) item.model!,
    ];
    final subtitle = subtitleParts.join(' · ');
    final attachmentLabel = _attachmentPillLabel(item);
    final warrantyPill = _warrantyPillSpec(item);

    return Container(
      key: const ValueKey('asset-item-card-linked'),
      margin: const EdgeInsets.only(bottom: 12),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: PlannerColors.surface,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(
          color: PlannerColors.primary.withValues(alpha: 0.28),
        ),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                decoration: BoxDecoration(
                  color: PlannerColors.primarySubtle,
                  borderRadius: BorderRadius.circular(999),
                ),
                child: const Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Icon(
                      Icons.home_work_outlined,
                      size: 13,
                      color: PlannerColors.primarySubtleInk,
                    ),
                    SizedBox(width: 4),
                    Text(
                      'HomeHero',
                      style: TextStyle(
                        fontSize: 11,
                        fontWeight: FontWeight.w600,
                        color: PlannerColors.primarySubtleInk,
                      ),
                    ),
                  ],
                ),
              ),
              if (item.locationName != null) ...[
                const SizedBox(width: 6),
                Expanded(
                  child: Text(
                    item.locationName!,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(
                      fontSize: 11,
                      color: PlannerColors.inkSecondary,
                    ),
                  ),
                ),
              ] else
                const Spacer(),
              IconButton(
                key: const ValueKey('asset-item-unlink'),
                tooltip: 'Unlink HomeHero item',
                visualDensity: VisualDensity.compact,
                constraints: const BoxConstraints.tightFor(
                  width: 28,
                  height: 28,
                ),
                padding: EdgeInsets.zero,
                onPressed: working ? null : onUnlink,
                icon: const Icon(
                  Icons.link_off,
                  size: 16,
                  color: PlannerColors.inkSecondary,
                ),
              ),
            ],
          ),
          const SizedBox(height: 8),
          Text(
            item.name,
            key: const ValueKey('asset-item-card-name'),
            style: const TextStyle(
              fontSize: 14,
              fontWeight: FontWeight.w600,
              color: PlannerColors.ink,
            ),
          ),
          if (subtitle.isNotEmpty) ...[
            const SizedBox(height: 2),
            Text(
              subtitle,
              key: const ValueKey('asset-item-card-subtitle'),
              style: const TextStyle(
                fontSize: 12,
                color: PlannerColors.inkSecondary,
              ),
            ),
          ],
          if (warrantyPill != null || attachmentLabel != null) ...[
            const SizedBox(height: 8),
            Wrap(
              spacing: 6,
              runSpacing: 6,
              children: [
                if (warrantyPill != null)
                  _StatusPill(
                    key: const ValueKey('asset-item-warranty-pill'),
                    icon: warrantyPill.icon,
                    label: warrantyPill.label,
                    background: warrantyPill.background,
                    foreground: warrantyPill.foreground,
                    border: warrantyPill.border,
                  ),
                if (attachmentLabel != null)
                  _StatusPill(
                    key: const ValueKey('asset-item-attachments-pill'),
                    icon: item.hasPdf
                        ? Icons.picture_as_pdf_outlined
                        : Icons.attach_file,
                    label: attachmentLabel,
                    background: PlannerColors.surfaceMuted,
                    foreground: PlannerColors.ink,
                    border: PlannerColors.hairline,
                  ),
              ],
            ),
          ],
          if (item.nextTaskTitle != null) ...[
            const SizedBox(height: 8),
            Container(
              key: const ValueKey('asset-item-next-task'),
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
              decoration: BoxDecoration(
                color: PlannerColors.surfaceMuted,
                borderRadius: BorderRadius.circular(8),
                border: Border.all(color: PlannerColors.hairline),
              ),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  const Padding(
                    padding: EdgeInsets.only(top: 1),
                    child: Icon(
                      Icons.event_note_outlined,
                      size: 14,
                      color: PlannerColors.inkSecondary,
                    ),
                  ),
                  const SizedBox(width: 6),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          item.nextTaskTitle!,
                          style: const TextStyle(
                            fontSize: 12,
                            fontWeight: FontWeight.w500,
                            color: PlannerColors.ink,
                          ),
                        ),
                        if (item.nextTaskDueAt != null)
                          Text(
                            'Due ${formatAssetItemDueDate(item.nextTaskDueAt!)}',
                            style: const TextStyle(
                              fontSize: 11,
                              color: PlannerColors.inkSecondary,
                            ),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ],
          if (error != null) ...[
            const SizedBox(height: 8),
            Text(
              error!,
              key: const ValueKey('asset-item-card-error'),
              style: const TextStyle(
                fontSize: 11,
                color: PlannerColors.danger,
              ),
            ),
          ],
          const SizedBox(height: 10),
          Row(
            children: [
              Expanded(
                child: FilledButton.tonalIcon(
                  key: const ValueKey('asset-item-open-homehero'),
                  onPressed: working || onOpenItem == null
                      ? null
                      : () => onOpenItem!(item),
                  style: FilledButton.styleFrom(
                    backgroundColor: PlannerColors.primarySubtle,
                    foregroundColor: PlannerColors.primarySubtleInk,
                    padding: const EdgeInsets.symmetric(
                      horizontal: 12,
                      vertical: 8,
                    ),
                    textStyle: const TextStyle(
                      fontSize: 12,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  icon: const Icon(Icons.open_in_new, size: 15),
                  label: const Text('Open in HomeHero'),
                ),
              ),
              if (onLink != null) ...[
                const SizedBox(width: 6),
                IconButton(
                  key: const ValueKey('asset-item-change'),
                  tooltip: 'Change linked HomeHero item',
                  visualDensity: VisualDensity.compact,
                  constraints: const BoxConstraints.tightFor(
                    width: 32,
                    height: 32,
                  ),
                  padding: EdgeInsets.zero,
                  onPressed: working ? null : onLink,
                  icon: const Icon(
                    Icons.swap_horiz,
                    size: 17,
                    color: PlannerColors.inkSecondary,
                  ),
                ),
              ],
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildStaleCard(BuildContext context) {
    return Container(
      key: const ValueKey('asset-item-card-stale'),
      margin: const EdgeInsets.only(bottom: 12),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: PlannerColors.amberSubtle,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: PlannerColors.amberBorder),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          const Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Icon(
                Icons.warning_amber_rounded,
                size: 17,
                color: PlannerColors.amber,
              ),
              SizedBox(width: 8),
              Expanded(
                child: Text(
                  'Linked HomeHero item was removed',
                  style: TextStyle(
                    fontSize: 13,
                    fontWeight: FontWeight.w600,
                    color: PlannerColors.ink,
                  ),
                ),
              ),
            ],
          ),
          if (error != null) ...[
            const SizedBox(height: 6),
            Text(
              error!,
              key: const ValueKey('asset-item-card-error'),
              style: const TextStyle(
                fontSize: 11,
                color: PlannerColors.danger,
              ),
            ),
          ],
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 6,
            children: [
              OutlinedButton.icon(
                key: const ValueKey('asset-item-stale-unlink'),
                onPressed: working ? null : onUnlink,
                style: OutlinedButton.styleFrom(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 6,
                  ),
                  textStyle: const TextStyle(
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                icon: const Icon(Icons.link_off, size: 15),
                label: const Text('Unlink'),
              ),
              FilledButton.tonalIcon(
                key: const ValueKey('asset-item-stale-relink'),
                onPressed: working ? null : onLink,
                style: FilledButton.styleFrom(
                  backgroundColor: PlannerColors.primarySubtle,
                  foregroundColor: PlannerColors.primarySubtleInk,
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 6,
                  ),
                  textStyle: const TextStyle(
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                  ),
                ),
                icon: const Icon(Icons.link, size: 15),
                label: const Text('Relink…'),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildUnlinkedControl(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          OutlinedButton.icon(
            key: const ValueKey('asset-item-link-button'),
            onPressed: working ? null : onLink,
            style: OutlinedButton.styleFrom(
              foregroundColor: PlannerColors.inkSecondary,
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
              textStyle: const TextStyle(
                fontSize: 12,
                fontWeight: FontWeight.w600,
              ),
            ),
            icon: const Icon(Icons.link, size: 16),
            label: const Text('Link to HomeHero item…'),
          ),
          if (error != null) ...[
            const SizedBox(height: 6),
            Row(
              children: [
                Expanded(
                  child: Text(
                    error!,
                    key: const ValueKey('asset-item-card-error'),
                    style: const TextStyle(
                      fontSize: 11,
                      color: PlannerColors.danger,
                    ),
                  ),
                ),
                if (onRetry != null)
                  IconButton(
                    key: const ValueKey('asset-item-retry'),
                    tooltip: 'Retry',
                    visualDensity: VisualDensity.compact,
                    constraints: const BoxConstraints.tightFor(
                      width: 28,
                      height: 28,
                    ),
                    padding: EdgeInsets.zero,
                    onPressed: working ? null : onRetry,
                    icon: const Icon(Icons.refresh, size: 16),
                  ),
              ],
            ),
          ],
        ],
      ),
    );
  }
}

/// Compact floating pill shown in 3D view when a linked 3D asset is selected.
/// Hidden automatically when Clean View mode is active.
class HomeHero3dAssetPill extends StatelessWidget {
  const HomeHero3dAssetPill({
    super.key,
    required this.card,
    this.onOpenItem,
    this.onInspect,
  });

  final PlannerAssetItemCard card;
  final Future<void> Function(PlannerAssetItemDetail item)? onOpenItem;
  final VoidCallback? onInspect;

  @override
  Widget build(BuildContext context) {
    if (!card.linked) return const SizedBox.shrink();
    final item = card.item;
    final warrantyPill = item == null ? null : _warrantyPillSpec(item);

    return ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 320),
      child: Material(
        key: const ValueKey('homehero-3d-asset-pill'),
        color: PlannerColors.surface.withValues(alpha: 0.94),
        elevation: 2,
        shadowColor: Colors.black.withValues(alpha: 0.12),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(14),
          side: BorderSide(
            color: item == null
                ? PlannerColors.amberBorder
                : PlannerColors.hairline,
          ),
        ),
        child: InkWell(
          borderRadius: BorderRadius.circular(14),
          onTap: onInspect,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            child: item == null
                ? const Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(
                        Icons.warning_amber_rounded,
                        size: 16,
                        color: PlannerColors.amber,
                      ),
                      SizedBox(width: 8),
                      Flexible(
                        child: Text(
                          'Linked HomeHero item was removed',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(
                            fontSize: 12,
                            fontWeight: FontWeight.w500,
                            color: PlannerColors.ink,
                          ),
                        ),
                      ),
                    ],
                  )
                : Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Container(
                        width: 28,
                        height: 28,
                        decoration: BoxDecoration(
                          color: PlannerColors.primarySubtle,
                          borderRadius: BorderRadius.circular(8),
                        ),
                        child: const Icon(
                          Icons.home_work_outlined,
                          size: 16,
                          color: PlannerColors.primarySubtleInk,
                        ),
                      ),
                      const SizedBox(width: 8),
                      Flexible(
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              item.name,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: const TextStyle(
                                fontSize: 12,
                                fontWeight: FontWeight.w600,
                                color: PlannerColors.ink,
                              ),
                            ),
                            if (warrantyPill != null || item.hasPdf)
                              Padding(
                                padding: const EdgeInsets.only(top: 2),
                                child: Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    if (warrantyPill != null) ...[
                                      Icon(
                                        warrantyPill.icon,
                                        size: 12,
                                        color: warrantyPill.foreground,
                                      ),
                                      const SizedBox(width: 3),
                                      Flexible(
                                        child: Text(
                                          warrantyPill.label,
                                          maxLines: 1,
                                          overflow: TextOverflow.ellipsis,
                                          style: TextStyle(
                                            fontSize: 11,
                                            color: warrantyPill.foreground,
                                          ),
                                        ),
                                      ),
                                    ],
                                    if (warrantyPill != null && item.hasPdf)
                                      const Padding(
                                        padding: EdgeInsets.symmetric(
                                          horizontal: 4,
                                        ),
                                        child: Text(
                                          '·',
                                          style: TextStyle(
                                            fontSize: 11,
                                            color: PlannerColors.inkSecondary,
                                          ),
                                        ),
                                      ),
                                    if (item.hasPdf) ...[
                                      const Icon(
                                        Icons.picture_as_pdf_outlined,
                                        size: 12,
                                        color: PlannerColors.inkSecondary,
                                      ),
                                      const SizedBox(width: 2),
                                      const Text(
                                        'PDF',
                                        style: TextStyle(
                                          fontSize: 11,
                                          color: PlannerColors.inkSecondary,
                                        ),
                                      ),
                                    ],
                                  ],
                                ),
                              ),
                          ],
                        ),
                      ),
                      if (onOpenItem != null) ...[
                        const SizedBox(width: 6),
                        IconButton(
                          key: const ValueKey('homehero-3d-pill-open'),
                          tooltip: 'Open in HomeHero',
                          visualDensity: VisualDensity.compact,
                          constraints: const BoxConstraints.tightFor(
                            width: 28,
                            height: 28,
                          ),
                          padding: EdgeInsets.zero,
                          onPressed: () => onOpenItem!(item),
                          icon: const Icon(
                            Icons.open_in_new,
                            size: 16,
                            color: PlannerColors.primary,
                          ),
                        ),
                      ],
                    ],
                  ),
          ),
        ),
      ),
    );
  }
}

/// Fast search picker dialog for linking a placed 2D/3D object to a HomeHero
/// inventory item. Items in [preferredLocationId] are pre-grouped at the top.
Future<PlannerAssetItemDetail?> showAssetItemLinkPickerDialog(
  BuildContext context, {
  required PropertyPlannerClient client,
  required AccountSession session,
  required String planId,
  required String assetName,
  String? preferredLocationId,
  String? preferredLocationName,
  String? currentItemId,
  required bool Function() isContextCurrent,
  required Listenable sessionChanges,
  required Listenable contextChanges,
}) => showDialog<PlannerAssetItemDetail>(
  context: context,
  builder: (_) => AssetItemLinkPickerDialog(
    client: client,
    session: session,
    planId: planId,
    assetName: assetName,
    preferredLocationId: preferredLocationId,
    preferredLocationName: preferredLocationName,
    currentItemId: currentItemId,
    isContextCurrent: isContextCurrent,
    sessionChanges: sessionChanges,
    contextChanges: contextChanges,
  ),
);

class AssetItemLinkPickerDialog extends StatefulWidget {
  const AssetItemLinkPickerDialog({
    super.key,
    required this.client,
    required this.session,
    required this.planId,
    required this.assetName,
    this.preferredLocationId,
    this.preferredLocationName,
    this.currentItemId,
    required this.isContextCurrent,
    required this.sessionChanges,
    required this.contextChanges,
  });

  final PropertyPlannerClient client;
  final AccountSession session;
  final String planId;
  final String assetName;
  final String? preferredLocationId;
  final String? preferredLocationName;
  final String? currentItemId;
  final bool Function() isContextCurrent;
  final Listenable sessionChanges;
  final Listenable contextChanges;

  @override
  State<AssetItemLinkPickerDialog> createState() =>
      _AssetItemLinkPickerDialogState();
}

class _AssetItemLinkPickerDialogState extends State<AssetItemLinkPickerDialog> {
  final TextEditingController _searchController = TextEditingController();
  List<PlannerAssetItemDetail>? _items;
  String? _error;
  bool _loading = true;
  int _generation = 0;

  @override
  void initState() {
    super.initState();
    widget.sessionChanges.addListener(_invalidateStaleContext);
    widget.contextChanges.addListener(_invalidateStaleContext);
    _searchController.addListener(_onSearchChanged);
    _refresh();
  }

  void _onSearchChanged() {
    if (mounted) setState(() {});
  }

  void _invalidateStaleContext() {
    _generation++;
    if (!mounted) return;
    setState(() {
      _items = null;
      _loading = false;
      _error = 'The account or plan changed. Close and reopen this picker.';
    });
  }

  bool _requestIsCurrent(int generation) {
    if (!mounted || generation != _generation) return false;
    if (!widget.isContextCurrent()) {
      _invalidateStaleContext();
      return false;
    }
    return true;
  }

  Future<void> _refresh() async {
    if (!widget.isContextCurrent()) {
      _invalidateStaleContext();
      return;
    }
    final generation = ++_generation;
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final items = await widget.client.fetchPropertyItems(
        widget.session,
        widget.planId,
      );
      if (!_requestIsCurrent(generation)) return;
      setState(() {
        _items = items;
        _loading = false;
      });
    } on Object catch (error) {
      if (!_requestIsCurrent(generation)) return;
      setState(() {
        _items = null;
        _loading = false;
        _error = assetItemErrorMessage(error);
      });
    }
  }

  @override
  void dispose() {
    _generation++;
    widget.sessionChanges.removeListener(_invalidateStaleContext);
    widget.contextChanges.removeListener(_invalidateStaleContext);
    _searchController.removeListener(_onSearchChanged);
    _searchController.dispose();
    super.dispose();
  }

  bool _matchesQuery(PlannerAssetItemDetail item, String query) {
    if (query.isEmpty) return true;
    final needle = query.toLowerCase();
    return item.name.toLowerCase().contains(needle) ||
        (item.brand?.toLowerCase().contains(needle) ?? false) ||
        (item.model?.toLowerCase().contains(needle) ?? false) ||
        (item.locationName?.toLowerCase().contains(needle) ?? false);
  }

  @override
  Widget build(BuildContext context) {
    final query = _searchController.text.trim();
    final items = _items ?? const <PlannerAssetItemDetail>[];
    final filtered = [
      for (final item in items)
        if (_matchesQuery(item, query)) item,
    ];
    final preferredId = widget.preferredLocationId;
    final inRoom = preferredId == null
        ? const <PlannerAssetItemDetail>[]
        : [
            for (final item in filtered)
              if (item.locationId == preferredId) item,
          ];
    final otherItems = preferredId == null
        ? filtered
        : [
            for (final item in filtered)
              if (item.locationId != preferredId) item,
          ];
    final roomDisplayName =
        inRoom.firstOrNull?.locationName ??
        widget.preferredLocationName ??
        'This room';

    return AlertDialog(
      key: const ValueKey('asset-item-picker-dialog'),
      title: Text('Link “${widget.assetName}” to HomeHero'),
      content: SizedBox(
        width: 480,
        height: 440,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            TextField(
              key: const ValueKey('asset-item-picker-search'),
              controller: _searchController,
              autofocus: true,
              decoration: InputDecoration(
                hintText: 'Search by name, brand, or model…',
                prefixIcon: const Icon(Icons.search, size: 19),
                suffixIcon: query.isEmpty
                    ? null
                    : IconButton(
                        tooltip: 'Clear search',
                        onPressed: _searchController.clear,
                        icon: const Icon(Icons.close, size: 18),
                      ),
                isDense: true,
                border: const OutlineInputBorder(),
              ),
            ),
            const SizedBox(height: 10),
            Expanded(
              child: _loading
                  ? const Center(child: CircularProgressIndicator())
                  : _error != null
                  ? Center(
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(
                            _error!,
                            key: const ValueKey('asset-item-picker-error'),
                            textAlign: TextAlign.center,
                          ),
                          const SizedBox(height: 12),
                          OutlinedButton.icon(
                            key: const ValueKey('asset-item-picker-retry'),
                            onPressed: _refresh,
                            icon: const Icon(Icons.refresh, size: 16),
                            label: const Text('Retry'),
                          ),
                        ],
                      ),
                    )
                  : filtered.isEmpty
                  ? Center(
                      child: Text(
                        items.isEmpty
                            ? 'No HomeHero items found in this property.'
                            : 'No items match “$query”.',
                        style: const TextStyle(
                          color: PlannerColors.inkSecondary,
                        ),
                      ),
                    )
                  : ListView(
                      key: const ValueKey('asset-item-picker-list'),
                      children: [
                        if (inRoom.isNotEmpty) ...[
                          _PickerSectionHeader(
                            key: const ValueKey(
                              'asset-item-picker-room-header',
                            ),
                            icon: Icons.meeting_room_outlined,
                            label: 'In this room — $roomDisplayName',
                          ),
                          for (final item in inRoom)
                            _buildItemTile(item, showLocation: false),
                          if (otherItems.isNotEmpty) ...[
                            const SizedBox(height: 8),
                            const _PickerSectionHeader(
                              key: ValueKey('asset-item-picker-other-header'),
                              icon: Icons.home_work_outlined,
                              label: 'Other items in property',
                            ),
                          ],
                        ],
                        for (final item in otherItems)
                          _buildItemTile(item, showLocation: true),
                      ],
                    ),
            ),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: const Text('Cancel'),
        ),
      ],
    );
  }

  Widget _buildItemTile(
    PlannerAssetItemDetail item, {
    required bool showLocation,
  }) {
    final subtitleParts = [
      if (item.brand != null) item.brand!,
      if (item.model != null) item.model!,
      if (showLocation && item.locationName != null) item.locationName!,
    ];
    final isCurrent = item.id == widget.currentItemId;
    final warrantyPill = _warrantyPillSpec(item);

    return Card(
      margin: const EdgeInsets.symmetric(vertical: 3),
      clipBehavior: Clip.antiAlias,
      child: ListTile(
        key: ValueKey('asset-item-picker-option-${item.id}'),
        dense: true,
        selected: isCurrent,
        onTap: () {
          if (!widget.isContextCurrent()) {
            _invalidateStaleContext();
            return;
          }
          Navigator.pop(context, item);
        },
        title: Text(
          item.name,
          style: const TextStyle(fontWeight: FontWeight.w600),
        ),
        subtitle: subtitleParts.isEmpty
            ? null
            : Text(
                subtitleParts.join(' · '),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
              ),
        trailing: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (warrantyPill != null)
              Icon(
                warrantyPill.icon,
                size: 16,
                color: warrantyPill.foreground,
              ),
            if (item.hasPdf) ...[
              const SizedBox(width: 4),
              const Icon(
                Icons.picture_as_pdf_outlined,
                size: 16,
                color: PlannerColors.inkSecondary,
              ),
            ],
            if (isCurrent) ...[
              const SizedBox(width: 4),
              const Icon(
                Icons.check_circle,
                size: 16,
                color: PlannerColors.primary,
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _PickerSectionHeader extends StatelessWidget {
  const _PickerSectionHeader({
    super.key,
    required this.icon,
    required this.label,
  });

  final IconData icon;
  final String label;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.fromLTRB(4, 4, 4, 6),
      child: Row(
        children: [
          Icon(icon, size: 15, color: PlannerColors.primary),
          const SizedBox(width: 6),
          Expanded(
            child: Text(
              label,
              style: const TextStyle(
                fontSize: 12,
                fontWeight: FontWeight.w600,
                color: PlannerColors.inkSecondary,
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _StatusPill extends StatelessWidget {
  const _StatusPill({
    super.key,
    required this.icon,
    required this.label,
    required this.background,
    required this.foreground,
    required this.border,
  });

  final IconData icon;
  final String label;
  final Color background;
  final Color foreground;
  final Color border;

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
      decoration: BoxDecoration(
        color: background,
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: border),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(icon, size: 13, color: foreground),
          const SizedBox(width: 4),
          Flexible(
            child: Text(
              label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(
                fontSize: 11,
                fontWeight: FontWeight.w600,
                color: foreground,
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _WarrantyPillSpec {
  const _WarrantyPillSpec({
    required this.icon,
    required this.label,
    required this.background,
    required this.foreground,
    required this.border,
  });

  final IconData icon;
  final String label;
  final Color background;
  final Color foreground;
  final Color border;
}

_WarrantyPillSpec? _warrantyPillSpec(PlannerAssetItemDetail item) {
  final status = item.warrantyStatus?.toLowerCase();
  final label = item.warrantyLabel;
  if (status == null && label == null) return null;
  return switch (status) {
    'active' => _WarrantyPillSpec(
      icon: Icons.verified_user_outlined,
      label: label ?? 'Warranty active',
      background: PlannerColors.primarySubtle,
      foreground: PlannerColors.primarySubtleInk,
      border: PlannerColors.primary.withValues(alpha: 0.25),
    ),
    'expired' => _WarrantyPillSpec(
      icon: Icons.gpp_maybe_outlined,
      label: label ?? 'Warranty expired',
      background: PlannerColors.dangerSubtle,
      foreground: PlannerColors.danger,
      border: PlannerColors.danger.withValues(alpha: 0.28),
    ),
    _ => _WarrantyPillSpec(
      icon: Icons.shield_outlined,
      label: label ?? 'Warranty recorded',
      background: PlannerColors.surfaceMuted,
      foreground: PlannerColors.inkSecondary,
      border: PlannerColors.hairline,
    ),
  };
}

String? _attachmentPillLabel(PlannerAssetItemDetail item) {
  if (item.attachmentCount <= 0 && !item.hasPdf) return null;
  if (item.hasPdf) {
    if (item.attachmentCount > 1) {
      return '${item.attachmentCount} files · PDF';
    }
    return 'Manual / Receipt PDF';
  }
  return item.attachmentCount == 1
      ? '1 file'
      : '${item.attachmentCount} files';
}
