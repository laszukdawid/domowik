import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/material.dart';

import 'asset_library.dart';
import 'asset_thumbnails.dart';
import 'furnish_catalog.dart';
import 'planner_theme.dart';
import 'studio_rail.dart';

/// Active expandable tray/sheet above [MobileStudioDock] on compact (`< 900px`)
/// viewports.
enum MobileStudioPanel { none, build, furnish, view }

/// Bottom thumb-reachable navigation dock shown on mobile and narrow tablet
/// viewports (`< 900px`). Keeps Select, Build, Furnish, View/Snap, and Details
/// one tap away with zero horizontal scrolling or clipped controls.
class MobileStudioDock extends StatelessWidget {
  const MobileStudioDock({
    super.key,
    required this.activeTool,
    required this.openPanel,
    required this.onSelect,
    required this.onToggleBuild,
    required this.onToggleFurnish,
    required this.onToggleView,
    this.onOpenDetails,
  });

  /// `'select'`, `'wall'`, `'door'`, `'window'`, `'staircase'`, `'asset'`, or `'room'`.
  final String activeTool;
  final MobileStudioPanel openPanel;
  final VoidCallback onSelect;
  final VoidCallback onToggleBuild;
  final VoidCallback onToggleFurnish;
  final VoidCallback onToggleView;
  final VoidCallback? onOpenDetails;

  bool get _isBuildTool =>
      activeTool == 'wall' ||
      activeTool == 'door' ||
      activeTool == 'window' ||
      activeTool == 'staircase' ||
      activeTool == 'room';

  String get _buildBadgeLabel => switch (activeTool) {
    'wall' => 'Walls',
    'door' => 'Doors',
    'window' => 'Windows',
    'staircase' => 'Stairs',
    'room' => 'Room',
    _ => 'Build',
  };

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final hairline = colors.outlineVariant.withValues(alpha: 0.8);

    return Material(
      key: const ValueKey('mobile-bottom-dock'),
      color: colors.surface,
      child: Container(
        decoration: BoxDecoration(
          border: Border(top: BorderSide(color: hairline)),
        ),
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 4),
        child: Row(
          children: [
            Expanded(
              child: _MobileDockItem(
                key: const ValueKey('mobile-dock-select'),
                icon: Icons.near_me_outlined,
                label: 'Select',
                tooltip: 'Select and move',
                selected:
                    activeTool == 'select' &&
                    openPanel == MobileStudioPanel.none,
                onTap: onSelect,
              ),
            ),
            Expanded(
              child: _MobileDockItem(
                key: const ValueKey('mobile-dock-build'),
                icon: Icons.polyline_outlined,
                label: _isBuildTool ? _buildBadgeLabel : 'Build',
                tooltip: 'Build walls, doors, windows and stairs',
                selected: openPanel == MobileStudioPanel.build || _isBuildTool,
                showActiveDot:
                    _isBuildTool && openPanel != MobileStudioPanel.build,
                onTap: onToggleBuild,
              ),
            ),
            Expanded(
              child: _MobileDockItem(
                key: const ValueKey('mobile-dock-furnish'),
                icon: Icons.chair_outlined,
                label: 'Furnish',
                tooltip: 'Browse furniture and appliances',
                selected:
                    openPanel == MobileStudioPanel.furnish ||
                    activeTool == 'asset',
                showActiveDot:
                    activeTool == 'asset' &&
                    openPanel != MobileStudioPanel.furnish,
                onTap: onToggleFurnish,
              ),
            ),
            Expanded(
              child: _MobileDockItem(
                key: const ValueKey('mobile-dock-view'),
                icon: Icons.grid_on_outlined,
                label: 'Snap',
                tooltip: 'Zoom, grid and snapping controls',
                selected: openPanel == MobileStudioPanel.view,
                onTap: onToggleView,
              ),
            ),
            Expanded(
              child: _MobileDockItem(
                key: const ValueKey('inspector-toggle'),
                icon: Icons.layers_outlined,
                label: 'Details',
                tooltip: 'Levels and plan details',
                selected: false,
                onTap: () {
                  if (onOpenDetails != null) {
                    onOpenDetails!();
                  } else {
                    Scaffold.maybeOf(context)?.openEndDrawer();
                  }
                },
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _MobileDockItem extends StatelessWidget {
  const _MobileDockItem({
    super.key,
    required this.icon,
    required this.label,
    required this.tooltip,
    required this.selected,
    required this.onTap,
    this.showActiveDot = false,
  });

  final IconData icon;
  final String label;
  final String tooltip;
  final bool selected;
  final VoidCallback onTap;
  final bool showActiveDot;

  @override
  Widget build(BuildContext context) {
    final fg = selected
        ? PlannerColors.primarySubtleInk
        : PlannerColors.inkSecondary;

    return Tooltip(
      message: tooltip,
      child: Material(
        color: selected ? PlannerColors.primarySubtle : Colors.transparent,
        borderRadius: BorderRadius.circular(10),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          onTap: onTap,
          child: SizedBox(
            height: 48,
            child: Column(
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                Stack(
                  clipBehavior: Clip.none,
                  children: [
                    Icon(icon, size: 20, color: fg),
                    if (showActiveDot)
                      Positioned(
                        top: -2,
                        right: -4,
                        child: Container(
                          width: 6,
                          height: 6,
                          decoration: const BoxDecoration(
                            color: PlannerColors.primary,
                            shape: BoxShape.circle,
                          ),
                        ),
                      ),
                  ],
                ),
                const SizedBox(height: 2),
                Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    fontSize: 10.5,
                    height: 1.1,
                    fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
                    color: fg,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Docked Build tray shown above [MobileStudioDock] for structural tools
/// (Walls, Doors, Windows, Stairs, plus Scan room / Property plans).
class MobileBuildTray extends StatelessWidget {
  const MobileBuildTray({
    super.key,
    required this.activeTool,
    required this.canAddStairs,
    required this.doorMechanism,
    required this.windowMechanism,
    required this.onWalls,
    required this.onDoors,
    required this.onDoorMechanismChanged,
    required this.onWindows,
    required this.onWindowMechanismChanged,
    required this.onStairs,
    required this.onClose,
    this.roomAction,
    this.propertyPlans,
  });

  final String activeTool;
  final bool canAddStairs;
  final String doorMechanism;
  final String windowMechanism;
  final VoidCallback onWalls;
  final VoidCallback onDoors;
  final ValueChanged<String> onDoorMechanismChanged;
  final VoidCallback onWindows;
  final ValueChanged<String> onWindowMechanismChanged;
  final VoidCallback? onStairs;
  final VoidCallback onClose;
  final Widget? roomAction;
  final Widget? propertyPlans;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final hairline = colors.outlineVariant.withValues(alpha: 0.8);

    return _MobileSheetFrame(
      key: const ValueKey('mobile-build-tray'),
      title: 'Build structure',
      icon: Icons.polyline_outlined,
      onClose: onClose,
      child: SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 12),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                ChoiceChip(
                  key: const ValueKey('wall-chain-tool'),
                  avatar: const Icon(Icons.polyline_outlined, size: 17),
                  label: const Text('Walls'),
                  selected: activeTool == 'wall',
                  showCheckmark: false,
                  onSelected: (_) => onWalls(),
                ),
                _MobileSplitToolChip(
                  icon: Icons.door_front_door_outlined,
                  label: 'Doors',
                  selected: activeTool == 'door',
                  menuKey: const ValueKey('door-type-menu'),
                  menuTooltip: 'Choose door type',
                  currentValue: doorMechanism,
                  onPressed: onDoors,
                  onSelected: onDoorMechanismChanged,
                  options: const [
                    ('doorHinged', 'Hinged door'),
                    ('doorSliding', 'Sliding door'),
                    ('doorGarage', 'Garage door'),
                  ],
                ),
                _MobileSplitToolChip(
                  icon: Icons.window_outlined,
                  label: 'Windows',
                  selected: activeTool == 'window',
                  menuKey: const ValueKey('window-type-menu'),
                  menuTooltip: 'Choose window type',
                  currentValue: windowMechanism,
                  onPressed: onWindows,
                  onSelected: onWindowMechanismChanged,
                  options: const [
                    ('windowSideHung', 'Side-hung window'),
                    ('windowDoubleSwing', 'Double-swing window'),
                    ('windowLift', 'Lift window'),
                  ],
                ),
                Tooltip(
                  message: canAddStairs
                      ? 'Draw downstairs to the nearest level below'
                      : 'Add a level below this floor before drawing stairs',
                  child: ChoiceChip(
                    key: const ValueKey('add-stairs-tool'),
                    avatar: const Icon(Icons.stairs_outlined, size: 17),
                    label: const Text('Stairs'),
                    selected: activeTool == 'staircase',
                    showCheckmark: false,
                    onSelected: canAddStairs && onStairs != null
                        ? (_) => onStairs!()
                        : null,
                  ),
                ),
              ],
            ),
            if (roomAction != null || propertyPlans != null) ...[
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 10),
                child: Divider(height: 1, color: hairline),
              ),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  if (roomAction != null) roomAction!,
                  if (propertyPlans != null) propertyPlans!,
                ],
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _MobileSplitToolChip extends StatelessWidget {
  const _MobileSplitToolChip({
    required this.icon,
    required this.label,
    required this.selected,
    required this.menuKey,
    required this.menuTooltip,
    required this.currentValue,
    required this.onPressed,
    required this.onSelected,
    required this.options,
  });

  final IconData icon;
  final String label;
  final bool selected;
  final Key menuKey;
  final String menuTooltip;
  final String currentValue;
  final VoidCallback onPressed;
  final ValueChanged<String> onSelected;
  final List<(String, String)> options;

  @override
  Widget build(BuildContext context) {
    final fg = selected
        ? PlannerColors.primarySubtleInk
        : PlannerColors.inkSecondary;

    return Container(
      decoration: BoxDecoration(
        color: selected ? PlannerColors.primarySubtle : PlannerColors.surface,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(
          color: selected
              ? PlannerColors.primary.withValues(alpha: 0.45)
              : PlannerColors.hairline,
        ),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          InkWell(
            borderRadius: const BorderRadius.horizontal(
              left: Radius.circular(9),
            ),
            onTap: onPressed,
            child: Padding(
              padding: const EdgeInsets.fromLTRB(10, 7, 6, 7),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Icon(icon, size: 17, color: fg),
                  const SizedBox(width: 6),
                  Text(
                    label,
                    style: TextStyle(
                      fontSize: 13,
                      fontWeight: selected ? FontWeight.w600 : FontWeight.w500,
                      color: selected
                          ? PlannerColors.primarySubtleInk
                          : PlannerColors.ink,
                    ),
                  ),
                ],
              ),
            ),
          ),
          Container(
            width: 1,
            height: 20,
            color: selected
                ? PlannerColors.primary.withValues(alpha: 0.25)
                : PlannerColors.hairline,
          ),
          PopupMenuButton<String>(
            key: menuKey,
            tooltip: menuTooltip,
            initialValue: currentValue,
            position: PopupMenuPosition.over,
            padding: EdgeInsets.zero,
            onSelected: onSelected,
            itemBuilder: (_) => [
              for (final (value, text) in options)
                PopupMenuItem<String>(value: value, child: Text(text)),
            ],
            child: SizedBox(
              width: 28,
              height: 32,
              child: Icon(Icons.arrow_drop_down, size: 18, color: fg),
            ),
          ),
        ],
      ),
    );
  }
}

/// Docked Zoom, Grid & Snapping tray shown above [MobileStudioDock].
class MobileViewTray extends StatelessWidget {
  const MobileViewTray({
    super.key,
    required this.showGrid,
    required this.snapGrid,
    required this.snapObject,
    required this.snapAngle,
    required this.onZoomOut,
    required this.onFit,
    required this.onZoomIn,
    required this.onToggleGrid,
    required this.onToggleSnapGrid,
    required this.onToggleSnapObject,
    required this.onToggleSnapAngle,
    required this.onClose,
  });

  final bool showGrid;
  final bool snapGrid;
  final bool snapObject;
  final bool snapAngle;
  final VoidCallback onZoomOut;
  final VoidCallback onFit;
  final VoidCallback onZoomIn;
  final VoidCallback onToggleGrid;
  final VoidCallback onToggleSnapGrid;
  final VoidCallback onToggleSnapObject;
  final VoidCallback onToggleSnapAngle;
  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) {
    Widget snapToggle({
      Key? key,
      required IconData icon,
      required String label,
      required String tooltip,
      required bool selected,
      required VoidCallback onPressed,
    }) {
      return Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          IconButton(
            key: key,
            onPressed: onPressed,
            tooltip: tooltip,
            isSelected: selected,
            constraints: const BoxConstraints.tightFor(width: 40, height: 36),
            padding: EdgeInsets.zero,
            style: IconButton.styleFrom(
              backgroundColor: selected
                  ? PlannerColors.primarySubtle
                  : PlannerColors.surfaceMuted,
              foregroundColor: selected
                  ? PlannerColors.primarySubtleInk
                  : PlannerColors.inkSecondary,
              side: BorderSide(
                color: selected
                    ? PlannerColors.primary.withValues(alpha: 0.4)
                    : PlannerColors.hairline,
              ),
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(10),
              ),
            ),
            icon: Icon(icon, size: 18),
          ),
          const SizedBox(height: 3),
          Text(
            label,
            style: TextStyle(
              fontSize: 10.5,
              fontWeight: selected ? FontWeight.w600 : FontWeight.w500,
              color: selected
                  ? PlannerColors.primarySubtleInk
                  : PlannerColors.inkSecondary,
            ),
          ),
        ],
      );
    }

    return _MobileSheetFrame(
      key: const ValueKey('mobile-view-tray'),
      title: 'View & snapping',
      icon: Icons.grid_on_outlined,
      onClose: onClose,
      child: SingleChildScrollView(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 12),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                const Text(
                  'Zoom',
                  style: TextStyle(
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                    color: PlannerColors.inkSecondary,
                  ),
                ),
                const Spacer(),
                DecoratedBox(
                  decoration: BoxDecoration(
                    color: PlannerColors.surfaceMuted,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: PlannerColors.hairline),
                  ),
                  child: Padding(
                    padding: const EdgeInsets.all(2),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        IconButton(
                          onPressed: onZoomOut,
                          tooltip: 'Zoom out',
                          constraints: const BoxConstraints.tightFor(
                            width: 36,
                            height: 32,
                          ),
                          padding: EdgeInsets.zero,
                          icon: const Icon(Icons.remove, size: 18),
                        ),
                        IconButton(
                          onPressed: onFit,
                          tooltip: 'Fit plan',
                          constraints: const BoxConstraints.tightFor(
                            width: 36,
                            height: 32,
                          ),
                          padding: EdgeInsets.zero,
                          icon: const Icon(Icons.fit_screen, size: 18),
                        ),
                        IconButton(
                          onPressed: onZoomIn,
                          tooltip: 'Zoom in',
                          constraints: const BoxConstraints.tightFor(
                            width: 36,
                            height: 32,
                          ),
                          padding: EdgeInsets.zero,
                          icon: const Icon(Icons.add, size: 18),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 12),
            Row(
              mainAxisAlignment: MainAxisAlignment.spaceAround,
              children: [
                snapToggle(
                  icon: Icons.grid_4x4,
                  label: 'Grid',
                  tooltip: showGrid
                      ? 'Hide grid and rulers'
                      : 'Show grid and rulers',
                  selected: showGrid,
                  onPressed: onToggleGrid,
                ),
                snapToggle(
                  key: const ValueKey('snap-grid'),
                  icon: Icons.grid_on,
                  label: 'Grid snap',
                  tooltip: 'Grid snapping (new walls)',
                  selected: snapGrid,
                  onPressed: onToggleSnapGrid,
                ),
                snapToggle(
                  key: const ValueKey('snap-object'),
                  icon: Icons.adjust,
                  label: 'Objects',
                  tooltip: 'Object snapping (new walls)',
                  selected: snapObject,
                  onPressed: onToggleSnapObject,
                ),
                snapToggle(
                  key: const ValueKey('snap-angle'),
                  icon: Icons.change_history,
                  label: 'Angles',
                  tooltip: 'Angle snapping (new walls)',
                  selected: snapAngle,
                  onPressed: onToggleSnapAngle,
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

/// Non-blocking docked bottom catalog sheet for mobile & narrow tablets
/// (`< 900px`). Lets users browse categories (Storage, Appliances, Seating,
/// Tables, Beds, Lighting, Decor), search, view recently placed items, and tap
/// an item to arm placement on the floor plan.
class MobileFurnishSheet extends StatefulWidget {
  const MobileFurnishSheet({
    super.key,
    required this.activeBucketId,
    required this.onBucketChanged,
    required this.searchController,
    required this.searchFocusNode,
    required this.onSearchChanged,
    required this.embedded,
    required this.catalogModels,
    required this.catalogLoading,
    required this.catalogError,
    required this.onRetryDiscover,
    required this.onPreview,
    required this.recentDigests,
    required this.activeDigest,
    required this.onSelectModel,
    required this.onClose,
    this.onOpenFullLibrary,
    this.onImportModel,
  });

  final String activeBucketId;
  final ValueChanged<String> onBucketChanged;
  final TextEditingController searchController;
  final FocusNode searchFocusNode;
  final ValueChanged<String> onSearchChanged;
  final List<LibraryModel> embedded;
  final List<LibraryModel> catalogModels;
  final bool catalogLoading;
  final String? catalogError;
  final VoidCallback onRetryDiscover;
  final Future<Uint8List> Function(LibraryModel) onPreview;
  final List<String> recentDigests;
  final String? activeDigest;
  final ValueChanged<LibraryModel> onSelectModel;
  final VoidCallback onClose;
  final VoidCallback? onOpenFullLibrary;
  final VoidCallback? onImportModel;

  @override
  State<MobileFurnishSheet> createState() => _MobileFurnishSheetState();
}

class _MobileFurnishSheetState extends State<MobileFurnishSheet> {
  final AssetThumbnailCache _thumbnails = AssetThumbnailCache();
  bool _showClassicModels = false;

  @override
  void dispose() {
    _thumbnails.dispose();
    super.dispose();
  }

  FurnishPresentation get _presentation => buildFurnishPresentation(
    embedded: widget.embedded,
    catalogModels: widget.catalogModels,
    bucket: furnishBucketById(widget.activeBucketId),
    rawQuery: widget.searchController.text,
    recentKeys: widget.recentDigests,
    showClassicModels: _showClassicModels,
  );

  String _assetKey(LibraryModel m) => m.selectionKey;

  String _dimsLabel(LibraryModel m) => formatFurnishDimsLabel(m);

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final hairline = colors.outlineVariant.withValues(alpha: 0.75);
    final bucket = furnishBucketById(widget.activeBucketId);
    final presentation = _presentation;
    final items = presentation.filteredModels;
    final recents = presentation.recentModels;
    final hiddenClassicCount = presentation.hiddenClassicCount;
    final classicInViewCount = presentation.classicInViewCount;
    final query = widget.searchController.text.trim();
    final viewportHeight = MediaQuery.sizeOf(context).height;

    return LayoutBuilder(
      builder: (context, constraints) {
        final width = constraints.maxWidth.isFinite
            ? constraints.maxWidth
            : MediaQuery.sizeOf(context).width;
        final availableHeight = constraints.maxHeight.isFinite
            ? constraints.maxHeight
            : viewportHeight;
        // Reserve ~48px for the sheet frame header so the sheet stays bounded
        // within the visible canvas even when a soft keyboard shrinks the
        // Scaffold body. On tall viewports cap at ~56% so the plan stays
        // visible above; on tight viewports use the available canvas space.
        const frameHeaderHeight = 48.0;
        final maxBodyHeight = math.max(
          0.0,
          availableHeight - frameHeaderHeight,
        );
        final preferredBodyHeight = availableHeight >= 460
            ? math.min(390.0, availableHeight * 0.56)
            : maxBodyHeight;
        final sheetBodyHeight = math.min(preferredBodyHeight, maxBodyHeight);
        final columns = width >= 720
            ? 4
            : width >= 500
            ? 3
            : 2;

        final pinSearch = sheetBodyHeight >= 64;
        final searchBox = Padding(
          padding: const EdgeInsets.fromLTRB(12, 6, 12, 8),
          child: SizedBox(
            height: 36,
            child: TextField(
              key: const ValueKey('mobile-catalog-search'),
              controller: widget.searchController,
              focusNode: widget.searchFocusNode,
              onChanged: widget.onSearchChanged,
              style: const TextStyle(fontSize: 13, color: PlannerColors.ink),
              decoration: InputDecoration(
                isDense: true,
                filled: true,
                fillColor: PlannerColors.canvas,
                hintText: 'Search furniture, shelves, fridge…',
                hintStyle: TextStyle(
                  fontSize: 12.5,
                  color: PlannerColors.inkSecondary.withValues(alpha: 0.8),
                ),
                prefixIcon: const Icon(
                  Icons.search,
                  size: 16,
                  color: PlannerColors.inkSecondary,
                ),
                prefixIconConstraints: const BoxConstraints(
                  minWidth: 34,
                  minHeight: 34,
                ),
                suffixIcon: query.isNotEmpty
                    ? IconButton(
                        tooltip: 'Clear search',
                        iconSize: 16,
                        padding: EdgeInsets.zero,
                        constraints: const BoxConstraints.tightFor(
                          width: 30,
                          height: 30,
                        ),
                        onPressed: () {
                          widget.searchController.clear();
                          widget.onSearchChanged('');
                        },
                        icon: const Icon(
                          Icons.close,
                          size: 16,
                          color: PlannerColors.inkSecondary,
                        ),
                      )
                    : null,
                contentPadding: const EdgeInsets.symmetric(vertical: 8),
                enabledBorder: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(10),
                  borderSide: const BorderSide(color: PlannerColors.hairline),
                ),
                focusedBorder: OutlineInputBorder(
                  borderRadius: BorderRadius.circular(10),
                  borderSide: const BorderSide(
                    color: PlannerColors.primary,
                    width: 1.4,
                  ),
                ),
              ),
            ),
          ),
        );

        return _MobileSheetFrame(
          key: const ValueKey('mobile-furnish-sheet'),
          title: query.isNotEmpty ? 'Search results' : bucket.title,
          icon: bucket.icon,
          badgeText: '${items.length}',
          trailingAction: widget.onOpenFullLibrary == null
              ? null
              : TextButton(
                  key: const ValueKey('asset-library'),
                  onPressed: widget.onOpenFullLibrary,
                  style: TextButton.styleFrom(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 8,
                      vertical: 4,
                    ),
                    minimumSize: Size.zero,
                    tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                    textStyle: const TextStyle(
                      fontSize: 12,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  child: const Text('Library…'),
                ),
          closeKey: const ValueKey('close-mobile-furnish-sheet'),
          onClose: widget.onClose,
          child: SizedBox(
            height: sheetBodyHeight,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (pinSearch) searchBox,
                Expanded(
                  child: CustomScrollView(
                    slivers: [
                      if (!pinSearch) SliverToBoxAdapter(child: searchBox),
                      SliverToBoxAdapter(
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            SizedBox(
                              height: 34,
                              child: ListView.separated(
                                scrollDirection: Axis.horizontal,
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 12,
                                ),
                                itemCount: furnishBuckets.length,
                                separatorBuilder: (_, _) =>
                                    const SizedBox(width: 6),
                                itemBuilder: (context, index) {
                                  final b = furnishBuckets[index];
                                  final selected =
                                      query.isEmpty &&
                                      widget.activeBucketId == b.id;
                                  return InkWell(
                                    key: ValueKey('mobile-bucket-${b.id}'),
                                    onTap: () {
                                      if (query.isNotEmpty) {
                                        widget.searchController.clear();
                                        widget.onSearchChanged('');
                                      }
                                      widget.onBucketChanged(b.id);
                                    },
                                    borderRadius: BorderRadius.circular(999),
                                    child: Container(
                                      padding: const EdgeInsets.symmetric(
                                        horizontal: 10,
                                      ),
                                      decoration: BoxDecoration(
                                        color: selected
                                            ? PlannerColors.primarySubtle
                                            : PlannerColors.surface,
                                        borderRadius: BorderRadius.circular(
                                          999,
                                        ),
                                        border: Border.all(
                                          color: selected
                                              ? PlannerColors.primary
                                                    .withValues(alpha: 0.45)
                                              : PlannerColors.hairline,
                                        ),
                                      ),
                                      child: Row(
                                        mainAxisSize: MainAxisSize.min,
                                        children: [
                                          Icon(
                                            b.icon,
                                            size: 14,
                                            color: selected
                                                ? PlannerColors.primarySubtleInk
                                                : PlannerColors.inkSecondary,
                                          ),
                                          const SizedBox(width: 5),
                                          Text(
                                            b.shortLabel,
                                            style: TextStyle(
                                              fontSize: 12,
                                              fontWeight: selected
                                                  ? FontWeight.w600
                                                  : FontWeight.w500,
                                              color: selected
                                                  ? PlannerColors
                                                        .primarySubtleInk
                                                  : PlannerColors.inkSecondary,
                                            ),
                                          ),
                                        ],
                                      ),
                                    ),
                                  );
                                },
                              ),
                            ),
                            const SizedBox(height: 8),
                            Divider(height: 1, color: hairline),
                            if (query.isEmpty && recents.isNotEmpty) ...[
                              SizedBox(
                                height: 40,
                                child: ListView.separated(
                                  scrollDirection: Axis.horizontal,
                                  padding: const EdgeInsets.symmetric(
                                    horizontal: 12,
                                    vertical: 4,
                                  ),
                                  itemCount: recents.length,
                                  separatorBuilder: (_, _) =>
                                      const SizedBox(width: 6),
                                  itemBuilder: (context, index) {
                                    final m = recents[index];
                                    final active =
                                        widget.activeDigest != null &&
                                        m.selectionKey == widget.activeDigest;
                                    return ActionChip(
                                      visualDensity: VisualDensity.compact,
                                      backgroundColor: active
                                          ? PlannerColors.primarySubtle
                                          : PlannerColors.canvas,
                                      side: BorderSide(
                                        color: active
                                            ? PlannerColors.primary
                                            : PlannerColors.hairline,
                                      ),
                                      label: Text(
                                        m.name,
                                        style: TextStyle(
                                          fontSize: 11.5,
                                          fontWeight: active
                                              ? FontWeight.w600
                                              : FontWeight.w500,
                                          color: active
                                              ? PlannerColors.primarySubtleInk
                                              : PlannerColors.ink,
                                        ),
                                      ),
                                      onPressed: () => widget.onSelectModel(m),
                                    );
                                  },
                                ),
                              ),
                              Divider(height: 1, color: hairline),
                            ],
                            if (classicInViewCount > 0) ...[
                              Container(
                                color: PlannerColors.canvas,
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 12,
                                  vertical: 4,
                                ),
                                child: Row(
                                  children: [
                                    Expanded(
                                      child: Text(
                                        _showClassicModels
                                            ? 'Showing classic static models'
                                            : '$hiddenClassicCount classic sizes merged into parametric items',
                                        maxLines: 1,
                                        overflow: TextOverflow.ellipsis,
                                        style: const TextStyle(
                                          fontSize: 11,
                                          color: PlannerColors.inkSecondary,
                                        ),
                                      ),
                                    ),
                                    TextButton(
                                      key: const ValueKey(
                                        'furnish-show-classic-toggle',
                                      ),
                                      onPressed: () => setState(
                                        () => _showClassicModels =
                                            !_showClassicModels,
                                      ),
                                      style: TextButton.styleFrom(
                                        padding: const EdgeInsets.symmetric(
                                          horizontal: 6,
                                          vertical: 2,
                                        ),
                                        minimumSize: Size.zero,
                                        tapTargetSize:
                                            MaterialTapTargetSize.shrinkWrap,
                                        textStyle: const TextStyle(
                                          fontSize: 11,
                                          fontWeight: FontWeight.w600,
                                        ),
                                      ),
                                      child: Text(
                                        _showClassicModels
                                            ? 'Hide classic'
                                            : 'Show classic',
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                              Divider(height: 1, color: hairline),
                            ],
                            if (widget.onImportModel != null) ...[
                              Container(
                                color: PlannerColors.canvas,
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 12,
                                  vertical: 4,
                                ),
                                child: Row(
                                  children: [
                                    TextButton.icon(
                                      key: const ValueKey(
                                        'furnish-import-model',
                                      ),
                                      onPressed: widget.onImportModel,
                                      icon: const Icon(
                                        Icons.upload_file_outlined,
                                        size: 15,
                                      ),
                                      label: const Text('Import 3D model'),
                                      style: TextButton.styleFrom(
                                        padding: const EdgeInsets.symmetric(
                                          horizontal: 8,
                                          vertical: 4,
                                        ),
                                        minimumSize: Size.zero,
                                        tapTargetSize:
                                            MaterialTapTargetSize.shrinkWrap,
                                        textStyle: const TextStyle(
                                          fontSize: 11.5,
                                          fontWeight: FontWeight.w600,
                                        ),
                                      ),
                                    ),
                                  ],
                                ),
                              ),
                              Divider(height: 1, color: hairline),
                            ],
                            if (widget.catalogError != null) ...[
                              Container(
                                key: const ValueKey('drawer-catalog-error'),
                                color: PlannerColors.amberSubtle,
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 12,
                                  vertical: 6,
                                ),
                                child: Row(
                                  children: [
                                    const Icon(
                                      Icons.cloud_off_outlined,
                                      size: 15,
                                      color: PlannerColors.amber,
                                    ),
                                    const SizedBox(width: 6),
                                    Expanded(
                                      child: Text(
                                        widget.catalogError!,
                                        style: const TextStyle(
                                          fontSize: 11.5,
                                          color: PlannerColors.ink,
                                        ),
                                      ),
                                    ),
                                    const SizedBox(width: 4),
                                    TextButton(
                                      key: const ValueKey(
                                        'drawer-catalog-retry',
                                      ),
                                      onPressed: widget.catalogLoading
                                          ? null
                                          : widget.onRetryDiscover,
                                      style: TextButton.styleFrom(
                                        padding: const EdgeInsets.symmetric(
                                          horizontal: 8,
                                          vertical: 4,
                                        ),
                                        minimumSize: Size.zero,
                                        tapTargetSize:
                                            MaterialTapTargetSize.shrinkWrap,
                                        textStyle: const TextStyle(
                                          fontSize: 11.5,
                                          fontWeight: FontWeight.w600,
                                        ),
                                      ),
                                      child: const Text('Retry'),
                                    ),
                                  ],
                                ),
                              ),
                              Divider(height: 1, color: hairline),
                            ],
                          ],
                        ),
                      ),
                      if (widget.catalogLoading && items.isEmpty)
                        const SliverFillRemaining(
                          hasScrollBody: false,
                          child: Center(
                            child: SizedBox(
                              width: 24,
                              height: 24,
                              child: CircularProgressIndicator(strokeWidth: 2),
                            ),
                          ),
                        )
                      else if (items.isEmpty)
                        SliverFillRemaining(
                          hasScrollBody: false,
                          child: Center(
                            child: Padding(
                              padding: const EdgeInsets.all(16),
                              child: Text(
                                query.isNotEmpty
                                    ? 'No items match "$query".'
                                    : 'No items in this category yet.',
                                textAlign: TextAlign.center,
                                style: const TextStyle(
                                  fontSize: 12.5,
                                  color: PlannerColors.inkSecondary,
                                ),
                              ),
                            ),
                          ),
                        )
                      else
                        SliverPadding(
                          padding: const EdgeInsets.all(10),
                          sliver: SliverGrid(
                            gridDelegate:
                                SliverGridDelegateWithFixedCrossAxisCount(
                                  crossAxisCount: columns,
                                  crossAxisSpacing: 8,
                                  mainAxisSpacing: 8,
                                  childAspectRatio: 0.92,
                                ),
                            delegate: SliverChildBuilderDelegate((
                              context,
                              index,
                            ) {
                              final model = items[index];
                              final active =
                                  widget.activeDigest != null &&
                                  model.selectionKey == widget.activeDigest;
                              return _MobileCatalogCard(
                                model: model,
                                dimsLabel: _dimsLabel(model),
                                active: active,
                                thumbnailCache: _thumbnails,
                                assetKey: _assetKey(model),
                                onPreview: () => widget.onPreview(model),
                                onTap: () => widget.onSelectModel(model),
                              );
                            }, childCount: items.length),
                          ),
                        ),
                    ],
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}

/// Calm floating pill anchored above [MobileStudioDock] when a placement or
/// drawing tool is armed and no mobile tray is expanded.
class MobileActiveToolPill extends StatelessWidget {
  const MobileActiveToolPill({
    super.key,
    required this.icon,
    required this.message,
    required this.onDone,
    this.secondaryLabel,
    this.onSecondary,
  });

  final IconData icon;
  final String message;
  final VoidCallback onDone;
  final String? secondaryLabel;
  final VoidCallback? onSecondary;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 0, 12, 10),
      child: Center(
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 460),
          child: Material(
            key: const ValueKey('mobile-active-tool-pill'),
            color: colors.surface.withValues(alpha: 0.96),
            elevation: 4,
            shadowColor: Colors.black.withValues(alpha: 0.14),
            shape: RoundedRectangleBorder(
              borderRadius: BorderRadius.circular(999),
              side: BorderSide(
                color: PlannerColors.primary.withValues(alpha: 0.35),
              ),
            ),
            child: Padding(
              padding: const EdgeInsets.fromLTRB(12, 6, 8, 6),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Icon(icon, size: 16, color: PlannerColors.primary),
                  const SizedBox(width: 7),
                  Flexible(
                    child: Text(
                      message,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: const TextStyle(
                        fontSize: 12.5,
                        fontWeight: FontWeight.w500,
                        color: PlannerColors.ink,
                      ),
                    ),
                  ),
                  if (secondaryLabel != null && onSecondary != null) ...[
                    const SizedBox(width: 6),
                    TextButton(
                      key: const ValueKey('mobile-tool-pill-switch'),
                      onPressed: onSecondary,
                      style: TextButton.styleFrom(
                        padding: const EdgeInsets.symmetric(
                          horizontal: 8,
                          vertical: 4,
                        ),
                        minimumSize: Size.zero,
                        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                        textStyle: const TextStyle(
                          fontSize: 12,
                          fontWeight: FontWeight.w600,
                        ),
                      ),
                      child: Text(secondaryLabel!),
                    ),
                  ],
                  const SizedBox(width: 2),
                  FilledButton.tonal(
                    key: const ValueKey('mobile-tool-pill-done'),
                    onPressed: onDone,
                    style: FilledButton.styleFrom(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 10,
                        vertical: 4,
                      ),
                      minimumSize: Size.zero,
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                      textStyle: const TextStyle(
                        fontSize: 12,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    child: const Text('Done'),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _MobileSheetFrame extends StatelessWidget {
  const _MobileSheetFrame({
    super.key,
    required this.title,
    required this.icon,
    required this.onClose,
    required this.child,
    this.badgeText,
    this.trailingAction,
    this.closeKey,
  });

  final String title;
  final IconData icon;
  final VoidCallback onClose;
  final Widget child;
  final String? badgeText;
  final Widget? trailingAction;
  final Key? closeKey;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final hairline = colors.outlineVariant.withValues(alpha: 0.8);

    return Material(
      color: colors.surface,
      elevation: 8,
      shadowColor: Colors.black.withValues(alpha: 0.16),
      shape: RoundedRectangleBorder(
        borderRadius: const BorderRadius.vertical(top: Radius.circular(16)),
        side: BorderSide(color: hairline),
      ),
      clipBehavior: Clip.antiAlias,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Center(
            child: Container(
              margin: const EdgeInsets.only(top: 7, bottom: 2),
              width: 34,
              height: 4,
              decoration: BoxDecoration(
                color: colors.outlineVariant,
                borderRadius: BorderRadius.circular(999),
              ),
            ),
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 2, 6, 4),
            child: Row(
              children: [
                Icon(icon, size: 17, color: PlannerColors.primary),
                const SizedBox(width: 6),
                Expanded(
                  child: Text(
                    title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(
                      fontSize: 13.5,
                      fontWeight: FontWeight.w700,
                      color: PlannerColors.ink,
                    ),
                  ),
                ),
                if (badgeText != null) ...[
                  Container(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 7,
                      vertical: 2,
                    ),
                    decoration: BoxDecoration(
                      color: PlannerColors.surfaceMuted,
                      borderRadius: BorderRadius.circular(999),
                    ),
                    child: Text(
                      badgeText!,
                      style: const TextStyle(
                        fontSize: 11,
                        fontWeight: FontWeight.w600,
                        color: PlannerColors.inkSecondary,
                      ),
                    ),
                  ),
                  const SizedBox(width: 4),
                ],
                if (trailingAction != null) ...[
                  trailingAction!,
                  const SizedBox(width: 2),
                ],
                IconButton(
                  key: closeKey,
                  tooltip: 'Close panel',
                  visualDensity: VisualDensity.compact,
                  constraints: const BoxConstraints.tightFor(
                    width: 30,
                    height: 30,
                  ),
                  padding: EdgeInsets.zero,
                  onPressed: onClose,
                  icon: const Icon(
                    Icons.close,
                    size: 17,
                    color: PlannerColors.inkSecondary,
                  ),
                ),
              ],
            ),
          ),
          Divider(height: 1, color: hairline),
          Flexible(child: child),
        ],
      ),
    );
  }
}

class _MobileCatalogCard extends StatelessWidget {
  const _MobileCatalogCard({
    required this.model,
    required this.dimsLabel,
    required this.active,
    required this.thumbnailCache,
    required this.assetKey,
    required this.onPreview,
    required this.onTap,
  });

  final LibraryModel model;
  final String dimsLabel;
  final bool active;
  final AssetThumbnailCache thumbnailCache;
  final String assetKey;
  final Future<Uint8List> Function() onPreview;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    return Material(
      color: active ? PlannerColors.primarySubtle : PlannerColors.surface,
      shape: RoundedRectangleBorder(
        borderRadius: BorderRadius.circular(11),
        side: BorderSide(
          color: active ? PlannerColors.primary : PlannerColors.hairline,
          width: active ? 1.5 : 1,
        ),
      ),
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.all(7),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Expanded(
                child: Container(
                  decoration: BoxDecoration(
                    color: PlannerColors.canvas,
                    borderRadius: BorderRadius.circular(8),
                  ),
                  alignment: Alignment.center,
                  padding: const EdgeInsets.all(4),
                  child: AssetThumbnail(
                    cache: thumbnailCache,
                    assetKey: assetKey,
                    name: model.name,
                    load: onPreview,
                  ),
                ),
              ),
              const SizedBox(height: 5),
              Text(
                model.name,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(
                  fontSize: 11.5,
                  fontWeight: FontWeight.w600,
                  height: 1.15,
                  color: PlannerColors.ink,
                ),
              ),
              const SizedBox(height: 1),
              Text(
                dimsLabel,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(
                  fontSize: 10.5,
                  color: PlannerColors.inkSecondary,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
