import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/material.dart';

import 'asset_library.dart';
import 'asset_thumbnails.dart';
import 'furnish_catalog.dart';
import 'planner_theme.dart';
import 'tool_shortcuts.dart';

/// Primary furnishing bucket grouping Domowik's catalog categories into
/// scannable rail entries with matching `F <key>` chord shortcuts.
class FurnishBucket {
  const FurnishBucket({
    required this.id,
    required this.shortLabel,
    required this.title,
    required this.icon,
    required this.shortcutKey,
    required this.categories,
  });

  final String id;
  final String shortLabel;
  final String title;
  final IconData icon;
  final String shortcutKey;

  /// Catalog category names belonging to this bucket; `null` matches all.
  final Set<String>? categories;

  bool matches(LibraryModel model) {
    final cats = categories;
    if (cats == null) return true;
    final cat = model.parametricCategory ?? model.catalog?.category;
    if (cat == null) return false;
    return cats.contains(cat);
  }
}

const List<FurnishBucket> furnishBuckets = [
  FurnishBucket(
    id: 'all',
    shortLabel: 'All',
    title: 'All items',
    icon: Icons.grid_view_outlined,
    shortcutKey: 'F',
    categories: null,
  ),
  FurnishBucket(
    id: 'storage',
    shortLabel: 'Storage',
    title: 'Storage & shelves',
    icon: Icons.shelves,
    shortcutKey: 'O',
    categories: {'Storage'},
  ),
  FurnishBucket(
    id: 'appliances',
    shortLabel: 'Appliances',
    title: 'Kitchen & appliances',
    icon: Icons.kitchen_outlined,
    shortcutKey: 'A',
    categories: {'Kitchen and bathroom'},
  ),
  FurnishBucket(
    id: 'seating',
    shortLabel: 'Seating',
    title: 'Seating & sofas',
    icon: Icons.weekend_outlined,
    shortcutKey: 'S',
    categories: {'Sofas', 'Seating'},
  ),
  FurnishBucket(
    id: 'tables',
    shortLabel: 'Tables',
    title: 'Tables & office',
    icon: Icons.table_restaurant_outlined,
    shortcutKey: 'T',
    categories: {'Tables', 'Office'},
  ),
  FurnishBucket(
    id: 'beds',
    shortLabel: 'Beds',
    title: 'Beds',
    icon: Icons.bed_outlined,
    shortcutKey: 'B',
    categories: {'Beds'},
  ),
  FurnishBucket(
    id: 'lighting',
    shortLabel: 'Lighting',
    title: 'Lighting & power',
    icon: Icons.lightbulb_outline,
    shortcutKey: 'L',
    categories: {'Lighting', 'Electrical and HVAC'},
  ),
  FurnishBucket(
    id: 'decor',
    shortLabel: 'Decor',
    title: 'Decor & outdoor',
    icon: Icons.yard_outlined,
    shortcutKey: 'D',
    categories: {'Textiles and decor', 'Outdoor'},
  ),
];

FurnishBucket furnishBucketById(String id) => furnishBuckets.firstWhere(
  (b) => b.id == id,
  orElse: () => furnishBuckets.first,
);

/// Left vertical studio rail (Option 2): keeps Select, Build tools, and direct
/// Furnish category drawers one click (or one chord shortcut) away.
class StudioToolRail extends StatelessWidget {
  const StudioToolRail({
    super.key,
    required this.activeTool,
    required this.canAddStairs,
    required this.doorMechanism,
    required this.windowMechanism,
    required this.drawerOpen,
    required this.activeBucketId,
    required this.activeChord,
    required this.onSelect,
    required this.onWalls,
    required this.onDoors,
    required this.onDoorMechanismChanged,
    required this.onWindows,
    required this.onWindowMechanismChanged,
    required this.onStairs,
    required this.onBucketTap,
    this.onOpenLibrary,
  });

  /// `'select'`, `'wall'`, `'door'`, `'window'`, `'staircase'`, `'asset'`, or `'room'`.
  final String activeTool;
  final bool canAddStairs;
  final String doorMechanism;
  final String windowMechanism;
  final bool drawerOpen;
  final String activeBucketId;
  final ChordPrefix? activeChord;
  final VoidCallback onSelect;
  final VoidCallback onWalls;
  final VoidCallback onDoors;
  final ValueChanged<String> onDoorMechanismChanged;
  final VoidCallback onWindows;
  final ValueChanged<String> onWindowMechanismChanged;
  final VoidCallback? onStairs;
  final ValueChanged<String> onBucketTap;
  final VoidCallback? onOpenLibrary;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final hairline = colors.outlineVariant.withValues(alpha: 0.75);
    final buildChord = activeChord == ChordPrefix.build;
    final furnishChord = activeChord == ChordPrefix.furnish;

    return Container(
      key: const ValueKey('studio-tool-rail'),
      width: 60,
      decoration: BoxDecoration(
        color: colors.surface,
        border: Border(right: BorderSide(color: hairline)),
      ),
      child: SingleChildScrollView(
        padding: const EdgeInsets.symmetric(horizontal: 3, vertical: 4),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            _RailButton(
              chipKey: const ValueKey('select-tool'),
              icon: Icons.near_me_outlined,
              label: 'Select',
              tooltip: 'Select & move (S)',
              selected: activeTool == 'select',
              onPressed: onSelect,
            ),
            const _RailDivider(),
            _RailSectionLabel(label: 'BUILD', highlighted: buildChord),
            _RailButton(
              chipKey: const ValueKey('wall-chain-tool'),
              icon: Icons.polyline_outlined,
              label: 'Walls',
              tooltip: 'Draw connected walls (B W)',
              selected: activeTool == 'wall',
              badgeKey: buildChord ? 'W' : null,
              onPressed: onWalls,
            ),
            const SizedBox(height: 2),
            _RailSplitButton(
              icon: Icons.door_front_door_outlined,
              label: 'Doors',
              tooltip: 'Place door (B D)',
              menuKey: const ValueKey('door-type-menu'),
              menuTooltip: 'Choose door type',
              selected: activeTool == 'door',
              badgeKey: buildChord ? 'D' : null,
              onPressed: onDoors,
              onSelected: onDoorMechanismChanged,
              currentValue: doorMechanism,
              options: const [
                ('doorHinged', 'Hinged door'),
                ('doorSliding', 'Sliding door'),
                ('doorGarage', 'Garage door'),
              ],
            ),
            const SizedBox(height: 2),
            _RailSplitButton(
              icon: Icons.window_outlined,
              label: 'Windows',
              tooltip: 'Place window (B I)',
              menuKey: const ValueKey('window-type-menu'),
              menuTooltip: 'Choose window type',
              selected: activeTool == 'window',
              badgeKey: buildChord ? 'I' : null,
              onPressed: onWindows,
              onSelected: onWindowMechanismChanged,
              currentValue: windowMechanism,
              options: const [
                ('windowSideHung', 'Side-hung window'),
                ('windowDoubleSwing', 'Double-swing window'),
                ('windowLift', 'Lift window'),
              ],
            ),
            const SizedBox(height: 2),
            _RailButton(
              chipKey: const ValueKey('add-stairs-tool'),
              icon: Icons.stairs_outlined,
              label: 'Stairs',
              tooltip: canAddStairs
                  ? 'Draw downstairs to the nearest level below (B S)'
                  : 'Add a level below this floor before drawing stairs',
              selected: activeTool == 'staircase',
              badgeKey: buildChord && canAddStairs ? 'S' : null,
              onPressed: canAddStairs ? onStairs : null,
            ),
            const _RailDivider(),
            _RailSectionLabel(label: 'FURNISH', highlighted: furnishChord),
            for (final bucket in furnishBuckets.skip(1)) ...[
              _RailButton(
                chipKey: ValueKey('rail-bucket-${bucket.id}'),
                icon: bucket.icon,
                label: bucket.shortLabel,
                tooltip: '${bucket.title} (F ${bucket.shortcutKey})',
                selected: drawerOpen && activeBucketId == bucket.id,
                badgeKey: furnishChord ? bucket.shortcutKey : null,
                onPressed: () => onBucketTap(bucket.id),
              ),
              const SizedBox(height: 2),
            ],
            if (onOpenLibrary != null) ...[
              const _RailDivider(),
              _RailButton(
                chipKey: const ValueKey('asset-library'),
                icon: Icons.upload_file_outlined,
                label: 'Library',
                tooltip: 'Furniture & custom model library (upload / folders)',
                selected: false,
                onPressed: onOpenLibrary,
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _RailDivider extends StatelessWidget {
  const _RailDivider();

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 3),
      child: Divider(
        height: 1,
        indent: 10,
        endIndent: 10,
        color: Theme.of(context).colorScheme.outlineVariant
            .withValues(alpha: 0.8),
      ),
    );
  }
}

class _RailSectionLabel extends StatelessWidget {
  const _RailSectionLabel({required this.label, this.highlighted = false});

  final String label;
  final bool highlighted;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 2),
      child: Text(
        label,
        style: TextStyle(
          fontSize: 8.5,
          fontWeight: FontWeight.w700,
          letterSpacing: 0.55,
          color: highlighted
              ? PlannerColors.primary
              : PlannerColors.inkSecondary.withValues(alpha: 0.75),
        ),
      ),
    );
  }
}

class _RailButton extends StatelessWidget {
  const _RailButton({
    this.chipKey,
    required this.icon,
    required this.label,
    required this.tooltip,
    required this.selected,
    required this.onPressed,
    this.badgeKey,
  });

  final Key? chipKey;
  final IconData icon;
  final String label;
  final String tooltip;
  final bool selected;
  final VoidCallback? onPressed;
  final String? badgeKey;

  @override
  Widget build(BuildContext context) {
    final enabled = onPressed != null;
    final fg = !enabled
        ? PlannerColors.inkSecondary.withValues(alpha: 0.35)
        : selected
        ? PlannerColors.primarySubtleInk
        : PlannerColors.inkSecondary;

    return Stack(
      clipBehavior: Clip.none,
      children: [
        ChoiceChip(
          key: chipKey,
          tooltip: tooltip,
          selected: selected,
          showCheckmark: false,
          onSelected: onPressed == null ? null : (_) => onPressed!(),
          backgroundColor: Colors.transparent,
          selectedColor: PlannerColors.primarySubtle,
          disabledColor: Colors.transparent,
          surfaceTintColor: Colors.transparent,
          elevation: 0,
          pressElevation: 0,
          padding: EdgeInsets.zero,
          labelPadding: EdgeInsets.zero,
          materialTapTargetSize: MaterialTapTargetSize.shrinkWrap,
          side: BorderSide(
            color: selected
                ? PlannerColors.primary.withValues(alpha: 0.3)
                : Colors.transparent,
          ),
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(10),
          ),
          label: SizedBox(
            width: 52,
            height: 36,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              mainAxisAlignment: MainAxisAlignment.center,
              children: [
                Icon(icon, size: 16, color: fg),
                const SizedBox(height: 1),
                Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    fontSize: 9,
                    height: 1.1,
                    fontWeight: selected ? FontWeight.w600 : FontWeight.w500,
                    color: fg,
                  ),
                ),
              ],
            ),
          ),
        ),
        if (badgeKey != null)
          Positioned(
            top: 1,
            right: 1,
            child: IgnorePointer(child: _RailKeyBadge(label: badgeKey!)),
          ),
      ],
    );
  }
}

/// Rail button with a compact corner dropdown trigger for Doors / Windows types.
class _RailSplitButton extends StatelessWidget {
  const _RailSplitButton({
    required this.icon,
    required this.label,
    required this.tooltip,
    required this.menuKey,
    required this.menuTooltip,
    required this.selected,
    required this.onPressed,
    required this.onSelected,
    required this.currentValue,
    required this.options,
    this.badgeKey,
  });

  final IconData icon;
  final String label;
  final String tooltip;
  final Key menuKey;
  final String menuTooltip;
  final bool selected;
  final VoidCallback onPressed;
  final ValueChanged<String> onSelected;
  final String currentValue;
  final List<(String, String)> options;
  final String? badgeKey;

  @override
  Widget build(BuildContext context) {
    final fg = selected
        ? PlannerColors.primarySubtleInk
        : PlannerColors.inkSecondary;

    return Stack(
      clipBehavior: Clip.none,
      children: [
        _RailButton(
          icon: icon,
          label: label,
          tooltip: tooltip,
          selected: selected,
          onPressed: onPressed,
          badgeKey: badgeKey,
        ),
        if (badgeKey == null)
          Positioned(
            top: 1,
            right: 1,
            child: PopupMenuButton<String>(
              key: menuKey,
              tooltip: menuTooltip,
              initialValue: currentValue,
              position: PopupMenuPosition.under,
              padding: EdgeInsets.zero,
              onSelected: onSelected,
              itemBuilder: (_) => [
                for (final (value, text) in options)
                  PopupMenuItem<String>(value: value, child: Text(text)),
              ],
              child: SizedBox(
                width: 16,
                height: 16,
                child: Icon(
                  Icons.arrow_drop_down,
                  size: 14,
                  color: fg.withValues(alpha: 0.8),
                ),
              ),
            ),
          ),
      ],
    );
  }
}

class _RailKeyBadge extends StatelessWidget {
  const _RailKeyBadge({required this.label});

  final String label;

  @override
  Widget build(BuildContext context) {
    return Container(
      constraints: const BoxConstraints(minWidth: 16, minHeight: 16),
      padding: const EdgeInsets.symmetric(horizontal: 3),
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: PlannerColors.primary,
        borderRadius: BorderRadius.circular(4),
        boxShadow: [
          BoxShadow(
            color: Colors.black.withValues(alpha: 0.16),
            blurRadius: 2,
            offset: const Offset(0, 1),
          ),
        ],
      ),
      child: Text(
        label,
        style: const TextStyle(
          color: Colors.white,
          fontSize: 9.5,
          fontWeight: FontWeight.w700,
          height: 1.1,
        ),
      ),
    );
  }
}

/// Quiet centered search pill in Option 2's single top bar (`F F` or `/`).
class TopCatalogSearchBox extends StatelessWidget {
  const TopCatalogSearchBox({
    super.key,
    required this.controller,
    required this.focusNode,
    required this.onChanged,
    required this.onTap,
    required this.onClear,
    this.width = 230,
  });

  final TextEditingController controller;
  final FocusNode focusNode;
  final ValueChanged<String> onChanged;
  final VoidCallback onTap;
  final VoidCallback onClear;
  final double width;

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      width: width,
      height: 32,
      child: TextField(
        key: const ValueKey('top-catalog-search'),
        controller: controller,
        focusNode: focusNode,
        onTap: onTap,
        onChanged: onChanged,
        style: const TextStyle(fontSize: 12.5, color: PlannerColors.ink),
        decoration: InputDecoration(
          isDense: true,
          filled: true,
          fillColor: PlannerColors.canvas,
          hintText: 'Search furniture, shelves…',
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
            minWidth: 32,
            minHeight: 32,
          ),
          suffixIcon: controller.text.isNotEmpty
              ? IconButton(
                  tooltip: 'Clear search',
                  iconSize: 15,
                  padding: EdgeInsets.zero,
                  constraints: const BoxConstraints.tightFor(
                    width: 28,
                    height: 28,
                  ),
                  onPressed: onClear,
                  icon: const Icon(
                    Icons.close,
                    size: 15,
                    color: PlannerColors.inkSecondary,
                  ),
                )
              : Padding(
                  padding: const EdgeInsets.only(right: 6),
                  child: Center(
                    widthFactor: 1,
                    child: Container(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 5,
                        vertical: 1.5,
                      ),
                      decoration: BoxDecoration(
                        color: PlannerColors.surfaceMuted,
                        borderRadius: BorderRadius.circular(4),
                        border: Border.all(color: PlannerColors.hairline),
                      ),
                      child: const Text(
                        'FF',
                        style: TextStyle(
                          fontSize: 10,
                          fontWeight: FontWeight.w700,
                          color: PlannerColors.inkSecondary,
                        ),
                      ),
                    ),
                  ),
                ),
          suffixIconConstraints: const BoxConstraints(
            minWidth: 28,
            minHeight: 28,
          ),
          contentPadding: const EdgeInsets.symmetric(vertical: 6),
          enabledBorder: OutlineInputBorder(
            borderRadius: BorderRadius.circular(9),
            borderSide: const BorderSide(color: PlannerColors.hairline),
          ),
          focusedBorder: OutlineInputBorder(
            borderRadius: BorderRadius.circular(9),
            borderSide: const BorderSide(
              color: PlannerColors.primary,
              width: 1.4,
            ),
          ),
        ),
      ),
    );
  }
}

/// Non-modal docked catalog drawer beside [StudioToolRail] for rapid multi-room
/// furnishing (bookshelves, appliances, seating, lighting, etc.).
class StudioCatalogDrawer extends StatefulWidget {
  const StudioCatalogDrawer({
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
  State<StudioCatalogDrawer> createState() => _StudioCatalogDrawerState();
}

class _StudioCatalogDrawerState extends State<StudioCatalogDrawer> {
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

    return Container(
      key: const ValueKey('studio-catalog-drawer'),
      width: 274,
      decoration: BoxDecoration(
        color: colors.surface,
        border: Border(right: BorderSide(color: hairline)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 10, 8, 8),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Icon(bucket.icon, size: 17, color: PlannerColors.primary),
                    const SizedBox(width: 6),
                    Expanded(
                      child: Text(
                        query.isNotEmpty ? 'Search results' : bucket.title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(
                          fontSize: 13.5,
                          fontWeight: FontWeight.w700,
                          color: PlannerColors.ink,
                        ),
                      ),
                    ),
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
                        '${items.length}',
                        style: const TextStyle(
                          fontSize: 11,
                          fontWeight: FontWeight.w600,
                          color: PlannerColors.inkSecondary,
                        ),
                      ),
                    ),
                    const SizedBox(width: 2),
                    IconButton(
                      key: const ValueKey('close-catalog-drawer'),
                      tooltip: 'Collapse catalog panel',
                      visualDensity: VisualDensity.compact,
                      constraints: const BoxConstraints.tightFor(
                        width: 28,
                        height: 28,
                      ),
                      padding: EdgeInsets.zero,
                      onPressed: widget.onClose,
                      icon: const Icon(
                        Icons.close,
                        size: 16,
                        color: PlannerColors.inkSecondary,
                      ),
                    ),
                  ],
                ),
                const SizedBox(height: 8),
                SizedBox(
                  height: 32,
                  child: TextField(
                    key: const ValueKey('drawer-catalog-search'),
                    controller: widget.searchController,
                    focusNode: widget.searchFocusNode,
                    onChanged: widget.onSearchChanged,
                    style: const TextStyle(
                      fontSize: 12.5,
                      color: PlannerColors.ink,
                    ),
                    decoration: InputDecoration(
                      isDense: true,
                      filled: true,
                      fillColor: PlannerColors.canvas,
                      hintText: 'Filter items (bookcase, fridge…)',
                      hintStyle: TextStyle(
                        fontSize: 12,
                        color: PlannerColors.inkSecondary.withValues(
                          alpha: 0.8,
                        ),
                      ),
                      prefixIcon: const Icon(
                        Icons.search,
                        size: 15,
                        color: PlannerColors.inkSecondary,
                      ),
                      prefixIconConstraints: const BoxConstraints(
                        minWidth: 30,
                        minHeight: 30,
                      ),
                      suffixIcon: query.isNotEmpty
                          ? IconButton(
                              tooltip: 'Clear search',
                              iconSize: 14,
                              padding: EdgeInsets.zero,
                              constraints: const BoxConstraints.tightFor(
                                width: 26,
                                height: 26,
                              ),
                              onPressed: () {
                                widget.searchController.clear();
                                widget.onSearchChanged('');
                              },
                              icon: const Icon(
                                Icons.close,
                                size: 14,
                                color: PlannerColors.inkSecondary,
                              ),
                            )
                          : null,
                      suffixIconConstraints: const BoxConstraints(
                        minWidth: 26,
                        minHeight: 26,
                      ),
                      contentPadding: const EdgeInsets.symmetric(vertical: 6),
                      enabledBorder: OutlineInputBorder(
                        borderRadius: BorderRadius.circular(8),
                        borderSide: const BorderSide(
                          color: PlannerColors.hairline,
                        ),
                      ),
                      focusedBorder: OutlineInputBorder(
                        borderRadius: BorderRadius.circular(8),
                        borderSide: const BorderSide(
                          color: PlannerColors.primary,
                          width: 1.4,
                        ),
                      ),
                    ),
                  ),
                ),
                const SizedBox(height: 8),
                Wrap(
                  spacing: 4,
                  runSpacing: 4,
                  children: [
                    for (final b in furnishBuckets)
                      _BucketPill(
                        label: b.shortLabel,
                        selected:
                            query.isEmpty && widget.activeBucketId == b.id,
                        onTap: () {
                          if (query.isNotEmpty) {
                            widget.searchController.clear();
                            widget.onSearchChanged('');
                          }
                          widget.onBucketChanged(b.id);
                        },
                      ),
                  ],
                ),
              ],
            ),
          ),
          Divider(height: 1, color: hairline),
          if (query.isEmpty && recents.isNotEmpty) ...[
            const Padding(
              padding: EdgeInsets.fromLTRB(12, 8, 12, 4),
              child: Text(
                'RECENTLY PLACED',
                style: TextStyle(
                  fontSize: 10,
                  fontWeight: FontWeight.w700,
                  letterSpacing: 0.5,
                  color: PlannerColors.inkSecondary,
                ),
              ),
            ),
            SizedBox(
              height: 36,
              child: ListView.separated(
                scrollDirection: Axis.horizontal,
                padding: const EdgeInsets.symmetric(horizontal: 10),
                itemCount: recents.length,
                separatorBuilder: (_, _) => const SizedBox(width: 6),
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
                        fontWeight: active ? FontWeight.w600 : FontWeight.w500,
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
            const SizedBox(height: 6),
            Divider(height: 1, color: hairline),
          ],
          if (widget.catalogError != null) ...[
            Container(
              key: const ValueKey('drawer-catalog-error'),
              color: PlannerColors.amberSubtle,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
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
                    key: const ValueKey('drawer-catalog-retry'),
                    onPressed: widget.catalogLoading
                        ? null
                        : widget.onRetryDiscover,
                    style: TextButton.styleFrom(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 4,
                      ),
                      minimumSize: Size.zero,
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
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
          Expanded(
            child: widget.catalogLoading && items.isEmpty
                ? const Center(
                    child: SizedBox(
                      width: 24,
                      height: 24,
                      child: CircularProgressIndicator(strokeWidth: 2),
                    ),
                  )
                : items.isEmpty
                ? Center(
                    child: Padding(
                      padding: const EdgeInsets.all(18),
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
                  )
                : GridView.builder(
                    padding: const EdgeInsets.all(10),
                    gridDelegate:
                        const SliverGridDelegateWithFixedCrossAxisCount(
                          crossAxisCount: 2,
                          crossAxisSpacing: 8,
                          mainAxisSpacing: 8,
                          childAspectRatio: 0.86,
                        ),
                    itemCount: items.length,
                    itemBuilder: (context, index) {
                      final model = items[index];
                      final active =
                          widget.activeDigest != null &&
                          model.selectionKey == widget.activeDigest;
                      return _CatalogItemCard(
                        model: model,
                        dimsLabel: _dimsLabel(model),
                        active: active,
                        thumbnailCache: _thumbnails,
                        assetKey: _assetKey(model),
                        onPreview: () => widget.onPreview(model),
                        onTap: () => widget.onSelectModel(model),
                      );
                    },
                  ),
          ),
          Divider(height: 1, color: hairline),
          if (classicInViewCount > 0) ...[
            Container(
              color: PlannerColors.canvas,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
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
                        fontSize: 10.5,
                        color: PlannerColors.inkSecondary,
                      ),
                    ),
                  ),
                  TextButton(
                    key: const ValueKey('furnish-show-classic-toggle'),
                    onPressed: () => setState(
                      () => _showClassicModels = !_showClassicModels,
                    ),
                    style: TextButton.styleFrom(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 6,
                        vertical: 2,
                      ),
                      minimumSize: Size.zero,
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                      textStyle: const TextStyle(
                        fontSize: 10.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    child: Text(
                      _showClassicModels ? 'Hide classic' : 'Show classic',
                    ),
                  ),
                ],
              ),
            ),
            Divider(height: 1, color: hairline),
          ],
          Container(
            color: PlannerColors.canvas,
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
            child: Row(
              children: [
                if (widget.onImportModel != null)
                  TextButton.icon(
                    key: const ValueKey('furnish-import-model'),
                    onPressed: widget.onImportModel,
                    icon: const Icon(Icons.upload_file_outlined, size: 14),
                    label: const Text('Import 3D'),
                    style: TextButton.styleFrom(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 6,
                        vertical: 4,
                      ),
                      minimumSize: Size.zero,
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                      textStyle: const TextStyle(
                        fontSize: 11.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  )
                else
                  const Expanded(
                    child: Text(
                      'Click item, then place on plan',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        fontSize: 11,
                        color: PlannerColors.inkSecondary,
                      ),
                    ),
                  ),
                if (widget.onImportModel != null) const Spacer(),
                if (widget.onOpenFullLibrary != null)
                  TextButton(
                    onPressed: widget.onOpenFullLibrary,
                    style: TextButton.styleFrom(
                      padding: const EdgeInsets.symmetric(
                        horizontal: 8,
                        vertical: 4,
                      ),
                      minimumSize: Size.zero,
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                      textStyle: const TextStyle(
                        fontSize: 11.5,
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    child: const Text('My Models…'),
                  ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _BucketPill extends StatelessWidget {
  const _BucketPill({
    required this.label,
    required this.selected,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    return InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(999),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
        decoration: BoxDecoration(
          color: selected ? PlannerColors.primarySubtle : PlannerColors.surface,
          borderRadius: BorderRadius.circular(999),
          border: Border.all(
            color: selected
                ? PlannerColors.primary.withValues(alpha: 0.4)
                : PlannerColors.hairline,
          ),
        ),
        child: Text(
          label,
          style: TextStyle(
            fontSize: 11,
            fontWeight: selected ? FontWeight.w600 : FontWeight.w500,
            color: selected
                ? PlannerColors.primarySubtleInk
                : PlannerColors.inkSecondary,
          ),
        ),
      ),
    );
  }
}

class _CatalogItemCard extends StatelessWidget {
  const _CatalogItemCard({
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
              const SizedBox(height: 6),
              Text(
                model.name,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: const TextStyle(
                  fontSize: 11.5,
                  fontWeight: FontWeight.w600,
                  height: 1.2,
                  color: PlannerColors.ink,
                ),
              ),
              const SizedBox(height: 2),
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
