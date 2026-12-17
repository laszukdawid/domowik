import 'package:flutter/material.dart';

import 'planner_theme.dart';

/// Predictable header controls for scanning a room from photos, placing ready
/// scanned rooms, and falling back to local `.domo-room.json` import in
/// standalone mode.
class ScanRoomHeaderControls extends StatelessWidget {
  const ScanRoomHeaderControls({
    super.key,
    required this.canScanFromPhotos,
    this.readyRoomCount = 0,
    this.compact = false,
    this.enabled = true,
    this.isPlacingRoom = false,
    this.showOverflowMenu = true,
    this.scanTooltip,
    this.onScanFromPhotos,
    this.onOpenReadyRooms,
    this.onImportLocalFile,
  });

  /// Whether photo-based room scanning is available in the current environment.
  final bool canScanFromPhotos;

  /// Number of scanned rooms waiting to be placed onto the floor plan.
  final int readyRoomCount;

  /// Renders the primary button as a compact icon-only pill on narrow viewports
  /// while keeping its full tooltip.
  final bool compact;

  /// Enables or disables interactive actions (e.g. when no level is active).
  final bool enabled;

  /// Highlights the standalone import button while interactive room placement
  /// is active.
  final bool isPlacingRoom;

  /// Shows a quiet overflow menu in photo-scan mode when [onImportLocalFile]
  /// is provided so local `.domo-room.json` import stays reachable even when
  /// [readyRoomCount] is zero.
  final bool showOverflowMenu;

  /// Optional tooltip override for the primary `Scan room` button.
  final String? scanTooltip;

  /// Always launches room scanning (never changes meaning based on draft count).
  final VoidCallback? onScanFromPhotos;

  /// Opens the scanned rooms sheet/dialog for placing ready rooms.
  final VoidCallback? onOpenReadyRooms;

  /// Imports a local `.domo-room.json` room file.
  final VoidCallback? onImportLocalFile;

  String get _effectiveScanTooltip {
    final trimmed = scanTooltip?.trim();
    if (trimmed != null && trimmed.isNotEmpty) return trimmed;
    return 'Scan a room from photos';
  }

  @override
  Widget build(BuildContext context) {
    if (!canScanFromPhotos) {
      return _buildStandaloneControls();
    }
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        _buildScanButton(),
        if (readyRoomCount > 0) ...[
          const SizedBox(width: 6),
          _buildReadyPill(),
        ],
        if (showOverflowMenu && onImportLocalFile != null) ...[
          const SizedBox(width: 2),
          _buildOverflowMenu(),
        ],
      ],
    );
  }

  Widget _buildScanButton() {
    final onPressed = enabled ? onScanFromPhotos : null;
    final style = ButtonStyle(
      backgroundColor: WidgetStateProperty.resolveWith((states) {
        if (states.contains(WidgetState.disabled)) {
          return PlannerColors.surfaceMuted;
        }
        if (states.contains(WidgetState.hovered) ||
            states.contains(WidgetState.pressed)) {
          return const Color(0xFFD8EBE1);
        }
        return PlannerColors.primarySubtle;
      }),
      foregroundColor: WidgetStateProperty.resolveWith((states) {
        if (states.contains(WidgetState.disabled)) {
          return PlannerColors.inkSecondary.withValues(alpha: 0.6);
        }
        return PlannerColors.primarySubtleInk;
      }),
      side: WidgetStatePropertyAll<BorderSide>(
        BorderSide(color: PlannerColors.primary.withValues(alpha: 0.18)),
      ),
      shape: const WidgetStatePropertyAll<OutlinedBorder>(StadiumBorder()),
      elevation: const WidgetStatePropertyAll<double>(0),
      minimumSize: WidgetStatePropertyAll<Size>(
        compact ? const Size(36, 34) : const Size(0, 34),
      ),
      padding: WidgetStatePropertyAll<EdgeInsetsGeometry>(
        compact
            ? const EdgeInsets.symmetric(horizontal: 10)
            : const EdgeInsets.symmetric(horizontal: 12),
      ),
      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
      visualDensity: VisualDensity.compact,
      textStyle: const WidgetStatePropertyAll<TextStyle>(
        TextStyle(fontSize: 13, fontWeight: FontWeight.w600),
      ),
    );

    return Tooltip(
      message: _effectiveScanTooltip,
      child: compact
          ? TextButton(
              key: const ValueKey('tool-scan-room'),
              onPressed: onPressed,
              style: style,
              child: const Icon(Icons.photo_camera_outlined, size: 18),
            )
          : TextButton.icon(
              key: const ValueKey('tool-scan-room'),
              onPressed: onPressed,
              style: style,
              icon: const Icon(Icons.photo_camera_outlined, size: 17),
              label: const Text('Scan room'),
            ),
    );
  }

  Widget _buildReadyPill() {
    final onPressed = enabled ? onOpenReadyRooms : null;
    return Tooltip(
      message: 'Place scanned rooms on your plan',
      child: TextButton(
        key: const ValueKey('tool-ready-rooms'),
        onPressed: onPressed,
        style: ButtonStyle(
          backgroundColor: WidgetStateProperty.resolveWith((states) {
            if (states.contains(WidgetState.disabled)) {
              return PlannerColors.surfaceMuted;
            }
            if (states.contains(WidgetState.hovered) ||
                states.contains(WidgetState.pressed)) {
              return const Color(0xFFFCE8C2);
            }
            return PlannerColors.amberSubtle;
          }),
          foregroundColor: WidgetStateProperty.resolveWith((states) {
            if (states.contains(WidgetState.disabled)) {
              return PlannerColors.inkSecondary.withValues(alpha: 0.6);
            }
            return PlannerColors.amber;
          }),
          side: const WidgetStatePropertyAll<BorderSide>(
            BorderSide(color: PlannerColors.amberBorder),
          ),
          shape: const WidgetStatePropertyAll<OutlinedBorder>(StadiumBorder()),
          minimumSize: const WidgetStatePropertyAll<Size>(Size(0, 34)),
          padding: const WidgetStatePropertyAll<EdgeInsetsGeometry>(
            EdgeInsets.symmetric(horizontal: 11),
          ),
          tapTargetSize: MaterialTapTargetSize.shrinkWrap,
          visualDensity: VisualDensity.compact,
          textStyle: const WidgetStatePropertyAll<TextStyle>(
            TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600),
          ),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            const Icon(Icons.layers_outlined, size: 15),
            const SizedBox(width: 5),
            Text('$readyRoomCount ready'),
          ],
        ),
      ),
    );
  }

  Widget _buildOverflowMenu() {
    return PopupMenuButton<String>(
      key: const ValueKey('tool-scan-room-more'),
      enabled: enabled,
      tooltip: 'More room options',
      padding: EdgeInsets.zero,
      constraints: const BoxConstraints(minWidth: 28, minHeight: 34),
      icon: const Icon(
        Icons.more_horiz,
        size: 18,
        color: PlannerColors.inkSecondary,
      ),
      onSelected: (value) {
        if (value == 'ready') {
          onOpenReadyRooms?.call();
        } else if (value == 'import-local') {
          onImportLocalFile?.call();
        }
      },
      itemBuilder: (_) => [
        if (onOpenReadyRooms != null)
          const PopupMenuItem<String>(
            value: 'ready',
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Icon(Icons.layers_outlined, size: 18),
                SizedBox(width: 10),
                Text('Scanned rooms'),
              ],
            ),
          ),
        if (onImportLocalFile != null)
          const PopupMenuItem<String>(
            value: 'import-local',
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Icon(Icons.upload_file_outlined, size: 18),
                SizedBox(width: 10),
                Text('Import room file (.domo-room.json)'),
              ],
            ),
          ),
      ],
    );
  }

  Widget _buildStandaloneControls() {
    final onPressed = enabled ? onImportLocalFile : null;
    final tooltip = 'Import room (.domo-room.json)';
    final style = TextButton.styleFrom(
      backgroundColor: isPlacingRoom
          ? PlannerColors.primarySubtle
          : PlannerColors.surfaceMuted,
      foregroundColor: isPlacingRoom
          ? PlannerColors.primarySubtleInk
          : PlannerColors.ink,
      shape: StadiumBorder(
        side: BorderSide(
          color: isPlacingRoom
              ? PlannerColors.primary.withValues(alpha: 0.25)
              : PlannerColors.hairline,
        ),
      ),
      minimumSize: compact ? const Size(36, 34) : const Size(0, 34),
      padding: compact
          ? const EdgeInsets.symmetric(horizontal: 10)
          : const EdgeInsets.symmetric(horizontal: 12),
      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
      visualDensity: VisualDensity.compact,
      textStyle: const TextStyle(fontSize: 13, fontWeight: FontWeight.w500),
    );

    final importButton = Tooltip(
      message: tooltip,
      child: compact
          ? TextButton(
              key: const ValueKey('tool-import-room'),
              onPressed: onPressed,
              style: style,
              child: const Icon(Icons.add_home_work_outlined, size: 18),
            )
          : TextButton.icon(
              key: const ValueKey('tool-import-room'),
              onPressed: onPressed,
              style: style,
              icon: const Icon(Icons.add_home_work_outlined, size: 17),
              label: const Text('Import room'),
            ),
    );

    if (readyRoomCount <= 0 || onOpenReadyRooms == null) {
      return importButton;
    }

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [importButton, const SizedBox(width: 6), _buildReadyPill()],
    );
  }
}

/// Lightweight view model for a scanned room ready to be placed on a plan.
class ScannedRoomItem {
  const ScannedRoomItem({
    required this.id,
    required this.name,
    required this.clearAreaM2,
    required this.openingCount,
    this.itemCount = 0,
    this.createdAt,
  });

  final String id;
  final String name;
  final double clearAreaM2;
  final int openingCount;
  final int itemCount;
  final String? createdAt;
}

/// Clean dialog presenting scanned rooms ready to place onto the floor plan.
class ScannedRoomsDialog extends StatelessWidget {
  const ScannedRoomsDialog({
    super.key,
    required this.rooms,
    this.loading = false,
    this.error,
    this.busyRoomId,
    this.scanNewLabel = 'Scan a new room',
    this.onScanNewRoom,
    this.onRefresh,
    required this.onPlaceRoom,
    this.onDeleteRoom,
    this.onImportLocalFile,
    this.onClose,
  });

  /// Ready scanned rooms currently available to place.
  final List<ScannedRoomItem> rooms;

  /// Whether the list is currently loading or refreshing.
  final bool loading;

  /// Optional error message shown inline when a load or action fails.
  final String? error;

  /// Identifier of a room currently being fetched for placement or deleted.
  final String? busyRoomId;

  /// Label for the top primary scan button.
  final String scanNewLabel;

  /// Starts a new room scan when available.
  final VoidCallback? onScanNewRoom;

  /// Reloads the list of scanned rooms.
  final VoidCallback? onRefresh;

  /// Places the selected scanned room onto the active floor plan.
  final ValueChanged<ScannedRoomItem> onPlaceRoom;

  /// Deletes the selected scanned room.
  final ValueChanged<ScannedRoomItem>? onDeleteRoom;

  /// Quietly imports a local `.domo-room.json` file.
  final VoidCallback? onImportLocalFile;

  /// Closes the dialog; defaults to popping the current route.
  final VoidCallback? onClose;

  bool get _anyBusy => loading || busyRoomId != null;

  @override
  Widget build(BuildContext context) {
    final handleClose = onClose ?? () => Navigator.of(context).maybePop();
    return Dialog(
      key: const ValueKey('room-drafts-dialog'),
      backgroundColor: PlannerColors.surface,
      surfaceTintColor: Colors.transparent,
      insetPadding: const EdgeInsets.symmetric(horizontal: 20, vertical: 24),
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(PlannerColors.sheetRadius),
        side: const BorderSide(color: PlannerColors.hairline),
      ),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 460),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(22, 18, 22, 16),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _buildHeader(handleClose),
              if (onScanNewRoom != null) ...[
                const SizedBox(height: 14),
                SizedBox(
                  height: 44,
                  child: FilledButton.icon(
                    key: const ValueKey('room-draft-open-source'),
                    onPressed: _anyBusy ? null : onScanNewRoom,
                    style: FilledButton.styleFrom(
                      backgroundColor: PlannerColors.primary,
                      foregroundColor: Colors.white,
                      shape: const StadiumBorder(),
                      elevation: 0,
                      textStyle: const TextStyle(
                        fontSize: 14,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    icon: const Icon(Icons.photo_camera_outlined, size: 19),
                    label: Text(
                      scanNewLabel.trim().isNotEmpty
                          ? scanNewLabel.trim()
                          : 'Scan a new room',
                    ),
                  ),
                ),
              ],
              const SizedBox(height: 16),
              const Divider(height: 1, color: PlannerColors.hairline),
              const SizedBox(height: 14),
              if (error != null && error!.trim().isNotEmpty) ...[
                _buildErrorBanner(error!.trim()),
                const SizedBox(height: 12),
              ],
              if (loading)
                const Padding(
                  padding: EdgeInsets.symmetric(vertical: 28),
                  child: Center(
                    child: SizedBox(
                      width: 24,
                      height: 24,
                      child: CircularProgressIndicator(
                        strokeWidth: 2.5,
                        color: PlannerColors.primary,
                      ),
                    ),
                  ),
                )
              else if (rooms.isEmpty)
                _buildEmptyState()
              else
                ConstrainedBox(
                  constraints: const BoxConstraints(maxHeight: 320),
                  child: ListView.separated(
                    shrinkWrap: true,
                    itemCount: rooms.length,
                    separatorBuilder: (_, _) => const SizedBox(height: 8),
                    itemBuilder: (_, index) => _buildRoomCard(rooms[index]),
                  ),
                ),
              if (onImportLocalFile != null) ...[
                const SizedBox(height: 14),
                const Divider(height: 1, color: PlannerColors.hairline),
                const SizedBox(height: 8),
                Align(
                  alignment: Alignment.centerLeft,
                  child: TextButton.icon(
                    key: const ValueKey('room-import-local-file'),
                    onPressed: _anyBusy ? null : onImportLocalFile,
                    style: TextButton.styleFrom(
                      foregroundColor: PlannerColors.inkSecondary,
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 6,
                      ),
                      minimumSize: const Size(0, 34),
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                      textStyle: const TextStyle(
                        fontSize: 13,
                        fontWeight: FontWeight.w500,
                      ),
                    ),
                    icon: const Icon(Icons.upload_file_outlined, size: 16),
                    label: const Text('Import room file (.domo-room.json)'),
                  ),
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildHeader(VoidCallback handleClose) {
    return Row(
      children: [
        const Expanded(
          child: Text(
            'Scanned rooms',
            style: TextStyle(
              fontSize: 18,
              fontWeight: FontWeight.w700,
              color: PlannerColors.ink,
              letterSpacing: -0.2,
            ),
          ),
        ),
        if (onRefresh != null)
          IconButton(
            key: const ValueKey('room-drafts-refresh'),
            tooltip: 'Refresh scanned rooms',
            onPressed: _anyBusy ? null : onRefresh,
            icon: const Icon(Icons.refresh, size: 19),
            color: PlannerColors.inkSecondary,
            style: IconButton.styleFrom(
              minimumSize: const Size(34, 34),
              padding: const EdgeInsets.all(6),
            ),
          ),
        IconButton(
          key: const ValueKey('room-drafts-close'),
          tooltip: 'Close',
          onPressed: handleClose,
          icon: const Icon(Icons.close, size: 19),
          color: PlannerColors.inkSecondary,
          style: IconButton.styleFrom(
            minimumSize: const Size(34, 34),
            padding: const EdgeInsets.all(6),
          ),
        ),
      ],
    );
  }

  Widget _buildErrorBanner(String message) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: PlannerColors.dangerSubtle,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: PlannerColors.danger.withValues(alpha: 0.22)),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          const Padding(
            padding: EdgeInsets.only(top: 1),
            child: Icon(
              Icons.error_outline,
              size: 16,
              color: PlannerColors.danger,
            ),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              message,
              style: const TextStyle(
                fontSize: 13,
                color: PlannerColors.danger,
                height: 1.35,
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildEmptyState() {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 22),
      decoration: BoxDecoration(
        color: PlannerColors.canvas,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: PlannerColors.hairline),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Container(
            width: 40,
            height: 40,
            decoration: const BoxDecoration(
              color: PlannerColors.primarySubtle,
              shape: BoxShape.circle,
            ),
            child: const Icon(
              Icons.photo_camera_outlined,
              size: 20,
              color: PlannerColors.primarySubtleInk,
            ),
          ),
          const SizedBox(height: 12),
          const Text(
            'No scanned rooms waiting yet. Take photos of a room and it will appear right here ready to place.',
            textAlign: TextAlign.center,
            style: TextStyle(
              fontSize: 13.5,
              color: PlannerColors.inkSecondary,
              height: 1.45,
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildRoomCard(ScannedRoomItem room) {
    final isBusyItem = busyRoomId == room.id;
    final metadataParts = <String>[
      '${room.clearAreaM2.toStringAsFixed(1)} m²',
      '${room.openingCount} ${room.openingCount == 1 ? 'opening' : 'openings'}',
      if (room.itemCount > 0)
        '${room.itemCount} ${room.itemCount == 1 ? 'item' : 'items'}',
    ];

    return Container(
      padding: const EdgeInsets.fromLTRB(14, 11, 10, 11),
      decoration: BoxDecoration(
        color: PlannerColors.canvas,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: PlannerColors.hairline),
      ),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  room.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(
                    fontSize: 14.5,
                    fontWeight: FontWeight.w600,
                    color: PlannerColors.ink,
                  ),
                ),
                const SizedBox(height: 3),
                Text(
                  metadataParts.join(' · '),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(
                    fontSize: 12.5,
                    color: PlannerColors.inkSecondary,
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(width: 10),
          FilledButton(
            key: ValueKey('room-draft-place-${room.id}'),
            onPressed: _anyBusy ? null : () => onPlaceRoom(room),
            style: FilledButton.styleFrom(
              backgroundColor: PlannerColors.primary,
              foregroundColor: Colors.white,
              shape: const StadiumBorder(),
              elevation: 0,
              minimumSize: const Size(66, 34),
              padding: const EdgeInsets.symmetric(horizontal: 14),
              tapTargetSize: MaterialTapTargetSize.shrinkWrap,
              visualDensity: VisualDensity.compact,
              textStyle: const TextStyle(
                fontSize: 13,
                fontWeight: FontWeight.w600,
              ),
            ),
            child: isBusyItem
                ? const SizedBox(
                    width: 14,
                    height: 14,
                    child: CircularProgressIndicator(
                      strokeWidth: 2,
                      color: Colors.white,
                    ),
                  )
                : const Text('Place'),
          ),
          if (onDeleteRoom != null) ...[
            const SizedBox(width: 2),
            IconButton(
              key: ValueKey('room-draft-delete-${room.id}'),
              tooltip: 'Delete scanned room',
              onPressed: _anyBusy ? null : () => onDeleteRoom!(room),
              icon: const Icon(Icons.delete_outline, size: 18),
              color: PlannerColors.inkSecondary,
              style: IconButton.styleFrom(
                minimumSize: const Size(34, 34),
                padding: const EdgeInsets.all(6),
              ),
            ),
          ],
        ],
      ),
    );
  }
}
