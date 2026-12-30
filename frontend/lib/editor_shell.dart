import 'dart:math' as math;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

/// Exposes whether [EditorShell] is currently rendering its compact (`< 900px`)
/// chrome so child controls like [AccountButton] can adapt without relying on
/// [MediaQuery.sizeOf] (which ignores parent constraints and `setSurfaceSize`).
class EditorCompactScope extends InheritedWidget {
  const EditorCompactScope({
    super.key,
    required this.compact,
    required super.child,
  });

  final bool compact;

  static bool of(BuildContext context) =>
      context
          .dependOnInheritedWidgetOfExactType<EditorCompactScope>()
          ?.compact ??
      false;

  @override
  bool updateShouldNotify(EditorCompactScope oldWidget) =>
      compact != oldWidget.compact;
}

/// Presentation only: callers own document state, editing and native handles.
///
/// Renders a clean single-row top bar on desktop when [leftRail] is supplied
/// (with optional collapsible [leftDrawer] and [floatingBottomLeft] canvas
/// controls), a single-row top bar + thumb-reachable bottom dock on compact
/// viewports (`< 900px`) when [mobileBottomDock] is supplied (with optional
/// [mobileOverlaySheet] stacked over the canvas without resizing it), or a
/// compact two-row fallback chrome when neither is provided. The inspector
/// becomes a drawer below 900 logical pixels while keeping the canvas mounted
/// across that breakpoint to preserve active input.
class EditorShell extends StatelessWidget {
  const EditorShell({
    super.key,
    required this.fileName,
    this.editableTitle,
    this.onRenamePlan,
    this.isOnline = false,
    this.liveSyncControl,
    required this.onNew,
    required this.onOpen,
    required this.onSave,
    this.saveTooltip = 'Save plan',
    required this.onSaveAs,
    this.onExportUsdz,
    this.onAssets,
    this.roomAction,
    this.onPreferences,
    this.account,
    this.propertyPlans,
    this.onNewOnline,
    this.newOnlineTooltip = 'New online plan',
    this.onOpenOnline,
    this.onSaveAsOnline,
    this.saveAsLabel = 'Save as…',
    this.onViewModeChanged,
    this.viewMode = '2d',
    required this.onUndo,
    required this.onRedo,
    required this.tools,
    required this.inspector,
    required this.canvas,
    required this.status,
    required this.statusIsError,
    this.inspectorOpen = true,
    this.onToggleInspector,
    this.viewOptions,
    this.topCenter,
    this.leftRail,
    this.leftDrawer,
    this.floatingBottomLeft,
    this.mobileBottomDock,
    this.mobileOverlaySheet,
    this.showStatusBar = true,
    this.canvasOverlay,
    this.onDismissStatus,
    this.statusAction,
  });

  final String fileName;

  /// The raw editable plan name (without unsaved status suffixes) shown when
  /// the user clicks the title to rename inline. Defaults to [fileName].
  final String? editableTitle;

  /// When supplied, clicking the plan title switches it into an inline text
  /// field and calls this callback with the committed trimmed name.
  final ValueChanged<String>? onRenamePlan;

  /// Whether the open plan is currently stored online (vs offline / local).
  final bool isOnline;

  /// Optional live-sync (observer mode) pill rendered beside the Online badge
  /// whenever a hosted online plan is open.
  final Widget? liveSyncControl;

  /// The sign-in / avatar control, placed in the top-right corner when a
  /// server is configured.
  final Widget? account;
  final Widget? propertyPlans;
  final VoidCallback onNew;
  final VoidCallback onOpen;

  /// Online counterparts of New and Open. When present, New and Open become
  /// split controls whose default action uses the online workflow and whose
  /// dropdown offers the local counterpart; absent when no account is signed in.
  final VoidCallback? onNewOnline;
  final String newOnlineTooltip;
  final VoidCallback? onOpenOnline;

  /// Saves where the plan lives: its online plan or its own file (and online
  /// storage by default when signed in).
  final VoidCallback onSave;
  final String saveTooltip;

  /// Writes the plan to a file the user chooses. Reached from the save
  /// control's dropdown under [saveAsLabel]; a plan the plain [onSave]
  /// cannot update silently (never saved, or a browser download) reaches the
  /// same dialog through [onSave].
  final VoidCallback onSaveAs;
  final String saveAsLabel;

  /// Uploads the plan as a new online plan that later saves go to.
  final VoidCallback? onSaveAsOnline;

  /// Writes the whole plan as a `.usdz` 3D scene; absent where the platform
  /// cannot choose an export location.
  final VoidCallback? onExportUsdz;
  final VoidCallback? onAssets;
  final Widget? roomAction;
  final VoidCallback? onPreferences;
  final ValueChanged<String>? onViewModeChanged;
  final String viewMode;
  final VoidCallback? onUndo;
  final VoidCallback? onRedo;
  final Widget tools;
  final Widget inspector;
  final Widget canvas;
  final String status;
  final bool statusIsError;

  /// Whether the desktop details inspector panel (280px) is currently shown.
  /// Defaults to `true` for backward compatibility; when `false`, the canvas
  /// spans 100% of the workspace width.
  final bool inspectorOpen;

  /// When supplied, renders an Inspector toggle button in the top bar on
  /// desktop (`>= 900px`). Below 900px, the button opens the `endDrawer`.
  final VoidCallback? onToggleInspector;

  /// Optional right-aligned view/snap/zoom controls rendered on the drawing
  /// bar when [leftRail] is absent (or on compact viewports).
  final Widget? viewOptions;

  /// Optional centered control in the desktop top bar (e.g. quick catalog
  /// search), shown when horizontal width allows without crowding actions.
  final Widget? topCenter;

  /// Optional left vertical studio rail shown on desktop (`>= 900px`). When
  /// provided, desktop uses a single top bar instead of a second top ribbon.
  final Widget? leftRail;

  /// Optional collapsible docked drawer rendered immediately beside [leftRail].
  final Widget? leftDrawer;

  /// Optional floating control group stacked at the bottom-left of the canvas
  /// on desktop (e.g. zoom and grid/snap pills).
  final Widget? floatingBottomLeft;

  /// Optional bottom navigation dock rendered on compact (`< 900px`) viewports.
  /// When provided, compact mode uses a single clean top bar instead of a
  /// horizontally scrolling second toolbar row.
  final Widget? mobileBottomDock;

  /// Optional non-blocking tray, catalog sheet, or active-tool pill stacked at
  /// the bottom of the canvas above [mobileBottomDock] without resizing the
  /// canvas.
  final Widget? mobileOverlaySheet;

  /// When `true` (default), renders the fixed two-line status bar beneath the
  /// canvas. When `false`, hides the bottom bar and instead surfaces errors or
  /// active non-idle messages in a calm floating pill over the canvas without
  /// ever resizing the canvas.
  final bool showStatusBar;

  /// Optional non-blocking overlay stacked above the canvas (e.g., floating
  /// floor switcher, start card, or zoom pill).
  final Widget? canvasOverlay;

  /// Optional dismiss callback shown as a close button on the floating status
  /// pill when [showStatusBar] is `false`.
  final VoidCallback? onDismissStatus;

  /// Optional compact action widget rendered inside the status bar or floating
  /// status pill (for example, a 1-click "Reload latest online plan" button).
  final Widget? statusAction;

  /// Vertical padding on each side of the status bar's content. Read by both
  /// [_statusBarHeight] (sizing) and the bar's own `Container` (layout) —
  /// one constant, so the two can never drift apart.
  static const _statusVerticalPadding = 8.0;

  /// Matches the `Icon(size: ...)` used in the status bar below, so the
  /// reserved height never comes out shorter than the icon it must contain.
  static const _statusIconSize = 16.0;

  /// Resolves the status text's FULLY EXPLICIT style once per build: the
  /// same object is measured by [_statusBarHeight] and handed to the
  /// rendered `Text`, so the two can never disagree about line metrics.
  static TextStyle _resolvedStatusStyle(BuildContext context, Color color) {
    return DefaultTextStyle.of(context).style
        .merge(const TextStyle(fontSize: 12))
        .copyWith(color: color, inherit: false);
  }

  /// A strut matching `style`, forced onto every line regardless of which
  /// glyphs actually appear on it.
  static StrutStyle _statusStrutStyle(TextStyle style) => StrutStyle(
    fontFamily: style.fontFamily,
    fontFamilyFallback: style.fontFamilyFallback,
    fontSize: style.fontSize,
    height: style.height,
    forceStrutHeight: true,
  );

  /// Height that reserves exactly two lines of `style`/`strut` at the
  /// current accessibility text scale, text direction and locale, plus the
  /// bar's own vertical padding — floored so the status icon itself is
  /// never squeezed shorter than its own size at a very small text scale.
  static double _statusBarHeight(
    BuildContext context,
    TextStyle style,
    StrutStyle strut,
  ) {
    final painter = TextPainter(
      text: TextSpan(text: 'Ay\nAy', style: style),
      textDirection: Directionality.of(context),
      textScaler: MediaQuery.textScalerOf(context),
      locale: Localizations.maybeLocaleOf(context),
      strutStyle: strut,
      maxLines: 2,
    )..layout();
    final textHeight = painter.height;
    painter.dispose();
    return math.max(textHeight, _statusIconSize) + _statusVerticalPadding * 2;
  }

  /// Status messages read as sentences: the first letter is capitalised for
  /// display only, so callers keep composing them from lower-case parts.
  static String _sentence(String status) =>
      status.isEmpty ? status : status[0].toUpperCase() + status.substring(1);

  static bool _isIdleStatus(String status) {
    final normalized = status.trim().toLowerCase();
    return normalized.isEmpty ||
        normalized == 'ready' ||
        normalized == 'ready to draw';
  }

  bool get _shouldShowFloatingStatus =>
      statusAction != null ||
      (status.trim().isNotEmpty && (statusIsError || !_isIdleStatus(status)));

  /// A quiet header action; icon-only when the window is narrow.
  static Widget _headerButton({
    Key? key,
    required BuildContext context,
    required bool compact,
    required VoidCallback? onPressed,
    required String tooltip,
    required IconData icon,
    required String label,
  }) {
    final colors = Theme.of(context).colorScheme;
    if (compact) {
      return IconButton(
        key: key,
        onPressed: onPressed,
        tooltip: tooltip,
        visualDensity: VisualDensity.compact,
        constraints: const BoxConstraints.tightFor(width: 34, height: 34),
        padding: EdgeInsets.zero,
        icon: Icon(icon, size: 19, color: colors.onSurfaceVariant),
      );
    }
    return Tooltip(
      message: tooltip,
      child: TextButton.icon(
        key: key,
        onPressed: onPressed,
        style: TextButton.styleFrom(
          foregroundColor: colors.onSurfaceVariant,
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          minimumSize: const Size(0, 34),
          tapTargetSize: MaterialTapTargetSize.shrinkWrap,
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(8)),
          textStyle: const TextStyle(fontSize: 13, fontWeight: FontWeight.w500),
        ),
        icon: Icon(icon, size: 17),
        label: Text(label),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final primaryNew = onNewOnline ?? onNew;
    final primaryOpen = onOpenOnline ?? onOpen;
    return CallbackShortcuts(
      bindings: {
        const SingleActivator(
          LogicalKeyboardKey.keyS,
          control: true,
          includeRepeats: false,
        ): onSave,
        const SingleActivator(
          LogicalKeyboardKey.keyS,
          meta: true,
          includeRepeats: false,
        ): onSave,
        const SingleActivator(
          LogicalKeyboardKey.keyO,
          control: true,
          includeRepeats: false,
        ): primaryOpen,
        const SingleActivator(
          LogicalKeyboardKey.keyO,
          meta: true,
          includeRepeats: false,
        ): primaryOpen,
        const SingleActivator(
          LogicalKeyboardKey.keyN,
          control: true,
          includeRepeats: false,
        ): primaryNew,
        const SingleActivator(
          LogicalKeyboardKey.keyN,
          meta: true,
          includeRepeats: false,
        ): primaryNew,
      },
      child: _buildLayout(context),
    );
  }

  Widget _buildViewModeMenu(BuildContext context, {required bool compact}) {
    final colors = Theme.of(context).colorScheme;
    return PopupMenuButton<String>(
      key: const ValueKey('view-mode-menu'),
      tooltip: 'Choose 2D / 3D view',
      initialValue: viewMode,
      position: PopupMenuPosition.under,
      onSelected: onViewModeChanged,
      padding: EdgeInsets.zero,
      icon: compact
          ? Icon(
              Icons.view_in_ar_outlined,
              size: 19,
              color: colors.onSurfaceVariant,
            )
          : null,
      child: compact ? null : _ViewModePill(viewMode: viewMode),
      itemBuilder: (_) => const [
        PopupMenuItem(value: '2d', child: Text('2D plan')),
        PopupMenuItem(value: '3d', child: Text('3D view')),
        PopupMenuItem(value: 'split', child: Text('2D + 3D split view')),
      ],
    );
  }

  Widget _buildUndoButton(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return IconButton(
      onPressed: onUndo,
      tooltip: 'Undo',
      visualDensity: VisualDensity.compact,
      constraints: const BoxConstraints.tightFor(width: 34, height: 34),
      padding: EdgeInsets.zero,
      icon: Icon(
        Icons.undo,
        size: 18,
        color: onUndo != null
            ? colors.onSurfaceVariant
            : colors.onSurfaceVariant.withValues(alpha: 0.35),
      ),
    );
  }

  Widget _buildRedoButton(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return IconButton(
      onPressed: onRedo,
      tooltip: 'Redo',
      visualDensity: VisualDensity.compact,
      constraints: const BoxConstraints.tightFor(width: 34, height: 34),
      padding: EdgeInsets.zero,
      icon: Icon(
        Icons.redo,
        size: 18,
        color: onRedo != null
            ? colors.onSurfaceVariant
            : colors.onSurfaceVariant.withValues(alpha: 0.35),
      ),
    );
  }

  Widget _buildBrandMark(ColorScheme colors, {required bool compact}) {
    final boxSize = compact ? 26.0 : 30.0;
    return Container(
      width: boxSize,
      height: boxSize,
      decoration: BoxDecoration(
        color: colors.primaryContainer.withValues(alpha: 0.65),
        borderRadius: BorderRadius.circular(8),
      ),
      alignment: Alignment.center,
      child: Icon(
        Icons.cottage_outlined,
        color: colors.primary,
        size: compact ? 16 : 18,
      ),
    );
  }

  Widget _buildPlanFileMenu({required bool compact}) => _PlanFileMenu(
    compact: compact,
    onNew: onNew,
    onNewOnline: onNewOnline,
    newOnlineTooltip: newOnlineTooltip,
    onOpen: onOpen,
    onOpenOnline: onOpenOnline,
    onSaveAs: onSaveAs,
    saveAsLabel: saveAsLabel,
    onSaveAsOnline: onSaveAsOnline,
    onExportUsdz: onExportUsdz,
  );

  Widget _buildDesktopTopRow(
    BuildContext context,
    Color hairline,
    double maxWidth,
  ) {
    final colors = Theme.of(context).colorScheme;
    final hasLiveSync = liveSyncControl != null;
    final highTextScale = MediaQuery.textScalerOf(context).scale(14) > 18;
    final inlineLiveSync =
        hasLiveSync && maxWidth >= 1040 && (!highTextScale || maxWidth >= 1320);
    final showTopCenter =
        topCenter != null && maxWidth >= (inlineLiveSync ? 1380 : 1220);
    final tight = maxWidth < 1080;
    final veryTight = maxWidth < 980;
    final gap = tight ? 4.0 : 6.0;
    final topRow = Padding(
      key: const ValueKey('header-top-row'),
      padding: EdgeInsets.symmetric(horizontal: tight ? 10 : 14, vertical: 7),
      child: Row(
        children: [
          // Left: Brand icon, inline-editable plan title, quiet online/local
          // status, optional live-sync pill, single Plan/File menu, and
          // Undo/Redo history controls.
          Expanded(
            child: Row(
              children: [
                _buildBrandMark(colors, compact: tight),
                SizedBox(width: tight ? 6 : 8),
                Flexible(
                  child: _EditablePlanTitle(
                    displayText: fileName,
                    editableTitle: editableTitle ?? fileName,
                    onRename: onRenamePlan,
                    compact: tight,
                  ),
                ),
                const SizedBox(width: 5),
                if (veryTight)
                  Tooltip(
                    message: isOnline ? 'Online plan' : 'Offline plan',
                    child: Container(
                      key: const ValueKey('plan-storage-badge'),
                      width: 8,
                      height: 8,
                      decoration: BoxDecoration(
                        color: isOnline
                            ? colors.primary
                            : colors.onSurfaceVariant.withValues(alpha: 0.5),
                        shape: BoxShape.circle,
                      ),
                    ),
                  )
                else
                  _PlanStorageBadge(
                    isOnline: isOnline,
                    compact: tight || inlineLiveSync,
                  ),
                if (inlineLiveSync) ...[
                  const SizedBox(width: 5),
                  Flexible(
                    flex: 2,
                    child: ConstrainedBox(
                      constraints: BoxConstraints(
                        maxWidth: veryTight
                            ? 220
                            : tight
                            ? 260
                            : 320,
                      ),
                      child: liveSyncControl!,
                    ),
                  ),
                ],
                const SizedBox(width: 2),
                _buildPlanFileMenu(compact: tight),
                SizedBox(width: tight ? 3 : 6),
                _ToolbarHairlineDivider(color: hairline),
                const SizedBox(width: 2),
                _buildUndoButton(context),
                _buildRedoButton(context),
                if (showTopCenter) ...[
                  const SizedBox(width: 10),
                  Flexible(
                    flex: 2,
                    child: Align(
                      alignment: Alignment.center,
                      child: ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 230),
                        child: topCenter!,
                      ),
                    ),
                  ),
                ],
              ],
            ),
          ),
          SizedBox(width: gap),
          // Right: Contextual actions (Scan room, 2D/3D, property plans,
          // inspector toggle), Primary Save split pill, Preferences, Account.
          // Constrained cleanly so wide caller widgets never cause RenderFlex
          // overflow or silent horizontal clipping.
          Flexible(
            flex: 0,
            child: ConstrainedBox(
              constraints: BoxConstraints(
                maxWidth: math.max(
                  300.0,
                  maxWidth *
                      (inlineLiveSync
                          ? (veryTight ? 0.46 : 0.48)
                          : (veryTight ? 0.68 : 0.66)),
                ),
              ),
              child: FittedBox(
                fit: BoxFit.scaleDown,
                alignment: Alignment.centerRight,
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    if (roomAction != null) ...[
                      roomAction!,
                      SizedBox(width: gap),
                    ],
                    if (onViewModeChanged != null) ...[
                      _buildViewModeMenu(context, compact: tight),
                      SizedBox(width: gap),
                    ],
                    if (propertyPlans != null) ...[
                      propertyPlans!,
                      SizedBox(width: gap),
                    ],
                    if (onToggleInspector != null) ...[
                      _InspectorToggleButton(
                        isOpen: inspectorOpen,
                        tooltip: inspectorOpen
                            ? 'Hide details panel'
                            : 'Show details panel',
                        onPressed: onToggleInspector!,
                      ),
                      SizedBox(width: gap),
                    ],
                    _SaveSplitButton(
                      compact: tight,
                      onSave: onSave,
                      saveTooltip: saveTooltip,
                      onSaveAs: onSaveAs,
                      saveAsLabel: saveAsLabel,
                      onSaveAsOnline: onSaveAsOnline,
                      onExportUsdz: onExportUsdz,
                    ),
                    if (onPreferences != null) ...[
                      const SizedBox(width: 4),
                      IconButton(
                        key: const ValueKey('preferences'),
                        onPressed: onPreferences,
                        tooltip: 'Preferences',
                        visualDensity: VisualDensity.compact,
                        constraints: const BoxConstraints.tightFor(
                          width: 34,
                          height: 34,
                        ),
                        padding: EdgeInsets.zero,
                        icon: Icon(
                          Icons.settings_outlined,
                          size: 20,
                          color: colors.onSurfaceVariant,
                        ),
                      ),
                    ],
                    if (account != null) ...[
                      const SizedBox(width: 4),
                      account!,
                    ],
                  ],
                ),
              ),
            ),
          ),
        ],
      ),
    );
    if (!hasLiveSync || inlineLiveSync) return topRow;
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        topRow,
        Padding(
          padding: EdgeInsets.fromLTRB(tight ? 10 : 14, 0, tight ? 10 : 14, 6),
          child: Align(
            alignment: Alignment.centerLeft,
            child: liveSyncControl!,
          ),
        ),
      ],
    );
  }

  Widget _buildMobileStudioTopRow(BuildContext context, double maxWidth) {
    final colors = Theme.of(context).colorScheme;
    final showStoragePill = maxWidth >= 540;
    final highTextScale = MediaQuery.textScalerOf(context).scale(14) > 18;
    final inlineLiveSync =
        liveSyncControl != null && maxWidth >= 820 && !highTextScale;
    final iconOnlySave = maxWidth < 460;
    final tight = maxWidth < 420;
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Padding(
          key: const ValueKey('header-top-row'),
          padding: EdgeInsets.symmetric(
            horizontal: tight ? 8 : 10,
            vertical: 6,
          ),
          child: Row(
            children: [
              Expanded(
                child: Row(
                  children: [
                    _buildBrandMark(colors, compact: true),
                    SizedBox(width: tight ? 6 : 8),
                    Flexible(
                      child: _EditablePlanTitle(
                        displayText: fileName,
                        editableTitle: editableTitle ?? fileName,
                        onRename: onRenamePlan,
                        compact: true,
                      ),
                    ),
                    const SizedBox(width: 4),
                    if (showStoragePill)
                      _PlanStorageBadge(isOnline: isOnline, compact: true)
                    else
                      Tooltip(
                        message: isOnline ? 'Online plan' : 'Offline plan',
                        child: Container(
                          key: const ValueKey('plan-storage-badge'),
                          width: 8,
                          height: 8,
                          decoration: BoxDecoration(
                            color: isOnline
                                ? colors.primary
                                : colors.onSurfaceVariant.withValues(
                                    alpha: 0.5,
                                  ),
                            shape: BoxShape.circle,
                          ),
                        ),
                      ),
                    if (inlineLiveSync) ...[
                      const SizedBox(width: 4),
                      Flexible(
                        flex: 2,
                        child: ConstrainedBox(
                          constraints: const BoxConstraints(maxWidth: 260),
                          child: liveSyncControl!,
                        ),
                      ),
                    ],
                    const SizedBox(width: 2),
                    _buildPlanFileMenu(compact: true),
                  ],
                ),
              ),
              SizedBox(width: tight ? 4 : 6),
              Flexible(
                flex: 0,
                child: ConstrainedBox(
                  constraints: BoxConstraints(
                    maxWidth: math.max(
                      210.0,
                      maxWidth * (inlineLiveSync ? 0.52 : 0.64),
                    ),
                  ),
                  child: FittedBox(
                    fit: BoxFit.scaleDown,
                    alignment: Alignment.centerRight,
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        _buildUndoButton(context),
                        _buildRedoButton(context),
                        if (onViewModeChanged != null)
                          _buildViewModeMenu(context, compact: true),
                        const SizedBox(width: 2),
                        _SaveSplitButton(
                          compact: true,
                          iconOnly: iconOnlySave,
                          onSave: onSave,
                          saveTooltip: saveTooltip,
                          onSaveAs: onSaveAs,
                          saveAsLabel: saveAsLabel,
                          onSaveAsOnline: onSaveAsOnline,
                          onExportUsdz: onExportUsdz,
                        ),
                        if (onPreferences != null) ...[
                          const SizedBox(width: 2),
                          IconButton(
                            key: const ValueKey('preferences'),
                            onPressed: onPreferences,
                            tooltip: 'Preferences',
                            visualDensity: VisualDensity.compact,
                            constraints: const BoxConstraints.tightFor(
                              width: 32,
                              height: 32,
                            ),
                            padding: EdgeInsets.zero,
                            icon: Icon(
                              Icons.settings_outlined,
                              size: 19,
                              color: colors.onSurfaceVariant,
                            ),
                          ),
                        ],
                        if (account != null) ...[
                          const SizedBox(width: 2),
                          account!,
                        ],
                      ],
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
        if (liveSyncControl != null && !inlineLiveSync)
          Padding(
            padding: EdgeInsets.fromLTRB(tight ? 8 : 10, 0, tight ? 8 : 10, 6),
            child: Align(
              alignment: Alignment.centerLeft,
              child: liveSyncControl!,
            ),
          ),
      ],
    );
  }

  Widget _buildCompactTopRow(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Padding(
      key: const ValueKey('header-top-row'),
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      child: Row(
        children: [
          _buildBrandMark(colors, compact: true),
          const SizedBox(width: 8),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              mainAxisSize: MainAxisSize.min,
              children: [
                _EditablePlanTitle(
                  displayText: fileName,
                  editableTitle: editableTitle ?? fileName,
                  onRename: onRenamePlan,
                  compact: true,
                ),
                const SizedBox(height: 2),
                SingleChildScrollView(
                  scrollDirection: Axis.horizontal,
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      _PlanStorageBadge(isOnline: isOnline, compact: true),
                      if (liveSyncControl != null) ...[
                        const SizedBox(width: 4),
                        liveSyncControl!,
                      ],
                      const SizedBox(width: 2),
                      _buildPlanFileMenu(compact: true),
                    ],
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(width: 4),
          if (onPreferences != null)
            IconButton(
              key: const ValueKey('preferences'),
              onPressed: onPreferences,
              tooltip: 'Preferences',
              visualDensity: VisualDensity.compact,
              constraints: const BoxConstraints.tightFor(width: 34, height: 34),
              padding: EdgeInsets.zero,
              icon: Icon(
                Icons.settings_outlined,
                size: 19,
                color: colors.onSurfaceVariant,
              ),
            ),
          if (account != null) ...[const SizedBox(width: 2), account!],
        ],
      ),
    );
  }

  Widget _buildDrawingRow(
    BuildContext context, {
    required bool compact,
    required Color hairline,
  }) {
    return Padding(
      key: const ValueKey('header-actions-row'),
      padding: EdgeInsets.symmetric(horizontal: compact ? 10 : 14, vertical: 6),
      child: Row(
        children: [
          Expanded(
            child: compact
                ? ShaderMask(
                    shaderCallback: (bounds) => const LinearGradient(
                      begin: Alignment.centerLeft,
                      end: Alignment.centerRight,
                      colors: [Colors.white, Colors.white, Colors.transparent],
                      stops: [0.0, 0.88, 1.0],
                    ).createShader(bounds),
                    blendMode: BlendMode.dstIn,
                    child: SingleChildScrollView(
                      key: const ValueKey('drawing-toolbar-scroll'),
                      scrollDirection: Axis.horizontal,
                      padding: const EdgeInsets.only(right: 14),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          tools,
                          if (onAssets != null) ...[
                            const SizedBox(width: 6),
                            _ToolbarHairlineDivider(color: hairline),
                            const SizedBox(width: 6),
                            _headerButton(
                              key: const ValueKey('asset-library'),
                              context: context,
                              compact: compact,
                              onPressed: onAssets,
                              tooltip: 'Furniture and model library',
                              icon: Icons.chair_outlined,
                              label: 'Furniture',
                            ),
                          ],
                          if (roomAction != null) ...[
                            const SizedBox(width: 4),
                            roomAction!,
                          ],
                          if (onViewModeChanged != null ||
                              propertyPlans != null) ...[
                            const SizedBox(width: 4),
                            _ToolbarHairlineDivider(color: hairline),
                            const SizedBox(width: 2),
                          ],
                          if (onViewModeChanged != null)
                            _buildViewModeMenu(context, compact: true),
                          if (propertyPlans != null) ...[
                            const SizedBox(width: 4),
                            propertyPlans!,
                          ],
                          if (viewOptions != null) ...[
                            const SizedBox(width: 4),
                            _ToolbarHairlineDivider(color: hairline),
                            const SizedBox(width: 4),
                            viewOptions!,
                          ],
                        ],
                      ),
                    ),
                  )
                : SingleChildScrollView(
                    key: const ValueKey('drawing-toolbar-scroll'),
                    scrollDirection: Axis.horizontal,
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        tools,
                        if (onAssets != null) ...[
                          const SizedBox(width: 6),
                          _ToolbarHairlineDivider(color: hairline),
                          const SizedBox(width: 6),
                          _headerButton(
                            key: const ValueKey('asset-library'),
                            context: context,
                            compact: compact,
                            onPressed: onAssets,
                            tooltip: 'Furniture and model library',
                            icon: Icons.chair_outlined,
                            label: 'Furniture',
                          ),
                        ],
                      ],
                    ),
                  ),
          ),
          if (!compact && viewOptions != null) ...[
            const SizedBox(width: 8),
            _ToolbarHairlineDivider(color: hairline),
            const SizedBox(width: 8),
            viewOptions!,
          ],
          if (compact) ...[
            _ToolbarHairlineDivider(color: hairline),
            const SizedBox(width: 4),
            _buildUndoButton(context),
            _buildRedoButton(context),
            Builder(
              builder: (context) => _InspectorToggleButton(
                isOpen: false,
                tooltip: 'Levels and plan details',
                onPressed: () => Scaffold.of(context).openEndDrawer(),
              ),
            ),
            const SizedBox(width: 4),
            _SaveSplitButton(
              compact: true,
              onSave: onSave,
              saveTooltip: saveTooltip,
              onSaveAs: onSaveAs,
              saveAsLabel: saveAsLabel,
              onSaveAsOnline: onSaveAsOnline,
              onExportUsdz: onExportUsdz,
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildLegacyStatusBar(BuildContext context, Color hairline) {
    final colors = Theme.of(context).colorScheme;
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        Divider(height: 1, thickness: 1, color: hairline),
        // Fixed height, reserved for two lines at the CURRENT text scale (see
        // `_statusBarHeight`): a message changing length or error state must
        // never resize this bar, because that resizes the canvas above it and
        // moves geometry beneath an unchanged pointer (issue 0048).
        Builder(
          builder: (context) {
            final statusColor = statusIsError
                ? colors.onErrorContainer
                : colors.onSurfaceVariant;
            final statusStyle = _resolvedStatusStyle(context, statusColor);
            final statusStrut = _statusStrutStyle(statusStyle);
            void copyStatus() {
              Clipboard.setData(ClipboardData(text: status));
            }

            return SizedBox(
              key: const ValueKey('editor-status-bar'),
              height: _statusBarHeight(context, statusStyle, statusStrut),
              child: Container(
                width: double.infinity,
                color: statusIsError ? colors.errorContainer : colors.surface,
                padding: const EdgeInsets.symmetric(
                  horizontal: 16,
                  vertical: _statusVerticalPadding,
                ),
                child: Row(
                  children: [
                    Icon(
                      statusIsError ? Icons.error_outline : Icons.info_outline,
                      size: _statusIconSize,
                      color: statusColor,
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Tooltip(
                        message: _sentence(status),
                        child: Text(
                          _sentence(status),
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                          style: statusStyle,
                          strutStyle: statusStrut,
                          locale: Localizations.maybeLocaleOf(context),
                        ),
                      ),
                    ),
                    if (statusAction != null) ...[
                      const SizedBox(width: 8),
                      statusAction!,
                    ],
                    IconButton(
                      tooltip: 'Copy status message',
                      constraints: const BoxConstraints.tightFor(
                        width: 32,
                        height: 32,
                      ),
                      padding: EdgeInsets.zero,
                      visualDensity: VisualDensity.compact,
                      onPressed: copyStatus,
                      icon: Icon(
                        Icons.copy_outlined,
                        size: 16,
                        color: statusColor,
                      ),
                    ),
                  ],
                ),
              ),
            );
          },
        ),
      ],
    );
  }

  Widget _buildLayout(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final hairline = colors.outlineVariant.withValues(alpha: 0.75);
    return LayoutBuilder(
      builder: (context, constraints) {
        final compact = constraints.maxWidth < 900;
        final useDesktopRail = !compact && leftRail != null;
        final useMobileDock = compact && mobileBottomDock != null;
        return EditorCompactScope(
          compact: useMobileDock,
          child: Scaffold(
            backgroundColor: colors.surfaceContainerLowest,
            endDrawer: compact
                ? Drawer(child: SafeArea(child: inspector))
                : null,
            body: SafeArea(
              child: Column(
                children: [
                  Material(
                    color: colors.surface,
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        if (useMobileDock)
                          _buildMobileStudioTopRow(
                            context,
                            constraints.maxWidth,
                          )
                        else if (compact)
                          _buildCompactTopRow(context)
                        else
                          _buildDesktopTopRow(
                            context,
                            hairline,
                            constraints.maxWidth,
                          ),
                        Divider(height: 1, thickness: 1, color: hairline),
                        if (!useDesktopRail && !useMobileDock) ...[
                          _buildDrawingRow(
                            context,
                            compact: compact,
                            hairline: hairline,
                          ),
                          Divider(height: 1, thickness: 1, color: hairline),
                        ],
                      ],
                    ),
                  ),
                  Expanded(
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        if (useDesktopRail) leftRail!,
                        if (useDesktopRail && leftDrawer != null) leftDrawer!,
                        Expanded(
                          key: const ValueKey('editor-canvas-expanded'),
                          child: Stack(
                            fit: StackFit.expand,
                            children: [
                              ClipRect(
                                key: const ValueKey('editor-canvas-slot'),
                                child: canvas,
                              ),
                              if (canvasOverlay != null) canvasOverlay!,
                              if (useDesktopRail && floatingBottomLeft != null)
                                Positioned(
                                  left: 14,
                                  bottom: 12,
                                  child: floatingBottomLeft!,
                                ),
                              if (useMobileDock && mobileOverlaySheet != null)
                                Positioned.fill(
                                  child: Align(
                                    alignment: Alignment.bottomCenter,
                                    child: mobileOverlaySheet!,
                                  ),
                                ),
                              if (!showStatusBar && _shouldShowFloatingStatus)
                                Positioned(
                                  left: useMobileDock ? 12 : 16,
                                  right: useMobileDock ? 12 : 16,
                                  top:
                                      useMobileDock &&
                                          mobileOverlaySheet != null
                                      ? 10
                                      : null,
                                  bottom:
                                      useMobileDock &&
                                          mobileOverlaySheet != null
                                      ? null
                                      : (useDesktopRail &&
                                                floatingBottomLeft != null
                                            ? 58
                                            : useMobileDock
                                            ? 12
                                            : 16),
                                  child: Align(
                                    alignment:
                                        useMobileDock &&
                                            mobileOverlaySheet != null
                                        ? Alignment.topCenter
                                        : Alignment.bottomLeft,
                                    child: _FloatingStatusPill(
                                      rawStatus: status,
                                      displayText: _sentence(status),
                                      isError: statusIsError,
                                      onDismiss: onDismissStatus,
                                      action: statusAction,
                                    ),
                                  ),
                                ),
                            ],
                          ),
                        ),
                        if (!compact && inspectorOpen) ...[
                          VerticalDivider(
                            width: 1,
                            thickness: 1,
                            color: hairline,
                          ),
                          SizedBox(
                            key: const ValueKey('editor-inspector-panel'),
                            width: 280,
                            child: Material(
                              color: colors.surface,
                              child: inspector,
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                  if (useMobileDock) mobileBottomDock!,
                  if (showStatusBar) _buildLegacyStatusBar(context, hairline),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

/// Subtle 1px vertical separator used to group chrome controls cleanly.
class _ToolbarHairlineDivider extends StatelessWidget {
  const _ToolbarHairlineDivider({required this.color});

  final Color color;

  @override
  Widget build(BuildContext context) =>
      SizedBox(height: 20, child: VerticalDivider(width: 1, color: color));
}

/// Crisp Inspector panel toggle button, highlighted when the panel is open.
class _InspectorToggleButton extends StatelessWidget {
  const _InspectorToggleButton({
    required this.isOpen,
    required this.tooltip,
    required this.onPressed,
  });

  final bool isOpen;
  final String tooltip;
  final VoidCallback onPressed;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Tooltip(
      message: tooltip,
      child: Material(
        color: isOpen ? colors.primaryContainer : Colors.transparent,
        borderRadius: BorderRadius.circular(8),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          key: const ValueKey('inspector-toggle'),
          onTap: onPressed,
          child: SizedBox(
            width: 34,
            height: 34,
            child: Icon(
              Icons.view_sidebar_outlined,
              size: 18,
              color: isOpen
                  ? colors.onPrimaryContainer
                  : colors.onSurfaceVariant,
            ),
          ),
        ),
      ),
    );
  }
}

/// Calm floating status pill displayed over the bottom-left of the canvas when
/// [EditorShell.showStatusBar] is `false`. Never resizes the canvas.
class _FloatingStatusPill extends StatelessWidget {
  const _FloatingStatusPill({
    required this.rawStatus,
    required this.displayText,
    required this.isError,
    this.onDismiss,
    this.action,
  });

  final String rawStatus;
  final String displayText;
  final bool isError;
  final VoidCallback? onDismiss;
  final Widget? action;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final foreground = isError
        ? colors.onErrorContainer
        : colors.onSurfaceVariant;
    final background = isError
        ? colors.errorContainer
        : colors.surface.withValues(alpha: 0.96);
    final borderColor = isError
        ? colors.error.withValues(alpha: 0.35)
        : colors.outlineVariant;

    return ConstrainedBox(
      constraints: BoxConstraints(maxWidth: action != null ? 640 : 480),
      child: Material(
        key: const ValueKey('floating-status-pill'),
        color: background,
        elevation: 3,
        shadowColor: Colors.black.withValues(alpha: 0.12),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(12),
          side: BorderSide(color: borderColor),
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                isError ? Icons.error_outline : Icons.info_outline,
                size: 16,
                color: foreground,
              ),
              const SizedBox(width: 8),
              Flexible(
                child: Tooltip(
                  message: displayText,
                  child: Text(
                    displayText,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: 12.5,
                      fontWeight: isError ? FontWeight.w500 : FontWeight.w400,
                      color: foreground,
                    ),
                  ),
                ),
              ),
              if (action != null) ...[const SizedBox(width: 8), action!],
              if (isError) ...[
                const SizedBox(width: 4),
                IconButton(
                  tooltip: 'Copy status message',
                  constraints: const BoxConstraints.tightFor(
                    width: 28,
                    height: 28,
                  ),
                  padding: EdgeInsets.zero,
                  visualDensity: VisualDensity.compact,
                  onPressed: () =>
                      Clipboard.setData(ClipboardData(text: rawStatus)),
                  icon: Icon(Icons.copy_outlined, size: 15, color: foreground),
                ),
              ],
              if (onDismiss != null)
                IconButton(
                  tooltip: 'Dismiss message',
                  constraints: const BoxConstraints.tightFor(
                    width: 28,
                    height: 28,
                  ),
                  padding: EdgeInsets.zero,
                  visualDensity: VisualDensity.compact,
                  onPressed: onDismiss,
                  icon: Icon(Icons.close, size: 15, color: foreground),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// Document / File menu anchored beside the plan title and storage badge.
class _PlanFileMenu extends StatelessWidget {
  const _PlanFileMenu({
    required this.compact,
    required this.onNew,
    this.onNewOnline,
    required this.newOnlineTooltip,
    required this.onOpen,
    this.onOpenOnline,
    required this.onSaveAs,
    required this.saveAsLabel,
    this.onSaveAsOnline,
    this.onExportUsdz,
  });

  final bool compact;
  final VoidCallback onNew;
  final VoidCallback? onNewOnline;
  final String newOnlineTooltip;
  final VoidCallback onOpen;
  final VoidCallback? onOpenOnline;
  final VoidCallback onSaveAs;
  final String saveAsLabel;
  final VoidCallback? onSaveAsOnline;
  final VoidCallback? onExportUsdz;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return PopupMenuButton<String>(
      key: const ValueKey('plan-file-menu'),
      tooltip: 'Plan menu',
      position: PopupMenuPosition.under,
      padding: EdgeInsets.zero,
      onSelected: (action) {
        switch (action) {
          case 'new-online':
            onNewOnline?.call();
          case 'new-local':
            onNew();
          case 'open-online':
            onOpenOnline?.call();
          case 'open-local':
            onOpen();
          case 'save-as':
            onSaveAs();
          case 'save-as-online':
            onSaveAsOnline?.call();
          case 'export-usdz':
            onExportUsdz?.call();
        }
      },
      itemBuilder: (_) => [
        if (onNewOnline != null) ...[
          PopupMenuItem<String>(
            key: const ValueKey('plan-menu-new-online'),
            value: 'new-online',
            child: Row(
              children: [
                const Icon(Icons.note_add_outlined, size: 18),
                const SizedBox(width: 8),
                Flexible(child: Text(newOnlineTooltip)),
              ],
            ),
          ),
          const PopupMenuItem<String>(
            key: ValueKey('plan-menu-new-local'),
            value: 'new-local',
            child: Row(
              children: [
                Icon(Icons.insert_drive_file_outlined, size: 18),
                SizedBox(width: 8),
                Flexible(child: Text('New local plan')),
              ],
            ),
          ),
        ] else
          const PopupMenuItem<String>(
            key: ValueKey('plan-menu-new'),
            value: 'new-local',
            child: Row(
              children: [
                Icon(Icons.note_add_outlined, size: 18),
                SizedBox(width: 8),
                Flexible(child: Text('New plan')),
              ],
            ),
          ),
        if (onOpenOnline != null) ...[
          const PopupMenuItem<String>(
            key: ValueKey('plan-menu-open-online'),
            value: 'open-online',
            child: Row(
              children: [
                Icon(Icons.cloud_outlined, size: 18),
                SizedBox(width: 8),
                Flexible(child: Text('Open online plan…')),
              ],
            ),
          ),
          const PopupMenuItem<String>(
            key: ValueKey('plan-menu-open-local'),
            value: 'open-local',
            child: Row(
              children: [
                Icon(Icons.folder_open_outlined, size: 18),
                SizedBox(width: 8),
                Flexible(child: Text('Open local file…')),
              ],
            ),
          ),
        ] else
          const PopupMenuItem<String>(
            key: ValueKey('plan-menu-open'),
            value: 'open-local',
            child: Row(
              children: [
                Icon(Icons.folder_open_outlined, size: 18),
                SizedBox(width: 8),
                Flexible(child: Text('Open plan…')),
              ],
            ),
          ),
        const PopupMenuDivider(),
        PopupMenuItem<String>(
          key: const ValueKey('plan-menu-save-as'),
          value: 'save-as',
          child: Row(
            children: [
              const Icon(Icons.save_as_outlined, size: 18),
              const SizedBox(width: 8),
              Flexible(child: Text(saveAsLabel)),
            ],
          ),
        ),
        if (onSaveAsOnline != null)
          const PopupMenuItem<String>(
            key: ValueKey('plan-menu-save-as-online'),
            value: 'save-as-online',
            child: Row(
              children: [
                Icon(Icons.cloud_upload_outlined, size: 18),
                SizedBox(width: 8),
                Flexible(child: Text('Save as new online plan…')),
              ],
            ),
          ),
        if (onExportUsdz != null)
          const PopupMenuItem<String>(
            key: ValueKey('plan-menu-export-usdz'),
            value: 'export-usdz',
            child: Row(
              children: [
                Icon(Icons.view_in_ar_outlined, size: 18),
                SizedBox(width: 8),
                Flexible(
                  child: Text(
                    'Export 3D (.usdz)',
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
              ],
            ),
          ),
      ],
      child: SizedBox(
        width: compact ? 22 : 26,
        height: compact ? 20 : 28,
        child: Center(
          child: Icon(
            Icons.keyboard_arrow_down_rounded,
            size: compact ? 16 : 18,
            color: colors.onSurfaceVariant,
          ),
        ),
      ),
    );
  }
}

/// The header's save control: one filled pill whose wide lead area runs
/// [onSave] and whose fixed-width chevron area opens the save menu.
class _SaveSplitButton extends StatelessWidget {
  const _SaveSplitButton({
    required this.compact,
    this.iconOnly = false,
    required this.onSave,
    required this.saveTooltip,
    required this.onSaveAs,
    required this.saveAsLabel,
    this.onSaveAsOnline,
    this.onExportUsdz,
  });

  final bool compact;
  final bool iconOnly;
  final VoidCallback onSave;
  final String saveTooltip;
  final VoidCallback onSaveAs;
  final String saveAsLabel;
  final VoidCallback? onSaveAsOnline;
  final VoidCallback? onExportUsdz;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Material(
      color: colors.primary,
      shape: const StadiumBorder(),
      clipBehavior: Clip.antiAlias,
      child: IntrinsicHeight(
        child: Row(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Tooltip(
              message: saveTooltip,
              child: InkWell(
                key: const ValueKey('save-action'),
                onTap: onSave,
                child: Container(
                  padding: EdgeInsets.symmetric(
                    horizontal: iconOnly
                        ? 8
                        : compact
                        ? 10
                        : 12,
                    vertical: compact ? 7 : 8,
                  ),
                  alignment: Alignment.center,
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Icon(
                        Icons.save_outlined,
                        size: compact ? 16 : 17,
                        color: colors.onPrimary,
                      ),
                      if (!iconOnly) ...[
                        const SizedBox(width: 5),
                        Text(
                          'Save',
                          style: Theme.of(context).textTheme.labelLarge
                              ?.copyWith(
                                color: colors.onPrimary,
                                fontSize: compact ? 12.5 : 13,
                                fontWeight: FontWeight.w600,
                              ),
                        ),
                      ],
                    ],
                  ),
                ),
              ),
            ),
            VerticalDivider(
              width: 1,
              thickness: 1,
              indent: 8,
              endIndent: 8,
              color: colors.onPrimary.withValues(alpha: 0.3),
            ),
            PopupMenuButton<String>(
              key: const ValueKey('save-menu'),
              tooltip: 'More ways to save',
              position: PopupMenuPosition.under,
              itemBuilder: (_) => [
                PopupMenuItem<String>(
                  key: const ValueKey('save-as'),
                  value: 'save-as',
                  child: Row(
                    children: [
                      const Icon(Icons.save_as_outlined, size: 18),
                      const SizedBox(width: 8),
                      Flexible(child: Text(saveAsLabel)),
                    ],
                  ),
                ),
                if (onSaveAsOnline != null)
                  const PopupMenuItem<String>(
                    key: ValueKey('save-as-online'),
                    value: 'save-as-online',
                    child: Row(
                      children: [
                        Icon(Icons.cloud_upload_outlined, size: 18),
                        SizedBox(width: 8),
                        Flexible(child: Text('Save as new online plan…')),
                      ],
                    ),
                  ),
                if (onExportUsdz != null)
                  const PopupMenuItem<String>(
                    key: ValueKey('export-usdz'),
                    value: 'export-usdz',
                    child: Row(
                      children: [
                        Icon(Icons.view_in_ar_outlined, size: 18),
                        SizedBox(width: 8),
                        Flexible(
                          child: Text(
                            'Export 3D (.usdz)',
                            overflow: TextOverflow.ellipsis,
                          ),
                        ),
                      ],
                    ),
                  ),
              ],
              onSelected: (action) {
                if (action == 'save-as') onSaveAs();
                if (action == 'save-as-online') onSaveAsOnline?.call();
                if (action == 'export-usdz') onExportUsdz?.call();
              },
              child: SizedBox(
                width: compact ? 24 : 26,
                child: Center(
                  child: Icon(
                    Icons.arrow_drop_down,
                    size: compact ? 20 : 22,
                    color: colors.onPrimary,
                  ),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// Quiet status pill next to the plan title showing whether the open plan is
/// stored online or offline (local).
class _PlanStorageBadge extends StatelessWidget {
  const _PlanStorageBadge({required this.isOnline, this.compact = false});

  final bool isOnline;
  final bool compact;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final background = isOnline
        ? colors.primaryContainer.withValues(alpha: 0.75)
        : colors.surfaceContainerHighest.withValues(alpha: 0.8);
    final foreground = isOnline
        ? colors.onPrimaryContainer
        : colors.onSurfaceVariant;
    final dotColor = isOnline
        ? colors.primary
        : colors.onSurfaceVariant.withValues(alpha: 0.55);
    return Container(
      key: const ValueKey('plan-storage-badge'),
      padding: EdgeInsets.symmetric(
        horizontal: compact ? 6 : 8,
        vertical: compact ? 1.5 : 2.5,
      ),
      decoration: BoxDecoration(
        color: background,
        borderRadius: BorderRadius.circular(999),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Container(
            width: 6,
            height: 6,
            decoration: BoxDecoration(color: dotColor, shape: BoxShape.circle),
          ),
          const SizedBox(width: 5),
          Text(
            isOnline ? 'Online' : 'Offline',
            style: TextStyle(
              fontSize: compact ? 10.5 : 11,
              fontWeight: isOnline ? FontWeight.w600 : FontWeight.w500,
              color: foreground,
            ),
          ),
        ],
      ),
    );
  }
}

/// Displays the plan name in the unified top bar; when [onRename] is supplied,
/// clicking it switches inline into a compact text field.
class _EditablePlanTitle extends StatefulWidget {
  const _EditablePlanTitle({
    required this.displayText,
    required this.editableTitle,
    required this.onRename,
    required this.compact,
  });

  final String displayText;
  final String editableTitle;
  final ValueChanged<String>? onRename;
  final bool compact;

  @override
  State<_EditablePlanTitle> createState() => _EditablePlanTitleState();
}

class _EditablePlanTitleState extends State<_EditablePlanTitle> {
  bool _editing = false;
  bool _hovered = false;
  bool _cancelled = false;
  late final TextEditingController _controller = TextEditingController();
  late final FocusNode _focusNode = FocusNode()..addListener(_handleFocus);

  @override
  void didUpdateWidget(covariant _EditablePlanTitle oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.onRename == null && _editing) {
      _editing = false;
    }
  }

  @override
  void dispose() {
    _focusNode.removeListener(_handleFocus);
    _focusNode.dispose();
    _controller.dispose();
    super.dispose();
  }

  void _startEditing() {
    if (widget.onRename == null) return;
    _cancelled = false;
    _controller.text = widget.editableTitle;
    _controller.selection = TextSelection(
      baseOffset: 0,
      extentOffset: _controller.text.length,
    );
    setState(() => _editing = true);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _editing) _focusNode.requestFocus();
    });
  }

  void _handleFocus() {
    if (!_focusNode.hasFocus && _editing) {
      if (_cancelled) {
        setState(() => _editing = false);
      } else {
        _commit();
      }
    }
  }

  void _cancel() {
    _cancelled = true;
    if (_editing) {
      setState(() => _editing = false);
    }
    _focusNode.unfocus();
  }

  void _commit() {
    if (!_editing) return;
    final trimmed = _controller.text.trim();
    setState(() => _editing = false);
    if (trimmed.isNotEmpty && trimmed != widget.editableTitle) {
      widget.onRename?.call(trimmed);
    }
  }

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    if (_editing) {
      return SizedBox(
        width: widget.compact ? 140 : 200,
        child: Focus(
          onKeyEvent: (_, event) {
            if (event is KeyDownEvent &&
                event.logicalKey == LogicalKeyboardKey.escape) {
              _cancel();
              return KeyEventResult.handled;
            }
            return KeyEventResult.ignored;
          },
          child: TextField(
            key: const ValueKey('plan-title-input'),
            controller: _controller,
            focusNode: _focusNode,
            autofocus: true,
            style: TextStyle(
              fontSize: widget.compact ? 13 : 14,
              fontWeight: FontWeight.w600,
              color: colors.onSurface,
            ),
            decoration: InputDecoration(
              isDense: true,
              contentPadding: const EdgeInsets.symmetric(
                horizontal: 8,
                vertical: 5,
              ),
              border: OutlineInputBorder(
                borderRadius: BorderRadius.circular(6),
              ),
            ),
            onSubmitted: (_) => _commit(),
          ),
        ),
      );
    }

    final text = Text(
      widget.displayText,
      key: const ValueKey('plan-title'),
      maxLines: 1,
      overflow: TextOverflow.ellipsis,
      style: TextStyle(
        fontSize: widget.compact ? 13 : 14.5,
        fontWeight: FontWeight.w600,
        letterSpacing: -0.15,
        color: colors.onSurface,
      ),
    );
    if (widget.onRename == null) return text;

    return Tooltip(
      message: 'Click to rename plan',
      child: MouseRegion(
        cursor: SystemMouseCursors.text,
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() => _hovered = false),
        child: InkWell(
          key: const ValueKey('plan-title-button'),
          onTap: _startEditing,
          borderRadius: BorderRadius.circular(6),
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 2),
            decoration: BoxDecoration(
              color: _hovered
                  ? colors.surfaceContainerHighest.withValues(alpha: 0.7)
                  : Colors.transparent,
              borderRadius: BorderRadius.circular(6),
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Flexible(child: text),
                const SizedBox(width: 4),
                Icon(
                  Icons.edit_outlined,
                  size: 13,
                  color: colors.onSurfaceVariant.withValues(
                    alpha: _hovered ? 0.95 : 0.45,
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

/// Compact pill face for the 2D / 3D view switcher on desktop.
class _ViewModePill extends StatelessWidget {
  const _ViewModePill({required this.viewMode});

  final String viewMode;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      decoration: BoxDecoration(
        color: colors.surfaceContainerHighest.withValues(alpha: 0.6),
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: colors.outlineVariant.withValues(alpha: 0.7)),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Icon(
            Icons.view_in_ar_outlined,
            size: 16,
            color: colors.onSurfaceVariant,
          ),
          const SizedBox(width: 6),
          Text(
            switch (viewMode) {
              '3d' => '3D',
              'split' => '2D + 3D',
              _ => '2D',
            },
            style: TextStyle(
              fontSize: 12.5,
              color: colors.onSurface,
              fontWeight: FontWeight.w600,
            ),
          ),
          const SizedBox(width: 2),
          Icon(
            Icons.keyboard_arrow_down_rounded,
            size: 16,
            color: colors.onSurfaceVariant,
          ),
        ],
      ),
    );
  }
}
