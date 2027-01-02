// Domowik editor, using the shared Rust core through the native C ABI.
//
// WHAT THIS PROVES that the standalone harnesses could not. The plain-Dart and
// C harnesses load the core with an absolute path handed to them on the
// command line. An APPLICATION has no such path: it has a bundle, and the
// question is whether the native code is inside it, whether the loader finds
// it, whether code signing survives it, and whether a Rust panic on a UI
// thread takes the window down. Nothing here is simulated — every number and
// every wall on screen came out of the Rust core through the C ABI.
//
// It remains experimental. The workspace presents the core's geometry and
// routes user gestures through the shared editing API.

import 'dart:async';
import 'dart:convert';
import 'dart:ui' as ui;
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui';

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:flutter/material.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';

import 'core/domowik_core.dart';
export 'core/domowik_core.dart' show expectedAbi;
import 'core/platform_core.dart';
import 'platform/entry.dart';
import 'platform/file_dialogs.dart';
import 'platform/host.dart';
import 'platform/model_drop.dart';
import 'platform/model_import.dart';
import 'platform/room_import.dart';
import 'platform/catalog_host.dart';
import 'platform/account_host.dart';
import 'account.dart';
import 'account_button.dart';
import 'hosted_library.dart';
import 'hosted_live_sync.dart';
import 'hosted_workflow.dart';
import 'asset_item_card.dart';
import 'furnish_catalog.dart';
import 'furniture_resize.dart';
import 'parametric_inspector.dart';
import 'property_planner.dart';
import 'catalog.dart';
import 'clearance_overlay.dart';
import 'planner_theme.dart';
import 'editor_shell.dart';
import 'editor_start_card.dart';
import 'scan_room_controls.dart';
import 'mobile_studio_dock.dart';
import 'studio_rail.dart';
import 'tool_shortcuts.dart';
import 'editor_workflows.dart';
import 'file_workflows.dart';
import 'plan_session.dart';
import 'plan_geometry_cache.dart';
import 'plan_view_presets.dart';
import 'plan_viewport.dart';
import 'selection_state.dart';
import 'inspector_metric.dart';
import 'level_state.dart';
import 'level_align_dialog.dart';
import 'level_properties_form.dart';
import 'opening_properties_form.dart';
import 'wall_properties_form.dart';
import 'solid_colors_dialog.dart';
import 'asset_hydration.dart';
import 'asset_library.dart';
import 'asset_rotation.dart';
import 'room_placement.dart';
import 'user_config.dart';
import 'preferences_dialog.dart';
import 'render_quality.dart';
import 'three_d_view.dart';
import 'web_graphics_policy.dart';
import 'warnings_banner.dart';
import 'plan_painter.dart';
import 'wall_chain_state.dart';
import 'benchmark_stats.dart';
import 'staircase_properties_form.dart';
import 'stair_drawing.dart';
import 'stair_resize.dart';
import 'live_property_edits.dart';

// Preserve the editor's existing public imports while keeping scene payloads
// and painting separate from the editor's input/file lifecycle.
export 'plan_painter.dart';

part 'app_benchmark.dart';

/// Set to `1` in the environment to drive the real UI for one interaction,
/// report what the painter actually received, and exit.
///
/// The headless self-test proves the bundle can CALL the core. It does not
/// prove the widget tree renders what the core returned, and "the author
/// looked at a window" is not evidence that survives review. This probe runs
/// the same widgets, the same button handler and the same painter as a person
/// clicking, and reports from inside `paint`.
const String firstFrameVariable = 'DOMOWIK_SPIKE_FIRSTFRAME';

/// Set to `1` as a page URL query parameter to run the browser build's
/// release probe (see `_runWebProbe`).
const String webProbeVariable = 'DOMOWIK_WEB_PROBE';

bool get _firstFrameProbeRequested =>
    hostEnvironment(firstFrameVariable) == '1' || firstFrameProbeArgument;

void main(List<String> arguments) {
  // Native builds may be launched as a headless probe; see platform/entry.dart.
  if (runProbeEntry(arguments)) return;
  if (kIsWeb) {
    // Secondary clicks open the editor's own menus (asset actions), which the
    // browser's page menu would otherwise cover (issue 0088). The call goes
    // through a platform channel, so the binding must exist first.
    WidgetsFlutterBinding.ensureInitialized();
    BrowserContextMenu.disableContextMenu();
  }
  runApp(const DomowikApp());
}

class DomowikApp extends StatelessWidget {
  const DomowikApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Domowik',
      debugShowCheckedModeBanner: false,
      theme: buildPlannerTheme(),
      home: const PlanPage(),
    );
  }
}

/// What a drag is doing, decided when it starts.
enum _DragMode {
  staircase,
  stairResize,
  furnitureResize,
  none,
  draw,
  endpoint,
  body,
  opening,
  openingResize,
  openingSwing,
  asset,
  assetRotate,
  poseAccept,
  pan,
  place,
  selectOnly,
  marquee,
  group,
}

/// Native hit candidates retain their entity identity and authoritative order.
class _PlanHit {
  const _PlanHit(this.kind, this.entityId, this.closest);

  final String kind;
  final String entityId;
  final Offset closest;
}

class _SnapPreview {
  const _SnapPreview(this.point, this.guide);
  final Offset point;
  final (Offset, Offset)? guide;
}

class PlanPage extends StatefulWidget {
  const PlanPage({
    super.key,
    this.bridgeLoader,
    this.configStore,
    this.fileDialogs,
    this.modelPicker,
    this.modelDirectoryPicker,
    this.modelUploads,
    this.roomFragmentPicker,
    this.catalogClient,
    this.accountClient,
    this.graphicsPolicy,
    this.accountClients,
    this.propertyHint,
    this.locateRef,
    this.startupUri,
    this.liveSyncPollInterval,
  });

  /// Tests load the real native library directly; bundles use
  /// [loadPlatformCore].
  final DomowikCore Function()? bridgeLoader;

  /// Tests can inject a temporary preference file. Native-loader tests default
  /// to in-memory preferences so they never read/write the real user's config.
  final UserConfigStore? configStore;

  /// Native dialogs by default; tests may inject paths and close approval.
  final FileDialogs? fileDialogs;

  /// Picks a model file to upload; the browser's file chooser by default.
  final Future<(String, Uint8List)?> Function()? modelPicker;

  /// Picks a `.domo-room.json` fragment file; the platform's file chooser by default.
  final Future<(String, Uint8List)?> Function()? roomFragmentPicker;

  /// Picks a directory of model files; platforms may provide their native or
  /// browser directory chooser.
  final Future<PickedModelDirectory?> Function()? modelDirectoryPicker;

  /// Whether the asset library offers uploads instead of directories; the
  /// host decides by default (browsers have no directories, issue 0088).
  final bool? modelUploads;

  /// Browser hosts use the first-party catalog by default. Custom core hosts
  /// (including tests) opt in explicitly so they never contact a default server.
  /// Native hosts do not enable hosted discovery. The page owns and closes a
  /// supplied client; it must not be shared with another page.
  final CatalogClient? catalogClient;

  /// A fixed account transport, primarily for lifecycle tests. The hosted
  /// UI appears only when this client also supports plan operations.
  final AccountClient? accountClient;

  /// Browser safety defaults to the host policy; tests may inject a policy.
  final WebGraphicsPolicy? graphicsPolicy;

  /// Creates the account client for a saved desktop Server preference, so
  /// tests can exercise changing servers without a real one. Hosts that load
  /// the platform core default to [createAccountClient]; custom core hosts
  /// (including tests) get no client unless they supply one.
  final AccountClient? Function(String? savedServerUrl)? accountClients;

  /// Optional override for the `?property=` query parameter, primarily for
  /// tests. Defaults to `Uri.base.queryParameters['property']`.
  final String? propertyHint;

  /// Optional override for the `?ref=` locate target reference, primarily for
  /// tests. Defaults to `Uri.base.queryParameters['ref']`.
  final String? locateRef;

  /// Optional override for the page's startup URL (e.g. `?local=1` or
  /// `?auth_error=<code>` in widget tests). Defaults to [Uri.base].
  final Uri? startupUri;

  /// Optional override for the AI live sync polling interval (defaults to
  /// 1.3 seconds). Primarily for deterministic widget tests.
  final Duration? liveSyncPollInterval;

  @override
  State<PlanPage> createState() => PlanPageState();
}

class PlanPageState extends State<PlanPage>
    with WidgetsBindingObserver, TickerProviderStateMixin {
  late final TabController _inspectorTabs;
  final ScrollController _selectionScroll = ScrollController();
  final LivePropertyEdits _livePropertyEdits = LivePropertyEdits();
  DomowikCore? _bridge;
  late final CatalogClient? _catalogClient =
      widget.catalogClient ??
      (widget.bridgeLoader == null ? createCatalogClient() : null);

  /// Signing in to a server: an injected client, or the one the Server
  /// preference (desktop) or the page (browser) names once preferences
  /// load. Null keeps the editor anonymous and local. A server change
  /// replaces it and bumps [_accountClientGeneration].
  late AccountClient? _accountClient = widget.accountClient;
  int _accountClientGeneration = 0;
  AccountSession? _accountSession;
  HostedCapabilities? _publicCapabilities;
  int _capabilitiesGen = 0;
  final List<String> _pendingScanLaunchTokens = <String>[];
  final Map<String, ({String? targetLevelId, String? hintDoorwayId})>
  _pendingScanLaunchContext =
      <String, ({String? targetLevelId, String? hintDoorwayId})>{};
  late String? _pendingPlaceDraftId = validatedOpaqueQueryParam(
    _startupUri.queryParameters['placeDraft'],
  );
  late String? _pendingPlaceReturnToPlanId = validatedOpaqueQueryParam(
    _startupUri.queryParameters['returnToPlanId'],
  );
  late String? _pendingPlaceTargetLevelId = validatedOpaqueQueryParam(
    _startupUri.queryParameters['targetLevelId'],
  );
  late String? _pendingPlaceHintDoorwayId = validatedOpaqueQueryParam(
    _startupUri.queryParameters['hintDoorwayId'],
  );
  ({String roomName, String levelId, String? hintDoorwayId})?
  _postPlacementScanPrompt;
  static const int _maxReconcileBatchSize = 50;
  PlannerPendingLocationMoves? _pendingLocationMoves;
  String? _pendingMovesPlanId;
  String? _pendingMovesRequestId;
  ({
    String planId,
    int planRevision,
    String payloadSignature,
    String requestId,
  })?
  _submittedReconcileAttempt;
  final Set<({AccountSession session, int accountClientGen, String planId})>
  _inFlightReconcileLocks = {};
  bool _reconcilingLocationMoves = false;
  bool _pendingMovesRefreshing = false;
  bool _pendingMovesNeedsRefresh = false;
  String? _pendingMovesError;
  int _pendingMovesCheckGen = 0;
  int _reconcileOpGen = 0;
  HostedPlan? _deferredPendingMovesCheckPlan;
  bool _placeDraftInFlight = false;
  Future<void>? _propertyAutoOpenInFlight;
  int _hostedRoomDraftCount = 0;
  HostedRoomDraftSource? _hostedRoomSource;
  int _roomDraftCountGen = 0;
  void Function()? _unsubscribeRoomDraftChanges;
  VoidCallback? _roomDraftsDialogRefresh;
  bool _startCardDismissedForPlan = false;
  bool? _inspectorPinned;
  bool _lastCanvasInspectorOpen = false;
  int _totalStaircaseCount = 0;
  int _totalConstructionBodyCount = 0;
  bool _initialPlanReady = false;
  bool _initialLocateRefHandled = false;
  bool _locateRefInFlight = false;
  bool _pendingLocateRefDeferred = false;
  bool _deferredLocateRefIsRetry = false;
  bool _initialPropertyHintHandled = false;
  late String? _pendingPropertyId = _propertyHint;
  bool _pendingPropertyDiscovery = false;
  String? _activePlanPropertyId;
  bool _activePlanPropertyLookupFailed = false;
  bool _serverSwitched = false;
  int _accountResetGeneration = 0;
  int _userDocumentActionGeneration = 0;
  final ValueNotifier<int> _propertyContextChanges = ValueNotifier(0);
  final ValueNotifier<int> _accountSessionChanges = ValueNotifier(0);
  final AssetItemCardController _assetItemController =
      AssetItemCardController();
  int? _propertyObservedDocumentRevision;
  String? _propertyObservedPlanId;
  String? _propertyObservedLevelId;
  bool? _propertyObservedDirty;
  HostedPlan? _hostedPlan;
  String? _customPlanTitle;
  HostedWorkflowCoordinator? _hostedWorkflow;
  late final HostedLiveSyncController _liveSync = HostedLiveSyncController(
    pollInterval:
        widget.liveSyncPollInterval ?? const Duration(milliseconds: 1300),
    onChanged: () {
      if (mounted) setState(() {});
    },
  );
  int _hotReloadGeneration = 0;
  bool _hostedLeaseReloadSuggested = false;
  bool _hostedReloadInFlight = false;
  String? _hostedLibraryActionError;
  bool _hostedSaveBlocked = false;
  bool _hostedSaveInFlight = false;
  int _hostedSaveGen = 0;
  bool get _isLiveSyncActive => _liveSync.isActive;
  bool get _hasIdleHostedWriter =>
      _hostedPlan != null &&
      _hostedWorkflow != null &&
      _accountSession != null &&
      !_isLiveSyncActive &&
      !_hostedReloadInFlight;
  bool get _isCurrentPlanReconcileInFlight {
    final session = _accountSession;
    final planId = _hostedPlan?.id;
    if (session == null || planId == null) return false;
    return _inFlightReconcileLocks.any(
      (lock) =>
          identical(lock.session, session) &&
          lock.accountClientGen == _accountClientGeneration &&
          lock.planId == planId,
    );
  }

  String? _loadError;
  int _abi = 0;
  PlanSession? _session;
  int get _handle => _session?.handle ?? 0;
  final LevelViewState _levelView = LevelViewState();
  String? get _levelId => _levelView.activeId;
  bool _resetLevelView = true;
  String? get _filePath => _session?.path;
  bool _dirty = false;
  int _undoDepth = 0;
  int _redoDepth = 0;
  bool get _fileActionPending => _fileWorkflow.busy;
  late final FileDialogs _fileDialogs =
      widget.fileDialogs ?? defaultFileDialogs();
  late final FileWorkflowController _fileWorkflow = FileWorkflowController(
    isDirty: () =>
        _dirty ||
        (_session?.isDirty ?? false) ||
        _pendingMeasuredProxies.isNotEmpty,
    askToLeave: _askToLeave,
    save: _saveFile,
    saveCopy: _saveLocalRecoveryCopy,
    beforeAction: () {
      _livePropertyEdits.flush();
      if (!_acceptAssetPose()) {
        throw StateError('Fix invalid placement values before continuing.');
      }
      _cancelDrag();
    },
    onBusyChanged: (busy) {
      if (mounted) {
        setState(() {});
        if (!busy && _pendingLocateRefDeferred) {
          _resumeDeferredLocateRef();
        }
      }
    },
    onError: (error) {
      if (mounted) {
        final message = _friendlyWorkflowError(error);
        setState(() {
          _hostedLibraryActionError = message;
          _setStatus('File action failed: $message', isError: true);
        });
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text('File action failed: $message')));
      }
    },
  );

  List<LevelInfo> get _levels => _levelView.levels;
  Map<String, List<Wall>> _wallsByLevel = const {};
  Map<String, List<(Wall, bool)>> _allJoins = const {};
  final PlanGeometryCache _geometryCache = PlanGeometryCache();
  Map<String, String> _currentGeometryKeys = const {};
  List<PlanLayer> _backgroundLevels = const [];
  Offset? _stairStart;
  List<PlanConstruction> _stairPreview = const [];
  String? _resizingStairId, _stairResizeEdge;
  String? _resizingFurnitureId, _furnitureResizeEdge;
  Offset _furnitureGrabOffsetMm = Offset.zero;
  double? _furnitureResizeSnapMm = 10.0;
  FurnitureResizePreview? _furnitureResizePreview;
  ModelDropSubscription? _modelDropSub;
  bool _modelDropHover = false;
  Offset? _stairHoverScreen;
  bool _stairPreviewReevalScheduled = false;
  String? _expandedStaircaseId;

  // Interactive RoomFragment v1 placement state (ABI 26).
  RoomFragmentSource? _roomFragment;
  RoomPreviewState? _roomPreview;
  RoomPreviewState? _paintedRoomPreview;
  int _roomPreviewRevision = -1;
  double _roomRotationDeg = 0.0;
  bool _roomSnap = true;
  Offset? _roomCursorMm;
  Offset? _roomHoverScreen;
  Offset? _roomPendingHoverMm;
  bool _roomPreviewScheduled = false;
  int _roomPlacementGen = 0;
  late final AnimationController _roomCommitPulseController;
  RoomCommitPulse? _roomCommitPulse;

  double get _roomSnapRadiusMm {
    final zoom = _view.zoom;
    if (!zoom.isFinite || zoom <= 0) return 450.0;
    return (32.0 / zoom).clamp(150.0, 900.0);
  }

  List<Wall> _walls = const [];
  List<AssetFootprint> _assetInstances = const [];
  final Set<String> _visibleLayers = {'furniture', 'lighting', 'electrical'};
  PlanViewConfig _viewConfig = const PlanViewConfig();

  /// How many captured instances the plan-session clipboard holds (issue
  /// 0113), mirrored from the native `list` response. Never persisted, never
  /// part of undo: plan replacement resets it with the native session.
  int _clipboardCount = 0;

  /// The snapshot's `documentId` (issue 0116): the stable key the device's
  /// remembered level hint (issue 0117) is stored under. Parsed on every
  /// snapshot read, exactly as the level list is — no document command can
  /// change it mid-session, so there is no second parse path. It never
  /// reaches the document being edited from here: it is a key for config
  /// storage only.
  String? _documentId;

  String? get _planPreferencesKey => _session?.levelPreferencesKey(
    _documentId,
    _levels.map((level) => level.id),
  );

  List<String> _assetDirectories = const [];
  late final UserConfigStore _userConfig =
      widget.configStore ??
      (widget.bridgeLoader == null
          ? UserConfigStore.standard()
          : UserConfigStore.inMemory());
  late final Future<void> _configReady;
  List<String> get _libraryDirectories =>
      {..._assetDirectories, ..._userConfig.assetDirectories}.toList();
  List<LibraryModel> _embeddedModels = const [];
  AssetChoice? _assetChoice;
  bool _assetPlaceWallMount = false;
  double _assetPlaceRotationDeg = 0.0;
  List<double>? _assetPlaceDimensionsMm;
  int _assetPlaceDimensionsGen = 0;
  String? _poseAssetId;
  List<double>? _poseInitial;
  List<double>? _poseDraft;
  bool _poseDraftValid = true;
  List<double>? _poseDragInitial;
  AssetRotationDrag? _assetRotationDrag;
  double? _poseHeight;
  int _posePreviewRevision = 0;
  List<double>? _pendingPose;
  bool _poseFrameScheduled = false;
  // Furniture translation overlay shown in 3D while a 2D drag is in flight.
  bool _dragPreviewActive = false, _dragPreviewScheduled = false;
  Map<String, ui.Image> _modelPreviews = const {};
  Map<String, String> _modelPreviewErrors = const {};
  final Set<(int, String)> _previewPending = {};
  bool _previewWorkerRunning = false;

  /// Deduplicated, generation-safe async asset hydration queue (PERF-04).
  final AssetHydrationQueue _assetHydration = AssetHydrationQueue(
    maxConcurrent: 2,
  );

  /// Read-only access to the editor's async asset hydration queue for
  /// diagnostics and widget tests.
  AssetHydrationQueue get assetHydration => _assetHydration;

  /// Editable measured proxies placed immediately while their catalog GLBs
  /// download/import asynchronously, keyed by ephemeral proxy instance ID.
  final Map<String, MeasuredProxyAsset> _pendingMeasuredProxies = {};

  /// Rust-backed placeholder instances placed by an early RoomFragment commit
  /// while background model downloads for that fragment are still in flight.
  final Map<int, List<({String instanceId, String name, String? digest})>>
  _pendingRoomCommitHydrations = {};
  String? _activeRoomHydrationKey;

  List<AssetFootprint> get _activeAssets => [
    ..._assetInstances.where((a) => a.levelId == _levelId),
    for (final proxy in _pendingMeasuredProxies.values)
      if (proxy.levelId == _levelId) proxy.toAssetFootprint(),
  ];

  bool _isEditableMeasuredProxy(String entityId) =>
      _pendingMeasuredProxies.containsKey(entityId) ||
      _assetHydration.isInstancePendingProxy(entityId);

  bool _isProxyActivelyBeingEdited(String proxyId) =>
      (_mode == _DragMode.asset && _dragWall == proxyId) ||
      _poseAssetId == proxyId;

  void _remapSelectionId(String oldId, String newId) {
    final snap = _selection.snapshot;
    if (!snap.ids.contains(oldId)) return;
    final nextIds = <String>{
      for (final id in snap.ids) id == oldId ? newId : id,
    };
    final nextPrimary = snap.primary == oldId ? newId : snap.primary;
    _selection.restoreSelection(SelectionSnapshot(nextIds, nextPrimary));
  }

  /// Starts or deduplicates asynchronous download + core import for a catalog
  /// model, hydrating any placed [MeasuredProxyAsset]s in-place once ready.
  Future<VisualResourceState> _enqueueCatalogModelHydration(
    CatalogModel entry, {
    String? instanceId,
    required bool affectsSave,
  }) {
    final handle = _handle;
    final catalogClient = _catalogClient;
    if (handle == 0 || catalogClient == null) {
      return Future<VisualResourceState>.value(VisualResourceState.failed);
    }
    return _assetHydration.enqueue<Uint8List>(
      key: entry.digest,
      label: entry.name,
      planHandle: handle,
      instanceId: instanceId,
      affectsSave: affectsSave,
      load: (token) async {
        final bytes = await catalogClient.download(entry);
        return bytes;
      },
      onLoaded: (bytes, instanceIds, token) {
        if (!mounted || token.isCancelled || _handle != handle) {
          return VisualResourceState.proxy;
        }
        final core = _bridge;
        if (core == null) return VisualResourceState.failed;
        final alreadyEmbedded = _embeddedModels.any(
          (m) => m.digest == entry.digest,
        );
        if (!alreadyEmbedded) {
          final reply = core.importModel(
            handle,
            'Domowik catalog (Apache-2.0)/${entry.name}.glb',
            bytes,
          );
          if (!reply.succeeded) {
            throw CoreException(reply.code, _lastError(core));
          }
          final imported = jsonDecode(reply.text!) as Map<String, Object?>;
          if (imported['digest'] != entry.digest) {
            throw StateError('Imported catalog digest changed');
          }
        }
        _refresh();
        final readyProxies = [
          for (final proxy in _pendingMeasuredProxies.values)
            if (proxy.digest == entry.digest) proxy,
        ];
        var committedAny = false;
        for (final proxy in readyProxies) {
          if (_isProxyActivelyBeingEdited(proxy.id)) {
            proxy.readyToCommit = true;
            continue;
          }
          if (_commitHydratedCatalogProxy(proxy)) {
            committedAny = true;
          }
        }
        if (committedAny) {
          _refresh();
        }
        return VisualResourceState.interactive;
      },
      onFailed: (error, instanceIds, token) {
        if (!mounted || token.isCancelled || _handle != handle) return;
        setState(
          () => _setStatus(
            instanceIds.isEmpty
                ? 'Could not add ${entry.name} from the catalog. Try again.'
                : 'Could not load ${entry.name} from the catalog. Select it to retry.',
            isError: true,
          ),
        );
      },
    );
  }

  /// Commits a hydrated [MeasuredProxyAsset] into the authoritative Rust plan
  /// in a single undoable batch at its latest user-edited pose, preserving all
  /// moves/rotations/dimension edits made while loading with zero extra undo
  /// entries.
  bool _commitHydratedCatalogProxy(MeasuredProxyAsset proxy) {
    final core = _bridge;
    if (core == null || _handle == 0) return false;
    final catalog = proxy.catalog;
    Map<String, Object?> buildRequest({required bool wallSnap}) => {
      'kind': 'place',
      'levelId': proxy.levelId,
      'digest': proxy.digest,
      'positionMm': [
        roundPositionMm(proxy.position.dx),
        roundPositionMm(proxy.position.dy),
      ],
      'rotationDeg': proxy.rotationDeg,
      if (proxy.dimensionsEdited)
        'dimensionsMm': [proxy.widthMm, proxy.depthMm],
      if (proxy.elevationMm != 0.0) 'elevationMm': proxy.elevationMm,
      if (catalog.role != null) 'role': catalog.role,
      if (wallSnap && catalog.defaultAttachment == 'wall')
        'snapToWallElevationMm': (catalog.defaultElevationMm ?? 1100).toDouble()
      else if (catalog.defaultAttachment == 'ceiling')
        'attachment': const {'kind': 'ceiling', 'dropMm': 0.0}
      else if (catalog.defaultAttachment == 'floorSurface')
        'attachment': const {'kind': 'floorSurface', 'thicknessMm': 10.0},
    };
    var reply = core.assets(_handle, jsonEncode(buildRequest(wallSnap: true)));
    if (!reply.succeeded && catalog.defaultAttachment == 'wall') {
      // If the user dragged a wall-mounted proxy away from a wall while
      // loading, fall back to open floor placement rather than discarding it.
      reply = core.assets(_handle, jsonEncode(buildRequest(wallSnap: false)));
    }
    if (!reply.succeeded || reply.text == null) {
      return false;
    }
    final result = jsonDecode(reply.text!) as Map<String, Object?>;
    final realId = result['instanceId'] as String?;
    if (realId == null) return false;
    _pendingMeasuredProxies.remove(proxy.id);
    _remapSelectionId(proxy.id, realId);
    if (_poseAssetId == proxy.id) {
      _poseAssetId = realId;
    }
    _setStatus('Placed ${proxy.name}', isError: false);
    return true;
  }

  /// Flushes any pending proxies whose model finished loading while the user
  /// was actively dragging or posing them.
  void _flushReadyProxies() {
    if (_pendingMeasuredProxies.isEmpty) return;
    final ready = [
      for (final proxy in _pendingMeasuredProxies.values)
        if (proxy.readyToCommit && !_isProxyActivelyBeingEdited(proxy.id))
          proxy,
    ];
    if (ready.isEmpty) return;
    var committedAny = false;
    for (final proxy in ready) {
      if (_commitHydratedCatalogProxy(proxy)) {
        committedAny = true;
      }
    }
    if (committedAny) {
      _refresh();
    }
  }

  void _onAssetHydrationChanged() {
    if (mounted) setState(() {});
  }

  Map<String, List<(Wall, bool)>> _joins = const {};
  Derived _derived = Derived.empty;
  final SelectionController _selection = SelectionController();
  String? get _selected => _selection.primary;
  int _documentRevision = 0;

  /// The core's embedded-content revision: an uploaded model can supply bytes
  /// a placed instance lacked, changing its footprint and 3D mesh without a
  /// document change (issue 0088).
  int _assetRevision = 0;
  int _modifierMask = 0;
  final GlobalKey _paintKey = GlobalKey();
  final GlobalKey<ThreeDViewState> _threeDKey = GlobalKey<ThreeDViewState>();
  String _viewMode = '2d';
  late final WebGraphicsPolicy _hostGraphicsPolicy =
      widget.graphicsPolicy ?? hostGraphicsPolicy();
  String? _web3dFailure;
  bool _safe2dBannerDismissed = false;
  WebGraphicsPolicy get _graphicsPolicy => _web3dFailure == null
      ? _hostGraphicsPolicy
      : const WebGraphicsPolicy.safe2d(
          'Safe 2D: 3D could not start with your browser\'s current graphics setup. '
          'You can continue editing and saving your plan in 2D. '
          'Your saved view preferences have not been changed. '
          'Reload the page to retry 3D after changing your browser setup.',
        );
  String get _effectiveViewMode => _graphicsPolicy.viewMode(_viewMode);
  Offset? _dragFrom;
  Offset? _dragTo;
  Offset? _pointerPosition;
  Offset? _pointerDownPosition;

  /// Latest canvas point in plan millimetres, the paste anchor (issue 0113).
  /// Null until the pointer has been over this canvas.
  Offset? _hoverPlanMm;
  bool _dragClassified = false;
  PointerDeviceKind _pointerKind = PointerDeviceKind.mouse;
  SelectionSnapshot? _selectionBeforeDrag;
  final Map<int, Offset> _touches = {};
  final Set<int> _releasedGestureTouches = {};
  PlanViewport? _navigationStart;
  int? _trackpadPointer;
  double _trackpadScale = 1;
  Offset? _navigationCentroid;

  /// What the current drag is doing, decided from the active tool and hit.
  _DragMode _mode = _DragMode.none;
  String? _dragWall;
  String? _dragOpening;
  String? _openingTargetHost;
  bool _openingResizeStart = false;
  bool _dragIsStart = false;

  PlanViewport _view = PlanViewport(zoom: 0.1, origin: Offset.zero);
  Size _canvasSize = Size.zero;
  Rect? _contentBounds;
  bool _fitRequested = true;
  Offset? _pendingCenterPlanMm;
  Rect? _pendingFocusBoundsMm;
  String _laidOutViewMode = '2d';
  bool _showGrid = true;
  bool _showClearances = false;
  String? _clearanceCacheKey;
  AssetClearanceResult? _clearanceCacheResult;
  bool _snapGrid = true;
  bool _snapObject = true;
  bool _snapAngle = true;
  bool _snapAltDisabled = false;
  _SnapPreview? _snapPreview;
  bool _snapFailed = false;
  bool _snapStartQueried = false;
  Offset? _snapRawStart;
  bool _snapReevalScheduled = false;
  final FocusNode _canvasFocus = FocusNode();
  int? _activePointer;
  PlanViewport? _panStart;

  /// What a click on a wall places. `null` means selection.
  String? _placing;
  String _doorMechanism = 'doorHinged';
  String _windowMechanism = 'windowSideHung';

  /// Whether the creation-only Walls chain tool (`wall-chain-tool`) is armed.
  bool _wallChainTool = false;
  bool _catalogDrawerOpen = false;
  MobileStudioPanel _mobilePanel = MobileStudioPanel.none;
  String _catalogBucketId = 'storage';
  final TextEditingController _catalogSearchController =
      TextEditingController();
  final FocusNode _catalogSearchFocus = FocusNode();
  final FocusNode _drawerSearchFocus = FocusNode();
  List<LibraryModel> _drawerCatalogModels = const [];
  bool _drawerCatalogLoading = false;
  bool _drawerCatalogLoaded = false;
  String? _drawerCatalogError;
  final List<String> _recentAssetDigests = [];
  ChordPrefix? _activeChord;
  Timer? _chordTimer;
  Duration? _chordEscapeTimestamp;
  Offset? _lastCanvasHoverScreen;
  bool _hoverPreviewReevalScheduled = false;
  MouseCursor _hoverCursor = SystemMouseCursors.basic;

  /// Whether the pointer is over a wall that can host the opening being placed.
  bool _hoverOnOpeningHost = false;
  Offset? _openingHoverScreen;
  bool _openingHoverReevalScheduled = false;
  OpeningPlacementPreview? _openingPlacementPreview;
  Offset? _wallStartPreview;
  final WallChainState _chain = WallChainState();
  Offset? _chainHoverAt;
  Offset? _chainHoverScreen;
  bool _chainHoverReevalScheduled = false;
  Duration? _lastChainClickTime;
  Offset? _lastChainClickScreen;
  String _status = '';
  bool _statusIsError = false;

  /// Validation warnings on the CURRENT document: non-blocking, so surfaced
  /// separately from `_status`/`_statusIsError`, which report the last
  /// accept/refuse action. Read from `planState`'s `warnings` array on every
  /// refresh and formatted against the current snapshot so entity references
  /// are useful to a person, not just stable to the core.
  List<String> _warnings = const [];
  List<Set<String>> _warningEntities = const [];
  Set<String> _highlightedWarningIds = const {};
  int _wallOverlapCount = 0;
  int _openPlans = 0;
  int _outstandingBuffers = 0;
  int _panicsSurvived = 0;

  int _idSeq = 0;

  @override
  void initState() {
    super.initState();
    _assetHydration.addListener(_onAssetHydrationChanged);
    _inspectorTabs = TabController(length: 2, vsync: this)
      ..addListener(_inspectorTabChanged);
    _roomCommitPulseController =
        AnimationController(vsync: this, duration: roomCommitPulseDuration)
          ..addListener(_onRoomCommitPulseTick)
          ..addStatusListener(_onRoomCommitPulseStatus);
    _syncRoomDraftChangeSubscription();
    if (_accountClient != null) {
      unawaited(_refreshHostedCapabilities());
    }
    _configReady = _userConfig
        .load()
        .then((_) {
          if (mounted) {
            final hadClient = _accountClient != null;
            setState(() => _accountClient ??= _createAccountClient());
            _syncRoomDraftChangeSubscription();
            if (!hadClient && _accountClient != null) {
              unawaited(_refreshHostedCapabilities());
            }
          }
        })
        .catchError((Object error) {
          if (mounted) {
            final hadClient = _accountClient != null;
            setState(() {
              // An unreadable preference turns accounts off unless
              // DOMOWIK_SERVER_URL names a server.
              _accountClient ??= _createAccountClient(saved: '');
              _setStatus(
                'Could not load user configuration: $error',
                isError: true,
              );
            });
            _syncRoomDraftChangeSubscription();
            if (!hadClient && _accountClient != null) {
              unawaited(_refreshHostedCapabilities());
            }
          }
        });
    WidgetsBinding.instance.addObserver(this);
    _modelDropSub = registerModelDropListener(
      canAcceptDrop: (pos) => _captureModelDropTarget(pos) != null,
      captureDropContext: _captureModelDropTarget,
      onHoverChanged: (hover) {
        if (mounted && _modelDropHover != hover) {
          setState(() => _modelDropHover = hover);
        }
      },
      onDrop: (file) {
        if (mounted) unawaited(_handleDroppedModel(file));
      },
      onError: (msg) {
        if (mounted) setState(() => _setStatus(msg, isError: true));
      },
    );
    _modifierMask = _readModifierMask();
    HardwareKeyboard.instance.addHandler(_observeSelectionKeys);
    GestureBinding.instance.pointerRouter.addGlobalRoute(
      _observeSelectionHover,
    );
    _fileDialogs.setCloseHandler(
      () => _fileWorkflow.run(() async {
        if (!await _fileWorkflow.confirmLeaving()) return false;
        await _userConfig.flush();
        // Lets the next run reopen the online plan at once; the server's
        // lease expiry covers a release that cannot be confirmed.
        try {
          await _hostedWorkflow?.release();
        } on Object {
          // Closing never waits on the server beyond the release's bound.
        }
        return true;
      }),
    );
    _open();
    if (hostEnvironment('DOMOWIK_3D_PROBE') == '1') {
      WidgetsBinding.instance.addPostFrameCallback((_) => _runThreeDProbe());
    }
    if (_firstFrameProbeRequested) {
      WidgetsBinding.instance.addPostFrameCallback(
        (_) => _runFirstFrameProbe(),
      );
    }
    if (hostEnvironment(webProbeVariable) == '1') {
      WidgetsBinding.instance.addPostFrameCallback((_) => _runWebProbe());
    }
    if (hostEnvironment(benchmarkVariable) case final output?
        when hostHasFilesystem) {
      WidgetsBinding.instance.addPostFrameCallback(
        (_) => _AppBenchmark(this, output).run(),
      );
    }
  }

  @override
  void didUpdateWidget(covariant PlanPage oldWidget) {
    super.didUpdateWidget(oldWidget);
    if ((oldWidget.propertyHint != widget.propertyHint ||
            oldWidget.startupUri != widget.startupUri) &&
        !_serverSwitched) {
      final nextHint = _propertyHint;
      if (_hostedPlan == null) {
        _pendingPropertyId = nextHint;
      }
    }
  }

  /// Set while the benchmark drives the editor; isolates user preferences.
  bool _benchmarking = false;

  /// [setState] for the benchmark runner, which lives outside this class.
  void _benchSetState(VoidCallback change) => setState(change);

  /// The browser build's release probe (issue 0088, frontend/scripts/
  /// web-probe.sh): the shipped page, its WebAssembly core and renderer, one
  /// pass through the editing, history, file, asset and 3D workflows, and a
  /// verdict on the console. Runs only when the page URL asks for it.
  Future<void> _runWebProbe() async {
    final failures = <String>[];
    void check(bool ok, String what) {
      hostLog('web probe: ${ok ? 'ok' : 'FAILED'} $what');
      if (!ok) failures.add(what);
    }

    Future<void> frames([int count = 3]) async {
      for (var i = 0; i < count; i++) {
        WidgetsBinding.instance.scheduleFrame();
        await WidgetsBinding.instance.endOfFrame;
      }
    }

    try {
      for (var i = 0; i < 400 && (_bridge == null || _handle == 0); i++) {
        if (_loadError != null) throw StateError(_loadError!);
        await Future<void>.delayed(const Duration(milliseconds: 25));
      }
      final core = _bridge!;
      check(core.abiVersion() == expectedAbi, 'core ABI $expectedAbi');
      check(!core.supportsPaths, 'the browser core reaches no filesystem');

      for (var i = 0; i < 4; i++) {
        _addWall();
      }
      await frames();
      check(_walls.length == 4, 'four walls drawn');
      check(_derived.rooms.length == 1, 'the core derives one room');
      check(PlanPainter.wallsPainted == 4, 'the painter drew four walls');
      check(await _rasterisedPixels() > 0, 'the plan rasterises');

      _changeHistory();
      check(_walls.length == 3, 'undo removes a wall');
      _changeHistory(redo: true);
      check(_walls.length == 4, 'redo restores it');

      Uint8List? saved;
      final session = _session!;
      final save = await session.save(
        PlanByteTarget('probe.domo', (bytes) async {
          saved = bytes;
          return true;
        }),
      );
      _refresh();
      check(save.succeeded && saved != null, 'the plan encodes for saving');
      check(!_dirty, 'a confirmed save leaves the plan clean');
      check(
        session.open(PlanBytes('probe.domo', saved!)).succeeded,
        'the saved bytes reopen',
      );
      _resetForPlanReplacement();
      _refresh();
      await frames();
      check(
        _walls.length == 4 && _derived.rooms.length == 1,
        'the reopened plan has its walls and room',
      );

      const cube =
          'v -1 0 -1\nv 1 0 -1\nv 1 1 -1\nv -1 1 -1\nv -1 0 1\nv 1 0 1\n'
          'v 1 1 1\nv -1 1 1\nf 1 4 3 2\nf 5 6 7 8\nf 1 5 8 4\nf 2 3 7 6\n'
          'f 4 8 7 3\nf 1 2 6 5\n';
      final imported = core.importModel(
        _handle,
        'cube.obj',
        Uint8List.fromList(utf8.encode(cube)),
      );
      check(imported.succeeded, 'an uploaded model embeds');
      final digest = (jsonDecode(imported.text ?? '{}') as Map)['digest'];
      final placed = _assetMutation({
        'kind': 'place',
        'digest': digest,
        'levelId': _levelId,
        'positionMm': [2500, 2000],
      }, 'Probe model');
      check(placed != null && _assetInstances.length == 1, 'the model places');

      // The characters from U+00A0 up the bundled fonts must supply, drawn on
      // every platform: by the painter as a room label, and by a widget as
      // the status line. ⌘ otherwise appears only in macOS hints, so a Linux
      // run would never prove its fallback. A font the engine cannot load
      // from the bundle fails scripts/web-probe.sh (ADR 0012 §6).
      const glyphs = 'Łódź ⌘ 12 m² — ±5°';
      final seed = _derived.rooms.single.seedCandidateMm!;
      _gesture({
        'kind': 'addRoom',
        'levelId': _levelId,
        'seed': [seed.dx, seed.dy],
        'name': glyphs,
      }, 'Probe room name');
      setState(() => _setStatus(glyphs, isError: false));
      await frames();
      check(
        _derived.rooms.single.label == glyphs,
        "the bundled fonts' glyphs reach the painter and the status line",
      );

      setState(() => _viewMode = 'split');
      Map<String, Object?>? stats;
      String? why;
      for (var i = 0; i < 400; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 25));
        final view = _threeDKey.currentState;
        why = view?.diagnosticError;
        if (view?.session == null) continue;
        stats = await view!.stats();
        if ((stats['triangles'] as int? ?? 0) > 0 &&
            (stats['frames'] as int? ?? 0) > 0) {
          break;
        }
      }
      final rendered = (stats?['triangles'] as int? ?? 0) > 0;
      check(rendered, '3D draws the plan on WebGPU (${why ?? 'no error'})');
      if (stats != null) hostLog('web probe 3D: ${jsonEncode(stats)}');
      check(core.failure == null, 'the core is still healthy');
      check(core.outstandingBuffers() == 0, 'no core buffer is outstanding');
    } catch (error, stack) {
      failures.add('$error');
      hostLogError('web probe error: $error\n$stack');
    }
    hostLog(
      failures.isEmpty
          ? 'WEB PROBE PASSED'
          : 'WEB PROBE FAILED: ${failures.join('; ')}',
    );
  }

  Future<void> _runThreeDProbe() async {
    try {
      // Core loading and the remembered-floor config are asynchronous. Like
      // the web probe, wait for _open to create its plan, not merely a frame.
      for (var i = 0; i < 400 && (_bridge == null || _handle == 0); i++) {
        if (_loadError != null) throw StateError(_loadError!);
        await Future<void>.delayed(const Duration(milliseconds: 25));
      }
      if (_bridge == null || _handle == 0) {
        throw StateError(_loadError ?? 'Timed out waiting for the probe plan');
      }
      for (var i = 0; i < 4; i++) {
        _addWall();
      }
      final (directory, file, cleanup) = await hostProbeModel(
        hostEnvironment('DOMOWIK_3D_PROBE_MODEL'),
        'v -1 0 -1\nv 1 0 -1\nv 1 1 -1\nv -1 1 -1\nv -1 0 1\nv 1 0 1\nv 1 1 1\nv -1 1 1\nf 1 4 3 2\nf 5 6 7 8\nf 1 5 8 4\nf 2 3 7 6\nf 4 8 7 3\nf 1 2 6 5\n',
      );
      try {
        for (var i = 0; i < 25; i++) {
          final result = _assetMutation({
            'kind': 'place',
            'sourceDirectory': directory,
            'file': file,
            'levelId': _levelId,
            'positionMm': [650 + (i % 5) * 750, 500 + (i ~/ 5) * 650],
            'dimensionsMm': [400, 400],
          }, 'Probe model');
          if (result == null)
            throw StateError('Could not place original probe model');
        }
        setState(() => _viewMode = 'split');
        Map<String, Object?>? before;
        for (var i = 0; i < 500; i++) {
          await Future<void>.delayed(const Duration(milliseconds: 20));
          final view = _threeDKey.currentState;
          if (view?.session != null) {
            final stats = await view!.stats();
            if ((stats['triangles'] as int) > 0 &&
                (stats['frames'] as int) >= 1) {
              before = stats;
              break;
            }
          }
        }
        if (before == null) {
          final view = _threeDKey.currentState;
          hostLog(
            '3D diagnostic: session=${view?.session}, scene requests=${view?.sceneRequests}, mesh requests=${view?.meshRequests}, error=${view?.diagnosticError}',
          );
          if (view?.session != null)
            hostLog('3D native diagnostic: ${jsonEncode(await view!.stats())}');
          throw StateError('Native 3D surface did not draw geometry');
        }
        final view = _threeDKey.currentState!;
        await view.diagnosticCapture();
        for (var i = 0; i < 100; i++) {
          await Future<void>.delayed(const Duration(milliseconds: 20));
          if (((await view.stats())['diagnosticPixels'] as int) > 1000) break;
        }
        final baseline = await view.stats();
        final sceneRequests = view.sceneRequests,
            meshRequests = view.meshRequests;
        final revision = _documentRevision;
        for (var i = 0; i < 120; i++) {
          view.camera.orbit(2, 0);
          view.cameraChanged();
          await Future<void>.delayed(const Duration(milliseconds: 20));
        }
        // Camera packets deliberately coalesce per frame. On a loaded software
        // renderer 120 gestures need not yield 21 packets in 2.4 seconds. This
        // is a cache-correctness probe, not a host-independent frame-rate gate:
        // keep the same packet-count assertion, with bounded additional input.
        for (var i = 0; i < 100; i++) {
          final progress = await view.stats();
          if ((progress['cameraUpdates'] as int) >
              (baseline['cameraUpdates'] as int) + 20)
            break;
          view.camera.orbit(2, 0);
          view.cameraChanged();
          await Future<void>.delayed(const Duration(milliseconds: 50));
        }
        final after = await view.stats();
        hostLog('3D GPU probe: ${jsonEncode(after)}');
        hostLog(
          '3D scene requests: $sceneRequests -> ${view.sceneRequests}; mesh requests: $meshRequests -> ${view.meshRequests}',
        );
        var good =
            (after['diagnosticPixels'] as int) > 1000 &&
            after['meshUploads'] == baseline['meshUploads'] &&
            after['instanceUploads'] == baseline['instanceUploads'] &&
            after['sceneUpdates'] == baseline['sceneUpdates'] &&
            view.sceneRequests == sceneRequests &&
            view.meshRequests == meshRequests &&
            _documentRevision == revision &&
            (after['cameraUpdates'] as int) >
                (baseline['cameraUpdates'] as int) + 20 &&
            (after['drawCalls'] as int) <= 4;
        // Presenters that load scenes inside Rust (macOS, issue 0101) report
        // their pooled targets; they must also follow edits and undo, and
        // keep that pool bounded across resizes.
        if (after.containsKey('targets')) {
          // Frames kept being produced AND pulled by Flutter throughout
          // navigation; pulls alone could be re-pulls of one stale frame.
          final pulled =
              (after['consumerPulls'] as int) >
                  (baseline['consumerPulls'] as int) + 10 &&
              (after['frames'] as int) > (baseline['frames'] as int) + 10;
          hostLog(
            '3D consumer probe: pulls ${baseline['consumerPulls']} -> ${after['consumerPulls']}, leases ${after['leases']}, pool waits ${after['poolWaits']}',
          );
          good = good && pulled;
          good = good && await _probeSceneFollowsHistory(view, after);
          good = good && await _probeHiddenLoadReloadsWhenShown(view);
          good = good && await _probeResizeKeepsPoolBounded(view);
        } else {
          // Linux's pushed scene packet must reject invalid instances without
          // installing even its otherwise valid replacement meshes/camera.
          good = good && await _probeRejectedScenePacket(view);
          good =
              good && await _probeSceneFollowsHistory(view, await view.stats());
        }
        if (hostEnvironment('DOMOWIK_3D_ORIENTATION_PROBE') == '1') {
          final orientation = await view.probeOrientation();
          var upright =
              (orientation['topRedPixels'] as int) > 1000 &&
              (orientation['bottomBluePixels'] as int) > 1000;
          if (after.containsKey('targets')) {
            // What Flutter composites, not only what the renderer drew.
            await Future<void>.delayed(const Duration(milliseconds: 200));
            final composited = await view.compositedOrientation();
            hostLog('3D composited orientation: ${jsonEncode(composited)}');
            upright =
                upright &&
                composited['topRedPixels']! > 1000 &&
                composited['bottomBluePixels']! > 1000;
          }
          hostLog('3D orientation probe: ${jsonEncode(orientation)}');
          hostLog(
            upright
                ? '3D ORIENTATION PROBE PASSED'
                : '3D ORIENTATION PROBE FAILED',
          );
          good = good && upright;
        }
        hostLog(good ? '3D GPU PROBE PASSED' : '3D GPU PROBE FAILED');
        await cleanup();
        hostExit(good ? 0 : 1);
      } finally {
        await cleanup();
      }
    } catch (e, stack) {
      hostLogError('3D GPU PROBE FAILED: $e\n$stack');
      hostExit(1);
    }
  }

  Future<Map<String, Object?>> _awaitStats(
    ThreeDViewState view,
    bool Function(Map<String, Object?>) done,
  ) async {
    var stats = await view.stats();
    for (var i = 0; i < 200 && !done(stats); i++) {
      await Future<void>.delayed(const Duration(milliseconds: 20));
      stats = await view.stats();
    }
    return stats;
  }

  Future<bool> _probeRejectedScenePacket(ThreeDViewState view) async {
    final before = await view.stats();
    var rejected = false;
    try {
      await ThreeDViewState.channel.invokeMethod<void>('scene', {
        'session': view.session,
        'meshes': {
          'builtin:cube': {'vertices': Float32List(30)},
        },
        'matrix': Float64List.fromList(
          List.generate(16, (i) => i % 5 == 0 ? 1.0 : 0.0),
        ),
        'width': 512,
        'height': 512,
        'nodes': [
          {'mesh': 'builtin:cube', 'matrix': Float32List(1)},
        ],
      });
    } on PlatformException {
      rejected = true;
    }
    await view.diagnosticCapture();
    final after = await _awaitStats(
      view,
      (s) => (s['frames'] as int) > (before['frames'] as int),
    );
    final good =
        rejected &&
        after['sceneUpdates'] == before['sceneUpdates'] &&
        after['meshUploads'] == before['meshUploads'] &&
        after['instanceUploads'] == before['instanceUploads'] &&
        after['triangles'] == before['triangles'] &&
        (after['diagnosticPixels'] as int) > 1000;
    hostLog(
      good
          ? '3D SCENE ATOMICITY PROBE PASSED'
          : '3D SCENE ATOMICITY PROBE FAILED',
    );
    return good;
  }

  /// Undoing the last placement must remove its geometry from the 3D scene
  /// and redoing it must restore it, each through one scene load.
  Future<bool> _probeSceneFollowsHistory(
    ThreeDViewState view,
    Map<String, Object?> before,
  ) async {
    final updates = before['sceneUpdates'] as int,
        triangles = before['triangles'] as int;
    _changeHistory();
    final undone = await _awaitStats(
      view,
      (s) =>
          (s['sceneUpdates'] as int) > updates &&
          (s['triangles'] as int) < triangles,
    );
    _changeHistory(redo: true);
    final redone = await _awaitStats(
      view,
      (s) =>
          (s['sceneUpdates'] as int) > (undone['sceneUpdates'] as int) &&
          s['triangles'] == triangles,
    );
    hostLog(
      '3D history probe: triangles $triangles -> ${undone['triangles']} -> ${redone['triangles']}',
    );
    return (undone['triangles'] as int) < triangles &&
        redone['triangles'] == triangles &&
        redone['error'] == '';
  }

  /// A history change whose scene load starts while 3D is visible and is
  /// still finishing as the view hides must be on screen once the view is
  /// shown again. Whichever order the load and the hide take, the shown scene
  /// is the undone one.
  Future<bool> _probeHiddenLoadReloadsWhenShown(ThreeDViewState view) async {
    final before = await view.stats();
    final updates = before['sceneUpdates'] as int,
        triangles = before['triangles'] as int;
    _changeHistory();
    await WidgetsBinding.instance.endOfFrame;
    setState(() => _viewMode = '2d');
    await Future<void>.delayed(const Duration(milliseconds: 300));
    setState(() => _viewMode = 'split');
    final shown = await _awaitStats(
      view,
      (s) =>
          (s['sceneUpdates'] as int) > updates &&
          (s['triangles'] as int) < triangles &&
          !view.loading,
    );
    _changeHistory(redo: true);
    final restored = await _awaitStats(
      view,
      (s) =>
          (s['sceneUpdates'] as int) > (shown['sceneUpdates'] as int) &&
          s['triangles'] == triangles,
    );
    hostLog(
      '3D hidden-load probe: triangles $triangles -> ${shown['triangles']} -> ${restored['triangles']}, scene updates $updates -> ${shown['sceneUpdates']}',
    );
    return (shown['triangles'] as int) < triangles &&
        restored['triangles'] == triangles &&
        restored['error'] == '';
  }

  /// Twenty resizes may recreate the buffer pool each time, but attached
  /// targets stay within the pool bound and frames keep arriving.
  Future<bool> _probeResizeKeepsPoolBounded(ThreeDViewState view) async {
    final frames = (await view.stats())['frames'] as int;
    final matrix = view.camera.matrix(1.5);
    for (var i = 0; i < 20; i++) {
      await ThreeDViewState.channel.invokeMethod<void>('camera', {
        'session': view.session,
        'matrix': matrix,
        'width': 400 + 40 * i,
        'height': 300 + 30 * i,
      });
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
    final stats = await _awaitStats(
      view,
      (s) => (s['frames'] as int) > frames + 5,
    );
    view.cameraChanged();
    hostLog(
      '3D resize probe: targets ${stats['targets']}, leases ${stats['leases']}, frames $frames -> ${stats['frames']}, pool waits ${stats['poolWaits']}',
    );
    // Old pools' buffers stay leased after a resize; the lease cap bounds
    // them across every pool generation.
    return (stats['targets'] as int) <= 12 &&
        (stats['leases'] as int) <= 10 &&
        (stats['frames'] as int) > frames + 5 &&
        stats['error'] == '';
  }

  /// Adds four walls through the ordinary button handler, then reports what
  /// the painter was handed on the frame after.
  Future<void> _runFirstFrameProbe() async {
    // The callback is registered while initState is still starting the
    // asynchronous core/config load. On a cold native launch the first frame
    // can therefore arrive before the initial plan has selected its level;
    // adding walls at that point is a silent no-op. Wait for the same ready
    // state a user sees before driving the ordinary add-wall handler.
    const maxStartupWaits = 400;
    var startupWaits = 0;
    while ((_bridge == null || _handle == 0 || _levelId == null) &&
        _loadError == null &&
        startupWaits < maxStartupWaits) {
      startupWaits++;
      await Future<void>.delayed(const Duration(milliseconds: 25));
    }
    if (_loadError != null) {
      hostLog('FIRST FRAME PROBE FAILED: $_loadError');
      hostExit(1);
    }
    if (_bridge == null || _handle == 0 || _levelId == null) {
      hostLog(
        'FIRST FRAME PROBE FAILED: the editor did not become ready '
        'within ${maxStartupWaits * 25} ms',
      );
      hostExit(1);
    }
    for (var i = 0; i < 4; i++) {
      _addWall();
    }
    WidgetsBinding.instance.addPostFrameCallback((_) async {
      // WAIT for the painter to report, bounded, instead of sampling once.
      //
      // One post-frame callback is not a guarantee that the frame it follows
      // painted the walls this probe just added: the callback fires after
      // whichever frame happened to be in flight, and on Android that is
      // reliably the one BEFORE the setState from `_addWall` has been laid
      // out. Sampling once made the probe a race that macOS and Linux happened
      // to win and Android reliably lost.
      //
      // This cannot pass vacuously. It still requires `painted == 4` below;
      // all the loop does is stop reading the counter too early, and it
      // reports how many frames it actually waited so a regression that slows
      // painting is visible rather than silently absorbed.
      const maxFrames = 120;
      var framesWaited = 0;
      while (PlanPainter.wallsPainted != _walls.length &&
          framesWaited < maxFrames) {
        framesWaited++;
        WidgetsBinding.instance.scheduleFrame();
        await WidgetsBinding.instance.endOfFrame;
      }
      final painted = PlanPainter.wallsPainted;
      hostLog('frames waited for the painter: $framesWaited');
      final lit = await _rasterisedPixels();
      final image = _bridge?.loadedImagePath();
      final bundle = hostBundleRoot();
      final buffers = _bridge?.outstandingBuffers() ?? -1;

      hostLog('walls in document: ${_walls.length}');
      hostLog('walls drawn by the painter: $painted');
      hostLog('non-background pixels rasterised: $lit');
      hostLog('outstanding buffers: $buffers');
      hostLog('image: $image');

      final good =
          _walls.length == 4 &&
          painted == 4 &&
          lit > 0 &&
          buffers == 0 &&
          image != null &&
          bundle != null &&
          image.startsWith(bundle);
      hostLog(
        good
            ? 'FIRST FRAME PROBE PASSED'
            : 'FIRST FRAME PROBE FAILED: the UI did not render the core\'s walls '
                  'from inside the bundle without leaking',
      );
      hostExit(good ? 0 : 1);
    });
    // A post-frame callback does not itself schedule the next frame.
    WidgetsBinding.instance.scheduleFrame();
  }

  @override
  void dispose() {
    _assetHydration.removeListener(_onAssetHydrationChanged);
    _assetHydration.dispose();
    _pendingMeasuredProxies.clear();
    _pendingRoomCommitHydrations.clear();
    _catalogClient?.close();
    _modelDropSub?.dispose();
    _modelDropSub = null;
    _unsubscribeRoomDraftChanges?.call();
    _unsubscribeRoomDraftChanges = null;
    _roomDraftsDialogRefresh = null;
    _hostedWorkflow?.dispose().ignore();
    _liveSync.dispose();
    _livePropertyEdits.cancel();
    _inspectorTabs.dispose();
    _roomCommitPulseController.dispose();
    _selectionScroll.dispose();
    for (final image in _modelPreviews.values) {
      image.dispose();
    }
    WidgetsBinding.instance.removeObserver(this);
    HardwareKeyboard.instance.removeHandler(_observeSelectionKeys);
    GestureBinding.instance.pointerRouter.removeGlobalRoute(
      _observeSelectionHover,
    );
    _fileWorkflow.dispose();
    _fileDialogs.setCloseHandler(null);
    _geometryCache.clear();
    _chordTimer?.cancel();
    _catalogSearchController.dispose();
    _catalogSearchFocus.dispose();
    _drawerSearchFocus.dispose();
    _canvasFocus.dispose();
    _session?.dispose();
    _propertyContextChanges.dispose();
    _accountSessionChanges.dispose();
    _assetItemController.dispose();
    super.dispose();
  }

  SelectionContext get _selectionContext => SelectionContext(
    viewKey: (_view.zoom, _view.origin),
    levelId: _levelId,
    documentRevision: _documentRevision,
    visibilityRevision: _levelView.revision,
    modifierMask: _modifierMask,
    pointerKind: _pointerKind,
  );

  static int _readModifierMask() {
    final keyboard = HardwareKeyboard.instance;
    return (keyboard.isControlPressed ? controlModifier : 0) |
        (keyboard.isMetaPressed ? metaModifier : 0) |
        (keyboard.isShiftPressed ? shiftModifier : 0) |
        (keyboard.isAltPressed ? altModifier : 0);
  }

  // Observe key edges even while another control has focus. Comparing only
  // the modifier mask at the next click loses press/release round trips.
  bool _observeSelectionKeys(KeyEvent event) {
    final next = _readModifierMask();
    if (next != _modifierMask) {
      final shiftChanged = ((next ^ _modifierMask) & shiftModifier) != 0;
      final controlChanged = ((next ^ _modifierMask) & controlModifier) != 0;
      final altChanged = ((next ^ _modifierMask) & altModifier) != 0;
      _modifierMask = next;
      _selection.observeContext(_selectionContext);
      if (altChanged &&
          _mode == _DragMode.furnitureResize &&
          _dragClassified &&
          _pointerPosition != null) {
        _updateFurnitureResizePreview(_view.toPlan(_pointerPosition!));
      }
      if (shiftChanged &&
          _mode == _DragMode.assetRotate &&
          _dragClassified &&
          _pointerPosition != null) {
        _updateAssetRotation(_view.toPlan(_pointerPosition!));
      }
      if (shiftChanged && _placing == 'room' && _roomFragment != null) {
        final at = _roomHoverScreen != null
            ? _view.toPlan(_roomHoverScreen!)
            : (_hoverPlanMm ?? _roomCursorMm);
        if (at != null && _finite(at)) {
          _updateRoomPreview(at);
        }
      }
      if (controlChanged && _placing == 'staircase') {
        final pointer = _mode == _DragMode.staircase && _dragClassified
            ? _pointerPosition
            : _stairStart != null && _activePointer == null
            ? _stairHoverScreen
            : null;
        if (pointer != null) _updateStairPreview(_view.toPlan(pointer));
      }
      if (controlChanged && _mode == _DragMode.stairResize && _dragClassified) {
        _updateStairResizePreview();
      }
      if ((event.logicalKey == LogicalKeyboardKey.altLeft ||
              event.logicalKey == LogicalKeyboardKey.altRight) &&
          _wallChainTool &&
          _chain.anchor == null &&
          _activePointer == null &&
          _lastCanvasHoverScreen != null) {
        _evaluateWallStartHover(_lastCanvasHoverScreen!);
      }
    }
    final keyboard = HardwareKeyboard.instance;
    if (event is KeyDownEvent &&
        !_fileActionPending &&
        _activePointer == null &&
        _navigationStart == null &&
        _poseAssetId == null &&
        ModalRoute.of(context)?.isCurrent == true) {
      final typing = ToolShortcutMatcher.isTextInputFocused();
      final threeDViewportFocused =
          _threeDKey.currentState?.hasViewportFocus == true;
      final threeDHoveringPlacement =
          _threeDKey.currentState?.isPlacementHoverActive == true;
      final inThreeD =
          _effectiveViewMode == '3d' ||
          threeDViewportFocused ||
          _isThreeDViewFocused() ||
          threeDHoveringPlacement;
      final hasModifier =
          keyboard.isControlPressed ||
          keyboard.isMetaPressed ||
          keyboard.isAltPressed;
      if (!typing && !inThreeD) {
        final hadChord = _activeChord != null;
        final resolution = ToolShortcutMatcher.match(
          key: event.logicalKey,
          activePrefix: _activeChord,
          hasModifier: hasModifier,
        );
        if (resolution.handled) {
          if (hadChord && event.logicalKey == LogicalKeyboardKey.escape) {
            _chordEscapeTimestamp = event.timeStamp;
          }
          _setChordPrefix(resolution.nextPrefix);
          if (resolution.action case final action?) {
            _dispatchToolShortcut(action);
          }
          return true;
        }
      }
      if (!typing &&
          !hasModifier &&
          _activeChord == null &&
          inThreeD &&
          !threeDViewportFocused &&
          _placing == 'asset' &&
          event.logicalKey == LogicalKeyboardKey.escape) {
        _cancelAssetPlacement();
        return true;
      }
      if (!typing &&
          !hasModifier &&
          _activeChord == null &&
          event.logicalKey == LogicalKeyboardKey.keyR) {
        if (_placing == 'room' && _roomFragment != null) {
          _rotateRoomPreview(keyboard.isShiftPressed ? -90 : 90);
          return true;
        }
        if (_placing == 'asset' && _assetChoice != null) {
          if (threeDViewportFocused) {
            // ThreeDView's Focus.onKeyEvent handles R once when the viewport
            // owns focus; return false so we neither rotate twice nor fall
            // through to rotating a previously selected document asset.
            return false;
          }
          if (inThreeD || _effectiveViewMode == 'split') {
            if (!(_threeDPlacementSpec?.isWallOnly ?? false)) {
              _rotateAssetPlacement(keyboard.isShiftPressed ? -90 : 90);
            }
            return true;
          }
          // While placing an asset in 2D, never hijack R to cancel placement
          // and open a previously selected asset's pose editor.
          return true;
        }
        final asset = _activeAssets.where((a) => a.id == _selected).firstOrNull;
        if (asset != null) {
          _rotateAsset(asset, show3d: false);
          return true;
        }
      }
    }
    return false;
  }

  // A global hover route also sees excursions outside the canvas, where its
  // own Listener cannot receive hover. It changes cycle state, not selection.
  void _observeSelectionHover(PointerEvent event) {
    if (event is! PointerHoverEvent ||
        !_finite(event.position) ||
        !_finite(event.delta) ||
        _activePointer != null ||
        _navigationStart != null)
      return;
    final box = _paintKey.currentContext?.findRenderObject();
    if (box is! RenderBox || !box.hasSize) return;
    final at = box.globalToLocal(event.position);
    if (!_finite(at) || !_finite(_view.toPlan(at))) return;
    _pointerKind = event.kind;
    _selection.observeContext(_selectionContext);
    _selection.observePointer(at);
    if (_wallChainTool && _chain.anchor != null) {
      // Preview follows hover between segments (mouse/stylus). Native
      // snapping owns the winning point and guide, same as a live drag —
      // this is the input event, not build/paint, so the FFI call is fine.
      _wallStartPreview = null;
      _chainHoverScreen = at;
      _evaluateChainHover(at);
    } else if (_wallChainTool && _chain.anchor == null) {
      final insideCanvas =
          at.dx >= 0 &&
          at.dy >= 0 &&
          at.dx <= box.size.width &&
          at.dy <= box.size.height;
      if (!insideCanvas) {
        _lastCanvasHoverScreen = null;
        if (_wallStartPreview != null || _snapPreview != null) {
          setState(() {
            _wallStartPreview = null;
            _snapPreview = null;
          });
        }
      } else {
        _lastCanvasHoverScreen = at;
        _evaluateWallStartHover(at);
      }
    }
  }

  bool _isThreeDViewFocused() {
    final ctx = FocusManager.instance.primaryFocus?.context;
    if (ctx == null) return false;
    if (ctx.widget is ThreeDView) return true;
    return ctx.findAncestorWidgetOfExactType<ThreeDView>() != null;
  }

  void _evaluateWallStartHover(Offset screenAt) {
    if (!_wallChainTool || _chain.anchor != null || !_finite(screenAt)) return;
    final raw = _view.toPlan(screenAt);
    if (!_finite(raw)) return;
    final altHeld = HardwareKeyboard.instance.isAltPressed;
    final result = _queryNativeSnap(raw, altDisabled: altHeld);
    final nextStart = result?.point ?? raw;
    final nextSnap = (result != null && result.snapped)
        ? _SnapPreview(result.point, result.guide)
        : null;
    if (nextStart != _wallStartPreview || nextSnap != _snapPreview) {
      setState(() {
        _wallStartPreview = nextStart;
        _snapPreview = nextSnap;
      });
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) _cancelDrag();
  }

  Future<void> _open() async {
    try {
      final loader = widget.bridgeLoader;
      final bridge = loader != null ? loader() : await loadPlatformCore();
      if (!mounted) return;
      final abi = bridge.abiVersion();
      if (abi != expectedAbi) {
        setState(() {
          _loadError =
              'The bundled core reports ABI $abi; this build was '
              'written against $expectedAbi. Refusing to proceed.';
        });
        return;
      }
      setState(() {
        _bridge = bridge;
        _session = PlanSession(bridge);
        _abi = abi;
      });
      // Issue 0117: the config store holds the remembered active level the
      // FIRST refresh applies through `LevelViewState.reset`, so it must be
      // readable before that snapshot can resolve — the two load futures
      // would otherwise race, and a reopen could land on the elevation
      // default whenever the config lagged. A failed load still reaches here:
      // `_configReady` completes normally and behaves like an empty store.
      await _configReady;
      if (!mounted) return;
      await _newPlan(initial: true);
      _initialPlanReady = true;
      final authError = _serverSwitched
          ? null
          : startupAuthErrorMessage(_startupUri);
      if (authError != null && mounted) {
        setState(() => _setStatus(authError, isError: true));
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!mounted) return;
          ScaffoldMessenger.of(context)
              .showSnackBar(SnackBar(content: Text(authError)));
        });
      }
      unawaited(_runStartupAutoFlows());
    } on Object catch (e) {
      setState(() => _loadError = '$e');
    }
  }

  /// A version-7-shaped identifier.
  ///
  /// Hand-rolled rather than taken from a package, for the reason recorded in
  /// the pubspec: this spike's dependency ledger is empty and stays that way.
  /// Uniqueness within one session is all that is needed here.
  String _mintId() {
    _idSeq++;
    final ms = DateTime.now().millisecondsSinceEpoch & 0xFFFFFFFFFFFF;
    final rand = math.Random(_idSeq * 2654435761);
    String hex(int v, int digits) => v.toRadixString(16).padLeft(digits, '0');
    final timeHigh = hex((ms >> 16) & 0xFFFFFFFF, 8);
    final timeLow = hex(ms & 0xFFFF, 4);
    final verAndSeq = hex(0x7000 | (_idSeq & 0x0FFF), 4);
    final variant = hex(0x8000 | rand.nextInt(0x4000), 4);
    final tail =
        hex(rand.nextInt(0xFFFFFFFF), 8) + hex(rand.nextInt(0xFFFF), 4);
    return '$timeHigh-$timeLow-$verAndSeq-$variant-$tail';
  }

  /// Rasterises the painter and counts pixels that are not the background.
  ///
  /// `wallsPainted` proves `drawLine` was CALLED. It does not prove anything
  /// reached a raster: a zero-width stroke, a transparent colour or a
  /// degenerate transform all call `drawLine` and produce nothing. This runs
  /// the same painter with the same data through a real raster and counts
  /// what came out.
  Future<int> _rasterisedPixels() async {
    const width = 320;
    const height = 240;
    final recorder = PictureRecorder();
    final canvas = Canvas(recorder);
    PlanPainter(
      _walls,
      _derived,
      _selected,
      null,
      view: PlanViewport.fit(
        const Size(320, 240),
        PlanPainter.boundsOf(_walls, _derived),
      ),
      showGrid: false,
      units: _userConfig.unitSystem,
    ).paint(canvas, Size(width.toDouble(), height.toDouble()));
    final picture = recorder.endRecording();
    final image = await picture.toImage(width, height);
    final data = await image.toByteData(format: ImageByteFormat.rawRgba);
    picture.dispose();
    image.dispose();
    if (data == null) {
      return 0;
    }
    var lit = 0;
    final bytes = data.buffer.asUint8List();
    for (var i = 3; i < bytes.length; i += 4) {
      if (bytes[i] != 0) {
        lit++;
      }
    }
    return lit;
  }

  /// Sends one batch and returns the status code, refreshing the view.
  int _execute(Map<String, Object?> request, String what) {
    if (_blockEditWhileLiveSyncing()) return rejected;
    final bridge = _bridge;
    if (bridge == null || _handle == 0) {
      return invalidArgument;
    }
    try {
      final reply = bridge.execute(_handle, jsonEncode(request));
      if (reply.succeeded) {
        _setStatus('$what accepted', isError: false);
      } else {
        _setStatus(
          '$what refused: ${_describe(reply.code)} — ${_readableError(_lastError(bridge))}',
          isError: true,
        );
      }
      return reply.code;
    } finally {
      _refresh();
    }
  }

  String _lastError(DomowikCore bridge) {
    final text = bridge.lastError(_handle);
    if (text == null) return 'no detail (last_error failed)';
    return text.isEmpty ? 'no detail' : text;
  }

  Object? _assetRequest(Map<String, Object?> request) {
    final bridge = _bridge;
    if (bridge == null || _handle == 0) return null;
    final reply = bridge.assets(_handle, jsonEncode(request));
    if (!reply.succeeded) {
      _setStatus(
        'Asset action refused: ${_readableError(_lastError(bridge))}',
        isError: true,
      );
      return null;
    }
    return jsonDecode(reply.text!);
  }

  Object? _assetMutation(Map<String, Object?> request, String what) {
    if (_blockEditWhileLiveSyncing()) return null;
    if (!_acceptAssetPose()) return null;
    final result = _assetRequest(request);
    if (result != null) _setStatus('$what accepted', isError: false);
    _refresh();
    return result;
  }

  Future<void> _openPreferences() async {
    await _configReady;
    if (!mounted) return;
    await _fileAction(() async {
      final key = _planPreferencesKey;
      final previous = _userConfig.viewModeFor(key);
      final remembered = _userConfig.rememberedViewModes.containsKey(key);
      final server = _effectiveServer();
      final saved = await showDialog<bool>(
        context: context,
        barrierDismissible: false,
        builder: (_) => PreferencesDialog(
          store: _userConfig,
          documentKey: key,
          layoutName: _filePath?.split('/').last,
          currentViewMode: _viewMode,
          showServer: _serverConfigurable,
          serverOverride: serverUrlOverride(),
          // Unsaved online work is settled while its server is still in use.
          beforeServerChange: () async =>
              _hostedPlan == null || await _fileWorkflow.confirmLeaving(),
        ),
      );
      if (!mounted || saved != true) return false;
      if (_serverConfigurable && _effectiveServer() != server) {
        await _switchServer();
        if (!mounted) return false;
      }
      setState(() {
        final next = _userConfig.viewModeFor(key);
        // An unrelated preference must not reset a temporary view choice.
        if (next != previous ||
            remembered != _userConfig.rememberedViewModes.containsKey(key)) {
          _viewMode = next;
        }
      });
      return true;
    });
  }

  void _changeViewMode(String mode) {
    if (_fileActionPending || !planViewModes.containsKey(mode)) return;
    if (mode != '2d' && !_graphicsPolicy.allows3d) {
      setState(
        () => _setStatus(_graphicsPolicy.disabledReason!, isError: false),
      );
      return;
    }
    _cancelDrag();
    setState(() => _viewMode = mode);
    _rememberViewMode();
  }

  void _on3dUnavailable(String details) {
    if (!mounted || _web3dFailure != null) return;
    // Keep the requested mode and persisted preferences intact. The effective
    // policy now unmounts 3D and suppresses retries for this page's lifetime.
    setState(() {
      _web3dFailure = details;
      _safe2dBannerDismissed = false;
    });
  }

  void _rememberViewMode() {
    if (_benchmarking || !_graphicsPolicy.allows3d) return;
    final key = _planPreferencesKey;
    if (!_userConfig.rememberedViewModes.containsKey(key)) return;
    _userConfig.saveRememberedViewMode(key, _viewMode).catchError((
      Object error,
    ) {
      if (mounted && _planPreferencesKey == key) {
        setState(
          () => _setStatus('Could not remember view: $error', isError: true),
        );
      }
    });
  }

  void _changeRenderQualityMode(RenderQualityMode mode) {
    if (!_graphicsPolicy.allows3d || _userConfig.renderQualityMode == mode) {
      return;
    }
    unawaited(
      _userConfig
          .saveRenderQualityMode(mode)
          .then((_) {
            if (mounted) setState(() {});
          })
          .catchError((Object error) {
            if (mounted) {
              setState(
                () => _setStatus(
                  'Could not save 3D quality preference: $error',
                  isError: true,
                ),
              );
            }
          }),
    );
  }

  Future<Uint8List> _previewLibraryModel(LibraryModel model) async {
    final handle = _handle;
    if (model.parametricSpec case final spec?) {
      final core = _bridge;
      if (!mounted || core == null || _handle != handle) {
        throw StateError('The plan is no longer open');
      }
      final result = await core.assetsInBackground(handle, {
        'kind': 'thumbnail',
        'spec': spec,
      }) as Map<String, Object?>;
      return Uint8List.fromList((result['png'] as List).cast<int>());
    }
    if (model.catalog case final entry?) {
      return _catalogClient!.preview(entry);
    }
    final core = _bridge;
    if (!mounted || core == null || _handle != handle) {
      throw StateError('The plan is no longer open');
    }
    final result = await core.assetsInBackground(handle, {
      'kind': 'thumbnail',
      if (model.file != null) 'file': model.file,
      if (model.file != null && model.sourceDirectory != null)
        'sourceDirectory': model.sourceDirectory,
      if (model.file == null) 'digest': model.digest,
    }) as Map<String, Object?>;
    return Uint8List.fromList((result['png'] as List).cast<int>());
  }

  Future<void> _ensureDrawerCatalogDiscovered({bool force = false}) async {
    final client = _catalogClient;
    if (client == null) return;
    if (_drawerCatalogLoading || (_drawerCatalogLoaded && !force)) return;
    setState(() {
      _drawerCatalogLoading = true;
      _drawerCatalogError = null;
    });
    try {
      final entries = await client.discover();
      if (!mounted) return;
      setState(() {
        _drawerCatalogModels = [
          for (final entry in entries)
            LibraryModel(
              name: entry.name,
              digest: entry.digest,
              sourceDescription: entry.description,
              catalog: entry,
            ),
        ];
        _drawerCatalogLoaded = true;
      });
    } catch (_) {
      if (mounted) {
        setState(() {
          _drawerCatalogError = 'Online catalog unavailable. Uploads and embedded models still work.';
        });
      }
    } finally {
      if (mounted) setState(() => _drawerCatalogLoading = false);
    }
  }

  void _toggleMobilePanel(MobileStudioPanel panel) {
    final effective = _effectiveMobilePanel;
    if (effective == panel) {
      setState(() {
        _mobilePanel = MobileStudioPanel.none;
        if (panel == MobileStudioPanel.furnish) {
          _catalogDrawerOpen = false;
        }
      });
      return;
    }
    setState(() {
      _startCardDismissedForPlan = true;
      _mobilePanel = panel;
      _catalogDrawerOpen = panel == MobileStudioPanel.furnish;
    });
    if (panel == MobileStudioPanel.furnish) {
      _ensureDrawerCatalogDiscovered();
    }
  }

  MobileStudioPanel get _effectiveMobilePanel =>
      _mobilePanel != MobileStudioPanel.none
      ? _mobilePanel
      : (_catalogDrawerOpen
            ? MobileStudioPanel.furnish
            : MobileStudioPanel.none);

  void _openCatalogBucket(
    String bucketId, {
    bool toggle = false,
    bool focusSearch = false,
    bool clearSearch = false,
  }) {
    if (toggle &&
        _catalogDrawerOpen &&
        _catalogBucketId == bucketId &&
        _catalogSearchController.text.isEmpty) {
      setState(() {
        _catalogDrawerOpen = false;
        if (_mobilePanel == MobileStudioPanel.furnish) {
          _mobilePanel = MobileStudioPanel.none;
        }
      });
      return;
    }
    setState(() {
      _startCardDismissedForPlan = true;
      _catalogDrawerOpen = true;
      _mobilePanel = MobileStudioPanel.furnish;
      _catalogBucketId = bucketId;
      if (clearSearch && _catalogSearchController.text.isNotEmpty) {
        _catalogSearchController.clear();
      }
    });
    _ensureDrawerCatalogDiscovered();
    if (focusSearch) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _drawerSearchFocus.requestFocus();
      });
    }
  }

  Future<void> _armLibraryModel(
    LibraryModel model, {
    bool closeMobileSheet = false,
  }) async {
    if (_blockEditWhileLiveSyncing()) return;
    if (!_acceptAssetPose()) return;
    _cancelDrag();
    final handle = _handle;
    var selected = AssetChoice(model);
    if (model.catalog case final entry?) {
      final alreadyEmbedded = _embeddedModels.any(
        (m) => m.digest == entry.digest,
      );
      if (alreadyEmbedded) {
        selected = AssetChoice(
          LibraryModel(name: entry.name, digest: entry.digest, catalog: entry),
        );
      } else if (_catalogClient != null &&
          hasTrustworthyModelDimensions(entry.dimensionsMm)) {
        // Nonblocking arm: measured catalog models arm immediately and
        // prefetch/import asynchronously so placement never stalls the UI.
        selected = AssetChoice(
          LibraryModel(name: entry.name, digest: entry.digest, catalog: entry),
        );
        unawaited(_enqueueCatalogModelHydration(entry, affectsSave: false));
      } else {
        final imported = await _fileAction(() async {
          _setStatus('Downloading ${entry.name}…', isError: false);
          try {
            final bytes = await _catalogClient!.download(entry);
            if (!mounted || _handle != handle) return false;
            final core = _bridge!;
            final reply = core.importModel(
              handle,
              'Domowik catalog (Apache-2.0)/${entry.name}.glb',
              bytes,
            );
            if (!reply.succeeded) {
              throw CoreException(reply.code, _lastError(core));
            }
            final result = jsonDecode(reply.text!) as Map<String, Object?>;
            if (result['digest'] != entry.digest) {
              throw StateError('Imported catalog digest changed');
            }
            _refresh();
            selected = AssetChoice(
              LibraryModel(
                name: entry.name,
                digest: entry.digest,
                catalog: entry,
              ),
            );
            return true;
          } catch (_) {
            if (mounted) {
              setState(
                () => _setStatus(
                  'Could not add ${entry.name} from the catalog. Try again.',
                  isError: true,
                ),
              );
            }
            return false;
          }
        });
        if (!imported || !mounted || _handle != handle) return;
      }
    }
    final recentKey = selected.model.selectionKey;
    setState(() {
      _startCardDismissedForPlan = true;
      _clearRoomPlacement();
      _resetAssetPlacementOptions();
      _assetChoice = selected;
      _placing = 'asset';
      _wallChainTool = false;
      if (closeMobileSheet) {
        _mobilePanel = MobileStudioPanel.none;
        _catalogDrawerOpen = false;
      }
      _hoverCursor = SystemMouseCursors.basic;
      _recentAssetDigests.remove(recentKey);
      _recentAssetDigests.insert(0, recentKey);
      if (_recentAssetDigests.length > 8) {
        _recentAssetDigests.removeRange(8, _recentAssetDigests.length);
      }
    });
    _resolveArmedAssetDimensions(selected.model);
    if (_effectiveViewMode == '3d') {
      _threeDKey.currentState?.requestFocus();
    } else {
      _canvasFocus.requestFocus();
    }
  }

  void _resetAssetPlacementOptions() {
    _assetPlaceWallMount = false;
    _assetPlaceRotationDeg = 0.0;
    _assetPlaceDimensionsMm = null;
    _assetPlaceDimensionsGen++;
  }

  void _cancelAssetPlacement() {
    if (_placing != 'asset' && _assetChoice == null) return;
    setState(() {
      _placing = null;
      _assetChoice = null;
      _resetAssetPlacementOptions();
    });
  }

  void _rotateAssetPlacement(double deltaDeg) {
    setState(() {
      _assetPlaceRotationDeg = (_assetPlaceRotationDeg + deltaDeg) % 360.0;
      if (_assetPlaceRotationDeg < 0) _assetPlaceRotationDeg += 360.0;
    });
  }

  void _resolveArmedAssetDimensions(LibraryModel model) {
    final parametricDims = model.parametricDimensionsMm;
    if (parametricDims != null && parametricDims.length >= 3) {
      setState(() {
        _assetPlaceDimensionsMm = [
          parametricDims[0].toDouble(),
          parametricDims[1].toDouble(),
          parametricDims[2].toDouble(),
        ];
      });
      return;
    }
    final catalogDims = model.catalog?.dimensionsMm;
    if (catalogDims != null && catalogDims.length >= 3) {
      setState(() {
        _assetPlaceDimensionsMm = [
          catalogDims[0].toDouble(),
          catalogDims[1].toDouble(),
          catalogDims[2].toDouble(),
        ];
      });
      return;
    }
    final digest = model.digest;
    final file = model.file;
    final core = _bridge;
    final handle = _handle;
    if ((digest == null && file == null) || core == null || handle == 0) return;
    final request = <String, Object?>{
      'kind': 'size',
      if (digest != null) 'digest': digest,
      if (digest == null && file != null) 'file': file,
      if (digest == null && file != null && model.sourceDirectory != null)
        'sourceDirectory': model.sourceDirectory,
    };
    final gen = _assetPlaceDimensionsGen;
    unawaited(() async {
      try {
        final raw = await core.assetsInBackground(handle, request);
        if (!mounted ||
            _handle != handle ||
            gen != _assetPlaceDimensionsGen ||
            raw is! Map<String, Object?>) {
          return;
        }
        final dims = (raw['dimensionsMm'] as List?)?.cast<num>();
        if (dims == null || dims.length < 3) return;
        final values = [
          dims[0].toDouble(),
          dims[1].toDouble(),
          dims[2].toDouble(),
        ];
        if (values.any((v) => !v.isFinite || v <= 0)) return;
        setState(() => _assetPlaceDimensionsMm = values);
      } catch (_) {
        // Preview dimensions are optional; placement measures bytes on commit.
      }
    }());
  }

  ThreeDPlacementSpec? get _threeDPlacementSpec {
    if (_placing != 'asset' ||
        _activePointer != null ||
        _fileActionPending ||
        _levelId == null) {
      return null;
    }
    final choice = _assetChoice;
    if (choice == null) return null;
    final catalog = choice.model.catalog;
    final archetype = choice.model.parametricArchetype;
    String? defaultAttachment = catalog?.defaultAttachment;
    double? defaultElevationMm = catalog?.defaultElevationMm?.toDouble();
    final pSpec = choice.model.parametricSpec;
    if (defaultAttachment == null && pSpec != null) {
      if (archetype == 'rug') {
        defaultAttachment = 'floorSurface';
      } else if (archetype == 'curtain' ||
          archetype == 'wall-decor' ||
          archetype == 'light-switch' ||
          archetype == 'receptacle') {
        defaultAttachment = 'wall';
      } else if ((archetype == 'kitchen-cabinet' &&
              pSpec['variant'] == 'upper') ||
          (archetype == 'corner-cabinet' && pSpec['mount'] == 'upper')) {
        defaultAttachment = 'wall';
        defaultElevationMm ??= 1450.0;
      }
    }
    final parametricDims = choice.model.parametricDimensionsMm;
    final dims =
        _assetPlaceDimensionsMm ??
        (parametricDims != null && parametricDims.length >= 3
            ? [
                parametricDims[0].toDouble(),
                parametricDims[1].toDouble(),
                parametricDims[2].toDouble(),
              ]
            : (catalog != null && catalog.dimensionsMm.length >= 3
                  ? [
                      catalog.dimensionsMm[0].toDouble(),
                      catalog.dimensionsMm[1].toDouble(),
                      catalog.dimensionsMm[2].toDouble(),
                    ]
                  : null));
    return ThreeDPlacementSpec(
      name: choice.model.name,
      activeLevelId: _levelId!,
      digest: choice.model.digest,
      parametricSpec: choice.model.parametricSpec,
      defaultAttachment: defaultAttachment,
      defaultElevationMm: defaultElevationMm,
      wallMount: _assetPlaceWallMount,
      rotationDeg: _assetPlaceRotationDeg,
      dimensionsMm: dims,
      canToggleWallMount:
          defaultAttachment != 'wall' &&
          defaultAttachment != 'ceiling' &&
          defaultAttachment != 'floorSurface',
    );
  }

  void _setChordPrefix(ChordPrefix? prefix) {
    _chordTimer?.cancel();
    if (_activeChord != prefix) {
      setState(() => _activeChord = prefix);
    }
    if (prefix != null) {
      _chordTimer = Timer(const Duration(seconds: 3), () {
        if (mounted && _activeChord != null) {
          setState(() => _activeChord = null);
        }
      });
    }
  }

  void _activateSelectTool() {
    if (!_acceptAssetPose()) return;
    _cancelDrag();
    setState(() {
      _clearRoomPlacement();
      _wallChainTool = false;
      _chain.clear();
      _placing = null;
      _assetChoice = null;
      _resetAssetPlacementOptions();
      _mobilePanel = MobileStudioPanel.none;
      _openingPlacementPreview = null;
      _wallStartPreview = null;
      _snapPreview = null;
      _hoverCursor = SystemMouseCursors.basic;
    });
    _canvasFocus.requestFocus();
  }

  void _activateDoorTool({String? mechanism}) {
    if (_hostedReloadInFlight) return;
    if (_isLiveSyncActive) {
      unawaited(_resumeFromLiveSync(triggeredByEdit: true));
    }
    if (!_acceptAssetPose()) return;
    _cancelDrag();
    setState(() {
      _startCardDismissedForPlan = true;
      _clearRoomPlacement();
      _wallChainTool = false;
      _chain.clear();
      if (mechanism != null) _doorMechanism = mechanism;
      _placing = 'door';
      _catalogDrawerOpen = false;
      _mobilePanel = MobileStudioPanel.none;
      _wallStartPreview = null;
      _snapPreview = null;
      _hoverCursor = SystemMouseCursors.basic;
      _openingPlacementPreview = _hoverPlanMm == null
          ? null
          : _computeOpeningPlacementPreview(_hoverPlanMm!);
      _hoverOnOpeningHost = _openingPlacementPreview?.onWall ?? false;
    });
    _canvasFocus.requestFocus();
  }

  void _activateWindowTool({String? mechanism}) {
    if (_hostedReloadInFlight) return;
    if (_isLiveSyncActive) {
      unawaited(_resumeFromLiveSync(triggeredByEdit: true));
    }
    if (!_acceptAssetPose()) return;
    _cancelDrag();
    setState(() {
      _startCardDismissedForPlan = true;
      _clearRoomPlacement();
      _wallChainTool = false;
      _chain.clear();
      if (mechanism != null) _windowMechanism = mechanism;
      _placing = 'window';
      _catalogDrawerOpen = false;
      _mobilePanel = MobileStudioPanel.none;
      _wallStartPreview = null;
      _snapPreview = null;
      _hoverCursor = SystemMouseCursors.basic;
      _openingPlacementPreview = _hoverPlanMm == null
          ? null
          : _computeOpeningPlacementPreview(_hoverPlanMm!);
      _hoverOnOpeningHost = _openingPlacementPreview?.onWall ?? false;
    });
    _canvasFocus.requestFocus();
  }

  void _activateStairsTool() {
    if (!_canAddStairs) {
      setState(
        () => _setStatus(
          'Add a level below this floor before drawing stairs',
          isError: false,
        ),
      );
      return;
    }
    if (_hostedReloadInFlight) return;
    if (_isLiveSyncActive) {
      unawaited(_resumeFromLiveSync(triggeredByEdit: true));
    }
    if (!_acceptAssetPose()) return;
    _cancelDrag();
    setState(() {
      _startCardDismissedForPlan = true;
      _clearRoomPlacement();
      _wallChainTool = false;
      _chain.clear();
      _placing = 'staircase';
      _catalogDrawerOpen = false;
      _mobilePanel = MobileStudioPanel.none;
      _hoverCursor = SystemMouseCursors.basic;
    });
    _canvasFocus.requestFocus();
  }

  void _dispatchToolShortcut(ToolShortcutAction action) {
    switch (action.kind) {
      case ToolShortcutKind.select:
        _activateSelectTool();
      case ToolShortcutKind.buildWalls:
        setState(() => _catalogDrawerOpen = false);
        _activateWallDrawingTool();
      case ToolShortcutKind.buildDoors:
        _activateDoorTool();
      case ToolShortcutKind.buildWindows:
        _activateWindowTool();
      case ToolShortcutKind.buildStairs:
        _activateStairsTool();
      case ToolShortcutKind.buildScanRoom:
        if (_canScanFromPhotos) {
          _startRoomScan();
        } else if (widget.roomFragmentPicker != null ||
            roomFragmentImportAvailable ||
            _hostedRoomDraftClient != null) {
          _onRoomToolPressed();
        }
      case ToolShortcutKind.furnishBucket:
        _openCatalogBucket(action.bucketId ?? 'all', clearSearch: true);
      case ToolShortcutKind.furnishSearch:
        _openCatalogBucket('all', focusSearch: true);
    }
  }

  String get _activeRailTool {
    if (_wallChainTool) return 'wall';
    return _placing ?? 'select';
  }

  Future<void> _openAssetLibrary({
    String? initialSearch,
    bool autofocusSearch = false,
  }) async {
    if (!_acceptAssetPose()) return;
    await _configReady;
    if (!mounted) return;
    _cancelDrag();
    final handle = _handle;
    final choice = await showDialog<AssetChoice>(
      context: context,
      builder: (_) => AssetLibraryDialog(
        directories: _libraryDirectories,
        embedded: _embeddedModels,
        initialView: _userConfig.assetLibraryView,
        initialSearch: initialSearch,
        autofocusSearch: autofocusSearch,
        onViewChanged: (view) async {
          try {
            await _userConfig.saveAssetLibraryView(view);
          } catch (e) {
            if (mounted)
              setState(
                () => _setStatus(
                  'Could not remember asset view: $e',
                  isError: true,
                ),
              );
          }
        },
        onPreview: (model) async {
          if (model.catalog case final entry?) {
            return _catalogClient!.preview(entry);
          }
          final core = _bridge;
          if (!mounted || core == null || _handle != handle) {
            throw StateError('The plan is no longer open');
          }
          final result = await core.assetsInBackground(handle, {
            'kind': 'thumbnail',
            if (model.file != null) 'file': model.file,
            if (model.file != null && model.sourceDirectory != null)
              'sourceDirectory': model.sourceDirectory,
            if (model.file == null) 'digest': model.digest,
          }) as Map<String, Object?>;
          return Uint8List.fromList((result['png'] as List).cast<int>());
        },
        onUpload: _modelUploads ? () => _uploadModel(handle) : null,
        onUploadDirectory: modelDirectoryImportAvailable
            ? () => _uploadModelDirectory(handle)
            : null,
        directoriesAvailable: !_modelUploads,
        onDiscover: _catalogClient == null
            ? null
            : () async => [
                for (final entry in await _catalogClient.discover())
                  LibraryModel(
                    name: entry.name,
                    digest: entry.digest,
                    sourceDescription: entry.description,
                    catalog: entry,
                  ),
              ],
        onAttach: (directory) async {
          if (_handle != handle) return null;
          final path = await hostResolveDirectory(directory);
          if (path == null) return null;
          await _userConfig.saveDirectories([
            ..._userConfig.assetDirectories,
            path,
          ]);
          if (!mounted || _handle != handle) return null;
          setState(
            () => _setStatus(
              'Asset directory remembered in user configuration',
              isError: false,
            ),
          );
          return _libraryDirectories;
        },
        onReplace: (previous, directory) async {
          if (_handle != handle) return null;
          final path = await hostResolveDirectory(directory);
          if (path == null) return null;
          if (_assetDirectories.contains(previous)) {
            final result = _assetMutation({
              'kind': 'replaceDirectory',
              'previousDirectory': previous,
              'directory': path,
            }, 'Change asset directory');
            if (result == null) return null;
          }
          await _userConfig.saveDirectories([
            for (final p in _userConfig.assetDirectories)
              if (p != previous) p,
            path,
          ]);
          if (!mounted || _handle != handle) return null;
          setState(() {});
          return _libraryDirectories;
        },
      ),
    );
    if (!mounted || _handle != handle || choice == null) return;
    var selected = choice;
    if (choice.model.catalog case final entry?) {
      final alreadyEmbedded = _embeddedModels.any(
        (m) => m.digest == entry.digest,
      );
      if (alreadyEmbedded) {
        selected = AssetChoice(
          LibraryModel(name: entry.name, digest: entry.digest, catalog: entry),
        );
      } else if (_catalogClient != null &&
          hasTrustworthyModelDimensions(entry.dimensionsMm)) {
        selected = AssetChoice(
          LibraryModel(name: entry.name, digest: entry.digest, catalog: entry),
        );
        unawaited(_enqueueCatalogModelHydration(entry, affectsSave: false));
      } else {
        final imported = await _fileAction(() async {
          _setStatus('Downloading ${entry.name}…', isError: false);
          try {
            final bytes = await _catalogClient!.download(entry);
            if (!mounted || _handle != handle) return false;
            final core = _bridge!;
            final reply = core.importModel(
              handle,
              'Domowik catalog (Apache-2.0)/${entry.name}.glb',
              bytes,
            );
            if (!reply.succeeded)
              throw CoreException(reply.code, _lastError(core));
            final result = jsonDecode(reply.text!) as Map<String, Object?>;
            if (result['digest'] != entry.digest)
              throw StateError('Imported catalog digest changed');
            _refresh();
            selected = AssetChoice(
              LibraryModel(
                name: entry.name,
                digest: entry.digest,
                catalog: entry,
              ),
            );
            return true;
          } catch (_) {
            if (mounted)
              setState(
                () => _setStatus(
                  'Could not add ${entry.name} from the catalog. Reopen Furniture to retry.',
                  isError: true,
                ),
              );
            return false;
          }
        });
        if (!imported || !mounted || _handle != handle) return;
      }
    }
    setState(() {
      _startCardDismissedForPlan = true;
      _clearRoomPlacement();
      _resetAssetPlacementOptions();
      _assetChoice = selected;
      _placing = 'asset';
      _wallChainTool = false;
      _mobilePanel = MobileStudioPanel.none;
      _catalogDrawerOpen = false;
      _hoverCursor = SystemMouseCursors.basic;
    });
    _resolveArmedAssetDimensions(selected.model);
    if (_effectiveViewMode == '3d') {
      _threeDKey.currentState?.requestFocus();
    } else {
      _canvasFocus.requestFocus();
    }
  }

  /// Embeds a model file the user picks (browser hosts, issue 0088) and
  /// returns the plan's embedded models, or null if nothing was added.
  bool get _modelUploads => widget.modelUploads ?? !hostHasFilesystem;

  Future<void> _quickImportModel({bool closeMobileSheet = false}) async {
    final handle = _handle;
    if (closeMobileSheet) {
      setState(() {
        _mobilePanel = MobileStudioPanel.none;
        _catalogDrawerOpen = false;
      });
    }
    if (!_modelUploads) {
      if (modelDirectoryImportAvailable) {
        await _uploadModelDirectory(handle);
      } else {
        await _openAssetLibrary();
      }
      return;
    }
    try {
      final picked = await (widget.modelPicker ?? pickModelFile)();
      final core = _bridge;
      if (picked == null || core == null || !mounted || _handle != handle) {
        return;
      }
      final (name, bytes) = picked;
      final preflight = modelImportSizePreflightWarning(name, bytes.length);
      final reply = core.importModel(handle, name, bytes);
      if (!reply.succeeded) {
        throw CoreException(reply.code, _lastError(core));
      }
      final importedDigest =
          (jsonDecode(reply.text!) as Map<String, Object?>)['digest']
              as String?;
      _refresh();
      if (!mounted || _embeddedModels.isEmpty) return;
      final target = importedDigest == null
          ? _embeddedModels.last
          : _embeddedModels.firstWhere(
              (m) => m.digest == importedDigest,
              orElse: () => _embeddedModels.last,
            );
      await _armLibraryModel(target, closeMobileSheet: closeMobileSheet);
      if (mounted && preflight != null) {
        setState(() => _setStatus(preflight, isError: false));
      }
    } catch (e) {
      if (mounted) {
        setState(
          () => _setStatus('Could not import 3D model: $e', isError: true),
        );
      }
    }
  }

  @visibleForTesting
  bool canAcceptModelDropAtForTest(Offset clientPosition) =>
      _captureModelDropTarget(clientPosition) != null;

  ({int handle, String levelId, Offset planPoint})? _captureModelDropTarget(
    Offset clientPosition,
  ) {
    if (!mounted ||
        _bridge == null ||
        _hostedReloadInFlight ||
        _isLiveSyncActive ||
        _effectiveViewMode == '3d' ||
        _viewMode == '3d') {
      return null;
    }
    if (ModalRoute.of(context)?.isCurrent != true) return null;
    final box = _paintKey.currentContext?.findRenderObject() as RenderBox?;
    if (box == null || !box.hasSize || !box.attached) return null;
    final local = box.globalToLocal(clientPosition);
    if (local.dx < 0 ||
        local.dy < 0 ||
        local.dx > box.size.width ||
        local.dy > box.size.height) {
      return null;
    }
    final levelId = _levelId;
    if (levelId == null) return null;
    final planPt = _view.toPlan(local);
    if (!_finite(planPt)) return null;
    return (handle: _handle, levelId: levelId, planPoint: planPt);
  }

  /// Imports a 3D model dropped onto the active 2D canvas, placing it at the
  /// synchronously captured plan point only if the same plan and floor are
  /// still active after file bytes finish loading.
  Future<void> _handleDroppedModel(DroppedModelFile dropped) async {
    final target =
        dropped.dropContext
            as ({int handle, String levelId, Offset planPoint})? ??
        (dropped.clientPosition != null
            ? _captureModelDropTarget(dropped.clientPosition!)
            : null);
    final core = _bridge;
    if (target == null ||
        core == null ||
        !mounted ||
        _blockEditWhileLiveSyncing() ||
        _handle != target.handle ||
        _levelId != target.levelId) {
      return;
    }
    if (!isSupportedModelFileName(dropped.name)) {
      setState(
        () => _setStatus(
          'Unsupported file "${dropped.name}". Drop .glb, .usd/.usdz, .obj, or .zip.',
          isError: true,
        ),
      );
      return;
    }
    final preflight = modelImportSizePreflightWarning(
      dropped.name,
      dropped.bytes.length,
      placed: true,
    );
    try {
      final reply = core.importModel(
        target.handle,
        dropped.name,
        dropped.bytes,
      );
      if (!reply.succeeded) {
        throw CoreException(reply.code, _lastError(core));
      }
      final importedDigest =
          (jsonDecode(reply.text!) as Map<String, Object?>)['digest']
              as String?;
      _refresh();
      if (!mounted ||
          _handle != target.handle ||
          _levelId != target.levelId ||
          _embeddedModels.isEmpty) {
        return;
      }
      final model = importedDigest == null
          ? _embeddedModels.last
          : _embeddedModels.firstWhere(
              (m) => m.digest == importedDigest,
              orElse: () => _embeddedModels.last,
            );
      final placed = await _placeChosenAsset(
        AssetChoice(model),
        target.planPoint,
      );
      if (placed && mounted && preflight != null) {
        setState(() => _setStatus(preflight, isError: false));
      }
    } catch (e) {
      if (mounted) {
        setState(
          () =>
              _setStatus('Could not import ${dropped.name}: $e', isError: true),
        );
      }
    }
  }

  Future<List<LibraryModel>?> _uploadModel(int handle) async {
    final picked = await (widget.modelPicker ?? pickModelFile)();
    final core = _bridge;
    if (picked == null || core == null || !mounted || _handle != handle) {
      return null;
    }
    final (name, bytes) = picked;
    final preflight = modelImportSizePreflightWarning(name, bytes.length);
    final reply = core.importModel(handle, name, bytes);
    if (!reply.succeeded) {
      throw CoreException(reply.code, _lastError(core));
    }
    _refresh();
    if (mounted && preflight != null) {
      setState(() => _setStatus(preflight, isError: false));
    }
    return _embeddedModels;
  }

  /// Embeds every supported file from a selected model directory, one file at a
  /// time so the whole directory's bytes are never held in memory together.
  Future<AssetDirectoryImport?> _uploadModelDirectory(int handle) async {
    final selection =
        await (widget.modelDirectoryPicker ?? pickModelDirectory)();
    final core = _bridge;
    if (selection == null || core == null || !mounted || _handle != handle) {
      return null;
    }

    setState(
      () => _setStatus(
        'Importing models from the selected folder…',
        isError: false,
      ),
    );
    final diagnostics = [...selection.diagnostics];
    var imported = 0;
    var failed = 0;
    var selected = 0;
    try {
      await for (final file in selection.files) {
        selected++;
        if (!mounted || _handle != handle) return null;
        try {
          final bytes = await file.readBytes();
          if (!mounted || _handle != handle) return null;
          final reply = core.importModel(
            handle,
            file.sourcePath ?? file.name,
            bytes,
          );
          if (!reply.succeeded) {
            throw CoreException(reply.code, _lastError(core));
          }
          imported++;
        } catch (e) {
          failed++;
          if (failed <= 5) diagnostics.add('Could not import ${file.name}: $e');
        }
      }
    } catch (e) {
      failed++;
      diagnostics.add('Could not finish reading the selected folder: $e');
    }

    if (!mounted || _handle != handle) return null;
    if (selected == 0) {
      diagnostics.insert(
        0,
        'No supported GLB, OBJ, ZIP or USD files were found.',
      );
    }
    if (failed > 5) {
      diagnostics.add('${failed - 5} additional model imports failed.');
    }

    _refresh();
    setState(() {
      _setStatus(
        imported == 0
            ? 'No models were imported${failed == 0 ? '' : '; $failed failed'}'
            : 'Imported $imported model${imported == 1 ? '' : 's'}'
                  '${failed == 0 ? '' : '; $failed failed'}',
        isError: imported == 0 && failed > 0,
      );
    });
    return AssetDirectoryImport(_embeddedModels, diagnostics);
  }

  bool _placeAssetAt(Offset at) {
    if (_placing != 'asset') return false;
    final choice = _assetChoice;
    if (choice == null || _levelId == null) return true;
    _placeChosenAsset(choice, at);
    return true;
  }

  void _onRoomCommitPulseTick() {
    final pulse = _roomCommitPulse;
    if (!mounted || pulse == null) return;
    setState(() {
      _roomCommitPulse = pulse.copyWithProgress(
        _roomCommitPulseController.value,
      );
    });
  }

  void _onRoomCommitPulseStatus(AnimationStatus status) {
    if (status == AnimationStatus.completed ||
        status == AnimationStatus.dismissed) {
      if (mounted && _roomCommitPulse != null) {
        setState(() => _roomCommitPulse = null);
      }
    }
  }

  void _clearRoomCommitPulse() {
    if (_roomCommitPulseController.isAnimating) {
      _roomCommitPulseController.stop(canceled: true);
    }
    _roomCommitPulse = null;
  }

  void _startRoomCommitPulse(RoomPreviewState preview) {
    _clearRoomCommitPulse();
    if (!mounted || (MediaQuery.maybeDisableAnimationsOf(context) ?? false)) {
      return;
    }
    final pulse = RoomCommitPulse.fromCommittedPreview(preview);
    if (pulse == null) return;
    _roomCommitPulse = pulse;
    _roomCommitPulseController.forward(from: 0.0);
  }

  void _clearRoomPlacement({bool committed = false}) {
    final activeKey = _activeRoomHydrationKey;
    _activeRoomHydrationKey = null;
    if (!committed && activeKey != null) {
      _assetHydration.cancel(activeKey);
    }
    _roomPlacementGen++;
    _clearRoomCommitPulse();
    _roomFragment = null;
    _roomPreview = null;
    _paintedRoomPreview = null;
    _roomPreviewRevision = -1;
    _roomRotationDeg = 0.0;
    _roomCursorMm = null;
    _roomHoverScreen = null;
    _roomPendingHoverMm = null;
    _roomPreviewScheduled = false;
    if (_placing == 'room') _placing = null;
  }

  /// Installs [next] as the active room preview and marks it as visibly painted
  /// only after the current frame finishes painting, so pointer confirmation
  /// never commits an unpainted ghost.
  void _installRoomPreview(RoomPreviewState? next) {
    _roomPreview = next;
    _roomPreviewRevision = next == null ? -1 : _documentRevision;
    if (next == null) {
      _paintedRoomPreview = null;
      return;
    }
    final gen = _roomPlacementGen;
    final handle = _handle;
    final levelId = _levelId;
    final rev = _documentRevision;
    SchedulerBinding.instance.addPostFrameCallback((_) {
      if (!mounted ||
          !identical(_roomPreview, next) ||
          gen != _roomPlacementGen ||
          _handle != handle ||
          _levelId != levelId ||
          _documentRevision != rev) {
        return;
      }
      _paintedRoomPreview = next;
    });
    SchedulerBinding.instance.scheduleFrame();
  }

  Future<void> _importRoomFragment() async {
    if (!_acceptAssetPose()) return;
    final core = _bridge;
    final handle = _handle;
    final levelId = _levelId;
    if (core == null || levelId == null) return;
    final gen = ++_roomPlacementGen;
    final picker = widget.roomFragmentPicker ?? pickRoomFragmentFile;
    try {
      final picked = await picker();
      if (!mounted ||
          picked == null ||
          gen != _roomPlacementGen ||
          _handle != handle ||
          _levelId != levelId) {
        return;
      }
      final (fileName, bytes) = picked;
      final fragment = RoomFragmentSource.parseBytes(fileName, bytes);
      if (!mounted ||
          gen != _roomPlacementGen ||
          _handle != handle ||
          _levelId != levelId) {
        return;
      }
      if (_beginRoomPlacement(fragment)) {
        _startRoomFragmentModelHydration(fragment);
      }
    } on FormatException catch (e) {
      if (mounted &&
          gen == _roomPlacementGen &&
          _handle == handle &&
          _levelId == levelId) {
        setState(
          () =>
              _setStatus('Invalid room fragment: ${e.message}', isError: true),
        );
      }
    } catch (e) {
      if (mounted &&
          gen == _roomPlacementGen &&
          _handle == handle &&
          _levelId == levelId) {
        setState(
          () => _setStatus('Could not import room fragment: $e', isError: true),
        );
      }
    }
  }

  /// Hydrates a RoomFragment's external item models asynchronously after
  /// interactive preview has already started so local geometry previews
  /// immediately without blocking on catalog/hosted network downloads.
  void _startRoomFragmentModelHydration(
    RoomFragmentSource fragment, {
    (HostedRoomDraftClient, AccountSession, String)? draft,
  }) {
    final handle = _handle;
    final roomGen = _roomPlacementGen;
    if (handle == 0 || fragment.itemCount == 0) return;
    final key = 'room-fragment:$roomGen';
    _activeRoomHydrationKey = key;
    unawaited(
      _assetHydration.enqueue<RoomFragmentSource>(
        key: key,
        label: fragment.name,
        planHandle: handle,
        affectsSave: false,
        load: (token) => _withRoomModels(fragment, draft: draft),
        onLoaded: (hydrated, instanceIds, token) {
          if (!mounted || token.isCancelled || _handle != handle) {
            return VisualResourceState.proxy;
          }
          if (_placing == 'room' && _roomPlacementGen == roomGen) {
            setState(() {
              _roomFragment = hydrated;
            });
            return VisualResourceState.interactive;
          }
          final pendingCommitted = _pendingRoomCommitHydrations.remove(roomGen);
          if (pendingCommitted != null &&
              pendingCommitted.isNotEmpty &&
              hydrated.models.isNotEmpty) {
            _hydrateCommittedRoomPlaceholders(
              handle: handle,
              hydrated: hydrated,
              placeholders: pendingCommitted,
            );
          }
          return VisualResourceState.interactive;
        },
      ),
    );
  }

  /// Hydrates placeholder boxes that landed from an early RoomFragment commit
  /// once the fragment's background model fetches finish.
  void _hydrateCommittedRoomPlaceholders({
    required int handle,
    required RoomFragmentSource hydrated,
    required List<({String instanceId, String name, String? digest})>
    placeholders,
  }) {
    final core = _bridge;
    if (core == null || _handle != handle) return;
    final importedDigests = <String>{
      for (final m in _embeddedModels)
        if (m.digest != null) m.digest!,
    };
    var changed = false;
    for (final entry in hydrated.models.entries) {
      if (importedDigests.contains(entry.key)) continue;
      final itemName = placeholders
          .where((p) => p.digest == entry.key)
          .firstOrNull
          ?.name;
      final reply = core.importModel(
        handle,
        '${itemName ?? 'Room item'}.glb',
        entry.value,
      );
      if (reply.succeeded) {
        importedDigests.add(entry.key);
        changed = true;
      }
    }
    for (final item in placeholders) {
      var digest = item.digest;
      if (digest == null && hydrated.json['items'] is List) {
        for (final raw in hydrated.json['items'] as List) {
          if (raw is Map &&
              raw['name'] == item.name &&
              raw['digest'] is String &&
              raw['digest'] != placeholderModelDigest) {
            digest = raw['digest'] as String;
            break;
          }
        }
      }
      if (digest == null || !importedDigests.contains(digest)) continue;
      final current = _assetInstances
          .where((a) => a.id == item.instanceId && a.isPlaceholder)
          .firstOrNull;
      if (current == null) continue;
      final reply = core.assets(
        handle,
        jsonEncode({
          'kind': 'replaceSource',
          'instanceId': item.instanceId,
          'targetKind': 'model',
          'digest': digest,
          'sizing': 'keepCurrent',
        }),
      );
      if (reply.succeeded) {
        changed = true;
      }
    }
    if (changed) {
      _refresh();
    }
  }

  /// [fragment] with the item models it names: from the hosted [draft]
  /// first, then from the catalog on a 404 (local files: catalog only).
  /// Models nobody supplies are placed as boxes by the core.
  Future<RoomFragmentSource> _withRoomModels(
    RoomFragmentSource fragment, {
    (HostedRoomDraftClient, AccountSession, String)? draft,
  }) async {
    var resolved = fragment;
    Map<String, CatalogModel>? catalogByDigest;
    final catalogClient = _catalogClient;
    if (catalogClient != null) {
      try {
        final entries = await catalogClient.discover();
        final digestById = <String, String>{
          for (final entry in entries) entry.id: entry.digest,
        };
        catalogByDigest = <String, CatalogModel>{
          for (final entry in entries) entry.digest: entry,
        };
        // Hydrate catalogId-only static items (e.g. floor-lamp, potted-houseplant)
        // with their catalog digest so they download real GLBs instead of landing
        // as placeholder boxes, while leaving parametric-convertible items alone.
        resolved = fragment.withResolvedCatalogDigests(
          digestById,
          skip: isRoomFragmentItemConvertibleToParametric,
        );
      } on Object {
        // Offline or catalog unavailable; proceed with fragment digests only.
      }
    }
    // Skip downloading GLBs for recognized first-party catalog items that
    // `_commitRoomPreview` (`preferParametric: true`) will convert to native
    // parametric furniture, preserving the 8 MiB / 30 s budget for private GLBs.
    final digests = resolved.modelDigestsExcluding(
      isRoomFragmentItemConvertibleToParametric,
    );
    if (digests.isEmpty) return resolved;
    Future<Uint8List?> Function(String hex)? hosted;
    if (draft case (
      final HostedRoomDraftAssetClient client,
      final session,
      final draftId,
    )) {
      hosted = (hex) => client.getRoomDraftAsset(session, draftId, hex);
    }
    final models = await fetchRoomModels(
      digests,
      hosted: hosted,
      catalog: catalogClient == null
          ? null
          : (digest) async {
              final entry = catalogByDigest?[digest];
              if (entry != null) return catalogClient.download(entry);
              return _catalogModel(digest);
            },
    );
    return resolved.withModels(models);
  }

  /// The catalog model whose digest is [digest], downloaded and checked the
  /// way the Furniture picker does; null when the catalog has none.
  Future<Uint8List?> _catalogModel(String digest) async {
    final client = _catalogClient;
    if (client == null) return null;
    for (final entry in await client.discover()) {
      if (entry.digest == digest) return client.download(entry);
    }
    return null;
  }

  List<DoorwayHintTarget> _doorwayHintTargets({
    Set<String> newlyCreatedOpeningIds = const {},
  }) {
    final wallsById = <String, Wall>{for (final w in _walls) w.id: w};
    final out = <DoorwayHintTarget>[];
    for (final op in _derived.openings) {
      if (!op.isDoor || op.cut.isEmpty) continue;
      final hostWallId = op.hostWallId;
      if (hostWallId == null) continue;
      final wall = wallsById[hostWallId];
      if (wall == null) continue;
      var sx = 0.0;
      var sy = 0.0;
      for (final pt in op.cut) {
        sx += pt.dx;
        sy += pt.dy;
      }
      final mid = Offset(sx / op.cut.length, sy / op.cut.length);
      out.add(
        DoorwayHintTarget(
          id: op.id,
          hostWallStart: wall.start,
          hostWallEnd: wall.end,
          hostWallThicknessMm: wall.thicknessMm,
          midpointMm: mid,
          isNewlyCreated: newlyCreatedOpeningIds.contains(op.id),
        ),
      );
    }
    return out;
  }

  bool _beginRoomPlacement(
    RoomFragmentSource fragment, {
    String? statusMessage,
    String? hintDoorwayId,
  }) {
    final core = _bridge;
    final levelId = _levelId;
    if (core == null || levelId == null) return false;
    _cancelDrag();
    final effectiveSnap =
        _roomSnap && !HardwareKeyboard.instance.isShiftPressed;

    Offset initialCursor =
        _hoverPlanMm ??
        (_contentBounds != null ? _contentBounds!.center : Offset.zero);
    double initialRotationDeg = 0.0;
    RoomPreviewState? preview;

    if (hintDoorwayId != null && effectiveSnap) {
      final targetDoor = _doorwayHintTargets()
          .where((d) => d.id == hintDoorwayId)
          .firstOrNull;
      if (targetDoor != null) {
        final roomPolygons = [
          for (final r in _derived.rooms)
            RoomFootprintPolygon(outer: r.outer, holes: r.holes),
        ];
        final candidates = computeDoorwayHintInitialPoses(
          fragment: fragment,
          doorway: targetDoor,
          existingRooms: roomPolygons,
        );
        RoomPreviewState? bestFallback;
        DoorwayHintInitialPose? bestFallbackPose;
        for (final pose in candidates) {
          final trial = _evaluateRoomPreview(
            fragment,
            pose.cursorMm,
            rotationDeg: pose.rotationDeg,
            snap: true,
          );
          if (trial == null) continue;
          final snappedToHintedDoor =
              trial.valid &&
              trial.snappedTo == RoomSnapTarget.opening &&
              trial.resolvedPlacement['hostOpeningId'] == hintDoorwayId;
          if (snappedToHintedDoor) {
            preview = trial;
            initialCursor = pose.cursorMm;
            initialRotationDeg = pose.rotationDeg;
            break;
          }
          if (bestFallback == null || (trial.valid && !bestFallback.valid)) {
            bestFallback = trial;
            bestFallbackPose = pose;
          }
        }
        if (preview == null &&
            bestFallback != null &&
            bestFallbackPose != null) {
          preview = bestFallback;
          initialCursor = bestFallbackPose.cursorMm;
          initialRotationDeg = bestFallbackPose.rotationDeg;
        }
      }
    }

    preview ??= _evaluateRoomPreview(
      fragment,
      initialCursor,
      rotationDeg: initialRotationDeg,
      snap: effectiveSnap,
    );
    if (preview == null) return false;
    setState(() {
      _startCardDismissedForPlan = true;
      _postPlacementScanPrompt = null;
      _roomPlacementGen++;
      if (_viewMode == '3d') {
        _viewMode = '2d';
      }
      _wallChainTool = false;
      _catalogDrawerOpen = false;
      _mobilePanel = MobileStudioPanel.none;
      _chain.clear();
      _placing = 'room';
      _roomFragment = fragment;
      _roomRotationDeg = initialRotationDeg;
      _roomCursorMm = initialCursor;
      _roomPendingHoverMm = null;
      _paintedRoomPreview = null;
      _installRoomPreview(preview);
      _hoverCursor = SystemMouseCursors.basic;
      _setStatus(
        statusMessage ??
            'Move to position ${fragment.name}, press R or right-click to rotate, click to place',
        isError: false,
      );
    });
    _canvasFocus.requestFocus();
    return true;
  }

  RoomPreviewState? _evaluateRoomPreview(
    RoomFragmentSource fragment,
    Offset cursorMm, {
    required double rotationDeg,
    required bool snap,
  }) {
    final core = _bridge;
    final levelId = _levelId;
    if (core == null || levelId == null) return null;
    final reply = core.roomPreview(
      _handle,
      jsonEncode({
        'levelId': levelId,
        'fragment': fragment.json,
        'cursorMm': [cursorMm.dx, cursorMm.dy],
        'rotationDeg': rotationDeg,
        'anchor': 'bboxCenter',
        'snap': snap,
        'snapRadiusMm': _roomSnapRadiusMm,
      }),
    );
    if (!reply.succeeded || reply.text == null) {
      final err = core.lastError(_handle) ?? 'Invalid room fragment';
      setState(() => _setStatus('Room fragment rejected: $err', isError: true));
      return null;
    }
    final decoded = jsonDecode(reply.text!) as Map<String, Object?>;
    return RoomPreviewState.fromJson(decoded, roomName: fragment.name);
  }

  /// Queries Rust-derived spatial clearances for the currently dragged or
  /// selected asset on the active level when the Clearances toggle is enabled.
  AssetClearanceResult? _resolveClearanceOverlay() {
    if (!_showClearances) return null;
    final core = _bridge;
    final levelId = _levelId;
    if (core == null || levelId == null || _handle == 0) return null;

    if (_mode == _DragMode.asset &&
        _dragClassified &&
        _dragFrom != null &&
        _dragTo != null &&
        _dragWall != null) {
      if (_pendingMeasuredProxies.containsKey(_dragWall)) return null;
      final dragged = _activeAssets.where((a) => a.id == _dragWall).firstOrNull;
      if (dragged != null) {
        final target = dragged.position + (_dragTo! - _dragFrom!);
        final cx = roundPositionMm(target.dx);
        final cy = roundPositionMm(target.dy);
        final key =
            'drag:$_handle:$_documentRevision:$_assetRevision:$levelId:${dragged.id}:$cx:$cy';
        if (_clearanceCacheKey == key) return _clearanceCacheResult;
        final reply = core.clearance(
          _handle,
          jsonEncode({
            'levelId': levelId,
            'assetId': dragged.id,
            'thresholdMm': 800.0,
            'proposedPose': {
              'xMm': cx,
              'yMm': cy,
              'rotationDeg': dragged.rotationDeg,
              'elevationMm': dragged.elevationMm,
            },
          }),
        );
        _clearanceCacheKey = key;
        if (!reply.succeeded || reply.text == null) {
          _clearanceCacheResult = null;
          return null;
        }
        try {
          final decoded = jsonDecode(reply.text!);
          _clearanceCacheResult = decoded is Map<String, Object?>
              ? AssetClearanceResult.fromJson(decoded)
              : null;
        } on FormatException {
          _clearanceCacheResult = null;
        }
        return _clearanceCacheResult;
      }
    }

    final selectedId = _selected;
    if (selectedId == null || _pendingMeasuredProxies.containsKey(selectedId)) {
      return null;
    }
    final asset = _activeAssets.where((a) => a.id == selectedId).firstOrNull;
    if (asset == null) return null;
    final key =
        'asset:$_handle:$_documentRevision:$_assetRevision:$levelId:${asset.id}';
    if (_clearanceCacheKey == key) return _clearanceCacheResult;
    final reply = core.queryAssetClearance(
      _handle,
      levelId,
      asset.id,
      thresholdMm: 800.0,
    );
    _clearanceCacheKey = key;
    if (!reply.succeeded || reply.text == null) {
      _clearanceCacheResult = null;
      return null;
    }
    try {
      final decoded = jsonDecode(reply.text!);
      _clearanceCacheResult = decoded is Map<String, Object?>
          ? AssetClearanceResult.fromJson(decoded)
          : null;
    } on FormatException {
      _clearanceCacheResult = null;
    }
    return _clearanceCacheResult;
  }

  void _scheduleRoomPreview(Offset at, {Offset? screen}) {
    if (screen != null) _roomHoverScreen = screen;
    _roomPendingHoverMm = at;
    if (_roomPreviewScheduled) return;
    _roomPreviewScheduled = true;
    final gen = _roomPlacementGen;
    final handle = _handle;
    final levelId = _levelId;
    SchedulerBinding.instance.addPostFrameCallback((_) {
      _roomPreviewScheduled = false;
      if (!mounted ||
          _placing != 'room' ||
          gen != _roomPlacementGen ||
          _handle != handle ||
          _levelId != levelId) {
        return;
      }
      final target = _roomPendingHoverMm;
      if (target != null) _updateRoomPreview(target);
    });
    SchedulerBinding.instance.scheduleFrame();
  }

  void _updateRoomPreview(Offset at) {
    final fragment = _roomFragment;
    if (fragment == null || _placing != 'room') return;
    final effectiveSnap =
        _roomSnap && !HardwareKeyboard.instance.isShiftPressed;
    final next = _evaluateRoomPreview(
      fragment,
      at,
      rotationDeg: _roomRotationDeg,
      snap: effectiveSnap,
    );
    if (next == null) {
      if (mounted && (_roomPreview != null || _paintedRoomPreview != null)) {
        setState(() => _installRoomPreview(null));
      }
      return;
    }
    if (!mounted) return;
    setState(() {
      _roomCursorMm = at;
      _installRoomPreview(next);
    });
  }

  void _rotateRoomPreview(double deltaDeg) {
    if (_placing != 'room' || _roomFragment == null) return;
    _roomRotationDeg = normalizeRoomRotationDeg(_roomRotationDeg + deltaDeg);
    final at = _roomHoverScreen != null
        ? _view.toPlan(_roomHoverScreen!)
        : (_hoverPlanMm ?? _roomCursorMm ?? Offset.zero);
    _updateRoomPreview(at);
  }

  void _commitRoomPreview(
    RoomFragmentSource fragment,
    RoomPreviewState preview,
  ) {
    if (_blockEditWhileLiveSyncing()) return;
    final core = _bridge;
    final levelId = _levelId;
    if (core == null || levelId == null || !preview.valid) return;
    final existingRoomIds = _derived.roomRecords.map((r) => r.id).toSet();
    final existingOpeningIds = _derived.openings.map((o) => o.id).toSet();
    final existingAssetIds = _assetInstances.map((a) => a.id).toSet();
    final roomGen = _roomPlacementGen;
    final activeHydrationKey = _activeRoomHydrationKey;
    final hydrationStillPending =
        activeHydrationKey != null &&
        _assetHydration.stateForKey(activeHydrationKey) ==
            VisualResourceState.proxy;
    final reply = core.edit(
      _handle,
      jsonEncode({
        'kind': 'placeRoom',
        'preferParametric': true,
        'request': {
          'levelId': levelId,
          'fragment': fragment.json,
          'placement': preview.resolvedPlacement,
        },
        if (fragment.models.isNotEmpty)
          'assets': {
            for (final model in fragment.models.entries)
              model.key: base64Encode(model.value),
          },
      }),
    );
    if (!reply.succeeded) {
      final err = core.lastError(_handle) ?? 'Placement refused';
      setState(() {
        _installRoomPreview(preview);
        _setStatus('Room placement refused: $err', isError: true);
      });
      return;
    }
    _clearRoomPlacement(committed: hydrationStillPending);
    _refresh();
    if (hydrationStillPending) {
      final rawItems = fragment.json['items'] is List
          ? (fragment.json['items'] as List)
          : const [];
      final newPlaceholders = _assetInstances
          .where((a) => !existingAssetIds.contains(a.id) && a.isPlaceholder)
          .toList();
      if (newPlaceholders.isNotEmpty) {
        final tracked = <({String instanceId, String name, String? digest})>[];
        for (final inst in newPlaceholders) {
          String? expectedDigest;
          for (final raw in rawItems) {
            if (raw is Map &&
                raw['name'] == inst.name &&
                raw['digest'] is String &&
                raw['digest'] != placeholderModelDigest) {
              expectedDigest = raw['digest'] as String;
              break;
            }
          }
          tracked.add((
            instanceId: inst.id,
            name: inst.name,
            digest: expectedDigest,
          ));
          unawaited(
            _assetHydration.enqueue<RoomFragmentSource>(
              key: activeHydrationKey,
              label: fragment.name,
              planHandle: _handle,
              instanceId: inst.id,
              affectsSave: true,
              load: (_) async => fragment,
            ),
          );
        }
        _pendingRoomCommitHydrations[roomGen] = tracked;
      }
    }
    final newRecordId = _derived.roomRecords
        .where((r) => !existingRoomIds.contains(r.id))
        .firstOrNull
        ?.id;
    final newOpeningIds = _derived.openings
        .map((o) => o.id)
        .where((id) => !existingOpeningIds.contains(id))
        .toSet();
    final canGuideNextScan = _canScanFromPhotos && _accountSession != null;
    final hintDoorwayId = canGuideNextScan
        ? pickOpenDoorwayHint(
            doors: _doorwayHintTargets(newlyCreatedOpeningIds: newOpeningIds),
            existingRooms: [
              for (final r in _derived.rooms)
                RoomFootprintPolygon(outer: r.outer, holes: r.holes),
            ],
            placedRoomRing: preview.clearRingMm,
          )
        : null;
    final assets = (jsonDecode(reply.text ?? '{}') as Map)['roomAssets'];
    final boxes = assets is Map && assets['fallback'] is int
        ? assets['fallback'] as int
        : 0;
    setState(() {
      if (newRecordId != null) {
        _selection.selectForDrag(newRecordId);
      }
      _startRoomCommitPulse(preview);
      _postPlacementScanPrompt = canGuideNextScan
          ? (
              roomName: fragment.name,
              levelId: levelId,
              hintDoorwayId: hintDoorwayId,
            )
          : null;
      _setStatus(
        boxes == 0
            ? preview.commitStatusSummary
            : hydrationStillPending
            ? '${preview.commitStatusSummary} · loading $boxes item '
                  '${boxes == 1 ? 'model' : 'models'}…'
            : '${preview.commitStatusSummary} · $boxes item '
                  '${boxes == 1 ? 'model' : 'models'} unavailable, shown as boxes',
        isError: false,
      );
    });
  }

  bool _placeRoomAt(
    Offset at, {
    PointerDeviceKind kind = PointerDeviceKind.mouse,
  }) {
    if (_placing != 'room') return false;
    final fragment = _roomFragment;
    final core = _bridge;
    final levelId = _levelId;
    if (fragment == null || core == null || levelId == null) return true;
    _roomPendingHoverMm = null;
    final effectiveSnap =
        _roomSnap && !HardwareKeyboard.instance.isShiftPressed;
    final preview = _evaluateRoomPreview(
      fragment,
      at,
      rotationDeg: _roomRotationDeg,
      snap: effectiveSnap,
    );
    // Fail closed if preview evaluation fails; clear stale ghosts so neither
    // canvas click nor HUD Place can submit an older pose.
    if (preview == null) {
      if (mounted && (_roomPreview != null || _paintedRoomPreview != null)) {
        setState(() => _installRoomPreview(null));
      }
      return true;
    }
    if (!preview.valid) {
      setState(() {
        _roomCursorMm = at;
        _installRoomPreview(preview);
        _setStatus(
          'Cannot place ${fragment.name}: ${preview.shortError}',
          isError: true,
        );
      });
      return true;
    }
    // Click-vs-ghost parity & touch preview-before-confirm: compare against the
    // ghost that has actually painted on screen (`_paintedRoomPreview`), never
    // an unpainted in-memory preview.
    final painted = _paintedRoomPreview;
    if (painted == null ||
        _roomPreviewRevision != _documentRevision ||
        !preview.sameResolvedPlacement(painted)) {
      setState(() {
        _roomCursorMm = at;
        _installRoomPreview(preview);
        _setStatus(
          kind == PointerDeviceKind.touch
              ? 'Previewing ${fragment.name} — tap again or press Place to confirm'
              : 'Preview updated — click again or press Place to confirm',
          isError: false,
        );
      });
      return true;
    }

    _commitRoomPreview(fragment, painted);
    return true;
  }

  void _confirmRoomPlacement() {
    final fragment = _roomFragment;
    final painted = _paintedRoomPreview;
    final at = _roomCursorMm;
    if (_placing != 'room' ||
        fragment == null ||
        painted == null ||
        !painted.valid ||
        at == null ||
        !identical(painted, _roomPreview) ||
        _roomPreviewRevision != _documentRevision) {
      return;
    }
    _placeRoomAt(at, kind: PointerDeviceKind.mouse);
  }

  Future<void> _onRoomToolPressed() async {
    if (!_acceptAssetPose()) return;
    final client = _hostedRoomDraftClient;
    var session = _accountSession;
    if (session == null && client != null) {
      session = await _tryRestoreAccountSession();
      if (!mounted) return;
    }
    if (session != null && client != null && _hostedRoomDraftClient == client) {
      await _openRoomDraftsDialog(client, session);
      return;
    }
    await _importRoomFragment();
  }

  Future<void> _openRoomDraftsDialog(
    HostedRoomDraftClient client,
    AccountSession session,
  ) async {
    final handle = _handle;
    final levelId = _levelId;
    if (levelId == null) return;
    final gen = ++_roomPlacementGen;
    final localImportAvailable =
        widget.roomFragmentPicker != null || roomFragmentImportAvailable;

    HostedRoomDraftList? data;
    String? error;
    bool loading = true;
    String? busyDraftId;
    bool startedLoad = false;

    Object? result;
    try {
      result = await showDialog<Object?>(
        context: context,
        builder: (dialogContext) => StatefulBuilder(
          builder: (context, setDialogState) {
            Future<void> refresh() async {
              setDialogState(() {
                loading = true;
                error = null;
              });
              try {
                final next = await client.listRoomDrafts(session);
                if (!dialogContext.mounted) return;
                if (_handle != handle ||
                    _levelId != levelId ||
                    _accountSession?.token != session.token ||
                    _accountSession?.tokenId != session.tokenId ||
                    gen != _roomPlacementGen) {
                  if (ModalRoute.of(dialogContext)?.isCurrent == true) {
                    Navigator.of(dialogContext).pop();
                  }
                  return;
                }
                if (mounted &&
                    (_hostedRoomDraftCount != next.drafts.length ||
                        _hostedRoomSource?.enabled != next.source.enabled ||
                        _hostedRoomSource?.kind != next.source.kind ||
                        _hostedRoomSource?.launchPath !=
                            next.source.launchPath ||
                        _hostedRoomSource?.signInPath !=
                            next.source.signInPath ||
                        _hostedRoomSource?.label != next.source.label)) {
                  setState(() {
                    _hostedRoomDraftCount = next.drafts.length;
                    _hostedRoomSource = next.source;
                  });
                }
                setDialogState(() {
                  data = next;
                  loading = false;
                });
              } catch (e) {
                if (!dialogContext.mounted) return;
                setDialogState(() {
                  error = e is AccountException ? e.message : '$e';
                  loading = false;
                });
              }
            }

            _roomDraftsDialogRefresh = () {
              if (!dialogContext.mounted || loading || busyDraftId != null) {
                return;
              }
              unawaited(refresh());
            };

            if (!startedLoad) {
              startedLoad = true;
              Future.microtask(refresh);
            }

            final effectiveSource = data?.source ?? _effectiveRoomSource;
            final sourcePath = effectiveSource?.safeLaunchPath;
            final sourceLabel = effectiveSource?.label?.trim();
            final drafts = data?.drafts ?? const <HostedRoomDraftSummary>[];

            return ScannedRoomsDialog(
              rooms: [
                for (final d in drafts)
                  ScannedRoomItem(
                    id: d.id,
                    name: d.name,
                    clearAreaM2: d.clearAreaM2,
                    openingCount: d.openingCount,
                    createdAt: d.createdAt,
                  ),
              ],
              loading: loading,
              error: error,
              busyRoomId: busyDraftId,
              scanNewLabel: (sourceLabel != null && sourceLabel.isNotEmpty)
                  ? sourceLabel
                  : 'Scan a new room',
              onScanNewRoom: sourcePath != null
                  ? () => unawaited(
                      _startRoomScan(sourceOverride: effectiveSource),
                    )
                  : null,
              onRefresh: refresh,
              onPlaceRoom: (room) async {
                setDialogState(() => busyDraftId = room.id);
                try {
                  final detail = await client.getRoomDraft(session, room.id);
                  if (!dialogContext.mounted) return;
                  final bytes = Uint8List.fromList(
                    utf8.encode(jsonEncode(detail.fragment)),
                  );
                  final fragment = RoomFragmentSource.parseBytes(
                    '${detail.summary.name}.domo-room.json',
                    bytes,
                  );
                  if (!dialogContext.mounted) return;
                  if (ModalRoute.of(dialogContext)?.isCurrent == true) {
                    Navigator.of(dialogContext)
                        .pop((fragment, (client, session, room.id)));
                  }
                } catch (e) {
                  if (!dialogContext.mounted) return;
                  setDialogState(() {
                    busyDraftId = null;
                    error = e is AccountException ? e.message : '$e';
                  });
                }
              },
              onDeleteRoom: (room) async {
                setDialogState(() => busyDraftId = room.id);
                try {
                  await client.deleteRoomDraft(session, room.id);
                  if (!dialogContext.mounted) return;
                  busyDraftId = null;
                  await refresh();
                } catch (e) {
                  if (!dialogContext.mounted) return;
                  setDialogState(() {
                    busyDraftId = null;
                    error = e is AccountException ? e.message : '$e';
                  });
                }
              },
              onImportLocalFile: localImportAvailable
                  ? () => Navigator.of(dialogContext).pop('local')
                  : null,
              onClose: () => Navigator.of(dialogContext).pop(),
            );
          },
        ),
      );
    } finally {
      _roomDraftsDialogRefresh = null;
    }

    if (!mounted ||
        result == null ||
        _handle != handle ||
        _levelId != levelId ||
        _accountSession?.token != session.token ||
        _accountSession?.tokenId != session.tokenId ||
        gen != _roomPlacementGen) {
      return;
    }
    if (result == 'local') {
      await _importRoomFragment();
    } else if (result case (
      final RoomFragmentSource fragment,
      final (HostedRoomDraftClient, AccountSession, String) draft,
    )) {
      if (_beginRoomPlacement(fragment)) {
        _startRoomFragmentModelHydration(fragment, draft: draft);
      }
    } else if (result is RoomFragmentSource) {
      if (_beginRoomPlacement(result)) {
        _startRoomFragmentModelHydration(result);
      }
    }
  }

  Widget _roomImportAction() {
    final localAvailable =
        widget.roomFragmentPicker != null || roomFragmentImportAvailable;
    final canScan = _canScanFromPhotos;
    final client = _hostedRoomDraftClient;
    final enabled =
        _levelId != null &&
        (canScan ||
            localAvailable ||
            (_accountSession != null && client != null));
    final sourceLabel = _effectiveRoomSource?.label?.trim();
    return ScanRoomHeaderControls(
      canScanFromPhotos: canScan,
      readyRoomCount: _hostedRoomDraftCount,
      enabled: enabled,
      isPlacingRoom: _placing == 'room',
      scanTooltip: (sourceLabel != null && sourceLabel.isNotEmpty)
          ? sourceLabel
          : (_requiresSignInToScan
                ? 'Sign in to scan a room from photos'
                : 'Scan a room from photos'),
      onScanFromPhotos: canScan ? _startRoomScan : null,
      onOpenReadyRooms: (_accountSession != null && client != null)
          ? _onRoomToolPressed
          : null,
      onImportLocalFile: canScan
          ? (localAvailable ? _importRoomFragment : null)
          : ((localAvailable || client != null) ? _onRoomToolPressed : null),
    );
  }

  Widget _roomPlacementHud(BuildContext context) {
    final preview = _roomPreview;
    final fragment = _roomFragment;
    if (_placing != 'room' || fragment == null) return const SizedBox.shrink();
    final valid = preview?.valid ?? false;
    final Color badgeColor = !valid
        ? const Color(0xFFDC2626)
        : preview!.snappedTo != RoomSnapTarget.none
        ? const Color(0xFF059669)
        : const Color(0xFFB45309);
    final String badgeText = preview == null
        ? fragment.name
        : valid
        ? '${fragment.name}${preview.enclosedAreaM2 != null ? ' · ${preview.enclosedAreaM2!.toStringAsFixed(2)} m²' : ''} · ${preview.snapLabel}'
        : '${fragment.name} · ${preview.shortError}';
    final detailParts = <String>[
      if (valid && preview?.apertureResidualsSummary != null)
        preview!.apertureResidualsSummary!,
      if (valid && preview?.primaryWarning != null) preview!.primaryWarning!,
    ];
    final leadDiscrepancy = preview?.leadLoopClosureDiscrepancy;
    return Positioned(
      top: 12,
      left: 16,
      right: 16,
      child: Align(
        alignment: Alignment.topCenter,
        child: Material(
          key: const ValueKey('room-placement-hud'),
          elevation: 3,
          borderRadius: BorderRadius.circular(10),
          color: Theme.of(context).colorScheme.surface.withValues(alpha: 0.96),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Wrap(
                  spacing: 6,
                  runSpacing: 4,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Container(
                      width: 10,
                      height: 10,
                      decoration: BoxDecoration(
                        color: badgeColor,
                        shape: BoxShape.circle,
                      ),
                    ),
                    ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 340),
                      child: Text(
                        badgeText,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: Theme.of(context).textTheme.labelMedium
                            ?.copyWith(
                              color: badgeColor,
                              fontWeight: FontWeight.w600,
                            ),
                      ),
                    ),
                    const SizedBox(width: 4),
                    TextButton.icon(
                      key: const ValueKey('room-rotate-ccw'),
                      onPressed: () => _rotateRoomPreview(90),
                      style: TextButton.styleFrom(
                        visualDensity: VisualDensity.compact,
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                      ),
                      icon: const Icon(Icons.rotate_left, size: 16),
                      label: const Text('90°'),
                    ),
                    TextButton.icon(
                      key: const ValueKey('room-rotate-cw'),
                      onPressed: () => _rotateRoomPreview(-90),
                      style: TextButton.styleFrom(
                        visualDensity: VisualDensity.compact,
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                      ),
                      icon: const Icon(Icons.rotate_right, size: 16),
                      label: const Text('90°'),
                    ),
                    TextButton(
                      key: const ValueKey('room-rotate-fine'),
                      onPressed: () => _rotateRoomPreview(15),
                      style: TextButton.styleFrom(
                        visualDensity: VisualDensity.compact,
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                      ),
                      child: const Text('+15°'),
                    ),
                    FilterChip(
                      key: const ValueKey('room-snap-toggle'),
                      label: Text(_roomSnap ? 'Snap: ON' : 'Snap: OFF'),
                      selected: _roomSnap,
                      visualDensity: VisualDensity.compact,
                      onSelected: (v) {
                        setState(() => _roomSnap = v);
                        final at = _roomHoverScreen != null
                            ? _view.toPlan(_roomHoverScreen!)
                            : (_hoverPlanMm ?? _roomCursorMm);
                        if (at != null && _finite(at)) _updateRoomPreview(at);
                      },
                    ),
                    FilledButton(
                      key: const ValueKey('room-placement-confirm'),
                      onPressed: valid && preview != null
                          ? _confirmRoomPlacement
                          : null,
                      style: FilledButton.styleFrom(
                        visualDensity: VisualDensity.compact,
                        padding: const EdgeInsets.symmetric(horizontal: 10),
                      ),
                      child: const Text('Place'),
                    ),
                    TextButton(
                      key: const ValueKey('room-placement-cancel'),
                      onPressed: () => setState(() {
                        _clearRoomPlacement();
                        _setStatus('Cancelled room placement', isError: false);
                      }),
                      style: TextButton.styleFrom(
                        visualDensity: VisualDensity.compact,
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                      ),
                      child: const Text('Cancel'),
                    ),
                  ],
                ),
                if (detailParts.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(top: 3),
                    child: Text(
                      detailParts.join(' · '),
                      key: const ValueKey('room-placement-details'),
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: Theme.of(context).textTheme.bodySmall?.copyWith(
                        color: Theme.of(context).colorScheme.onSurfaceVariant,
                      ),
                    ),
                  ),
                if (leadDiscrepancy != null)
                  Padding(
                    padding: const EdgeInsets.only(top: 4),
                    child: Row(
                      key: const ValueKey('room-placement-loop-closure'),
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Icon(
                          Icons.warning_amber_rounded,
                          size: 15,
                          color: Colors.amber.shade800,
                        ),
                        const SizedBox(width: 4),
                        Flexible(
                          child: Text(
                            leadDiscrepancy.summary,
                            maxLines: 2,
                            overflow: TextOverflow.ellipsis,
                            style: Theme.of(context).textTheme.bodySmall
                                ?.copyWith(
                                  color: Colors.amber.shade900,
                                  fontWeight: FontWeight.w500,
                                ),
                          ),
                        ),
                      ],
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _postPlacementScanBar(
    BuildContext context,
    ({String roomName, String levelId, String? hintDoorwayId}) prompt,
  ) {
    final otherLevels = [
      for (final level in _levels)
        if (level.id != _levelId) level,
    ];
    void launchAdjacent() {
      if (_accountSession == null) return;
      setState(() => _postPlacementScanPrompt = null);
      if (_levels.any((l) => l.id == prompt.levelId) &&
          _levelId != prompt.levelId) {
        _activateLevel(prompt.levelId);
      }
      final validHint =
          _levelId == prompt.levelId &&
              prompt.hintDoorwayId != null &&
              _derived.openings.any(
                (o) => o.isDoor && o.id == prompt.hintDoorwayId,
              )
          ? prompt.hintDoorwayId
          : null;
      unawaited(
        _startRoomScan(
          targetLevelId: _levelId ?? prompt.levelId,
          hintDoorwayId: validHint,
        ),
      );
    }

    void launchFloor(String choice) {
      if (_accountSession == null) return;
      String? targetId;
      if (choice == '__new__') {
        targetId = _addLevel();
      } else if (_levels.any((l) => l.id == choice)) {
        _activateLevel(choice);
        targetId = _levelId == choice ? choice : null;
      }
      if (targetId != null) {
        setState(() => _postPlacementScanPrompt = null);
        unawaited(_startRoomScan(targetLevelId: targetId));
      }
    }

    return Positioned(
      top: 12,
      left: 16,
      right: 16,
      child: Align(
        alignment: Alignment.topCenter,
        child: Material(
          key: const ValueKey('post-placement-scan-prompt'),
          elevation: 3,
          borderRadius: BorderRadius.circular(10),
          color: Theme.of(context).colorScheme.surface.withValues(alpha: 0.96),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
            child: Wrap(
              spacing: 8,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 160),
                  child: Text(
                    'Keep mapping',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: Theme.of(context).textTheme.labelMedium
                        ?.copyWith(fontWeight: FontWeight.w600),
                  ),
                ),
                FilledButton.tonalIcon(
                  key: const ValueKey('post-placement-scan-adjacent'),
                  onPressed: launchAdjacent,
                  style: FilledButton.styleFrom(
                    visualDensity: VisualDensity.compact,
                    padding: const EdgeInsets.symmetric(horizontal: 10),
                  ),
                  icon: const Icon(Icons.door_front_door_outlined, size: 16),
                  label: const Text('Scan adjacent room'),
                ),
                if (otherLevels.isEmpty)
                  OutlinedButton.icon(
                    key: const ValueKey('post-placement-scan-floor'),
                    onPressed: () => launchFloor('__new__'),
                    style: OutlinedButton.styleFrom(
                      visualDensity: VisualDensity.compact,
                      padding: const EdgeInsets.symmetric(horizontal: 10),
                    ),
                    icon: const Icon(Icons.layers_outlined, size: 16),
                    label: const Text('Scan another floor'),
                  )
                else
                  PopupMenuButton<String>(
                    key: const ValueKey('post-placement-scan-floor'),
                    tooltip: 'Choose floor to scan',
                    onSelected: launchFloor,
                    itemBuilder: (_) => [
                      for (final level in otherLevels)
                        PopupMenuItem<String>(
                          value: level.id,
                          child: Text(level.name),
                        ),
                      const PopupMenuDivider(),
                      PopupMenuItem<String>(
                        value: '__new__',
                        child: Text('New floor (Level ${_levels.length + 1})'),
                      ),
                    ],
                    child: IgnorePointer(
                      child: OutlinedButton.icon(
                        onPressed: () {},
                        style: OutlinedButton.styleFrom(
                          visualDensity: VisualDensity.compact,
                          padding: const EdgeInsets.symmetric(horizontal: 10),
                        ),
                        icon: const Icon(Icons.layers_outlined, size: 16),
                        label: const Text('Scan another floor'),
                      ),
                    ),
                  ),
                IconButton(
                  key: const ValueKey('post-placement-scan-dismiss'),
                  tooltip: 'Dismiss',
                  visualDensity: VisualDensity.compact,
                  iconSize: 18,
                  onPressed: () =>
                      setState(() => _postPlacementScanPrompt = null),
                  icon: const Icon(Icons.close),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  void _clearPendingLocationMovesFields() {
    _pendingMovesCheckGen++;
    _reconcileOpGen++;
    _pendingLocationMoves = null;
    _pendingMovesPlanId = null;
    _pendingMovesRequestId = null;
    _submittedReconcileAttempt = null;
    _reconcilingLocationMoves = false;
    _pendingMovesRefreshing = false;
    _pendingMovesNeedsRefresh = false;
    _pendingMovesError = null;
    _deferredPendingMovesCheckPlan = null;
  }

  String _reconcileBatchSignature(List<PlannerPendingLocationMove> batch) {
    final buf = StringBuffer();
    for (final move in batch) {
      buf
        ..write(move.itemId)
        ..write('\u001f')
        ..write(move.fromLocationId ?? '')
        ..write('\u001f')
        ..write(move.expectedRevision)
        ..write('\u001f')
        ..write(move.expectedItemCreatedAt)
        ..write('\u001f')
        ..write(move.toLocationId)
        ..write('\u001e');
    }
    return buf.toString();
  }

  bool _isIdleHostedWriterContext({
    required String planId,
    required AccountSession session,
    required PropertyPlannerClient client,
    required HostedWorkflowCoordinator workflow,
    required int accountGen,
    required int accountClientGen,
    required int accountSessionRev,
  }) =>
      mounted &&
      _accountResetGeneration == accountGen &&
      _accountClientGeneration == accountClientGen &&
      _accountSessionChanges.value == accountSessionRev &&
      identical(_accountSession, session) &&
      identical(_propertyPlannerClient, client) &&
      identical(_hostedWorkflow, workflow) &&
      _hostedPlan?.id == planId &&
      !_isLiveSyncActive &&
      !_hostedReloadInFlight;

  String _generateUuidV4() {
    math.Random rng;
    try {
      rng = math.Random.secure();
    } on UnsupportedError {
      rng = math.Random();
    }
    final bytes = List<int>.generate(16, (_) => rng.nextInt(256));
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    String hex(int start, int end) => [
      for (var i = start; i < end; i++)
        bytes[i].toRadixString(16).padLeft(2, '0'),
    ].join();
    return '${hex(0, 4)}-${hex(4, 6)}-${hex(6, 8)}-${hex(8, 10)}-${hex(10, 16)}';
  }

  Future<void> _checkPendingLocationMovesAfterSave(
    HostedPlan plan, {
    bool explicitRefresh = false,
  }) async {
    if (_reconcilingLocationMoves || _isCurrentPlanReconcileInFlight) {
      if (!explicitRefresh) {
        _deferredPendingMovesCheckPlan = plan;
      }
      return;
    }
    if (explicitRefresh && _pendingMovesRefreshing) return;
    final client = _propertyPlannerClient;
    final session = _accountSession;
    final workflow = _hostedWorkflow;
    if (client == null ||
        session == null ||
        workflow == null ||
        !_hasIdleHostedWriter ||
        _hostedPlan?.id != plan.id) {
      return;
    }
    final checkGen = ++_pendingMovesCheckGen;
    final accountGen = _accountResetGeneration;
    final accountClientGen = _accountClientGeneration;
    final accountSessionRev = _accountSessionChanges.value;
    final planId = plan.id;
    final hadRefreshPending = explicitRefresh || _pendingMovesRefreshing;
    if (explicitRefresh) {
      setState(() => _pendingMovesRefreshing = true);
    }
    try {
      final pending = await client.fetchPendingLocationMoves(session, planId);
      if (_pendingMovesCheckGen != checkGen ||
          _reconcilingLocationMoves ||
          _isCurrentPlanReconcileInFlight ||
          !_isIdleHostedWriterContext(
            planId: planId,
            session: session,
            client: client,
            workflow: workflow,
            accountGen: accountGen,
            accountClientGen: accountClientGen,
            accountSessionRev: accountSessionRev,
          )) {
        return;
      }
      if (!pending.isCurrentHome ||
          !pending.reconcileEnabled ||
          pending.moves.isEmpty) {
        final clearStatus = hadRefreshPending
            ? (!pending.isCurrentHome
                  ? 'This plan is no longer set as Current Home.'
                  : !pending.reconcileEnabled
                  ? 'HomeHero location updates are currently unavailable.'
                  : 'No pending HomeHero room moves remain.')
            : null;
        if (_pendingLocationMoves != null ||
            _pendingMovesError != null ||
            _pendingMovesRefreshing ||
            clearStatus != null) {
          setState(() {
            _pendingLocationMoves = null;
            _pendingMovesPlanId = null;
            _pendingMovesRequestId = null;
            _submittedReconcileAttempt = null;
            _pendingMovesRefreshing = false;
            _pendingMovesNeedsRefresh = false;
            _pendingMovesError = null;
            if (clearStatus != null) {
              _setStatus(clearStatus, isError: false);
            }
          });
        }
        return;
      }
      final nextBatch = pending.moves
          .take(_maxReconcileBatchSize)
          .toList(growable: false);
      final nextSig = _reconcileBatchSignature(nextBatch);
      final previousAttempt = _submittedReconcileAttempt;
      final matchesPreviousAttempt =
          previousAttempt != null &&
          previousAttempt.planId == planId &&
          previousAttempt.planRevision == pending.planRevision &&
          previousAttempt.payloadSignature == nextSig;
      final nextRequestId = matchesPreviousAttempt
          ? previousAttempt.requestId
          : _generateUuidV4();
      setState(() {
        _pendingLocationMoves = pending;
        _pendingMovesPlanId = planId;
        _pendingMovesRequestId = nextRequestId;
        if (!matchesPreviousAttempt) {
          _submittedReconcileAttempt = null;
        }
        _pendingMovesRefreshing = false;
        _pendingMovesNeedsRefresh = false;
        _pendingMovesError = null;
        if (hadRefreshPending) {
          _setStatus(
            pending.syncAllowed == false
                ? 'HomeHero Sync is still required to update inventory locations.'
                : 'Refreshed pending HomeHero moves.',
            isError: false,
          );
        }
      });
    } on Object catch (error) {
      if (_pendingMovesCheckGen != checkGen ||
          _reconcilingLocationMoves ||
          _isCurrentPlanReconcileInFlight ||
          !_isIdleHostedWriterContext(
            planId: planId,
            session: session,
            client: client,
            workflow: workflow,
            accountGen: accountGen,
            accountClientGen: accountClientGen,
            accountSessionRev: accountSessionRev,
          )) {
        return;
      }
      if (hadRefreshPending || _pendingMovesRefreshing) {
        final detail = error is AccountException ? error.message : '$error';
        setState(() {
          _pendingMovesRefreshing = false;
          _pendingMovesError = 'Could not refresh pending moves: $detail';
          _setStatus(_pendingMovesError!, isError: true);
        });
      }
      // Save-triggered background checks remain strictly best-effort and must
      // never interfere with saving plan geometry.
    }
  }

  Future<void> _confirmPendingLocationMoves() async {
    if (_reconcilingLocationMoves ||
        _isCurrentPlanReconcileInFlight ||
        _pendingMovesRefreshing) {
      return;
    }
    final client = _propertyPlannerClient;
    final session = _accountSession;
    final workflow = _hostedWorkflow;
    final pending = _pendingLocationMoves;
    final plan = _hostedPlan;
    if (client == null ||
        session == null ||
        workflow == null ||
        pending == null ||
        plan == null ||
        !_hasIdleHostedWriter ||
        _fileActionPending ||
        plan.id != _pendingMovesPlanId ||
        _pendingMovesNeedsRefresh ||
        pending.moves.isEmpty ||
        pending.syncAllowed == false) {
      return;
    }

    final batch = pending.moves
        .take(_maxReconcileBatchSize)
        .toList(growable: false);
    final batchSig = _reconcileBatchSignature(batch);
    final previousAttempt = _submittedReconcileAttempt;
    final reusePrevious =
        previousAttempt != null &&
        previousAttempt.planId == plan.id &&
        previousAttempt.planRevision == pending.planRevision &&
        previousAttempt.payloadSignature == batchSig;
    final requestId = reusePrevious
        ? previousAttempt.requestId
        : (_pendingMovesRequestId ?? _generateUuidV4());
    final opGen = ++_reconcileOpGen;
    _pendingMovesCheckGen++;
    final accountGen = _accountResetGeneration;
    final accountClientGen = _accountClientGeneration;
    final accountSessionRev = _accountSessionChanges.value;
    final planId = plan.id;
    final submittedPlanRevision = pending.planRevision;
    final lockToken = (
      session: session,
      accountClientGen: accountClientGen,
      planId: planId,
    );
    _inFlightReconcileLocks.add(lockToken);
    HostedPlan? deferredToRun;

    setState(() {
      _pendingMovesRequestId = requestId;
      _submittedReconcileAttempt = (
        planId: planId,
        planRevision: submittedPlanRevision,
        payloadSignature: batchSig,
        requestId: requestId,
      );
      _reconcilingLocationMoves = true;
      _pendingMovesError = null;
    });

    bool isStillCurrentOp() =>
        _reconcileOpGen == opGen &&
        _isIdleHostedWriterContext(
          planId: planId,
          session: session,
          client: client,
          workflow: workflow,
          accountGen: accountGen,
          accountClientGen: accountClientGen,
          accountSessionRev: accountSessionRev,
        );

    bool prepareDeferredCheckIfQueued({
      required bool clearSubmittedAttempt,
      String? statusMessage,
      bool isError = false,
    }) {
      final deferred = _deferredPendingMovesCheckPlan;
      if (deferred == null) return false;
      _deferredPendingMovesCheckPlan = null;
      deferredToRun = deferred;
      setState(() {
        // Clear the stale revision's preview immediately so it cannot be
        // re-confirmed before the deferred GET returns the latest moves.
        _pendingLocationMoves = null;
        _pendingMovesPlanId = null;
        _pendingMovesRequestId = null;
        _pendingMovesNeedsRefresh = false;
        _pendingMovesError = null;
        _reconcilingLocationMoves = false;
        if (clearSubmittedAttempt) {
          _submittedReconcileAttempt = null;
        }
        if (statusMessage != null) {
          _setStatus(statusMessage, isError: isError);
        }
      });
      return true;
    }

    try {
      final result = await client.reconcileLocationMoves(
        session,
        planId,
        requestId: requestId,
        planRevision: submittedPlanRevision,
        moves: [
          for (final move in batch)
            PlannerReconcileMoveInput(
              itemId: move.itemId,
              expectedLocationId: move.fromLocationId,
              expectedRevision: move.expectedRevision,
              expectedItemCreatedAt: move.expectedItemCreatedAt,
              toLocationId: move.toLocationId,
            ),
        ],
      );
      if (!isStillCurrentOp() ||
          _pendingLocationMoves?.planRevision != submittedPlanRevision) {
        return;
      }

      final submittedIds = {for (final move in batch) move.itemId};
      final seenResultIds = <String>{};
      var responseValid =
          result.requestId == requestId &&
          result.planRevision == submittedPlanRevision &&
          submittedIds.length == batch.length &&
          result.results.length == batch.length;
      if (responseValid) {
        for (final outcome in result.results) {
          if (!submittedIds.contains(outcome.itemId) ||
              !seenResultIds.add(outcome.itemId)) {
            responseValid = false;
            break;
          }
        }
      }
      if (!responseValid) {
        if (prepareDeferredCheckIfQueued(clearSubmittedAttempt: false)) {
          return;
        }
        setState(() {
          _reconcilingLocationMoves = false;
          _pendingMovesError = 'HomeHero returned an unexpected update response. Retry or refresh before continuing.';
          _setStatus(_pendingMovesError!, isError: true);
        });
        return;
      }

      final settledIds = <String>{};
      var appliedCount = 0;
      var conflictCount = 0;
      var deletedCount = 0;
      var invalidCount = 0;
      for (final outcome in result.results) {
        if (outcome.isSettled) {
          settledIds.add(outcome.itemId);
          appliedCount++;
        } else if (outcome.status == 'conflict') {
          conflictCount++;
        } else if (outcome.status == 'deleted') {
          deletedCount++;
        } else {
          invalidCount++;
        }
      }

      if (appliedCount > 0) {
        _assetItemController.invalidatePlanContext();
        _propertyContextChanges.value++;
      }

      if (prepareDeferredCheckIfQueued(
        clearSubmittedAttempt: true,
        statusMessage: appliedCount > 0
            ? (appliedCount == 1
                  ? 'Updated 1 HomeHero item location; checking latest save.'
                  : 'Updated $appliedCount HomeHero item locations; checking latest save.')
            : null,
      )) {
        return;
      }

      final remaining = [
        for (final move in batch)
          if (!settledIds.contains(move.itemId)) move,
        ...pending.moves.skip(batch.length),
      ];

      if (remaining.isEmpty &&
          conflictCount == 0 &&
          deletedCount == 0 &&
          invalidCount == 0) {
        setState(() {
          _clearPendingLocationMovesFields();
          _setStatus(
            appliedCount == 1
                ? 'Updated 1 HomeHero item location.'
                : 'Updated $appliedCount HomeHero item locations.',
            isError: false,
          );
        });
        return;
      }

      if (conflictCount == 0 && deletedCount == 0 && invalidCount == 0) {
        // First batch of 50 succeeded; prepare next batch with a fresh requestId.
        setState(() {
          _pendingLocationMoves = pending.copyWith(moves: remaining);
          _pendingMovesRequestId = _generateUuidV4();
          _submittedReconcileAttempt = null;
          _reconcilingLocationMoves = false;
          _pendingMovesNeedsRefresh = false;
          _pendingMovesError = null;
          _setStatus(
            'Updated $appliedCount HomeHero item locations (${remaining.length} remaining).',
            isError: false,
          );
        });
        return;
      }

      final issueParts = <String>[
        if (conflictCount > 0)
          '$conflictCount changed in HomeHero since saving',
        if (deletedCount > 0) '$deletedCount deleted in HomeHero',
        if (invalidCount > 0) '$invalidCount target room unavailable',
      ];
      final prefix = appliedCount > 0 ? 'Updated $appliedCount; ' : '';
      setState(() {
        _pendingLocationMoves = remaining.isEmpty
            ? null
            : pending.copyWith(moves: remaining);
        if (remaining.isEmpty) {
          _pendingMovesPlanId = null;
        }
        _pendingMovesRequestId = null;
        _submittedReconcileAttempt = null;
        _reconcilingLocationMoves = false;
        _pendingMovesNeedsRefresh = remaining.isNotEmpty;
        _pendingMovesError =
            '$prefix${issueParts.join(', ')}. Refresh to re-check or keep as draft only.';
        _setStatus(_pendingMovesError!, isError: true);
      });
    } on AccountException catch (error) {
      if (!isStillCurrentOp()) return;
      final definitiveRefusal = switch (error.code) {
        'sync-entitlement-required' ||
        'revision-conflict' ||
        'current-home-required' ||
        'move-not-eligible' ||
        'idempotency-conflict' => true,
        _ => false,
      };
      if (prepareDeferredCheckIfQueued(
        clearSubmittedAttempt: definitiveRefusal,
      )) {
        return;
      }
      setState(() {
        _reconcilingLocationMoves = false;
        switch (error.code) {
          case 'sync-entitlement-required':
            _submittedReconcileAttempt = null;
            _pendingLocationMoves = pending.copyWith(syncAllowed: false);
            _pendingMovesError =
                'HomeHero Sync is required to update inventory locations.';
          case 'revision-conflict' ||
              'current-home-required' ||
              'move-not-eligible' ||
              'idempotency-conflict':
            _submittedReconcileAttempt = null;
            _pendingMovesRequestId = null;
            _pendingMovesNeedsRefresh = true;
            _pendingMovesError = error.message;
          default:
            // Keep `_submittedReconcileAttempt` and `_pendingMovesRequestId`
            // intact so retrying (directly or after an unchanged Refresh)
            // reuses the same idempotency key.
            _pendingMovesError = error.message;
        }
        _setStatus(_pendingMovesError!, isError: true);
      });
    } on Object catch (error) {
      if (!isStillCurrentOp()) return;
      if (prepareDeferredCheckIfQueued(clearSubmittedAttempt: false)) {
        return;
      }
      setState(() {
        _reconcilingLocationMoves = false;
        _pendingMovesError = 'Could not update HomeHero: $error';
        _setStatus(_pendingMovesError!, isError: true);
      });
    } finally {
      _inFlightReconcileLocks.remove(lockToken);
      // If a save occurred while this lock remained held (including after an
      // observer enter/resume cycle invalidated the original preview), run the
      // deferred check now that no reconcile POST is in flight.
      if (deferredToRun == null &&
          _deferredPendingMovesCheckPlan != null &&
          mounted &&
          _hasIdleHostedWriter &&
          _hostedPlan?.id == _deferredPendingMovesCheckPlan!.id &&
          !_isCurrentPlanReconcileInFlight) {
        deferredToRun = _deferredPendingMovesCheckPlan;
        _deferredPendingMovesCheckPlan = null;
      }
      if (deferredToRun != null &&
          mounted &&
          _hasIdleHostedWriter &&
          _hostedPlan?.id == deferredToRun!.id &&
          !_isCurrentPlanReconcileInFlight) {
        unawaited(_checkPendingLocationMovesAfterSave(deferredToRun!));
      } else if (mounted) {
        setState(() {});
      }
    }
  }

  Widget _pendingLocationMovesBar(
    BuildContext context,
    PlannerPendingLocationMoves pending,
  ) {
    final theme = Theme.of(context);
    final moves = pending.moves;
    final batchSize = math.min(moves.length, _maxReconcileBatchSize);
    final confirmLabel = moves.length > _maxReconcileBatchSize
        ? 'Update HomeHero ($batchSize of ${moves.length})'
        : 'Update HomeHero';
    final headline = moves.length == 1
        ? 'Moved ${moves.first.itemName} to ${moves.first.toLocationName}. Update HomeHero?'
        : 'Moved ${moves.length} linked items to different rooms. Update HomeHero?';
    final syncBlocked = pending.syncAllowed == false;
    final busy =
        _reconcilingLocationMoves ||
        _isCurrentPlanReconcileInFlight ||
        _pendingMovesRefreshing;
    final showRefreshButton =
        !_reconcilingLocationMoves &&
        !_isCurrentPlanReconcileInFlight &&
        _hostedPlan != null &&
        (_pendingMovesError != null ||
            _pendingMovesNeedsRefresh ||
            syncBlocked);

    return Positioned(
      top: 12,
      left: 16,
      right: 16,
      child: Align(
        alignment: Alignment.topCenter,
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 680),
          child: Material(
            key: const ValueKey('pending-location-moves-bar'),
            elevation: 4,
            borderRadius: BorderRadius.circular(10),
            color: theme.colorScheme.surface.withValues(alpha: 0.97),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Icon(
                        Icons.swap_horiz,
                        size: 18,
                        color: theme.colorScheme.primary,
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text(
                          headline,
                          key: const ValueKey('pending-moves-headline'),
                          maxLines: 3,
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.labelLarge?.copyWith(
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                    ],
                  ),
                  if (moves.length == 1) ...[
                    const SizedBox(height: 2),
                    Padding(
                      padding: const EdgeInsets.only(left: 26),
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          if (moves.first.fromLocationName != null)
                            Text(
                              'From: ${moves.first.fromLocationName}',
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: theme.textTheme.bodySmall?.copyWith(
                                color: theme.colorScheme.onSurfaceVariant,
                              ),
                            ),
                          Text(
                            'To: ${moves.first.toLocationName}',
                            key: const ValueKey('pending-move-destination-0'),
                            maxLines: 2,
                            overflow: TextOverflow.ellipsis,
                            style: theme.textTheme.bodySmall?.copyWith(
                              color: theme.colorScheme.onSurface,
                              fontWeight: FontWeight.w500,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ] else if (moves.length > 1) ...[
                    const SizedBox(height: 4),
                    Padding(
                      padding: const EdgeInsets.only(left: 26),
                      child: ConstrainedBox(
                        constraints: const BoxConstraints(maxHeight: 132),
                        child: SingleChildScrollView(
                          key: const ValueKey('pending-moves-list'),
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              for (var i = 0; i < moves.length; i++) ...[
                                if (i > 0) const SizedBox(height: 4),
                                Text(
                                  moves[i].itemName,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: theme.textTheme.bodySmall?.copyWith(
                                    fontWeight: FontWeight.w600,
                                    color: theme.colorScheme.onSurface,
                                  ),
                                ),
                                if (moves[i].fromLocationName != null)
                                  Text(
                                    'From: ${moves[i].fromLocationName}',
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: theme.textTheme.bodySmall?.copyWith(
                                      color: theme.colorScheme.onSurfaceVariant,
                                    ),
                                  ),
                                Text(
                                  'To: ${moves[i].toLocationName}',
                                  key: ValueKey('pending-move-destination-$i'),
                                  maxLines: 2,
                                  overflow: TextOverflow.ellipsis,
                                  style: theme.textTheme.bodySmall?.copyWith(
                                    color: theme.colorScheme.onSurface,
                                    fontWeight: FontWeight.w500,
                                  ),
                                ),
                              ],
                            ],
                          ),
                        ),
                      ),
                    ),
                  ],
                  if (syncBlocked || _pendingMovesError != null) ...[
                    const SizedBox(height: 6),
                    Padding(
                      padding: const EdgeInsets.only(left: 26),
                      child: Text(
                        _pendingMovesError ?? 'HomeHero Sync is required to update inventory locations.',
                        key: const ValueKey('pending-moves-error'),
                        maxLines: 3,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: theme.colorScheme.error,
                        ),
                      ),
                    ),
                  ],
                  const SizedBox(height: 8),
                  Padding(
                    padding: const EdgeInsets.only(left: 26),
                    child: Wrap(
                      spacing: 8,
                      runSpacing: 6,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        FilledButton(
                          key: const ValueKey('pending-moves-confirm'),
                          onPressed:
                              busy || syncBlocked || _pendingMovesNeedsRefresh
                              ? null
                              : _confirmPendingLocationMoves,
                          style: FilledButton.styleFrom(
                            visualDensity: VisualDensity.compact,
                            padding: const EdgeInsets.symmetric(horizontal: 12),
                          ),
                          child: _reconcilingLocationMoves
                              ? const SizedBox(
                                  width: 14,
                                  height: 14,
                                  child: CircularProgressIndicator(
                                    strokeWidth: 2,
                                  ),
                                )
                              : Text(confirmLabel),
                        ),
                        OutlinedButton(
                          key: const ValueKey('pending-moves-keep-draft'),
                          onPressed: busy
                              ? null
                              : () => setState(() {
                                  _clearPendingLocationMovesFields();
                                  _setStatus(
                                    'Kept room changes in Planner without updating HomeHero.',
                                    isError: false,
                                  );
                                }),
                          style: OutlinedButton.styleFrom(
                            visualDensity: VisualDensity.compact,
                            padding: const EdgeInsets.symmetric(horizontal: 12),
                          ),
                          child: const Text('Keep as draft only'),
                        ),
                        if (showRefreshButton)
                          TextButton(
                            key: const ValueKey('pending-moves-refresh'),
                            onPressed: _pendingMovesRefreshing
                                ? null
                                : () => unawaited(
                                    _checkPendingLocationMovesAfterSave(
                                      _hostedPlan!,
                                      explicitRefresh: true,
                                    ),
                                  ),
                            style: TextButton.styleFrom(
                              visualDensity: VisualDensity.compact,
                            ),
                            child: _pendingMovesRefreshing
                                ? const SizedBox(
                                    width: 14,
                                    height: 14,
                                    child: CircularProgressIndicator(
                                      strokeWidth: 2,
                                    ),
                                  )
                                : Text(
                                    syncBlocked ? 'Recheck Sync' : 'Refresh',
                                  ),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  void _placeAssetIn3d(ThreeDPlacementRequest request) {
    if (_placing != 'asset' || _activePointer != null || !_acceptAssetPose()) {
      return;
    }
    final choice = _assetChoice;
    if (choice == null || _levelId == null) return;
    if (request.previewTarget == null) {
      setState(
        () => _setStatus(
          request.rejectReason ??
              'Click on the floor or a wall to place ${choice.model.name}',
          isError: false,
        ),
      );
      return;
    }
    unawaited(
      _placeChosenAsset(choice, Offset.zero, placement3d: request.placement3d),
    );
  }

  Future<bool> _placeChosenAsset(
    AssetChoice choice,
    Offset at, {
    Map<String, Object?>? placement3d,
  }) async {
    if (_blockEditWhileLiveSyncing()) return false;
    final core = _bridge;
    if (core == null) return false;
    if (choice.model.parametricSpec case final spec?) {
      Map<String, String>? savedColors;
      final presetKey = choice.model.parametricPreset;
      if (presetKey != null && presetKey.startsWith('saved:')) {
        final savedId = presetKey.substring('saved:'.length);
        final saved = _userConfig.savedParametricPresets
            .where((p) => p.id == savedId)
            .firstOrNull;
        if (saved != null && saved.materialColors.isNotEmpty) {
          savedColors = saved.materialColors;
        }
      }
      final request = <String, Object?>{
        'kind': 'placeParametric',
        'levelId': _levelId,
        'positionMm': [roundPositionMm(at.dx), roundPositionMm(at.dy)],
        'spec': spec,
        'displayName': choice.model.name,
        if (savedColors != null) 'materialColors': savedColors,
        if (placement3d != null) 'placement3d': placement3d,
      };
      return _fileAction(() async {
        Map<String, Object?>? result;
        try {
          result = await core.assetsInBackground(
            _handle,
            request,
          ) as Map<String, Object?>?;
        } catch (e) {
          if (mounted) {
            setState(() => _setStatus('Placement failed: $e', isError: true));
          }
          return false;
        }
        if (!mounted || result == null) return false;
        final placedLevelId = result['levelId'] as String?;
        if (placedLevelId != null && placedLevelId != _levelId) {
          _activateLevel(placedLevelId);
        }
        _setStatus('Placed ${choice.model.name}', isError: false);
        _refresh();
        final instanceId = result['instanceId'] as String;
        _showSelectionInspector();
        setState(() {
          _selection.selectForDrag(instanceId);
          _placing = null;
          _assetChoice = null;
          _resetAssetPlacementOptions();
        });
        return true;
      });
    }
    final catalog = choice.model.catalog;
    if (catalog != null &&
        !_embeddedModels.any((m) => m.digest == catalog.digest)) {
      final levelId = _levelId;
      if (placement3d == null &&
          levelId != null &&
          _catalogClient != null &&
          hasTrustworthyModelDimensions(catalog.dimensionsMm)) {
        // Place an immediately selectable & movable measured proxy (<50 ms)
        // while the catalog GLB finishes downloading/importing asynchronously.
        final proxy = MeasuredProxyAsset(
          id: _mintId(),
          levelId: levelId,
          catalog: catalog,
          position: Offset(roundPositionMm(at.dx), roundPositionMm(at.dy)),
          widthMm: catalog.dimensionsMm[0].toDouble(),
          depthMm: catalog.dimensionsMm[1].toDouble(),
          heightMm: catalog.dimensionsMm[2].toDouble(),
          rotationDeg: _assetPlaceRotationDeg,
        );
        _pendingMeasuredProxies[proxy.id] = proxy;
        _showSelectionInspector();
        setState(() {
          _selection.selectForDrag(proxy.id);
          _placing = null;
          _assetChoice = null;
          _resetAssetPlacementOptions();
          _setStatus(
            'Placed ${catalog.name} · loading 3D model…',
            isError: false,
          );
        });
        unawaited(
          _enqueueCatalogModelHydration(
            catalog,
            instanceId: proxy.id,
            affectsSave: true,
          ),
        );
        return true;
      }
      // 3D raycast placement or unmeasured model: finish awaiting prefetch
      // before committing so Rust receives verified embedded bytes.
      final state = await _enqueueCatalogModelHydration(
        catalog,
        affectsSave: true,
      );
      if (!mounted ||
          state == VisualResourceState.failed ||
          !_embeddedModels.any((m) => m.digest == catalog.digest)) {
        return false;
      }
    }
    final request = <String, Object?>{
      'kind': 'place',
      'levelId': _levelId,
      // Placement commits at whole-millimetre resolution (roundPositionMm).
      'positionMm': [roundPositionMm(at.dx), roundPositionMm(at.dy)],
      if (choice.model.file != null) 'file': choice.model.file,
      if (choice.model.sourceDirectory != null)
        'sourceDirectory': choice.model.sourceDirectory,
      if (choice.model.digest != null) 'digest': choice.model.digest,
      if (catalog?.role != null) 'role': catalog!.role,
      if (placement3d == null && _assetPlaceRotationDeg != 0.0)
        'rotationDeg': _assetPlaceRotationDeg,
      if (placement3d != null)
        'placement3d': placement3d
      else ...{
        if (catalog?.defaultAttachment == 'wall')
          'snapToWallElevationMm': (catalog!.defaultElevationMm ?? 1100)
              .toDouble()
        else if (catalog?.defaultAttachment == 'ceiling')
          'attachment': const {'kind': 'ceiling', 'dropMm': 0.0}
        else if (catalog?.defaultAttachment == 'floorSurface')
          'attachment': const {'kind': 'floorSurface', 'thicknessMm': 10.0},
      },
    };
    return _fileAction(() async {
      _setStatus('Importing ${choice.model.name}…', isError: false);
      Map<String, Object?>? result;
      try {
        result = await core.assetsInBackground(
          _handle,
          request,
        ) as Map<String, Object?>?;
      } catch (e) {
        if (mounted)
          setState(() => _setStatus('Model import failed: $e', isError: true));
        return false;
      }
      if (!mounted || result == null) return false;
      final placedLevelId = result['levelId'] as String?;
      if (placedLevelId != null && placedLevelId != _levelId) {
        _activateLevel(placedLevelId);
      }
      final diagnostic = result['sizingDiagnostic'] as String?;
      final source = result['sizingSource'];
      _setStatus(
        'Placed ${choice.model.name}${diagnostic != null
            ? ' · Using a 1 m cube: $diagnostic'
            : source == 'proportions'
            ? ' · Units unknown; proportions preserved at a 1 m longest dimension'
            : ''}',
        isError: diagnostic != null,
      );
      _refresh();
      final instanceId = result['instanceId'] as String;
      _showSelectionInspector();
      setState(() {
        _selection.selectForDrag(instanceId);
        _placing = null;
        _assetChoice = null;
        _resetAssetPlacementOptions();
      });
      return true;
    });
  }

  void _setAsset(
    AssetFootprint asset, {
    Offset? position,
    List<double>? values,
  }) {
    final raw =
        position ??
        (values == null ? asset.position : Offset(values[0], values[1]));
    // Single-item drags, dialog edits and resize pass-throughs all commit at
    // the editor's whole-millimetre placement resolution (roundPositionMm).
    final at = Offset(roundPositionMm(raw.dx), roundPositionMm(raw.dy));
    final pendingProxy = _pendingMeasuredProxies[asset.id];
    if (pendingProxy != null) {
      setState(() {
        pendingProxy.position = at;
        if (values != null) {
          final wChanged = (values[2] - pendingProxy.widthMm).abs() > 0.01;
          final dChanged = (values[3] - pendingProxy.depthMm).abs() > 0.01;
          final hChanged = (values[5] - pendingProxy.heightMm).abs() > 0.01;
          pendingProxy.widthMm = values[2];
          pendingProxy.depthMm = values[3];
          pendingProxy.rotationDeg = ((values[4] % 360.0) + 360.0) % 360.0;
          pendingProxy.heightMm = values[5];
          if (wChanged || dChanged || hChanged) {
            pendingProxy.dimensionsEdited = true;
          }
        }
      });
      _flushReadyProxies();
      return;
    }
    if (asset.isParametric && values != null) {
      final spec = Map<String, Object?>.from(asset.parametric!);
      final wChanged = (values[2] - asset.widthMm).abs() > 0.01;
      final dChanged = (values[3] - asset.depthMm).abs() > 0.01;
      final hChanged =
          asset.heightMm != null && (values[5] - asset.heightMm!).abs() > 0.01;
      if (wChanged || dChanged || hChanged) {
        spec['widthMm'] = values[2].roundToDouble();
        spec['depthMm'] = values[3].roundToDouble();
        spec['heightMm'] = values[5].roundToDouble();
        spec.remove('preset');
      }
      _assetMutation({
        'kind': 'updateParametric',
        'instanceId': asset.id,
        'spec': spec,
        'positionMm': [at.dx, at.dy],
        'rotationDeg': values[4],
      }, 'Edit ${asset.name}');
      return;
    }
    _assetMutation({
      'kind': 'set',
      'instanceId': asset.id,
      'positionMm': [at.dx, at.dy],
      'dimensionsMm': values == null
          ? [asset.widthMm, asset.depthMm]
          : [values[2], values[3]],
      'rotationDeg': values == null ? asset.rotationDeg : values[4],
      if (values != null) 'heightMm': values[5],
    }, 'Edit model');
  }

  Future<void> _editAsset(AssetFootprint asset) async {
    _cancelAssetPose();
    final handle = _handle;
    final height = await _assetHeight(asset);
    if (!mounted || _handle != handle) return;
    final values = await showDialog<List<double>>(
      context: context,
      builder: (_) => AssetPropertiesDialog(
        asset: asset,
        heightMm: height,
        units: _userConfig.unitSystem,
      ),
    );
    if (mounted && _handle == handle && values != null)
      _setAsset(asset, values: values);
  }

  void _updateParametricAsset(AssetFootprint asset, Map<String, Object?> spec) {
    _cancelAssetPose();
    _assetMutation({
      'kind': 'updateParametric',
      'instanceId': asset.id,
      'spec': spec,
    }, 'Update ${asset.name}');
  }

  void _applyAssetColors(AssetFootprint asset, Map<String, String> colors) {
    _cancelAssetPose();
    _assetMutation({
      'kind': 'colors',
      'instanceId': asset.id,
      'materialColors': colors,
    }, 'Edit model colors');
  }

  Future<void> _replaceAsset(AssetFootprint asset) async {
    _cancelAssetPose();
    await _fileAction(() async {
      final handle = _handle;
      final choice = await showDialog<ReplaceAssetRequest>(
        context: context,
        builder: (_) => ReplaceAssetDialog(
          asset: asset,
          units: _userConfig.unitSystem,
          embeddedModels: _embeddedModels,
          catalogModels: _drawerCatalogModels,
          directories: _libraryDirectories,
          onPickModelFile: _modelUploads
              ? (widget.modelPicker ?? pickModelFile)
              : null,
        ),
      );
      if (!mounted || choice == null || _handle != handle) return false;
      final core = _bridge;
      if (core == null) return false;

      String? resolvedDigest = choice.digest;
      String? preflightWarning;
      if (choice.targetKind == 'model') {
        if (choice.stagedBytes case final bytes?) {
          preflightWarning = modelImportSizePreflightWarning(
            choice.stagedFileName ?? 'model.glb',
            bytes.length,
            placed: true,
          );
          final reply = core.importModel(
            handle,
            choice.stagedFileName ?? 'model.glb',
            bytes,
          );
          if (!reply.succeeded) {
            _setStatus(
              'Model import failed: ${_lastError(core)}',
              isError: true,
            );
            return false;
          }
          final imported = jsonDecode(reply.text!) as Map<String, Object?>;
          resolvedDigest = imported['digest'] as String?;
        } else if (choice.catalogModel case final entry?) {
          final alreadyEmbedded = _embeddedModels.any(
            (m) => m.digest == entry.digest,
          );
          if (!alreadyEmbedded) {
            _setStatus('Downloading ${entry.name}…', isError: false);
            try {
              final bytes = await _catalogClient!.download(entry);
              if (!mounted || _handle != handle) return false;
              final reply = core.importModel(
                handle,
                'Domowik catalog (Apache-2.0)/${entry.name}.glb',
                bytes,
              );
              if (!reply.succeeded) {
                throw CoreException(reply.code, _lastError(core));
              }
              final imported = jsonDecode(reply.text!) as Map<String, Object?>;
              if (imported['digest'] != entry.digest) {
                throw StateError('Imported catalog digest changed');
              }
            } catch (e) {
              if (mounted) {
                _setStatus(
                  'Could not download ${entry.name}: $e',
                  isError: true,
                );
              }
              return false;
            }
          }
          resolvedDigest = entry.digest;
        }
      }

      final req = <String, Object?>{
        'kind': 'replaceSource',
        'instanceId': asset.id,
        'targetKind': choice.targetKind,
        if (resolvedDigest != null) 'digest': resolvedDigest,
        if (choice.file != null) 'file': choice.file,
        if (choice.sourceDirectory != null)
          'sourceDirectory': choice.sourceDirectory,
        if (choice.spec != null) 'spec': choice.spec,
        'sizing': choice.sizing,
        'rotationDeltaDeg': choice.rotationDeltaDeg,
        if (choice.displayName != null) 'displayName': choice.displayName,
      };
      final result = _assetMutation(req, 'Replace model');
      if (result != null && mounted && preflightWarning != null) {
        setState(() => _setStatus(preflightWarning!, isError: false));
      }
      return result != null;
    });
  }

  Future<void> _saveCurrentParametricPreset(
    AssetFootprint asset,
    String name,
  ) async {
    final spec = asset.parametric;
    final archetype = spec?['archetype'] as String?;
    if (spec == null || archetype == null) return;
    final cleanSpec = Map<String, Object?>.from(spec)..remove('preset');
    final preset = SavedParametricPreset(
      id: 'u-${DateTime.now().microsecondsSinceEpoch}',
      name: name,
      archetype: archetype,
      spec: cleanSpec,
      materialColors: Map<String, String>.from(asset.materialColors),
    );
    try {
      await _userConfig.saveParametricPreset(preset);
      if (mounted) {
        setState(
          () => _setStatus('Saved preset "${preset.name}"', isError: false),
        );
      }
    } catch (e) {
      if (mounted) {
        setState(() => _setStatus('Could not save preset: $e', isError: true));
      }
    }
  }

  void _applySavedParametricPreset(
    AssetFootprint asset,
    SavedParametricPreset saved,
  ) {
    _cancelAssetPose();
    _assetMutation({
      'kind': 'updateParametric',
      'instanceId': asset.id,
      'spec': Map<String, Object?>.from(saved.spec),
      'materialColors': saved.materialColors,
    }, 'Apply preset "${saved.name}"');
  }

  Future<void> _deleteSavedParametricPreset(String presetId) async {
    try {
      await _userConfig.deleteParametricPreset(presetId);
      if (mounted) setState(() {});
    } catch (e) {
      if (mounted) {
        setState(
          () => _setStatus('Could not delete preset: $e', isError: true),
        );
      }
    }
  }

  Future<void> _editAssetColors(AssetFootprint asset) async {
    await _fileAction(() async {
      final core = _bridge;
      if (core == null) return false;
      final handle = _handle;
      try {
        final raw = await core.assetsInBackground(handle, {
          'kind': 'materials',
          'instanceId': asset.id,
        }) as List;
        if (!mounted || _handle != handle) return false;
        final materials = [
          for (final entry in raw)
            SolidColorMaterial(
              entry['key'] as String,
              entry['name'] as String,
              '#${(entry['color'] as List).take(3).map((v) => ((v as num) * 255).round().clamp(0, 255).toRadixString(16).padLeft(2, '0')).join().toUpperCase()}',
            ),
        ];
        final colors = await showDialog<Map<String, String>>(
          context: context,
          builder: (_) => SolidColorsDialog(
            title: '${asset.name} · colors',
            materials: materials,
            colors: asset.materialColors,
          ),
        );
        if (!mounted || colors == null || _handle != handle) return false;
        _assetMutation({
          'kind': 'colors',
          'instanceId': asset.id,
          'materialColors': colors,
        }, 'Edit model colors');
        return true;
      } catch (e) {
        _setStatus('Cannot edit model colors: $e', isError: true);
        return false;
      }
    });
  }

  /// One wall: each face is named by the room beside it. Several walls:
  /// both faces together, since sides differ per wall orientation.
  Future<void> _editWallColors(List<Wall> walls) async {
    final sides = walls.length == 1 ? _derived.wallSides[walls.first.id] : null;
    if (sides != null) return _editWallFaces(walls.first, sides);
    await _fileAction(() async {
      final common = walls.every((w) => w.color == walls.first.color)
          ? walls.first.color
          : null;
      final colors = await showDialog<Map<String, String>>(
        context: context,
        builder: (_) => SolidColorsDialog(
          title: walls.length == 1
              ? 'Wall color'
              : '${walls.length} walls · color',
          materials: const [
            SolidColorMaterial('wall', 'Wall color (both sides)', '#E8DCC4'),
          ],
          colors: {if (common != null) 'wall': common},
        ),
      );
      if (!mounted || colors == null) return false;
      _gesture({
        'kind': 'setWallColors',
        'wallIds': walls.map((w) => w.id).toList(),
        'color': colors['wall'],
      }, 'Edit wall colors');
      return true;
    });
  }

  Future<void> _editWallFaces(Wall wall, WallSidesView sides) async {
    final [left, right] = sides.rooms;
    final names = left != null && left == right
        ? ['$left (left)', '$right (right)']
        : [
            left ?? (right == null ? 'Left' : 'Other'),
            right ?? (left == null ? 'Right' : 'Other'),
          ];
    await _fileAction(() async {
      final handle = _handle;
      final colors = await showDialog<Map<String, String>>(
        context: context,
        builder: (_) => SolidColorsDialog(
          title: 'Wall color',
          materials: [
            SolidColorMaterial('left', '${names[0]} side', '#E8DCC4'),
            SolidColorMaterial('right', '${names[1]} side', '#E8DCC4'),
          ],
          colors: {
            if (sides.colors[0] != null) 'left': sides.colors[0]!,
            if (sides.colors[1] != null) 'right': sides.colors[1]!,
          },
        ),
      );
      if (!mounted || colors == null || _handle != handle) return false;
      _gesture({
        'kind': 'setWallFaces',
        'wallId': wall.id,
        'faces': [colors['left'], colors['right']],
      }, 'Edit wall colors');
      return true;
    });
  }

  /// Colors every wall face bounding a named room in one undoable step.
  Future<void> _paintRoom(Ring room) async {
    final roomId = room.recordId;
    if (roomId == null) return;
    await _fileAction(() async {
      final handle = _handle;
      final colors = await showDialog<Map<String, String>>(
        context: context,
        builder: (_) => SolidColorsDialog(
          title: '${room.label ?? 'Room'} · wall color',
          materials: const [
            SolidColorMaterial('walls', 'Walls facing this room', '#E8DCC4'),
          ],
          colors: const {},
        ),
      );
      if (!mounted || colors == null || _handle != handle) return false;
      _gesture({
        'kind': 'paintRoom',
        'roomId': roomId,
        'color': colors['walls'],
      }, 'Paint room walls');
      return true;
    });
  }

  /// Picks a built-in floor finish preset (or clears to default) for a named room.
  Future<void> _setRoomFloorFinish(Ring room) async {
    final roomId = room.recordId;
    if (roomId == null) return;
    final current = _derived.roomRecords
        .where((r) => r.id == roomId)
        .firstOrNull
        ?.floorStyleRef;
    await _fileAction(() async {
      final handle = _handle;
      final chosen = await showDialog<(bool, String?)>(
        context: context,
        builder: (dialogContext) => SimpleDialog(
          title: Text('${room.label ?? 'Room'} · floor finish'),
          children: [
            SimpleDialogOption(
              onPressed: () => Navigator.pop(dialogContext, (true, null)),
              child: Row(
                children: [
                  const SizedBox(width: 18, height: 18),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Text(
                      'Default floor',
                      style: TextStyle(
                        fontWeight: current == null ? FontWeight.w600 : null,
                      ),
                    ),
                  ),
                ],
              ),
            ),
            for (final (id, label, color) in floorFinishPresets)
              SimpleDialogOption(
                onPressed: () => Navigator.pop(dialogContext, (true, id)),
                child: Row(
                  children: [
                    Container(
                      width: 18,
                      height: 18,
                      decoration: BoxDecoration(
                        color: color,
                        borderRadius: BorderRadius.circular(4),
                        border: Border.all(color: Colors.black26),
                      ),
                    ),
                    const SizedBox(width: 10),
                    Expanded(
                      child: Text(
                        label,
                        style: TextStyle(
                          fontWeight: current == id ? FontWeight.w600 : null,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
          ],
        ),
      );
      if (!mounted || chosen == null || _handle != handle) return false;
      _gesture({
        'kind': 'setRoom',
        'roomId': roomId,
        'floorStyleRef': chosen.$2,
      }, 'Set floor finish');
      return true;
    });
  }

  Future<void> _editDoorColor(Aperture door) async {
    await _fileAction(() async {
      final handle = _handle;
      final colors = await showDialog<Map<String, String>>(
        context: context,
        builder: (_) => SolidColorsDialog(
          title: 'Door color',
          materials: [
            SolidColorMaterial(
              'door',
              'Door leaf',
              door.originalColor ?? '#9E6B40',
            ),
          ],
          colors: {if (door.color != null) 'door': door.color!},
        ),
      );
      if (!mounted || colors == null || _handle != handle) return false;
      _gesture({
        'kind': 'setDoorAppearance',
        'openingId': door.id,
        'color': colors['door'],
        'doorStyle': door.doorStyle,
      }, 'Edit door color');
      return true;
    });
  }

  Future<double> _assetHeight(AssetFootprint asset) async {
    if (asset.heightMm != null) return asset.heightMm!;
    // Legacy plans inferred height from stored width. Measure off the UI thread
    // only when editing them; leave their document metadata untouched otherwise.
    try {
      final core = _bridge;
      if (core != null) {
        final size = await core.assetsInBackground(_handle, {
          'kind': 'size',
          'instanceId': asset.id,
        }) as Map<String, Object?>;
        return math.max(
          1.0,
          asset.widthMm * (size['heightRatio'] as num).toDouble(),
        );
      }
    } catch (_) {
      /* Missing models retain the legacy cube height. */
    }
    return asset.widthMm;
  }

  Future<void> _resizeAsset(AssetFootprint asset) async {
    _cancelAssetPose();
    final handle = _handle;
    final height = await _assetHeight(asset);
    if (!mounted || _handle != handle) return;
    final size = await showDialog<List<double>>(
      context: context,
      builder: (_) => ResizeAssetDialog(
        units: _userConfig.unitSystem,
        asset: asset,
        heightMm: height,
        preview: _modelPreviews[asset.previewKey],
      ),
    );
    if (mounted && _handle == handle && size != null) {
      _setAsset(
        asset,
        values: [
          asset.position.dx,
          asset.position.dy,
          size[0],
          size[1],
          asset.rotationDeg,
          size[2],
        ],
      );
    }
  }

  Future<void> _assetContextMenu(PointerDownEvent event) async {
    if (_poseAssetId != null ||
        _activePointer != null ||
        _navigationStart != null ||
        _placing != null)
      return;
    _pointerKind = event.kind;
    final at = _view.toPlan(event.localPosition);
    final hits = _hitsAt(at);
    final hit = hits?.firstOrNull;
    AssetFootprint? asset;
    if (hit != null && hit.kind == 'asset-footprint') {
      asset = _activeAssets.where((a) => a.id == hit.entityId).firstOrNull;
    }
    // Empty space still offers Paste while the clipboard holds instances;
    // otherwise the menu belongs to the hit model alone.
    if (asset == null && _clipboardCount == 0) return;
    final handle = _handle;
    final overlay = Overlay.of(context).context.findRenderObject() as RenderBox;
    final point = overlay.globalToLocal(event.position);
    final choice = await showMenu<String>(
      context: context,
      position: RelativeRect.fromRect(
        Rect.fromLTWH(point.dx, point.dy, 0, 0),
        Offset.zero & overlay.size,
      ),
      items: [
        if (asset != null) ...const [
          PopupMenuItem(value: 'select', child: Text('Select')),
          PopupMenuItem(value: 'resize', child: Text('Resize…')),
          PopupMenuItem(value: 'rotate', child: Text('Rotate…')),
          PopupMenuDivider(),
          PopupMenuItem(value: 'copy', child: Text('Copy')),
          PopupMenuItem(value: 'cut', child: Text('Cut')),
        ],
        if (_clipboardCount > 0)
          const PopupMenuItem(value: 'paste', child: Text('Paste here')),
      ],
    );
    if (!mounted || _handle != handle || choice == null) return;
    if (choice == 'paste') {
      _pasteClipboard(at: at);
      return;
    }
    if (asset == null) return;
    final picked = asset;
    _showSelectionInspector();
    setState(() => _selection.selectForDrag(picked.id));
    if (choice == 'resize') await _resizeAsset(picked);
    if (choice == 'rotate') await _rotateAsset(picked);
    if (choice == 'copy') _copySelection(cut: false);
    if (choice == 'cut') _copySelection(cut: true);
  }

  Future<void> _rotateAsset(AssetFootprint asset, {bool show3d = true}) async {
    if (_poseAssetId == asset.id || !_acceptAssetPose()) return;
    _cancelDrag();
    final handle = _handle;
    final height = await _assetHeight(asset);
    if (!mounted || _handle != handle || _selected != asset.id) return;
    _showSelectionInspector();
    _canvasFocus.requestFocus();
    setState(() {
      _wallChainTool = false;
      _chain.clear();
      _placing = null;
      _assetChoice = null;
      _resetAssetPlacementOptions();
      _poseHeight = height;
      _selection.selectForDrag(asset.id);
      _poseAssetId = asset.id;
      // Seeded at the editor's whole-millimetre placement resolution, so an
      // untouched Apply equals the panel seeds and never dispatches a
      // rounding-only history entry.
      _poseInitial = [
        roundPositionMm(asset.position.dx),
        roundPositionMm(asset.position.dy),
        roundPositionMm(asset.elevationMm),
        asset.rotationXDeg,
        asset.rotationYDeg,
        asset.rotationDeg,
      ];
      _poseDraft = List.of(_poseInitial!);
      _poseDraftValid = true;
      if (show3d && _graphicsPolicy.allows3d) _viewMode = 'split';
    });
    if (show3d) _rememberViewMode();
  }

  void _previewAssetPose(List<double> values) {
    setState(() => _poseDraft = List.of(values));
    _pendingPose = List.of(values);
    if (_poseFrameScheduled) return;
    _poseFrameScheduled = true;
    WidgetsBinding.instance.scheduleFrameCallback((_) {
      _poseFrameScheduled = false;
      final pending = _pendingPose;
      _pendingPose = null;
      if (mounted && pending != null && _poseAssetId != null)
        _sendAssetPosePreview(pending);
    });
  }

  /// The furniture a drag would move and the offset its release commits, or
  /// null when the drag has no 3D preview (walls, openings, mixed groups).
  (List<String>, Offset)? get _dragPreviewTarget {
    final from = _dragFrom, to = _dragTo;
    if (from == null || to == null || !_dragClassified) return null;
    if (_mode == _DragMode.asset) {
      if (_pendingMeasuredProxies.containsKey(_dragWall)) return null;
      final asset = _activeAssets.where((a) => a.id == _dragWall).firstOrNull;
      if (asset == null) return null;
      // Match _setAsset's whole-millimetre commit so 3D shows the result.
      final p = asset.position + to - from;
      final at = Offset(roundPositionMm(p.dx), roundPositionMm(p.dy));
      return ([asset.id], at - asset.position);
    }
    if (_mode == _DragMode.group) {
      final ids = _selection.ids;
      final assets = {
        for (final a in _activeAssets)
          if (!_pendingMeasuredProxies.containsKey(a.id)) a.id,
      };
      if (ids.isEmpty || !ids.every(assets.contains)) return null;
      return (ids.toList(), to - from);
    }
    return null;
  }

  /// Sends at most one translation preview per frame, using the latest drag.
  void _scheduleDragPreview() {
    if (_dragPreviewScheduled ||
        _effectiveViewMode == '2d' ||
        _poseAssetId != null ||
        _dragPreviewTarget == null)
      return;
    _dragPreviewScheduled = true;
    WidgetsBinding.instance.scheduleFrameCallback((_) {
      _dragPreviewScheduled = false;
      final target = _dragPreviewTarget;
      if (!mounted || target == null || _activePointer == null) return;
      final (ids, delta) = target;
      final result = _assetRequest({
        'kind': 'translatePreview',
        'instanceIds': ids,
        'deltaMm': [delta.dx, delta.dy],
      });
      if (result == null) return;
      setState(() {
        _dragPreviewActive = true;
        _posePreviewRevision++;
      });
    });
  }

  void _clearDragPreview() {
    if (!_dragPreviewActive) return;
    _dragPreviewActive = false;
    _assetRequest({'kind': 'clearPosePreview'});
    _posePreviewRevision++;
  }

  void _sendAssetPosePreview(List<double> values) {
    final id = _poseAssetId;
    if (id == null) return;
    final pendingProxy = _pendingMeasuredProxies[id];
    if (pendingProxy != null) {
      setState(() {
        pendingProxy.position = Offset(
          roundPositionMm(values[0]),
          roundPositionMm(values[1]),
        );
        pendingProxy.elevationMm = roundPositionMm(values[2]);
        pendingProxy.rotationXDeg = values[3];
        pendingProxy.rotationYDeg = values[4];
        pendingProxy.rotationDeg = ((values[5] % 360.0) + 360.0) % 360.0;
      });
      return;
    }
    final result = _assetRequest({
      'kind': 'pose',
      'instanceId': id,
      'positionMm': values.sublist(0, 3),
      'rotationDeg': values.sublist(3),
      'preview': true,
      'heightMm': _poseHeight,
    });
    if (result != null) {
      final response = result as Map<String, Object?>;
      setState(() {
        _assetInstances = [
          for (final a in response['instances'] as List)
            AssetFootprint.fromJson(a as Map<String, Object?>),
        ];
        _posePreviewRevision++;
      });
    } else {
      _refresh(); // Surface failures, including a stopped browser core.
    }
  }

  void _applyAssetPose(List<double> values) {
    if (_blockEditWhileLiveSyncing()) return;
    _pendingPose = null;
    final id = _poseAssetId, initial = _poseInitial;
    if (id == null || initial == null) return;
    final pendingProxy = _pendingMeasuredProxies[id];
    if (pendingProxy != null) {
      setState(() {
        pendingProxy.position = Offset(
          roundPositionMm(values[0]),
          roundPositionMm(values[1]),
        );
        pendingProxy.elevationMm = roundPositionMm(values[2]);
        pendingProxy.rotationXDeg = values[3];
        pendingProxy.rotationYDeg = values[4];
        pendingProxy.rotationDeg = ((values[5] % 360.0) + 360.0) % 360.0;
        _poseAssetId = null;
        _poseInitial = null;
        _poseDraft = null;
      });
      _flushReadyProxies();
      return;
    }
    if (List.generate(6, (i) => values[i] == initial[i]).every((v) => v)) {
      _cancelAssetPose();
      return;
    }
    final result = _assetRequest({
      'kind': 'pose',
      'instanceId': id,
      'positionMm': values.sublist(0, 3),
      'rotationDeg': values.sublist(3),
      'heightMm': _poseHeight,
    });
    if (result == null) {
      setState(() {}); // Show the refusal while retaining the editable draft.
      return;
    }
    setState(() {
      _poseAssetId = null;
      _poseInitial = null;
      _poseDraft = null;
      _posePreviewRevision++;
    });
    _refresh();
  }

  bool get _poseHasChanges {
    final draft = _poseDraft, initial = _poseInitial;
    return _poseAssetId != null &&
        _poseDraftValid &&
        draft != null &&
        initial != null &&
        List.generate(6, (i) => draft[i] != initial[i]).any((v) => v);
  }

  /// Finish the latest draft, including input still queued for a preview frame.
  /// Refusal keeps rotation active and prevents the click's follow-up action.
  bool _acceptAssetPose() {
    if (_poseAssetId == null) return true;
    if (!_poseDraftValid) {
      setState(
        () => _setStatus(
          'Fix invalid placement values before finishing.',
          isError: true,
        ),
      );
      return false;
    }
    _cancelDrag();
    final values = _poseDraft;
    if (values == null) return false;
    _applyAssetPose(List.of(values));
    return _poseAssetId == null;
  }

  void _cancelAssetPose() {
    if (_assetRotationDrag != null) _cancelDrag();
    _pendingPose = null;
    final id = _poseAssetId;
    if (id == null) return;
    final pendingProxy = _pendingMeasuredProxies[id];
    if (pendingProxy != null) {
      final initial = _poseInitial;
      setState(() {
        if (initial != null) {
          pendingProxy.position = Offset(initial[0], initial[1]);
          pendingProxy.elevationMm = initial[2];
          pendingProxy.rotationXDeg = initial[3];
          pendingProxy.rotationYDeg = initial[4];
          pendingProxy.rotationDeg = initial[5];
        }
        _poseAssetId = null;
        _poseInitial = null;
        _poseDraft = null;
      });
      _flushReadyProxies();
      return;
    }
    _assetRequest({'kind': 'clearPosePreview'});
    _poseAssetId = null;
    _poseInitial = null;
    _poseDraft = null;
    _posePreviewRevision++;
    _refresh();
  }

  Future<void> _loadModelPreviews() async {
    if (_previewWorkerRunning || !mounted) return;
    final core = _bridge;
    if (core == null) return;
    _previewWorkerRunning = true;
    try {
      while (mounted && _handle != 0) {
        final visible = [
          ..._activeAssets,
          for (final layer in _backgroundLevels) ...layer.assets,
        ];
        final asset = visible
            .where(
              (a) =>
                  !a.isPlaceholder &&
                  !_modelPreviews.containsKey(a.previewKey) &&
                  !_modelPreviewErrors.containsKey(a.previewKey),
            )
            .firstOrNull;
        if (asset == null) break;
        final handle = _handle;
        final assetRevision = _assetRevision;
        final key = (handle, asset.previewKey);
        _previewPending.add(key);
        ui.Image? image;
        String? error;
        try {
          // Request by immutable source identity (`spec` or `digest`) rather
          // than mutable `instanceId` so a concurrent source replacement can
          // never cache the new source's PNG under the previous `previewKey`.
          final payload = await core.assetsInBackground(handle, {
            'kind': 'preview',
            if (asset.parametric != null) 'spec': asset.parametric,
            if (asset.parametric == null && asset.digest != null)
              'digest': asset.digest,
            if (asset.parametric == null && asset.digest == null)
              'instanceId': asset.id,
            'materialColors': asset.materialColors,
          }) as Map<String, Object?>;
          final png = Uint8List.fromList((payload['png'] as List).cast<int>());
          final codec = await ui.instantiateImageCodec(png);
          try {
            image = (await codec.getNextFrame()).image;
          } finally {
            codec.dispose();
          }
        } catch (e) {
          error = '$e';
        }
        _previewPending.remove(key);
        if (!mounted || _handle != handle) {
          image?.dispose();
          continue;
        }
        setState(() {
          if (image != null) {
            // 128 previews at 256² RGBA is at most 32 MiB. Evict an old,
            // currently invisible preview before admitting another.
            if (_modelPreviews.length >= 128) {
              final used = visible.map((a) => a.previewKey).toSet();
              final victim = _modelPreviews.keys
                  .where((d) => !used.contains(d))
                  .firstOrNull;
              if (victim != null) {
                _modelPreviews[victim]!.dispose();
                _modelPreviews = {..._modelPreviews}..remove(victim);
              } else {
                image!.dispose();
                image = null;
                error = 'Visible model preview cache is full';
              }
            }
            if (image != null) {
              _modelPreviews = {..._modelPreviews, asset.previewKey: image!};
              if (asset.digest case final digest?) {
                _assetHydration.markDetailed(digest);
              }
            }
          }
          // A failure from before an asset change may no longer hold; the
          // next pass retries against the new content.
          if (error != null && assetRevision == _assetRevision)
            _modelPreviewErrors = {
              ..._modelPreviewErrors,
              asset.previewKey: error!,
            };
        });
      }
    } finally {
      _previewWorkerRunning = false;
    }
  }

  /// Core errors use stable IDs for diagnostics. Resolve known entities before
  /// showing an error; unknown IDs are not useful to someone editing a plan.
  String _readableError(String message) {
    final names = <String, String>{
      for (final level in _levels)
        level.id: level.name.trim().isEmpty ? 'unnamed level' : level.name,
    };
    for (final walls in _wallsByLevel.values) {
      for (var i = 0; i < walls.length; i++) {
        names[walls[i].id] = 'wall segment ${i + 1}';
      }
    }
    return message.replaceAllMapped(
      RegExp(r'\b[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\b'),
      (match) => names[match.group(0)] ?? 'an object',
    );
  }

  static String _describe(int code) {
    switch (code) {
      case ok:
        return 'ok';
      case invalidArgument:
        return 'invalid argument';
      case unknownHandle:
        return 'unknown handle';
      case unknownBuffer:
        return 'unknown buffer';
      case malformedRequest:
        return 'malformed request';
      case rejected:
        return 'rejected by the core';
      case panicContained:
        return 'panic contained';
      case canceled:
        return 'canceled';
      default:
        return 'status $code';
    }
  }

  void _setStatus(String message, {required bool isError}) {
    _status = message;
    _statusIsError = isError;
  }

  /// Reads `planState`'s additive `warnings` array. Known entity references are
  /// resolved against the current snapshot: levels have their document names,
  /// while unnamed walls get deterministic per-level labels. A warning code
  /// this build does not recognise still falls back to its native message.
  static List<String> _parseWarnings(
    Map<String, Object?> state, {
    Iterable<LevelInfo> levels = const <LevelInfo>[],
    Map<String, List<Wall>> wallsByLevel = const <String, List<Wall>>{},
  }) {
    final levelNames = <String, String>{
      for (final level in levels)
        level.id: level.name.trim().isEmpty ? 'Unnamed level' : level.name,
    };
    final entityNames = <String, String>{...levelNames};
    for (final walls in wallsByLevel.values) {
      for (var i = 0; i < walls.length; i++) {
        entityNames[walls[i].id] = 'Wall segment ${i + 1}';
      }
    }

    String levelName(Object? id) =>
        id is String ? levelNames[id] ?? 'Unknown level' : 'Unknown level';
    String wallName(Object? id) =>
        id is String ? entityNames[id] ?? 'Unknown wall' : 'Unknown wall';
    String replaceEntityIds(String message) {
      var formatted = message;
      for (final entry in entityNames.entries) {
        formatted = formatted.replaceAll(entry.key, entry.value);
      }
      return formatted;
    }

    final raw = state['warnings'] as List<Object?>? ?? const [];
    return raw
        .map((w) {
          final map = w as Map<String, Object?>?;
          if (map == null) return null;
          switch (map['code']) {
            case 'wall-area-overlap':
              return '${wallName(map['wall'])} and '
                  '${wallName(map['other'])} on ${levelName(map['level'])} '
                  'overlap in thickness, but their axes do not meet';
            case 'slab-intrudes-below-level':
              return '${levelName(map['level'])}: its floor slab reaches below '
                  'the finished floor of ${levelName(map['below'])}';
            case 'ceiling-below-wall-height':
              return '${levelName(map['level'])}: ceiling height is below the '
                  'default wall height';
            case 'duplicate-elevation':
              return '${levelName(map['level'])}: shares elevation with '
                  '${levelName(map['other'])}';
            default:
              final message = map['message'] as String?;
              return message == null ? null : replaceEntityIds(message);
          }
        })
        .whereType<String>()
        .toList();
  }

  static int _countWallOverlaps(Map<String, Object?> state) =>
      (state['warnings'] as List<Object?>? ?? const [])
          .where(
            (warning) =>
                warning is Map<String, Object?> &&
                warning['code'] == 'wall-area-overlap',
          )
          .length;

  static List<Set<String>> _warningTargets(Map<String, Object?> state) => [
    for (final item in state['warnings'] as List<Object?>? ?? const [])
      {
        if (item is Map<String, Object?>)
          for (final key in ['wall', 'other', 'level', 'below'])
            if (item[key] is String) item[key] as String,
      },
  ];

  /// Re-reads the document from the core and repaints.
  void _refresh({String? hotReloadFallbackLevelName}) {
    _clearRoomCommitPulse();
    final bridge = _bridge;
    if (bridge == null || _handle == 0) {
      return;
    }
    final failure = bridge.failure;
    if (failure != null) {
      // Only the browser core can stop; its state is gone with it.
      setState(
        () => _loadError =
            'The core stopped and this plan cannot continue. Unsaved changes '
            'are lost; reload the page to start again.\n\n$failure',
      );
      return;
    }
    {
      final stateReply = bridge.state(_handle);
      if (!stateReply.succeeded) {
        setState(
          () => _setStatus(
            'session state failed: ${_describe(stateReply.code)}',
            isError: true,
          ),
        );
        return;
      }
      final state = jsonDecode(stateReply.text!) as Map<String, Object?>;
      final assetState =
          _assetRequest({'kind': 'list'}) as Map<String, Object?>?;
      if (assetState != null) {
        _assetDirectories = (assetState['directories'] as List).cast<String>();
        _embeddedModels = [
          for (final m in assetState['models'] as List)
            LibraryModel(
              name: m['name'] as String? ?? 'Model',
              digest: m['digest'] as String,
              sourceDescription: m['source'] as String?,
            ),
        ];
        _assetInstances = [
          for (final a in assetState['instances'] as List)
            AssetFootprint.fromJson(a as Map<String, Object?>),
        ];
        _clipboardCount =
            assetState['clipboardCount'] as int? ?? _clipboardCount;
      }
      final revision = state['document_revision'] as int;
      final dirty = state['dirty'] as bool;
      final assetRevision = state['asset_revision'] as int? ?? 0;
      _observePropertyContext(
        documentRevision: revision,
        levelId: _levelId,
        dirty: dirty,
      );
      if (!_resetLevelView &&
          _geometryCache.session == _handle &&
          revision == _documentRevision &&
          assetRevision == _assetRevision) {
        // A read/save/refusal changes no scene input or selection-cycle state.
        setState(() {
          _dirty = state['dirty'] as bool;
          _undoDepth = state['undo_depth'] as int;
          _redoDepth = state['redo_depth'] as int;
          _warnings = _parseWarnings(
            state,
            levels: _levels,
            wallsByLevel: _wallsByLevel,
          );
          _wallOverlapCount = _countWallOverlaps(state);
          _warningEntities = _warningTargets(state);
          if (_levelView.paintOrder.any(
            (level) => !_geometryCache.contains(level.id),
          )) {
            _rebuildVisibleScene(); // Retry a previously failed native read.
          }
          _openPlans = bridge.openPlans();
          _outstandingBuffers = bridge.outstandingBuffers();
        });
        return;
      }
      final snapshot = bridge.snapshot(_handle);
      if (!snapshot.succeeded) {
        setState(
          () => _setStatus(
            'snapshot failed: ${_describe(snapshot.code)}',
            isError: true,
          ),
        );
        return;
      }
      final document = jsonDecode(snapshot.text!) as Map<String, Object?>;
      final geometryInputs = <String, List<Object?>>{};
      final documentId = document['documentId'] as String?;
      final levels = (document['levels'] as List<Object?>? ?? const [])
          .map((e) => e as Map<String, Object?>)
          .map((l) {
            geometryInputs[l['id'] as String] = [
              l,
              <Object?>[],
              <Object?>[],
              <Object?>[],
              // Room records. They are an input to the native derivation —
              // the label, its anchor and every status come out of it — so a
              // rename that did not appear in this key would leave the cached
              // payload in place and the new name invisible until something
              // else moved.
              <Object?>[],
            ];
            return LevelInfo(
              id: l['id'] as String,
              name: (l['name'] as String?) ?? 'Level',
              elevationMm: (l['elevationMm'] as num).toDouble(),
              floorThicknessMm: (l['floorThicknessMm'] as num).toDouble(),
              defaultWallHeightMm: (l['defaultWallHeightMm'] as num).toDouble(),
              defaultCeilingHeightMm: (l['defaultCeilingHeightMm'] as num)
                  .toDouble(),
              // The stored panel ordinal (issue 0115), when the document
              // carries one. Ordinals are u53-capped by the format, so the
              // double round trip is exact.
              displayOrder: (l['displayOrder'] as num?)?.toInt(),
            );
          })
          .toList();
      final wallsByLevel = <String, List<Wall>>{};
      final wallsById = <String, Wall>{};
      final wallLevels = <String, String>{};
      for (final entry in (document['walls'] as List<Object?>? ?? const [])) {
        final w = entry as Map<String, Object?>;
        final s = (w['startMm'] as List<Object?>).cast<num>();
        final e = (w['endMm'] as List<Object?>).cast<num>();
        final wall = Wall(
          w['id'] as String,
          Offset(s[0].toDouble(), s[1].toDouble()),
          Offset(e[0].toDouble(), e[1].toDouble()),
          (w['thicknessMm'] as num).toDouble(),
          (w['heightMm'] as num).toDouble(),
          color: w['color'] as String?,
        );
        wallsById[wall.id] = wall;
        wallLevels[wall.id] = w['levelId'] as String;
        (geometryInputs[w['levelId']]?[1] as List<Object?>?)?.add(w);
        wallsByLevel.putIfAbsent(w['levelId'] as String, () => []).add(wall);
      }
      final joins = <String, List<(Wall, bool)>>{};
      for (final entry in (document['joins'] as List<Object?>? ?? const [])) {
        final join = entry as Map<String, Object?>;
        final members = <(Wall, bool)>[];
        final joinedLevels = <String>{};
        for (final entry in join['members'] as List<Object?>) {
          final member = entry as Map<String, Object?>;
          final wall = wallsById[member['wallId']];
          if (wall != null) {
            members.add((wall, member['role'] == 'Start'));
            joinedLevels.add(wallLevels[wall.id]!);
          }
        }
        for (final level in joinedLevels) {
          (geometryInputs[level]?[2] as List<Object?>?)?.add(join);
        }
        // Membership is a set. Choose a stable transport endpoint, not a new
        // selection identity, when the core moves this joined corner.
        members.sort((a, b) {
          final wallOrder = a.$1.id.compareTo(b.$1.id);
          return wallOrder != 0 ? wallOrder : (a.$2 ? 0 : 1) - (b.$2 ? 0 : 1);
        });
        if (members.isNotEmpty) joins[join['id'] as String] = members;
      }
      for (final entry
          in (document['openings'] as List<Object?>? ?? const [])) {
        final opening = entry as Map<String, Object?>;
        final level = wallLevels[opening['hostWallId']];
        (geometryInputs[level]?[3] as List<Object?>?)?.add(opening);
      }
      for (final entry
          in (document['roomRecords'] as List<Object?>? ?? const [])) {
        final record = entry as Map<String, Object?>;
        (geometryInputs[record['levelId']]?[4] as List<Object?>?)?.add(record);
      }
      final totalStaircaseCount =
          (document['staircases'] as List<Object?>? ?? const []).length;
      final totalConstructionBodyCount =
          (document['constructionBodies'] as List<Object?>? ?? const []).length;
      // Exact equality of the native derivation's authoritative inputs, not
      // a collision-prone hash or a Dart geometry implementation. Whole
      // entities cover field edits; unrelated levels keep their cached result.
      final geometryKeys = {
        for (final entry in geometryInputs.entries)
          entry.key: jsonEncode([
            entry.value,
            document['constructionBodies'],
            document['hostedOpenings'],
            document['levelConnections'],
            document['staircases'],
            if (totalStaircaseCount > 0) document['levels'],
          ]),
      };
      setState(() {
        _dirty = state['dirty'] as bool;
        _undoDepth = state['undo_depth'] as int;
        _redoDepth = state['redo_depth'] as int;
        final previousLevel = _levelId;
        _documentId = documentId;
        if (_resetLevelView) {
          final key = _session?.levelPreferencesKey(
            documentId,
            levels.map((l) => l.id),
          );
          _viewMode = _benchmarking ? '2d' : _userConfig.viewModeFor(key);
          // Issue 0117: the reopen default is the device-remembered level for
          // this document identity when it still exists, not always the
          // first listed level; LevelViewState.reset falls back whenever
          // there is no remembered value to match. Level flags and camera
          // framing still reset per BEHAVIOR-SPEC §2.6.
          _levelView.reset(
            levels,
            // A benchmark must not depend on, or change, the user's choice.
            rememberedActive: _benchmarking
                ? null
                : _userConfig.lastActiveLevels[key],
          );
          _resetLevelView = false;
        } else {
          _levelView.reconcile(levels);
          if (hotReloadFallbackLevelName != null &&
              previousLevel != null &&
              !levels.any((l) => l.id == previousLevel)) {
            final fallbackId = resolveHotReloadActiveLevelId(
              _levelView.levels,
              previousLevelId: previousLevel,
              previousLevelName: hotReloadFallbackLevelName,
            );
            if (fallbackId != null && fallbackId != _levelView.activeId) {
              _levelView.activate(fallbackId);
            }
          }
        }
        if (_levelId != previousLevel) _selection.clear();
        _wallsByLevel = wallsByLevel;
        _allJoins = joins;
        _totalStaircaseCount = totalStaircaseCount;
        _totalConstructionBodyCount = totalConstructionBodyCount;
        _currentGeometryKeys = geometryKeys;
        _documentRevision = revision;
        if (assetRevision != _assetRevision) {
          // Restored bytes can make a failed preview succeed; images stay,
          // being keyed by their immutable digest.
          _modelPreviewErrors = const {};
        }
        _assetRevision = assetRevision;
        _warnings = _parseWarnings(
          state,
          levels: levels,
          wallsByLevel: wallsByLevel,
        );
        _wallOverlapCount = _countWallOverlaps(state);
        _warningEntities = _warningTargets(state);
        _highlightedWarningIds = const {};
        _selection.observeContext(_selectionContext);
        _rebuildVisibleScene();
        if (!_isPlanCompletelyEmpty) {
          _startCardDismissedForPlan = true;
        }
        _selection.retainSurvivors({
          for (final asset in _activeAssets) asset.id,
          for (final wall in _walls) wall.id,
          for (final opening in _derived.openings) opening.id,
          for (final item in _derived.construction)
            if (item.kind == 'staircase') item.id,
          ..._joins.keys,
        });
        _openPlans = bridge.openPlans();
        _outstandingBuffers = bridge.outstandingBuffers();
      });
    }
  }

  void _observePropertyContext({
    required int documentRevision,
    required String? levelId,
    required bool dirty,
  }) {
    final planId = _hostedPlan?.id;
    if (_propertyObservedDocumentRevision == documentRevision &&
        _propertyObservedPlanId == planId &&
        _propertyObservedLevelId == levelId &&
        _propertyObservedDirty == dirty) {
      return;
    }
    _propertyObservedDocumentRevision = documentRevision;
    _propertyObservedPlanId = planId;
    _propertyObservedLevelId = levelId;
    _propertyObservedDirty = dirty;
    _propertyContextChanges.value++;
  }

  /// Asks the CORE for the level's occupied region and rooms.
  ///
  /// The snapshot above carries centre lines only. Everything a person
  /// recognises as a floor plan — the wall mass with its mitred corners, the
  /// rooms, the area — is derived, and it is derived once, in Rust.
  Derived? _readDerived(DomowikCore bridge, String levelId) {
    if (_handle == 0) {
      return null;
    }
    {
      final reply = bridge.derived(_handle, levelId);
      if (!reply.succeeded) {
        _setStatus(
          'level geometry failed: ${_describe(reply.code)}',
          isError: true,
        );
        return null;
      }
      final j = jsonDecode(reply.text!) as Map<String, Object?>;
      List<Ring> rings(String key) => (j[key] as List<Object?>)
          .map((e) => Ring.fromJson(e as Map<String, Object?>))
          .toList();
      return Derived(
        rings('occupied'),
        rings('rooms'),
        (j['openings'] as List<Object?>)
            .map((e) => Aperture.fromJson(e as Map<String, Object?>))
            .toList(),
        (j['floorAreaMm2'] as num).toDouble(),
        roomRecords: ((j['roomRecords'] as List<Object?>?) ?? const [])
            .map((e) => RoomRecordView.fromJson(e as Map<String, Object?>))
            .toList(),
        drawn: j['drawn'] == null ? null : rings('drawn'),
        wallPaints: (j['wallPaints'] as List<Object?>? ?? const [])
            .map((e) => WallPaintView.fromJson(e as Map<String, Object?>))
            .toList(),
        wallSides: {
          for (final MapEntry(:key, :value)
              in (j['wallSides'] as Map<String, Object?>? ?? const {}).entries)
            key: WallSidesView.fromJson(value as Map<String, Object?>),
        },
        floorSurfaces: j['floorSurfaces'] == null
            ? null
            : rings('floorSurfaces'),
        construction: ((j['construction'] as List<Object?>?) ?? const [])
            .map((e) => PlanConstruction.fromJson(e as Map<String, Object?>))
            .toList(),
        constructionDiagnostics:
            (j['constructionDiagnostics'] as List<Object?>? ?? const [])
                .cast<String>(),
      );
    }
  }

  /// Reuses Rust's derived payloads while that level's inputs are unchanged.
  /// View changes only compose layers; hidden/deleted payloads are evicted so
  /// visiting hidden levels cannot accumulate an unbounded historical cache.
  /// Called inside setState. It never changes document/history or the camera.
  void _rebuildVisibleScene() {
    final bridge = _bridge;
    if (bridge == null) return;
    final visible = _levelView.paintOrder;
    final flags = _levelView.visibility;
    if (_geometryCache.retain(
      _handle,
      visible.map((level) => level.id).toSet(),
    )) {
      for (final image in _modelPreviews.values) {
        image.dispose();
      }
      _modelPreviews = const {};
      _modelPreviewErrors = const {};
    }
    Derived derivedFor(String id) => _geometryCache.resolve(
      id,
      _currentGeometryKeys[id],
      () => _readDerived(bridge, id),
    );

    _walls = _wallsByLevel[_levelId] ?? const [];
    final activeWallIds = _walls.map((wall) => wall.id).toSet();
    _joins = {
      for (final entry in _allJoins.entries)
        if (entry.value.every((member) => activeWallIds.contains(member.$1.id)))
          entry.key: entry.value,
    };
    _derived = _levelId == null ? Derived.empty : derivedFor(_levelId!);
    _backgroundLevels = [
      for (final level in visible)
        if (level.id != _levelId)
          PlanLayer(
            levelId: level.id,
            walls: _wallsByLevel[level.id] ?? const [],
            derived: derivedFor(level.id),
            ghosted: flags[level.id] == LevelVisibility.ghosted,
            assets: _assetInstances
                .where((a) => a.levelId == level.id)
                .toList(),
          ),
    ];
    var bounds = PlanPainter.boundsOf(_walls, _derived, assets: _activeAssets);
    for (final layer in _backgroundLevels) {
      final next = PlanPainter.boundsOf(
        layer.walls,
        layer.derived,
        assets: layer.assets,
      );
      if (next != null) bounds = bounds?.expandToInclude(next) ?? next;
    }
    _contentBounds = bounds;
    if (_placing == 'staircase' && !_canAddStairs) {
      _placing = null;
      _stairStart = null;
      _stairPreview = const [];
      _stairHoverScreen = null;
      _hoverCursor = SystemMouseCursors.basic;
    }
    _hoverOnOpeningHost = _openingHostUnder(_hoverPlanMm);
    if (_placing == 'room' && _roomFragment != null && _levelId != null) {
      final at = _roomHoverScreen != null
          ? _view.toPlan(_roomHoverScreen!)
          : (_hoverPlanMm ?? _roomCursorMm);
      if (at != null && _finite(at)) {
        final effectiveSnap =
            _roomSnap && !HardwareKeyboard.instance.isShiftPressed;
        final updated = _evaluateRoomPreview(
          _roomFragment!,
          at,
          rotationDeg: _roomRotationDeg,
          snap: effectiveSnap,
        );
        if (mounted) {
          setState(() {
            _roomCursorMm = at;
            _installRoomPreview(updated);
          });
        }
      }
    }
    _loadModelPreviews();
    _outstandingBuffers = bridge.outstandingBuffers();
  }

  List<String> get _drawingWarnings => [
    ..._warnings,
    ...{
      ..._derived.constructionDiagnostics,
      for (final layer in _backgroundLevels)
        ...layer.derived.constructionDiagnostics,
    },
  ];

  Rect? _boundsForEntityOnActiveLevel(String entityId) {
    Rect? rectOfPoints(Iterable<Offset> points) {
      var minX = double.infinity;
      var minY = double.infinity;
      var maxX = double.negativeInfinity;
      var maxY = double.negativeInfinity;
      for (final p in points) {
        if (!p.dx.isFinite || !p.dy.isFinite) continue;
        if (p.dx < minX) minX = p.dx;
        if (p.dy < minY) minY = p.dy;
        if (p.dx > maxX) maxX = p.dx;
        if (p.dy > maxY) maxY = p.dy;
      }
      if (!minX.isFinite || !minY.isFinite) return null;
      return Rect.fromLTRB(minX, minY, maxX, maxY);
    }

    final asset = _activeAssets.where((a) => a.id == entityId).firstOrNull;
    if (asset != null) {
      final raw =
          rectOfPoints(asset.corners) ??
          Rect.fromCenter(
            center: asset.position,
            width: math.max(asset.widthMm, 100),
            height: math.max(asset.depthMm, 100),
          );
      final pad = math.max(900.0, raw.longestSide * 0.75);
      return raw.inflate(pad);
    }
    final room = _derived.rooms
        .where((r) => r.recordId == entityId)
        .firstOrNull;
    if (room != null) {
      return rectOfPoints(room.outer)?.inflate(450.0);
    }
    final wall = _walls.where((w) => w.id == entityId).firstOrNull;
    if (wall != null) {
      return Rect.fromPoints(
        wall.start,
        wall.end,
      ).inflate(wall.thicknessMm + 600.0);
    }
    final opening = _derived.openings
        .where((o) => o.id == entityId)
        .firstOrNull;
    if (opening != null) {
      return rectOfPoints(opening.cut)?.inflate(800.0);
    }
    final construction = _derived.construction
        .where((c) => c.id == entityId)
        .firstOrNull;
    if (construction != null) {
      return rectOfPoints(construction.outline)?.inflate(600.0);
    }
    return null;
  }

  /// Deterministically activates [levelId], selects [entityId], and frames its
  /// plan-space bounds on the 2D canvas (or queues the fit if the 2D viewport
  /// has not laid out yet, e.g., when switching out of 3D-only mode).
  ///
  /// Supports assets, named rooms (`recordId`), walls, openings, and
  /// architectural construction/staircase entities. Returns `true` when the
  /// target was found and framed.
  bool focusEntityIn2d(String levelId, String entityId) {
    if (!_levels.any((level) => level.id == levelId)) return false;
    if (_levelId != levelId) {
      _activateLevel(levelId);
      if (_levelId != levelId) return false;
    }

    final bounds = _boundsForEntityOnActiveLevel(entityId);
    if (bounds == null || !bounds.isFinite) return false;

    setState(() {
      _selection.selectForDrag(entityId);
      _fitRequested = false;
      _pendingCenterPlanMm = null;
      // Always defer fit to LayoutBuilder so any inspector open/close or view-mode
      // resize triggered by selection is reflected in the final canvas size.
      _pendingFocusBoundsMm = bounds;
    });
    return true;
  }

  /// Focuses [entityId] on [levelId] in 2D and, when 3D or Split view is
  /// active, flies the 3D orbit camera to an unobstructed viewpoint.
  bool focusEntity(String levelId, String entityId) {
    final ok2d = focusEntityIn2d(levelId, entityId);
    if (!ok2d) return false;
    if (_effectiveViewMode != '2d') {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || _effectiveViewMode == '2d') return;
        _threeDKey.currentState?.frameEntities([entityId]);
      });
    }
    return true;
  }

  void _focusRoomInView(Ring room) {
    final levelId = _levelId;
    if (levelId == null) return;
    if (room.recordId case final recordId?) {
      focusEntity(levelId, recordId);
      return;
    }
    var minX = double.infinity, minY = double.infinity;
    var maxX = double.negativeInfinity, maxY = double.negativeInfinity;
    for (final p in room.outer) {
      if (p.dx < minX) minX = p.dx;
      if (p.dy < minY) minY = p.dy;
      if (p.dx > maxX) maxX = p.dx;
      if (p.dy > maxY) maxY = p.dy;
    }
    if (!minX.isFinite) return;
    final bounds = Rect.fromLTRB(minX, minY, maxX, maxY).inflate(450.0);
    setState(() {
      _fitRequested = false;
      _pendingCenterPlanMm = null;
      _pendingFocusBoundsMm = bounds;
    });
  }

  bool _handle3dFrameOccluded(List<String> entityIds) {
    if (entityIds.isEmpty || _levelId == null) return false;
    Rect? combined;
    for (final id in entityIds) {
      final b = _boundsForEntityOnActiveLevel(id);
      if (b != null && b.isFinite) {
        combined = combined == null ? b : combined.expandToInclude(b);
      }
    }
    // If none matched the active floor, resolve a single cross-floor asset's level.
    if (combined == null && entityIds.length == 1) {
      final targetAsset = _assetInstances
          .where((a) => a.id == entityIds.single)
          .firstOrNull;
      if (targetAsset != null &&
          targetAsset.levelId != _levelId &&
          _levels.any((l) => l.id == targetAsset.levelId)) {
        _activateLevel(targetAsset.levelId);
        if (_levelId == targetAsset.levelId) {
          combined = _boundsForEntityOnActiveLevel(targetAsset.id);
        }
      }
    }
    if (combined == null || !combined.isFinite) return false;
    final targetBounds = combined;
    setState(() {
      if (_viewMode == '3d') {
        _viewMode = '2d';
      }
      _fitRequested = false;
      _pendingCenterPlanMm = null;
      _pendingFocusBoundsMm = targetBounds;
    });
    _setStatus('Framed in 2D (no unobstructed 3D viewpoint)', isError: false);
    return true;
  }

  void _activateLevel(String id) {
    if (!_levels.any((level) => level.id == id)) return;
    if (id == _levelId) {
      _rememberActiveLevel(id);
      return;
    }
    if (!_acceptAssetPose()) return;
    _livePropertyEdits.flush();
    _cancelDrag();
    setState(() {
      if (!_levelView.activate(id)) return;
      _selection.clear();
      _selection.observeContext(_selectionContext);
      _rebuildVisibleScene();
    });
    if (_placing == 'room' && _roomFragment != null) {
      _updateRoomPreview(_hoverPlanMm ?? _roomCursorMm ?? Offset.zero);
    }
    // Issue 0117: this activation is the next reopen's default, keyed by the
    // document identity the snapshot carried. Deliberately fire-and-forget:
    // the hint is device-local view state, so a config write that failed —
    // which has already marked the store unwritable for the interactive
    // preferences — must never fail the edit the user just made.
    _rememberActiveLevel(id);
  }

  void _rememberActiveLevel(String id) {
    if (_benchmarking) return;
    final key = _session?.levelPreferencesKey(
      _documentId,
      _levels.map((level) => level.id),
    );
    _userConfig.saveLastActiveLevel(key, id).catchError((Object _) {});
  }

  void _setLevelVisibility(String id, LevelVisibility visibility) {
    setState(() {
      if (!_levelView.setVisibility(id, visibility)) return;
      // Observe at the transition, not just at the eventual next click: a
      // hide/show round trip must not resurrect the previous cycle.
      _selection.observeContext(_selectionContext);
      _rebuildVisibleScene();
    });
  }

  /// Submits one whole-list `orderLevels` gesture (BEHAVIOR-SPEC §2.2, issue
  /// 0115) after a floor-panel drag. `onReorderItem` reports the DESTINATION
  /// index with the departed-item adjustment already applied, so the
  /// permutation is exactly the drag's move over the presentation order
  /// ([`LevelViewState.panelLevels`]) the panel renders — never the
  /// canonical `levels` list. Nothing moves locally: the document is the
  /// only source of the order, the refresh after the gesture
  /// repopulates the panel from its answer, and a refused drag simply leaves
  /// the stored order on screen.
  void _reorderLevels(int oldIndex, int newIndex) {
    final ids = _levelView.panelLevels.map((level) => level.id).toList();
    if (oldIndex == newIndex) return; // dropped where it was: no gesture
    ids.insert(newIndex, ids.removeAt(oldIndex));
    _gesture({'kind': 'orderLevels', 'levelIds': ids}, 'reorder floors');
  }

  /// Opens the level-properties dialog and, only if the user actually
  /// changed something, submits it as one atomic `setLevel` gesture.
  /// `level` is passed straight from the live `_levels` list, so the form
  /// always seeds from the current authoritative snapshot, never a stale
  /// cached copy. Active/visibility flags are untouched either way — this
  /// edits authoritative fields only (R2.4: changing them never touches
  /// view state).
  ///
  /// Routed through `_fileAction`, the SAME serialization New/Open/Save use,
  /// rather than a second untracked async path: it cancels any active drag
  /// before the modal opens, and — because `_fileActionPending` blocks New/
  /// Open/Close for its whole duration — a document or handle swap through
  /// THOSE controls cannot land while this dialog is showing, so `level`/
  /// `_handle` are still the ones the user was editing when it resolves.
  /// That does NOT make the `mounted` check redundant: this widget's own
  /// State can still be disposed during the `await` for reasons `_fileAction`
  /// does not gate at all — the page being popped, a hot reload, the test
  /// harness tearing down the tree — so the guard stays load-bearing.
  Future<void> _editLevelProperties(LevelInfo level) async {
    await _fileAction(() async {
      final changes = await LevelPropertiesDialog.show(
        context,
        level,
        units: _userConfig.unitSystem,
      );
      if (!mounted || changes == null || changes.isEmpty) return false;
      _gesture({
        'kind': 'setLevel',
        'levelId': level.id,
        ...changes.toJson(),
      }, 'edit level');
      return true;
    });
  }

  /// Opens the wall-measurements dialog and, only if something changed,
  /// submits every changed field as ONE atomic `setWall` gesture (R7.1.6).
  /// `lengthMm` travels to the bridge, which resolves it about the stored
  /// Start; this view derives no endpoint itself (ED-0101). Routed through
  /// `_fileAction` for the same serialization reason as the level and opening
  /// forms: an active drag is cancelled before the modal opens and no
  /// document or handle swap can land while it resolves.
  Future<void> _editWallProperties(Wall wall) async {
    await _fileAction(() async {
      final changes = await WallPropertiesDialog.show(
        context,
        wall,
        units: _userConfig.unitSystem,
      );
      if (!mounted || changes == null || changes.isEmpty) return false;
      _gesture({
        'kind': 'setWall',
        'wallId': wall.id,
        ...changes.toJson(),
      }, 'edit wall');
      return true;
    });
  }

  Future<void> _editOpeningProperties(Aperture opening) async {
    await _fileAction(() async {
      final values = await OpeningPropertiesDialog.show(
        context,
        opening,
        units: _userConfig.unitSystem,
      );
      if (!mounted || values == null) return false;
      final changes = <String, double>{
        for (final entry in values.entries)
          if (entry.value !=
              switch (entry.key) {
                'widthMm' => opening.widthMm,
                'heightMm' => opening.heightMm,
                'sillMm' => opening.sillMm,
                _ => opening.depthMm,
              })
            entry.key: entry.value,
      };
      if (changes.isEmpty) return false;
      _gesture({
        'kind': 'setOpening',
        'openingId': opening.id,
        ...changes,
      }, 'edit opening');
      return true;
    });
  }

  /// R7.1.7: one explicit group command, independent of selection primary.
  Future<void> _editWallsProperties(List<Wall> walls) async {
    await _fileAction(() async {
      final changes = await WallPropertiesDialog.showMultiple(
        context,
        walls,
        units: _userConfig.unitSystem,
      );
      if (!mounted || changes == null || changes.isEmpty) return false;
      _gesture({
        'kind': 'setWalls',
        'wallIds': walls.map((wall) => wall.id).toList(),
        ...changes.toJson(),
      }, 'edit walls');
      return true;
    });
  }

  /// Property dialogs share the same serialized gate as file actions.
  Future<bool> _fileAction(Future<bool> Function() action) =>
      _fileWorkflow.run(action);

  Future<LeaveDecision> _askToLeave() async {
    final hosted = _hostedPlan != null;
    final choice = await showDialog<LeaveDecision>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Save your changes?'),
        content: Text(
          hosted
              ? 'Save this online plan before leaving, '
                    '${_copiesAreFiles ? 'save' : 'download'} a copy, or leave without saving.'
              : 'Save this plan before leaving, or leave without saving.',
        ),
        actions: [
          TextButton(
            autofocus: true,
            onPressed: () => Navigator.pop(context, LeaveDecision.cancel),
            child: const Text('Cancel'),
          ),
          TextButton(
            onPressed: () => Navigator.pop(context, LeaveDecision.discard),
            child: const Text("Don't save"),
          ),
          if (hosted)
            OutlinedButton(
              key: const ValueKey('leave-download-copy'),
              onPressed: () => Navigator.pop(context, LeaveDecision.saveCopy),
              child: Text(_copiesAreFiles ? 'Save a copy…' : 'Download a copy'),
            ),
          FilledButton(
            onPressed: () => Navigator.pop(context, LeaveDecision.save),
            child: const Text('Save'),
          ),
        ],
      ),
    );
    return choice ?? LeaveDecision.cancel;
  }

  Future<LeaveDecision> _askToReloadDirtyHostedPlan() async {
    final choice = await showDialog<LeaveDecision>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Reload latest online plan?'),
        content: Text(
          'You have unsaved local edits. '
          '${_copiesAreFiles ? 'Save a copy' : 'Download a copy'} before '
          'reloading, discard your local edits, or cancel.',
        ),
        actions: [
          TextButton(
            key: const ValueKey('reload-dirty-cancel'),
            autofocus: true,
            onPressed: () => Navigator.pop(context, LeaveDecision.cancel),
            child: const Text('Cancel'),
          ),
          TextButton(
            key: const ValueKey('reload-dirty-discard'),
            onPressed: () => Navigator.pop(context, LeaveDecision.discard),
            child: const Text('Discard'),
          ),
          FilledButton(
            key: const ValueKey('reload-dirty-save-as'),
            onPressed: () => Navigator.pop(context, LeaveDecision.saveCopy),
            child: Text(_copiesAreFiles ? 'Save as…' : 'Download a copy'),
          ),
        ],
      ),
    );
    return choice ?? LeaveDecision.cancel;
  }

  Future<void> _requestNewPlan() async {
    _userDocumentActionGeneration++;
    await _fileWorkflow.replace(() async => _newPlan());
  }

  Future<void> _requestOpenFile() async {
    _userDocumentActionGeneration++;
    await _fileWorkflow.replace(_openFile);
  }

  Future<void> _requestSaveFile() async {
    await _fileAction(_saveFile);
  }

  Future<void> _requestSaveAsFile() async {
    await _fileAction(_saveAsFile);
  }

  Future<void> _requestNewOnlinePlan() async {
    final isPropertyPlan = _propertyPlannerClient != null;
    final title = await askOnlinePlanTitle(
      context,
      action: isPropertyPlan ? 'New property plan' : 'New online plan',
      confirm: 'Create',
      initialValue: 'Untitled plan',
    );
    if (title == null || !mounted) return;
    await _requestCreateHostedPlan(title, linkToProperty: isPropertyPlan);
  }

  Future<bool> _promptAndSaveAsOnlinePlan() async {
    final preset = _customPlanTitle?.trim();
    if (preset != null && preset.isNotEmpty) {
      return _saveAsOnlinePlan(preset);
    }
    final title = await askOnlinePlanTitle(
      context,
      action: 'Save online plan',
      confirm: 'Save',
      initialValue: _currentPlanTitle,
    );
    if (title == null || !mounted) return false;
    return _saveAsOnlinePlan(title);
  }

  Future<void> _requestOpenOnlinePlan() async {
    final client = _hostedPlanClient;
    final accountSession = _accountSession;
    if (client == null || accountSession == null) return;
    _hostedLibraryActionError = null;
    await showOnlinePlans(
      context,
      client: client,
      session: accountSession,
      onOpen: _requestOpenHostedPlan,
      lastActionError: () => _hostedLibraryActionError,
      activePlanId: _hostedPlan?.id,
      propertyClient: _propertyPlannerClient,
      propertyHint: _serverSwitched ? null : _propertyHint,
      onDeleted: _handleHostedPlanDeleted,
    );
  }

  Future<void> _handleHostedPlanDeleted(HostedPlan deleted) async {
    if (_hostedPlan?.id != deleted.id) return;
    _liveSync.stop();
    final previous = _hostedWorkflow;
    final previousPropertyId = _activePlanPropertyId;
    setState(() {
      _hostedWorkflow = null;
      _hostedPlan = null;
      _hostedSaveBlocked = false;
      _hostedLeaseReloadSuggested = false;
      _activePlanPropertyId = null;
      _activePlanPropertyLookupFailed = false;
      _pendingPropertyDiscovery = false;
      _pendingPropertyId =
          previousPropertyId ??
          _pendingPropertyId ??
          (_serverSwitched ? null : _propertyHint);
      _setStatus(
        'deleted online plan "${deleted.title}"; current plan remains open locally',
        isError: false,
      );
    });
    _refresh();
    await previous?.dispose(releaseRemote: false);
  }

  Future<void> _requestSaveAsOnlinePlan() async {
    final title = await askOnlinePlanTitle(
      context,
      action: 'Save as new online plan',
      confirm: 'Save',
      initialValue: _currentPlanTitle,
    );
    if (title == null || !mounted) return;
    await _fileAction(() => _saveAsOnlinePlan(title));
  }

  Future<void> _requestExportUsdz() async {
    await _fileAction(_exportUsdz);
  }

  HostedPlanClient? get _hostedPlanClient {
    final client = _accountClient;
    if (client is HostedPlanClient) return client as HostedPlanClient;
    return null;
  }

  HostedRoomDraftClient? get _hostedRoomDraftClient {
    final client = _accountClient;
    if (client is HostedRoomDraftClient) return client as HostedRoomDraftClient;
    return null;
  }

  HostedCapabilitiesClient? get _capabilitiesClient {
    final client = _accountClient;
    if (client is HostedCapabilitiesClient) {
      return client as HostedCapabilitiesClient;
    }
    return null;
  }

  HostedRoomDraftSource? get _effectiveRoomSource =>
      _hostedRoomSource ?? _publicCapabilities?.roomDraftSource;

  bool get _supportsRoomSourceLaunch {
    final client = _accountClient;
    if (client == null) return false;
    if (client is RoomSourceLaunchCapability) {
      return (client as RoomSourceLaunchCapability)
          .supportsSameOriginRoomLaunch;
    }
    return client is HostedRoomDraftClient ||
        client is SameOriginNavigationClient;
  }

  bool get _canScanFromPhotos {
    final source = _effectiveRoomSource;
    if (source == null || !source.enabled) return false;
    if (!_supportsRoomSourceLaunch) return false;
    if (source.isPhotoCapture &&
        (source.safeLaunchPath != null || source.safeSignInPath != null)) {
      return true;
    }
    if (_accountSession != null && source.safeLaunchPath != null) {
      return true;
    }
    return false;
  }

  bool get _requiresSignInToScan =>
      _canScanFromPhotos && _accountSession == null;

  bool get _hasSelection => _selection.ids.isNotEmpty;

  bool get _effectiveInspectorOpen => _inspectorPinned ?? _hasSelection;

  bool get _isPlanCompletelyEmpty {
    if (_assetInstances.isNotEmpty || _pendingMeasuredProxies.isNotEmpty) {
      return false;
    }
    if (_totalStaircaseCount > 0 || _totalConstructionBodyCount > 0) {
      return false;
    }
    if (_derived.construction.isNotEmpty || _stairPreview.isNotEmpty) {
      return false;
    }
    for (final walls in _wallsByLevel.values) {
      if (walls.isNotEmpty) return false;
    }
    return true;
  }

  bool get _shouldShowStartCard =>
      !_startCardDismissedForPlan &&
      _isPlanCompletelyEmpty &&
      _drawingWarnings.isEmpty &&
      !_firstFrameProbeRequested &&
      _loadError == null &&
      _bridge != null &&
      _handle != 0 &&
      _placing != 'room' &&
      !_fileActionPending &&
      _effectiveViewMode != '3d';

  void _rememberScanLaunchToken(
    String token, {
    String? targetLevelId,
    String? hintDoorwayId,
  }) {
    _pendingScanLaunchTokens.remove(token);
    _pendingScanLaunchTokens.add(token);
    _pendingScanLaunchContext[token] = (
      targetLevelId: targetLevelId,
      hintDoorwayId: hintDoorwayId,
    );
    while (_pendingScanLaunchTokens.length > 8) {
      final evicted = _pendingScanLaunchTokens.removeAt(0);
      _pendingScanLaunchContext.remove(evicted);
    }
  }

  void _stripBrowserQueryParams(Set<String> paramNames) {
    final client = _accountClient;
    if (client is SameOriginNavigationClient) {
      (client as SameOriginNavigationClient).replaceBrowserQueryParamRemoval(
        paramNames,
      );
    } else {
      removeBrowserQueryParams(paramNames);
    }
  }

  Future<void> _refreshHostedCapabilities() async {
    final accountClient = _accountClient;
    final client = _capabilitiesClient;
    if (accountClient == null || client == null) return;
    final gen = ++_capabilitiesGen;
    try {
      final caps = await client.getCapabilities();
      if (!mounted ||
          gen != _capabilitiesGen ||
          !identical(_accountClient, accountClient)) {
        return;
      }
      setState(() => _publicCapabilities = caps);
    } on Object {
      // Public capability discovery is best-effort and fails closed to local mode.
    }
  }

  Future<void> _startRoomScan({
    HostedRoomDraftSource? sourceOverride,
    String? targetLevelId,
    String? hintDoorwayId,
  }) async {
    if (!_acceptAssetPose()) return;
    final source = sourceOverride ?? _effectiveRoomSource;
    if (source == null || !source.enabled) return;
    if (_accountSession != null) {
      final client = _hostedRoomDraftClient;
      if (client != null && source.safeLaunchPath != null) {
        final effectiveLevelId = targetLevelId ?? _levelId;
        final token = nonce(16);
        _rememberScanLaunchToken(
          token,
          targetLevelId: effectiveLevelId,
          hintDoorwayId: hintDoorwayId,
        );
        final url =
            source.safeLaunchPathWithParams(
              launchToken: token,
              propertyId: _activePlanPropertyId ?? _pendingPropertyId,
              returnToPlanId: _hostedPlan?.id,
              targetLevelId: effectiveLevelId,
              hintDoorwayId: hintDoorwayId,
            ) ??
            source.safeLaunchPath!;
        await client.openSameOriginRoomSource(url);
      }
      return;
    }
    final client = _accountClient;
    if (client == null) return;
    if (client.signInLeavesEditor && _dirty) {
      if (!await _beforeAccountSignIn() || !mounted) return;
    }
    final signInUrl =
        source.safeSignInPathWithParams(propertyId: _pendingPropertyId) ??
        source.safeSignInPath;
    if (signInUrl != null && client is SameOriginNavigationClient) {
      await (client as SameOriginNavigationClient).navigateSameOrigin(
        signInUrl,
      );
      return;
    }
    final nextSession = await client.signIn();
    if (!mounted || nextSession == null) return;
    _accountSessionChanged(nextSession);
  }

  PropertyPlannerClient? get _propertyPlannerClient {
    final client = _accountClient;
    if (client is PropertyPlannerClient) return client as PropertyPlannerClient;
    return null;
  }

  String _friendlyWorkflowError(Object error) {
    if (error is AccountException && error.code == 'lease-held') {
      return 'This plan is being edited in another browser or API session. '
          'Close it there to release its writer lease, then refresh and try again. '
          'Your current plan remains open.';
    }
    if (error is AccountException && error.code == 'revision-conflict') {
      return 'This online plan has a newer version. Reopen it to continue; '
          'your current plan remains open.';
    }
    final detail = error is AccountException ? error.message : '$error';
    return 'The hosted action failed: $detail. Your current plan remains open.';
  }

  /// Whether this editor's server comes from the Server preference.
  bool get _serverConfigurable =>
      serverPreferenceAvailable &&
      widget.accountClient == null &&
      (widget.accountClients != null || widget.bridgeLoader == null);

  /// The client for the [saved] Server preference (the stored one by
  /// default), or null when there is none or it is not configurable here.
  AccountClient? _createAccountClient({String? saved}) {
    if (widget.accountClient != null) return widget.accountClient;
    final savedUrl = saved ?? _userConfig.serverUrl;
    if (widget.accountClients != null) return widget.accountClients!(savedUrl);
    if (widget.bridgeLoader != null) return null;
    return createAccountClient(savedServerUrl: savedUrl);
  }

  /// The effective server, compared to detect a change.
  String _effectiveServer() => effectiveServerUrl(
    override: serverUrlOverride(),
    saved: _userConfig.serverUrl,
  );

  /// Moves to the newly saved server. The open plan stays open and is never
  /// uploaded; its online lease is released and the old account signed out
  /// as best-effort cleanup that cannot block the change. The new server
  /// starts signed out.
  Future<void> _switchServer() async {
    final oldClient = _accountClient;
    final oldSession = _accountSession;
    await _detachHosted();
    if (!mounted) return;
    _accountSessionChanges.value++;
    setState(() {
      _serverSwitched = true;
      _pendingPropertyId = null;
      _pendingPropertyDiscovery = false;
      _activePlanPropertyId = null;
      _activePlanPropertyLookupFailed = false;
      _accountClientGeneration++;
      _accountClient = _createAccountClient();
      _accountSession = null;
      _publicCapabilities = null;
      _capabilitiesGen++;
      _pendingScanLaunchTokens.clear();
      _pendingScanLaunchContext.clear();
      _pendingPlaceDraftId = null;
      _pendingPlaceReturnToPlanId = null;
      _pendingPlaceTargetLevelId = null;
      _pendingPlaceHintDoorwayId = null;
      _postPlacementScanPrompt = null;
      _clearPendingLocationMovesFields();
      _hostedRoomDraftCount = 0;
      _hostedRoomSource = null;
      _roomDraftCountGen++;
      _setStatus(
        _accountClient == null
            ? 'online plans are off; plans are kept on this device'
            : 'server changed to ${_accountClient!.server.origin.host}',
        isError: false,
      );
    });
    _syncRoomDraftChangeSubscription();
    if (_accountClient != null) {
      unawaited(_refreshHostedCapabilities());
    }
    if (oldClient == null || oldSession == null) return;
    try {
      await oldClient.signOut(oldSession).timeout(const Duration(seconds: 5));
    } on Object {
      if (mounted) {
        setState(
          () => _setStatus(
            'server changed, but the previous server could not confirm '
            'sign-out; that sign-in expires on its own',
            isError: true,
          ),
        );
      }
    }
  }

  Future<AccountSession?> _tryRestoreAccountSession() async {
    final existing = _accountSession;
    if (existing != null) return existing;
    final client = _accountClient;
    if (client == null) return null;
    final gen = _accountClientGeneration;
    try {
      final restored = await client.restore();
      if (!mounted ||
          restored == null ||
          !identical(_accountClient, client) ||
          gen != _accountClientGeneration) {
        return null;
      }
      if (_accountSession != null) return _accountSession;
      setState(() => _accountClientGeneration++);
      _accountSessionChanged(restored);
      return restored;
    } catch (_) {
      return null;
    }
  }

  void _syncRoomDraftChangeSubscription() {
    _unsubscribeRoomDraftChanges?.call();
    _unsubscribeRoomDraftChanges = null;
    final client = _accountClient;
    if (client is RoomDraftEventSource) {
      final source = client as RoomDraftEventSource;
      _unsubscribeRoomDraftChanges = source.subscribeRoomDraftEvents((event) {
        if (!mounted) return;
        unawaited(_handleRoomDraftPublishedEvent(event));
      });
    } else if (client is RoomDraftChangeSource) {
      final source = client as RoomDraftChangeSource;
      _unsubscribeRoomDraftChanges = source.subscribeRoomDraftChanges(() {
        if (!mounted) return;
        unawaited(_handleRoomDraftPublishedEvent(null));
      });
    }
  }

  bool _canAutoPlaceNow() =>
      mounted &&
      _accountSession != null &&
      _hostedRoomDraftClient != null &&
      _bridge != null &&
      _handle != 0 &&
      _levelId != null &&
      !_fileActionPending &&
      _activePointer == null &&
      _mode == _DragMode.none &&
      ModalRoute.of(context)?.isCurrent == true;

  void _sendPlacementHandoff(
    AccountClient? client,
    String draftId,
    String launchToken,
    RoomDraftPlacementHandoffState state,
  ) {
    if (client is RoomDraftPlacementAcknowledger) {
      (client as RoomDraftPlacementAcknowledger).sendRoomDraftPlacementHandoff(
        draftId: draftId,
        launchToken: launchToken,
        state: state,
      );
    }
  }

  Future<void> _handleRoomDraftPublishedEvent(
    RoomDraftPublishedEvent? event,
  ) async {
    final client = _accountClient;
    final draftId = event?.draftId;
    final launchToken = event?.launchToken;
    final deadlineMs = event?.claimDeadlineMs;
    final withinDeadline =
        deadlineMs == null ||
        DateTime.now().millisecondsSinceEpoch <= deadlineMs;

    // Phase 1 (synchronous, before any await): claim the correlated handoff if
    // this tab owns the launch token, is currently ready to place, matches any
    // specified hosted plan id, and the capture tab has not already timed out
    // into direct navigation.
    final eventPlanId = event?.returnToPlanId;
    final matchesHostedPlan =
        eventPlanId == null ||
        _hostedPlan == null ||
        eventPlanId == _hostedPlan!.id;
    final claimedLaunch =
        draftId != null &&
        launchToken != null &&
        withinDeadline &&
        matchesHostedPlan &&
        _canAutoPlaceNow() &&
        _pendingScanLaunchTokens.remove(launchToken);
    final launchContext = claimedLaunch
        ? _pendingScanLaunchContext.remove(launchToken)
        : null;
    final targetLevelId = event?.targetLevelId ?? launchContext?.targetLevelId;
    final hintDoorwayId = event?.hintDoorwayId ?? launchContext?.hintDoorwayId;
    final claimedHandle = _handle;
    final claimedDocumentId = _documentId;
    final claimedHostedPlanId = _hostedPlan?.id;
    final claimedAccountGen = _accountClientGeneration;

    if (claimedLaunch) {
      _sendPlacementHandoff(
        client,
        draftId,
        launchToken,
        RoomDraftPlacementHandoffState.claiming,
      );
    }

    var placed = false;
    try {
      var current = _accountSession;
      if (current == null) {
        current = await _tryRestoreAccountSession();
        if (current == null || !mounted) return;
      } else if (client != null) {
        final gen = _accountClientGeneration;
        try {
          final restored = await client.restore();
          if (!mounted ||
              !identical(_accountClient, client) ||
              gen != _accountClientGeneration) {
            return;
          }
          if (restored == null ||
              restored.token != current.token ||
              restored.tokenId != current.tokenId) {
            setState(() => _accountClientGeneration++);
            _accountSessionChanged(restored);
            if (restored != null) {
              _roomDraftsDialogRefresh?.call();
            }
            return;
          }
        } catch (_) {
          // Fall through to best-effort draft refresh.
        }
      }

      _roomDraftsDialogRefresh?.call();
      await _refreshHostedRoomDraftCount(announceNew: !claimedLaunch);

      if (!claimedLaunch || !mounted) return;
      if (_handle != claimedHandle ||
          _documentId != claimedDocumentId ||
          _hostedPlan?.id != claimedHostedPlanId ||
          _accountClientGeneration != claimedAccountGen) {
        return;
      }
      placed = await _autoPlaceRoomDraftById(
        draftId,
        targetLevelId: targetLevelId,
        hintDoorwayId: hintDoorwayId,
        expectedDocumentId: claimedDocumentId,
        expectedHostedPlanId: claimedHostedPlanId,
        expectedAccountGen: claimedAccountGen,
        requireTargetLevel: targetLevelId != null,
      );
    } finally {
      if (claimedLaunch) {
        _sendPlacementHandoff(
          client,
          draftId,
          launchToken,
          placed
              ? RoomDraftPlacementHandoffState.accepted
              : RoomDraftPlacementHandoffState.declined,
        );
      }
    }
  }

  Future<bool> _autoPlaceRoomDraftById(
    String draftId, {
    String? targetLevelId,
    String? hintDoorwayId,
    String? expectedDocumentId,
    String? expectedHostedPlanId,
    int? expectedAccountGen,
    bool requireTargetLevel = false,
  }) async {
    final session = _accountSession;
    final roomClient = _hostedRoomDraftClient;
    final core = _bridge;
    final handle = _handle;
    final initialLevelId = _levelId;
    final docId = expectedDocumentId ?? _documentId;
    final accountGen = expectedAccountGen ?? _accountClientGeneration;
    if (session == null ||
        roomClient == null ||
        core == null ||
        handle == 0 ||
        initialLevelId == null ||
        _documentId != docId ||
        (expectedHostedPlanId != null &&
            _hostedPlan?.id != expectedHostedPlanId) ||
        _accountClientGeneration != accountGen ||
        _fileActionPending ||
        _activePointer != null ||
        _mode != _DragMode.none ||
        ModalRoute.of(context)?.isCurrent != true) {
      return false;
    }
    if (requireTargetLevel &&
        targetLevelId != null &&
        !_levels.any((l) => l.id == targetLevelId)) {
      return false;
    }
    final gen = ++_roomPlacementGen;
    bool destinationStillMatches() =>
        mounted &&
        gen == _roomPlacementGen &&
        _handle == handle &&
        _documentId == docId &&
        _levelId == initialLevelId &&
        (expectedHostedPlanId == null ||
            _hostedPlan?.id == expectedHostedPlanId) &&
        _accountClientGeneration == accountGen &&
        _accountSession?.token == session.token &&
        _accountSession?.tokenId == session.tokenId &&
        !_fileActionPending &&
        _activePointer == null &&
        _mode == _DragMode.none &&
        ModalRoute.of(context)?.isCurrent == true;
    try {
      final detail = await roomClient.getRoomDraft(session, draftId);
      if (!destinationStillMatches()) {
        return false;
      }
      final bytes = Uint8List.fromList(
        utf8.encode(jsonEncode(detail.fragment)),
      );
      final fragment = RoomFragmentSource.parseBytes(
        '${detail.summary.name}.domo-room.json',
        bytes,
      );
      if (!destinationStillMatches()) {
        return false;
      }
      String? effectiveHintDoorwayId = hintDoorwayId;
      if (targetLevelId != null) {
        if (!_levels.any((l) => l.id == targetLevelId)) {
          if (requireTargetLevel) return false;
          effectiveHintDoorwayId = null;
        } else if (targetLevelId != _levelId) {
          _activateLevel(targetLevelId);
          if (_levelId != targetLevelId) {
            return false;
          }
        }
      }
      final started = _beginRoomPlacement(
        fragment,
        statusMessage: 'Click anywhere to place ${detail.summary.name}',
        hintDoorwayId: effectiveHintDoorwayId,
      );
      if (started) {
        _startRoomFragmentModelHydration(
          fragment,
          draft: (roomClient, session, draftId),
        );
      }
      return started;
    } on Object catch (error) {
      if (!mounted || gen != _roomPlacementGen) return false;
      final detail = error is AccountException
          ? error.message
          : error is FormatException
          ? error.message
          : '$error';
      setState(() {
        _setStatus('Could not open scanned room: $detail', isError: true);
      });
      return false;
    }
  }

  Future<void> _refreshHostedRoomDraftCount({bool announceNew = false}) async {
    final session = _accountSession;
    final client = _hostedRoomDraftClient;
    final gen = ++_roomDraftCountGen;
    if (session == null || client == null) {
      if (mounted &&
          (_hostedRoomDraftCount != 0 || _hostedRoomSource != null)) {
        setState(() {
          _hostedRoomDraftCount = 0;
          _hostedRoomSource = null;
        });
      }
      return;
    }
    try {
      final list = await client.listRoomDrafts(session);
      if (!mounted ||
          gen != _roomDraftCountGen ||
          _accountSession?.token != session.token ||
          _accountSession?.tokenId != session.tokenId) {
        return;
      }
      setState(() {
        _hostedRoomDraftCount = list.drafts.length;
        _hostedRoomSource = list.source;
        if (announceNew && list.drafts.isNotEmpty) {
          final n = list.drafts.length;
          _setStatus(
            _canScanFromPhotos
                ? '${n == 1 ? 'Scanned room' : '$n scanned rooms'} ready — click $n ready to place'
                : 'Room draft ready — click Room ($n) to place',
            isError: false,
          );
        }
      });
    } on AccountException catch (error) {
      if ((error.statusCode == 401 || error.statusCode == 403) &&
          mounted &&
          gen == _roomDraftCountGen &&
          _accountSession?.token == session.token &&
          _accountSession?.tokenId == session.tokenId) {
        final accountClient = _accountClient;
        if (accountClient != null) {
          try {
            final restored = await accountClient.restore();
            if (mounted &&
                identical(_accountClient, accountClient) &&
                _accountSession?.token == session.token &&
                _accountSession?.tokenId == session.tokenId &&
                (restored == null ||
                    restored.token != session.token ||
                    restored.tokenId != session.tokenId)) {
              setState(() => _accountClientGeneration++);
              _accountSessionChanged(restored);
            }
          } catch (_) {
            // Background session reconcile is best-effort.
          }
        }
      }
    } catch (_) {
      // Background badge refresh is best-effort.
    }
  }

  bool _isAuthExpiredError(Object error) =>
      error is AccountException &&
      (error.statusCode == 401 ||
          error.code == 'unauthenticated' ||
          error.code == 'unauthorized' ||
          error.code == 'session-expired');

  void _handleHostedSessionExpired() {
    if (!mounted) return;
    _accountResetGeneration++;
    _accountSessionChanged(
      null,
      statusOverride: 'Session expired — sign in again to reconnect. Your open plan stays loaded locally.',
    );
  }

  void _accountSessionChanged(
    AccountSession? session, {
    String? statusOverride,
  }) {
    if (!mounted) return;
    final previousSession = _accountSession;
    final sessionChanged = !identical(previousSession, session);
    if (!sessionChanged && statusOverride == null) {
      return;
    }
    _accountSessionChanges.value++;
    _assetItemController.reset();
    _roomDraftCountGen++;
    HostedWorkflowCoordinator? detachedWorkflow;
    final detachedPlan = sessionChanged ? _hostedPlan : null;
    if (sessionChanged) {
      _liveSync.stop();
      if (_hostedPlan != null || _hostedWorkflow != null) {
        detachedWorkflow = _hostedWorkflow;
      }
    }
    setState(() {
      _accountSession = session;
      if (sessionChanged &&
          (detachedPlan != null || detachedWorkflow != null)) {
        _hostedWorkflow = null;
        _hostedPlan = null;
        _hostedSaveBlocked = false;
        _hostedLeaseReloadSuggested = false;
        _activePlanPropertyId = null;
        _activePlanPropertyLookupFailed = false;
        _pendingPropertyDiscovery = false;
        if (detachedPlan != null) {
          _customPlanTitle ??= detachedPlan.title;
          _pendingPropertyId = _serverSwitched ? null : _propertyHint;
          _setStatus(
            statusOverride ??
                (session == null
                    ? 'Signed out — your open plan stays loaded locally.'
                    : 'Account changed — your open plan stays loaded locally.'),
            isError: statusOverride != null,
          );
        }
      } else if (statusOverride != null) {
        _setStatus(statusOverride, isError: true);
      }
      if (session == null) {
        _hostedRoomDraftCount = 0;
        _hostedRoomSource = null;
      }
      if (sessionChanged) {
        _clearPendingLocationMovesFields();
      }
    });
    if (detachedWorkflow != null) {
      unawaited(detachedWorkflow.dispose());
    }
    if (session != null) {
      unawaited(_runStartupAutoFlows());
      unawaited(_refreshHostedRoomDraftCount());
    }
  }

  Future<void> _maybeAutoOpenReturnPlan() async {
    final planId = _pendingPlaceReturnToPlanId;
    final accountSession = _accountSession;
    final planClient = _hostedPlanClient;
    // Only open `returnToPlanId` as part of a genuine `placeDraft` handoff so
    // a standalone query parameter cannot acquire a writer lease on its own.
    if (_pendingPlaceDraftId == null ||
        planId == null ||
        _hostedPlan != null ||
        _filePath != null ||
        _customPlanTitle != null ||
        _dirty ||
        _fileActionPending ||
        accountSession == null ||
        planClient == null ||
        _session == null ||
        _handle == 0 ||
        ModalRoute.of(context)?.isCurrent != true) {
      return;
    }
    final sessionRevision = _accountSessionChanges.value;
    final initialActionGeneration = _userDocumentActionGeneration;
    final initialDocumentRevision = _documentRevision;
    try {
      final plan = await planClient.getPlan(accountSession, planId);
      if (!mounted ||
          !identical(_accountSession, accountSession) ||
          _accountSessionChanges.value != sessionRevision ||
          _hostedPlan != null ||
          _filePath != null ||
          _customPlanTitle != null ||
          _dirty ||
          _fileActionPending ||
          _userDocumentActionGeneration != initialActionGeneration ||
          _documentRevision != initialDocumentRevision ||
          ModalRoute.of(context)?.isCurrent != true) {
        return;
      }
      await _requestOpenHostedPlan(plan);
    } on Object {
      // Fall back calmly to the current open plan if returnToPlanId is gone.
    }
  }

  Future<void> _runStartupAutoFlows() async {
    final handledLocateRef = await _maybeConsumeLocateRef();
    if (!mounted) return;
    if (!handledLocateRef) {
      final pendingProperty = _propertyAutoOpenInFlight;
      if (pendingProperty != null) {
        await pendingProperty;
      } else {
        final run = _maybeAutoOpenPropertyPlan();
        _propertyAutoOpenInFlight = run;
        try {
          await run;
        } finally {
          if (identical(_propertyAutoOpenInFlight, run)) {
            _propertyAutoOpenInFlight = null;
          }
        }
      }
    }
    if (!mounted) return;
    await _maybeAutoOpenReturnPlan();
    if (!mounted) return;
    await _maybeConsumePendingPlaceDraft();
  }

  Future<void> _maybeConsumePendingPlaceDraft() async {
    final draftId = _pendingPlaceDraftId;
    final returnToPlanId = _pendingPlaceReturnToPlanId;
    final targetLevelId = _pendingPlaceTargetLevelId;
    final hintDoorwayId = _pendingPlaceHintDoorwayId;
    final session = _accountSession;
    final client = _hostedRoomDraftClient;
    final core = _bridge;
    final handle = _handle;
    final levelId = _levelId;
    if (draftId == null ||
        _placeDraftInFlight ||
        session == null ||
        client == null ||
        core == null ||
        handle == 0 ||
        levelId == null ||
        _fileActionPending ||
        ModalRoute.of(context)?.isCurrent != true) {
      return;
    }
    _placeDraftInFlight = true;
    _pendingPlaceDraftId = null;
    _pendingPlaceReturnToPlanId = null;
    _pendingPlaceTargetLevelId = null;
    _pendingPlaceHintDoorwayId = null;
    final paramsToStrip = <String>{
      'placeDraft',
      if (_startupUri.queryParameters.containsKey('targetLevelId'))
        'targetLevelId',
      if (_startupUri.queryParameters.containsKey('hintDoorwayId'))
        'hintDoorwayId',
      if (_startupUri.queryParameters.containsKey('returnToPlanId'))
        'returnToPlanId',
    };
    _stripBrowserQueryParams(paramsToStrip);
    try {
      if (returnToPlanId != null && _hostedPlan?.id != returnToPlanId) {
        if (mounted) {
          setState(() {
            _setStatus(
              'Scanned room is ready, but the original plan could not be opened here — '
              'return to the original tab or open that plan and choose Ready rooms to place it.',
              isError: false,
            );
          });
        }
        return;
      }
      if (targetLevelId != null && !_levels.any((l) => l.id == targetLevelId)) {
        if (mounted) {
          setState(() {
            _setStatus(
              'Scanned room is ready, but its target floor is not in this saved plan — '
              'switch to or add that floor, then choose Ready rooms to place it.',
              isError: false,
            );
          });
        }
        return;
      }
      await _autoPlaceRoomDraftById(
        draftId,
        targetLevelId: targetLevelId,
        hintDoorwayId: hintDoorwayId,
        expectedHostedPlanId: returnToPlanId,
        requireTargetLevel: targetLevelId != null,
      );
    } finally {
      _placeDraftInFlight = false;
    }
  }

  Uri get _startupUri => widget.startupUri ?? Uri.base;

  bool get _restoreAccountOnInit =>
      _serverSwitched || !shouldSkipInitialSessionRestore(_startupUri);

  String? get _propertyHint => validatedPropertyHint(
    widget.propertyHint ?? _startupUri.queryParameters['property'],
  );

  /// True when a `ref` parameter was explicitly supplied (even if empty or
  /// malformed), distinguishing absent from invalid refs.
  bool get _hasSuppliedLocateRef =>
      widget.locateRef != null ||
      _startupUri.queryParameters.containsKey('ref');

  String? get _rawLocateRef {
    if (!_hasSuppliedLocateRef) return null;
    return widget.locateRef ?? _startupUri.queryParameters['ref'];
  }

  /// When arriving at Planner with a `?ref=locref_...` deep-link reference and
  /// an authenticated session, resolves the opaque target server-side, opens
  /// the exact target plan (prompting to save/discard if another plan has
  /// unsaved edits), switches to the target level, selects the entity, and
  /// frames it cleanly.
  ///
  /// Distinguishes absent, empty/malformed, deferred (busy/modal), and resolved
  /// refs so a malformed or failed deep link NEVER falls back to
  /// `linkedPlans.first`, busy/modal states defer cleanly without losing `ref`,
  /// and transient errors keep an explicit Retry path.
  Future<bool> _maybeConsumeLocateRef() async {
    if (!_hasSuppliedLocateRef) return false;
    if (_serverSwitched) return false;
    if (_initialLocateRefHandled) return true;
    // Always suppress property auto-open whenever any `ref` param is supplied.
    _initialPropertyHintHandled = true;

    if (!_initialPlanReady || _session == null || _handle == 0) {
      // Wait for core and initial plan setup before resolving or displaying
      // ref errors so `_newPlan(initial: true)` does not overwrite the status.
      return true;
    }

    final ref = validatedLocateRef(_rawLocateRef);
    if (ref == null) {
      _initialLocateRefHandled = true;
      _stripBrowserQueryParams({'ref'});
      if (mounted) {
        setState(
          () => _setStatus(
            'Could not open linked target: invalid reference.',
            isError: true,
          ),
        );
      }
      return true;
    }

    final accountSession = _accountSession;
    final propertyClient = _propertyPlannerClient;
    final planClient = _hostedPlanClient;
    if (accountSession == null ||
        propertyClient == null ||
        planClient == null) {
      // Wait for sign-in without falling back to property auto-open.
      return true;
    }
    if (_locateRefInFlight) return true;
    if (_fileActionPending || ModalRoute.of(context)?.isCurrent != true) {
      _pendingLocateRefDeferred = true;
      _initialPropertyHintHandled = true;
      return true;
    }

    await _consumeLocateRef(ref);
    return true;
  }

  void _resumeDeferredLocateRef() {
    if (!_pendingLocateRefDeferred) return;
    final wasRetry = _deferredLocateRefIsRetry;
    _pendingLocateRefDeferred = false;
    _deferredLocateRefIsRetry = false;
    if (wasRetry) {
      final ref = validatedLocateRef(_rawLocateRef);
      if (ref != null) {
        unawaited(_consumeLocateRef(ref, isRetry: true));
      }
    } else {
      unawaited(_maybeConsumeLocateRef());
    }
  }

  Future<void> _consumeLocateRef(String ref, {bool isRetry = false}) async {
    if (_locateRefInFlight || _serverSwitched) return;
    final accountSession = _accountSession;
    final propertyClient = _propertyPlannerClient;
    final planClient = _hostedPlanClient;
    if (accountSession == null ||
        propertyClient == null ||
        planClient == null ||
        _session == null ||
        _handle == 0) {
      return;
    }
    if (_fileActionPending || ModalRoute.of(context)?.isCurrent != true) {
      _pendingLocateRefDeferred = true;
      _deferredLocateRefIsRetry = isRetry;
      return;
    }
    _locateRefInFlight = true;
    _initialPropertyHintHandled = true;

    final sessionRevision = _accountSessionChanges.value;
    final accountGen = _accountClientGeneration;
    final initialActionGeneration = _userDocumentActionGeneration;
    bool sessionStillCurrent() =>
        mounted &&
        identical(_accountSession, accountSession) &&
        _accountSessionChanges.value == sessionRevision &&
        _accountClientGeneration == accountGen &&
        !_serverSwitched;

    void showRetryableFailure(String message) {
      _initialLocateRefHandled = true;
      setState(() => _setStatus(message, isError: true));
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(message),
          action: SnackBarAction(
            label: 'Retry',
            onPressed: () => unawaited(_consumeLocateRef(ref, isRetry: true)),
          ),
        ),
      );
    }

    try {
      final target = await propertyClient.resolveLocateRef(accountSession, ref);
      if (!sessionStillCurrent() ||
          (!isRetry &&
              _userDocumentActionGeneration != initialActionGeneration)) {
        return;
      }

      if (_hostedPlan?.id != target.planId) {
        final plan = await planClient.getPlan(accountSession, target.planId);
        if (!sessionStillCurrent() ||
            (!isRetry &&
                _userDocumentActionGeneration != initialActionGeneration)) {
          return;
        }
        // If another file action or modal opened while resolving, defer cleanly
        // without stripping `ref` or mistaking busy-skip for user cancel.
        if (_fileActionPending || ModalRoute.of(context)?.isCurrent != true) {
          _pendingLocateRefDeferred = true;
          _deferredLocateRefIsRetry = isRetry;
          return;
        }
        final opened = await _requestOpenHostedPlan(
          plan,
          linkedPropertyId: target.propertyId,
          readOnly: true,
          expectedSession: accountSession,
          expectedSessionRevision: sessionRevision,
          expectedAccountGen: accountGen,
        );
        if (!sessionStillCurrent()) return;
        if (!opened) {
          if (_hostedLibraryActionError case final err?) {
            showRetryableFailure('Could not open linked plan: $err');
          } else {
            // User explicitly canceled the leave prompt.
            _initialLocateRefHandled = true;
            _stripBrowserQueryParams({'ref'});
          }
          return;
        }
      }

      if (!sessionStillCurrent() || _hostedPlan?.id != target.planId) {
        return;
      }
      _initialLocateRefHandled = true;
      _stripBrowserQueryParams({'ref'});
      final framed = focusEntity(target.levelId, target.entityId);
      if (!framed && mounted) {
        setState(
          () => _setStatus(
            'Opened plan, but the linked target was not found on this floor.',
            isError: true,
          ),
        );
      }
    } on Object catch (error) {
      if (!sessionStillCurrent()) return;
      final detail = error is AccountException ? error.message : '$error';
      final isTerminal =
          error is AccountException &&
          (error.statusCode == 400 ||
              error.statusCode == 403 ||
              error.statusCode == 404 ||
              error.code == 'locate-ref-not-found');
      if (isTerminal) {
        _initialLocateRefHandled = true;
        _stripBrowserQueryParams({'ref'});
        setState(
          () => _setStatus(
            'Could not open linked target: $detail',
            isError: true,
          ),
        );
      } else {
        showRetryableFailure('Could not open linked target: $detail');
      }
    } finally {
      _locateRefInFlight = false;
    }
  }

  /// When arriving at Planner with a `?property=<id>` hint and a signed-in
  /// session, automatically opens the property's most recently updated linked
  /// plan (or opens Property plans when none is linked yet). Runs at most once
  /// per visit and only while the editor is still on its initial untouched
  /// blank plan.
  Future<void> _maybeAutoOpenPropertyPlan() async {
    if (_initialPropertyHintHandled) return;
    final hint = _propertyHint;
    final accountSession = _accountSession;
    final propertyClient = _propertyPlannerClient;
    final planClient = _hostedPlanClient;
    if (hint == null ||
        accountSession == null ||
        propertyClient == null ||
        planClient == null ||
        _session == null ||
        _handle == 0) {
      return;
    }
    if (_hostedPlan != null ||
        _filePath != null ||
        _customPlanTitle != null ||
        _dirty ||
        _fileActionPending ||
        ModalRoute.of(context)?.isCurrent != true) {
      _initialPropertyHintHandled = true;
      return;
    }
    _initialPropertyHintHandled = true;
    final sessionRevision = _accountSessionChanges.value;
    final initialActionGeneration = _userDocumentActionGeneration;
    final initialDocumentRevision = _documentRevision;
    bool sessionStillCurrent(AccountSession session) =>
        mounted &&
        identical(_accountSession, session) &&
        _accountSessionChanges.value == sessionRevision;
    bool editorStillUntouched() =>
        _hostedPlan == null &&
        _filePath == null &&
        _customPlanTitle == null &&
        !_dirty &&
        !_fileActionPending &&
        _userDocumentActionGeneration == initialActionGeneration &&
        _documentRevision == initialDocumentRevision &&
        ModalRoute.of(context)?.isCurrent == true;
    try {
      final results = await Future.wait<Object>([
        propertyClient.propertyOverview(accountSession, propertyHint: hint),
        planClient.listPlans(accountSession),
      ]);
      if (!sessionStillCurrent(accountSession) || !editorStillUntouched()) {
        return;
      }
      final overview = results[0] as PlannerPropertyOverview;
      final plans = results[1] as List<HostedPlan>;
      final linkedPlans = [
        for (final summary in overview.plans)
          if (plans.where((candidate) => candidate.id == summary.id).firstOrNull
              case final plan?)
            plan,
      ];
      if (linkedPlans.isNotEmpty) {
        final preferredPlan =
            (_pendingPlaceDraftId != null && _pendingPlaceReturnToPlanId != null
                ? linkedPlans
                      .where((p) => p.id == _pendingPlaceReturnToPlanId)
                      .firstOrNull
                : null) ??
            linkedPlans.first;
        final opened = await _requestOpenHostedPlan(
          preferredPlan,
          linkedPropertyId: overview.property.id,
        );
        if (opened ||
            !sessionStillCurrent(accountSession) ||
            !editorStillUntouched()) {
          return;
        }
        await showPropertyPlannerDialog(
          context,
          client: propertyClient,
          planClient: planClient,
          session: accountSession,
          propertyHint: hint,
          isSessionCurrent: sessionStillCurrent,
          sessionChanges: _accountSessionChanges,
          onOpen: (plan) => _requestOpenHostedPlan(
            plan,
            linkedPropertyId: overview.property.id,
          ),
          initialOverview: overview,
          initialPlans: plans,
          initialError:
              _hostedLibraryActionError ??
              'Could not open "${linkedPlans.first.title}".',
        );
      } else if (_pendingPlaceDraftId == null) {
        await showPropertyPlannerDialog(
          context,
          client: propertyClient,
          planClient: planClient,
          session: accountSession,
          propertyHint: hint,
          isSessionCurrent: sessionStillCurrent,
          sessionChanges: _accountSessionChanges,
          onOpen: (plan) => _requestOpenHostedPlan(
            plan,
            linkedPropertyId: overview.property.id,
          ),
          initialOverview: overview,
          initialPlans: plans,
        );
      }
    } on Object catch (error) {
      if (!sessionStillCurrent(accountSession)) return;
      final detail = error is AccountException ? error.message : '$error';
      setState(
        () =>
            _setStatus('could not load property plans: $detail', isError: true),
      );
    }
  }

  Future<bool> _beforeAccountSignIn() => _fileWorkflow.run(() async {
    if (!await _fileWorkflow.confirmLeaving()) return false;
    return mounted;
  });

  Future<bool> _signOutFromAccount(AccountSession accountSession) =>
      _fileWorkflow.run(() async {
        if (!await _fileWorkflow.confirmLeaving()) return false;
        final client = _accountClient;
        if (client == null) return false;
        await _detachHosted();
        Object? signOutError;
        try {
          await client.signOut(accountSession);
        } on Object catch (error) {
          if (error is AccountException &&
              error.code == 'local-signout-failed') {
            if (mounted) {
              setState(
                () => _setStatus(
                  'could not sign out on this device: ${error.message}',
                  isError: true,
                ),
              );
              ScaffoldMessenger.of(context).showSnackBar(
                SnackBar(
                  content: Text(
                    'Could not sign out on this device: ${error.message}',
                  ),
                ),
              );
            }
            return false;
          }
          if (client.signInLeavesEditor) {
            if (mounted) {
              setState(
                () => _setStatus('could not sign out: $error', isError: true),
              );
              ScaffoldMessenger.of(context).showSnackBar(
                SnackBar(content: Text('Could not sign out: $error')),
              );
            }
            return false;
          }
          signOutError = error;
        }
        if (mounted) {
          _accountSessionChanges.value++;
          setState(() {
            _accountSession = null;
            _hostedRoomDraftCount = 0;
            _hostedRoomSource = null;
            _roomDraftCountGen++;
            _activePlanPropertyId = null;
            _activePlanPropertyLookupFailed = false;
            _pendingPropertyDiscovery = false;
            if (signOutError != null) {
              _setStatus(
                'signed out on this device; could not confirm server '
                'revocation ($signOutError)',
                isError: true,
              );
            } else {
              _setStatus(
                _dirty
                    ? 'signed out; current edits are local and unsaved'
                    : 'signed out',
                isError: false,
              );
            }
          });
        }
        return true;
      });

  /// Online plans need a hosted service and a signed-in account.
  bool get _onlineAvailable =>
      _hostedPlanClient != null && _accountSession != null;

  String get _currentPlanTitle =>
      _hostedPlan?.title ??
      _customPlanTitle ??
      _filePath?.split('/').last.replaceAll(RegExp(r'\.domo$'), '') ??
      'Untitled plan';

  Future<void> _renamePlan(String rawTitle) async {
    final title = rawTitle.trim();
    if (title.isEmpty) return;
    final hosted = _hostedPlan;
    if (hosted != null) {
      if (_blockEditWhileLiveSyncing()) return;
      if (title == hosted.title) return;
      final client = _hostedPlanClient;
      final accountSession = _accountSession;
      if (client == null || accountSession == null) return;
      try {
        final renamed = await client.renamePlan(
          accountSession,
          hosted.id,
          title,
        );
        if (!mounted || _hostedPlan?.id != hosted.id) return;
        setState(() {
          _hostedPlan = renamed;
          _setStatus(
            'renamed online plan to "${renamed.title}"',
            isError: false,
          );
        });
      } on Object catch (error) {
        if (!mounted) return;
        final detail = error is AccountException ? error.message : '$error';
        setState(
          () => _setStatus('could not rename plan: $detail', isError: true),
        );
      }
      return;
    }
    if (title == _currentPlanTitle && _customPlanTitle != null) return;
    if (title == 'Untitled plan' &&
        _filePath == null &&
        _customPlanTitle == null) {
      return;
    }
    setState(() {
      _userDocumentActionGeneration++;
      _customPlanTitle = title;
      _setStatus('renamed plan to "$title"', isError: false);
    });
  }

  Widget? _propertyPlans() {
    final client = _hostedPlanClient;
    final propertyClient = _propertyPlannerClient;
    if (client == null || propertyClient == null) return null;
    final accountSessionRevision = _accountSessionChanges.value;
    final currentHint = _serverSwitched ? null : _propertyHint;
    return PropertyPlannerManagerButton(
      client: propertyClient,
      planClient: client,
      session: _accountSession,
      propertyHint: currentHint,
      isSessionCurrent: (session) =>
          mounted &&
          identical(_accountSession, session) &&
          _accountSessionChanges.value == accountSessionRevision,
      sessionChanges: _accountSessionChanges,
      onOpen: (plan) =>
          _requestOpenHostedPlan(plan, linkedPropertyId: currentHint),
    );
  }

  Future<bool> _requestOpenHostedPlan(
    HostedPlan plan, {
    String? linkedPropertyId,
    bool readOnly = false,
    AccountSession? expectedSession,
    int? expectedSessionRevision,
    int? expectedAccountGen,
  }) {
    _hostedLibraryActionError = null;
    final originatingSession = expectedSession ?? _accountSession;
    final originatingRevision =
        expectedSessionRevision ?? _accountSessionChanges.value;
    final originatingAccountGen =
        expectedAccountGen ?? _accountClientGeneration;
    return _fileWorkflow.replace(
      () => _checkoutHostedPlan(
        plan,
        linkedPropertyId: linkedPropertyId,
        readOnly: readOnly,
        expectedSession: originatingSession,
        expectedSessionRevision: originatingRevision,
        expectedAccountGen: originatingAccountGen,
      ),
    );
  }

  Future<bool> _requestCreateHostedPlan(
    String title, {
    bool linkToProperty = false,
  }) {
    _hostedLibraryActionError = null;
    return _fileWorkflow.replace(() async {
      final client = _hostedPlanClient;
      final accountSession = _accountSession;
      if (client == null || accountSession == null) return false;
      final plan = await client.createPlan(accountSession, title);
      var linkedProperty = false;
      String? linkedPropertyId;
      String? failedPropertyTarget;
      var failedPropertyDiscovery = false;
      String? propertyLinkError;
      final propertyClient = linkToProperty ? _propertyPlannerClient : null;
      if (propertyClient != null) {
        final currentHint = _serverSwitched ? null : _propertyHint;
        String? resolvedPropertyId = currentHint;
        try {
          final overview = await propertyClient.propertyOverview(
            accountSession,
            propertyHint: currentHint,
          );
          resolvedPropertyId = overview.property.id;
          await propertyClient.linkPlanProperty(
            accountSession,
            plan.id,
            overview.property.id,
          );
          linkedProperty = true;
          linkedPropertyId = overview.property.id;
        } on Object catch (error) {
          failedPropertyTarget = resolvedPropertyId;
          failedPropertyDiscovery = resolvedPropertyId == null;
          propertyLinkError = error is AccountException
              ? error.message
              : '$error';
        }
      }
      final opened = await _checkoutHostedPlan(
        plan,
        linkedPropertyId: linkedPropertyId,
        pendingPropertyId: failedPropertyTarget,
        pendingPropertyDiscovery: failedPropertyDiscovery,
        resolvePropertyLink: false,
        isNewBlankPlan: true,
      );
      if (opened && mounted) {
        if (linkedProperty) {
          setState(
            () => _setStatus(
              'opened property plan "${plan.title}"',
              isError: false,
            ),
          );
        } else if (propertyLinkError != null) {
          setState(
            () => _setStatus(
              'opened online plan "${plan.title}"; could not link to property '
              '($propertyLinkError)',
              isError: false,
            ),
          );
        }
      }
      return opened;
    });
  }

  static bool _isConfirmedPropertyUnlinked(Object error) {
    if (error is UnimplementedError) return true;
    if (error is AccountException) {
      return error.code == 'property-unlinked' ||
          error.code == 'property-integration-disabled';
    }
    return false;
  }

  Future<bool> _confirmSaveCopyWithoutPropertyLink(String detail) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        key: const ValueKey('save-copy-without-property-link-dialog'),
        title: const Text('Save copy without property link?'),
        content: Text(
          'Could not verify whether this plan is linked to a property '
          '($detail). Save the new online copy without a property link?',
        ),
        actions: [
          TextButton(
            key: const ValueKey('cancel-save-without-property-link'),
            onPressed: () => Navigator.of(dialogContext).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const ValueKey('confirm-save-without-property-link'),
            onPressed: () => Navigator.of(dialogContext).pop(true),
            child: const Text('Save without link'),
          ),
        ],
      ),
    );
    return confirmed == true;
  }

  /// Uploads the current encoding as a new online plan and makes it where
  /// Save writes, keeping the open document and its history. Nothing changes
  /// unless the new plan's lease matches the uploaded revision and the open
  /// document handle/generation still matches the captured snapshot.
  Future<bool> _saveAsOnlinePlan(String title) async {
    final client = _hostedPlanClient;
    final accountSession = _accountSession;
    final session = _session;
    if (client == null || accountSession == null || session == null) {
      return false;
    }
    final sourceHostedPlan = _hostedPlan;
    final originatingRevision = _accountSessionChanges.value;
    final originatingAccountGen = _accountClientGeneration;
    bool isOriginatingSessionCurrent() =>
        mounted &&
        identical(_accountSession, accountSession) &&
        _accountSessionChanges.value == originatingRevision &&
        _accountClientGeneration == originatingAccountGen;
    final suspendedObserver = _liveSync.suspend();
    var adoptedNewPlan = false;
    try {
      final propertyClient = _propertyPlannerClient;
      if (_pendingPropertyId == null &&
          _activePlanPropertyId == null &&
          _activePlanPropertyLookupFailed &&
          sourceHostedPlan != null &&
          propertyClient != null) {
        try {
          final context = await propertyClient.planPropertyContext(
            accountSession,
            sourceHostedPlan.id,
          );
          if (!isOriginatingSessionCurrent()) return false;
          final resolvedId = context.property.id.isEmpty
              ? null
              : context.property.id;
          if (_hostedPlan?.id == sourceHostedPlan.id) {
            setState(() {
              _activePlanPropertyLookupFailed = false;
              _activePlanPropertyId = resolvedId;
            });
          }
        } on Object catch (error) {
          if (!isOriginatingSessionCurrent()) return false;
          if (_isConfirmedPropertyUnlinked(error)) {
            if (_hostedPlan?.id == sourceHostedPlan.id) {
              setState(() {
                _activePlanPropertyLookupFailed = false;
                _activePlanPropertyId = null;
              });
            }
          } else {
            final detail = error is AccountException ? error.message : '$error';
            final saveUnlinked = await _confirmSaveCopyWithoutPropertyLink(
              detail,
            );
            if (!saveUnlinked || !isOriginatingSessionCurrent()) return false;
          }
        }
      }
      if (!isOriginatingSessionCurrent() || !identical(_session, session)) {
        return false;
      }
      final snapshot = session.captureForSave();
      final HostedPlan plan;
      try {
        plan = await client.importPlan(accountSession, title, snapshot.bytes);
      } on Object {
        if (!isOriginatingSessionCurrent()) return false;
        rethrow;
      }
      if (!isOriginatingSessionCurrent()) return false;
      var linkedProperty = false;
      String? propertyLinkError;
      var propertyIdToLink = _pendingPropertyId ?? _activePlanPropertyId;
      var retainPendingDiscovery = false;
      if (propertyClient != null &&
          (propertyIdToLink != null || _pendingPropertyDiscovery)) {
        try {
          if (propertyIdToLink == null) {
            final overview = await propertyClient.propertyOverview(
              accountSession,
              propertyHint: _serverSwitched ? null : _propertyHint,
            );
            if (!isOriginatingSessionCurrent()) return false;
            propertyIdToLink = overview.property.id;
          }
          await propertyClient.linkPlanProperty(
            accountSession,
            plan.id,
            propertyIdToLink,
          );
          linkedProperty = true;
        } on Object catch (error) {
          if (!isOriginatingSessionCurrent()) return false;
          retainPendingDiscovery = propertyIdToLink == null;
          propertyLinkError = error is AccountException
              ? error.message
              : '$error';
        }
      }
      if (!isOriginatingSessionCurrent()) return false;
      if (!identical(_session, session) || !session.isSameDocument(snapshot)) {
        setState(
          () => _setStatus(
            'saved "$title" online, but the open plan changed before '
            'switching to it. It is listed under Open online plan; '
            'your current plan is unchanged',
            isError: true,
          ),
        );
        return false;
      }
      final candidate = _hostedWorkflowFor(client, accountSession);
      Object? failure;
      try {
        if (!await candidate.attach(plan, baseline: plan.revision)) {
          failure = 'it changed before it could be opened';
        }
      } on Object catch (error) {
        failure = error is AccountException ? error.message : error;
      }
      if (!isOriginatingSessionCurrent()) {
        await candidate.dispose();
        return false;
      }
      if (failure != null ||
          !identical(_session, session) ||
          !session.isSameDocument(snapshot)) {
        await candidate.dispose();
        if (isOriginatingSessionCurrent()) {
          final reason = failure ?? 'the open plan changed while saving';
          setState(
            () => _setStatus(
              'saved "$title" online, but could not switch to it ($reason). '
              'It is listed under Open online plan; your current plan is unchanged',
              isError: true,
            ),
          );
        }
        return false;
      }
      final previous = _hostedWorkflow;
      _liveSync.stop();
      session.detachFile(plan.title);
      final marked = session.markSaved(snapshot);
      final clean = marked.succeeded && !session.isDirty;
      adoptedNewPlan = true;
      setState(() {
        _hostedPlan = plan;
        _customPlanTitle = null;
        _hostedWorkflow = candidate;
        _hostedSaveBlocked = false;
        _hostedLeaseReloadSuggested = false;
        _activePlanPropertyLookupFailed = false;
        if (linkedProperty) {
          _activePlanPropertyId = propertyIdToLink;
          _pendingPropertyId = null;
          _pendingPropertyDiscovery = false;
        } else {
          _activePlanPropertyId = null;
          _pendingPropertyId = propertyIdToLink;
          _pendingPropertyDiscovery = retainPendingDiscovery;
        }
        final baseMessage = linkedProperty
            ? 'saved as new property plan "${plan.title}"'
            : 'saved as new online plan "${plan.title}"';
        final suffix = [
          if (propertyLinkError != null)
            'could not link to property ($propertyLinkError)',
          if (!clean) 'newer edits are not saved yet',
        ].join('; ');
        _setStatus(
          suffix.isEmpty ? baseMessage : '$baseMessage; $suffix',
          isError: false,
        );
      });
      _refresh();
      if (previous != null) {
        await previous.release();
        await previous.dispose();
      }
      return marked.succeeded;
    } finally {
      if (!adoptedNewPlan &&
          suspendedObserver != null &&
          mounted &&
          identical(_accountSession, accountSession) &&
          _accountSessionChanges.value == originatingRevision &&
          _accountClientGeneration == originatingAccountGen &&
          _hostedPlan?.id == suspendedObserver.plan.id &&
          _hostedWorkflow == null &&
          !_liveSync.isActive) {
        _liveSync.restore(suspendedObserver);
      }
    }
  }

  Future<bool> _checkoutHostedPlan(
    HostedPlan plan, {
    String? linkedPropertyId,
    String? pendingPropertyId,
    bool pendingPropertyDiscovery = false,
    bool resolvePropertyLink = true,
    bool isNewBlankPlan = false,
    bool readOnly = false,
    AccountSession? expectedSession,
    int? expectedSessionRevision,
    int? expectedAccountGen,
  }) async {
    final client = _hostedPlanClient;
    final accountSession = _accountSession;
    final session = _session;
    if (client == null || accountSession == null || session == null) {
      return false;
    }
    final originatingSession = expectedSession ?? accountSession;
    final originatingRevision =
        expectedSessionRevision ?? _accountSessionChanges.value;
    final originatingAccountGen =
        expectedAccountGen ?? _accountClientGeneration;
    bool isOriginatingSessionCurrent() =>
        mounted &&
        identical(_accountSession, originatingSession) &&
        _accountSessionChanges.value == originatingRevision &&
        _accountClientGeneration == originatingAccountGen;
    if (!isOriginatingSessionCurrent()) {
      return false;
    }
    final previous = _hostedWorkflow;
    final previousPlan = _hostedPlan;
    final previousBaseline = previous?.expectedRevision;
    final previousPropertyId = _activePlanPropertyId;
    final previousPropertyLookupFailed = _activePlanPropertyLookupFailed;
    final previousPendingPropertyId = _pendingPropertyId;
    final previousPendingDiscovery = _pendingPropertyDiscovery;
    final reopeningSamePlan = previous != null && previousPlan?.id == plan.id;
    final suspendedObserver = _liveSync.suspend();
    if (reopeningSamePlan) {
      final released = await previous.release(bestEffort: false);
      if (!released) {
        throw const AccountException(
          'Could not confirm release of the current hosted lease. The open plan is preserved; retry after the connection recovers.',
        );
      }
      if (!isOriginatingSessionCurrent()) {
        return false;
      }
    }
    HostedWorkflowCoordinator? candidate;
    try {
      HostedPlanDownload download;
      HostedObserveReason? observeReason;
      if (readOnly) {
        download = await client
            .downloadPlan(originatingSession, plan.id)
            .timeout(_liveSync.downloadTimeout);
        observeReason = HostedObserveReason.viewOnly;
      } else {
        final wf = _hostedWorkflowFor(client, originatingSession);
        try {
          final checkout = await wf.checkout(plan);
          candidate = wf;
          download = checkout.download;
        } on AccountException catch (error) {
          await wf.dispose();
          if (error.code != 'lease-held') rethrow;
          if (!isOriginatingSessionCurrent()) return false;
          download = await client
              .downloadPlan(originatingSession, plan.id)
              .timeout(_liveSync.downloadTimeout);
          observeReason = HostedObserveReason.lockedElsewhere;
        } on Object {
          await wf.dispose();
          rethrow;
        }
      }
      if (!isOriginatingSessionCurrent()) {
        await candidate?.dispose();
        return false;
      }
      String? resolvedPropertyId = linkedPropertyId;
      PlannerPlanContext? resolvedPlanContext;
      var propertyLookupFailed = false;
      if (resolvedPropertyId == null &&
          resolvePropertyLink &&
          (!reopeningSamePlan || previousPropertyLookupFailed)) {
        final propertyClient = _propertyPlannerClient;
        if (propertyClient != null) {
          try {
            final context = await propertyClient.planPropertyContext(
              originatingSession,
              plan.id,
            );
            resolvedPlanContext = context;
            resolvedPropertyId = context.property.id.isEmpty
                ? null
                : context.property.id;
            propertyLookupFailed = false;
          } on Object catch (error) {
            resolvedPropertyId = null;
            propertyLookupFailed = !_isConfirmedPropertyUnlinked(error);
          }
        }
      }
      if (!isOriginatingSessionCurrent()) {
        await candidate?.dispose();
        return false;
      }
      final effectiveRevision = download.revision.isNotEmpty
          ? download.revision
          : plan.revision;
      final effectivePlan = HostedPlan(
        id: plan.id,
        title: plan.title,
        revision: effectiveRevision,
        updatedAt: plan.updatedAt,
      );
      final result = session.open(
        PlanBytes(effectivePlan.title, download.bytes),
      );
      if (!result.succeeded) {
        await candidate?.dispose();
        final message = 'Could not open online plan: ${_describe(result.code)}';
        setState(() {
          _hostedLibraryActionError = message;
          _setStatus(message, isError: true);
        });
        ScaffoldMessenger.of(context)
            .showSnackBar(SnackBar(content: Text(message)));
        if (reopeningSamePlan &&
            previousPlan != null &&
            isOriginatingSessionCurrent()) {
          await _restoreHostedLeaseAfterFailedReopen(
            previous,
            previousPlan,
            previousBaseline,
            isSessionCurrent: isOriginatingSessionCurrent,
          );
        } else if (suspendedObserver != null &&
            isOriginatingSessionCurrent() &&
            _hostedPlan?.id == suspendedObserver.plan.id) {
          _liveSync.restore(suspendedObserver);
        }
        return false;
      }
      // The title names the online plan, never a local file to write.
      session.detachFile(effectivePlan.title);
      final openedStatus = switch (observeReason) {
        null => 'opened online plan "${effectivePlan.title}"',
        HostedObserveReason.viewOnly =>
          'Opened "${effectivePlan.title}" in view-only mode — click Edit plan to make changes',
        HostedObserveReason.lockedElsewhere =>
          'Opened "${effectivePlan.title}" in view-only mode (editing in another tab or device)',
        HostedObserveReason.aiLiveSync =>
          'opened online plan "${effectivePlan.title}"',
      };
      setState(() {
        _resetForPlanReplacement();
        if (resolvedPlanContext != null) {
          _assetItemController.seedPlanContext(
            originatingSession,
            effectivePlan.id,
            resolvedPlanContext,
          );
        }
        _startCardDismissedForPlan = !isNewBlankPlan;
        _hostedPlan = effectivePlan;
        _hostedWorkflow = candidate;
        _hostedSaveBlocked = false;
        _hostedLeaseReloadSuggested = false;
        _pendingPropertyId = reopeningSamePlan
            ? (pendingPropertyId ?? previousPendingPropertyId)
            : pendingPropertyId;
        _pendingPropertyDiscovery = reopeningSamePlan
            ? (pendingPropertyDiscovery || previousPendingDiscovery)
            : pendingPropertyDiscovery;
        _activePlanPropertyId = reopeningSamePlan
            ? (resolvedPropertyId ?? previousPropertyId)
            : resolvedPropertyId;
        _activePlanPropertyLookupFailed =
            _activePlanPropertyId == null &&
            (reopeningSamePlan && !resolvePropertyLink
                ? previousPropertyLookupFailed
                : propertyLookupFailed);
        _setStatus(openedStatus, isError: false);
      });
      if (observeReason != null) {
        _activateSelectTool();
      }
      _refresh();
      if (observeReason != null) {
        _liveSync.startObservingDetached(
          client: client,
          session: originatingSession,
          plan: effectivePlan,
          currentRevision: effectiveRevision,
          reason: observeReason,
          onRemoteRevision: _handleLiveSyncRemoteRevision,
          onPollError: _handleLiveSyncPollError,
        );
      }
      if (previous != null && !identical(previous, candidate)) {
        await previous.release();
        await previous.dispose();
      }
      return true;
    } on Object {
      await candidate?.dispose();
      if (reopeningSamePlan &&
          previousPlan != null &&
          isOriginatingSessionCurrent()) {
        await _restoreHostedLeaseAfterFailedReopen(
          previous,
          previousPlan,
          previousBaseline,
          isSessionCurrent: isOriginatingSessionCurrent,
        );
      } else if (suspendedObserver != null &&
          isOriginatingSessionCurrent() &&
          _hostedPlan?.id == suspendedObserver.plan.id) {
        _liveSync.restore(suspendedObserver);
      }
      rethrow;
    }
  }

  /// Re-takes the lease of the plan whose bytes are still open after a
  /// failed reopen. The editor keeps [baseline], the revision those bytes
  /// were last confirmed at; a different server revision is a conflict.
  Future<void> _restoreHostedLeaseAfterFailedReopen(
    HostedWorkflowCoordinator previous,
    HostedPlan previousPlan,
    String? baseline, {
    required bool Function() isSessionCurrent,
  }) async {
    try {
      if (baseline == null) throw StateError('no confirmed revision');
      final attached = await previous.attach(previousPlan, baseline: baseline);
      if (!isSessionCurrent()) {
        await previous.dispose();
        return;
      }
      setState(() {
        _hostedWorkflow = previous;
        _hostedPlan = previousPlan;
        _hostedSaveBlocked = !attached;
        _setStatus(
          attached
              ? 'reopen failed; your edits are still open and Save still saves online'
              : 'reopen failed. $_onlineConflictMessage',
          isError: true,
        );
      });
    } on Object {
      await previous.dispose();
      if (!isSessionCurrent()) return;
      setState(() {
        _hostedWorkflow = null;
        _hostedPlan = previousPlan;
        _hostedSaveBlocked = true;
        _setStatus(
          'reopen failed and the online plan could not be reconnected. '
          'Your edits are still open; use Save as to keep them',
          isError: true,
        );
      });
    }
  }

  static const _onlineConflictMessage =
      'The online version changed since your last confirmed save. Your edits '
      'are still open. Use Save as to keep them separately.';

  /// One writer checkout. Conflicts and lease losses surface a 1-click
  /// reload action while preserving local edits and normal Save recovery.
  HostedWorkflowCoordinator _hostedWorkflowFor(
    HostedPlanClient client,
    AccountSession accountSession,
  ) {
    late final HostedWorkflowCoordinator workflow;
    workflow = HostedWorkflowCoordinator(
      client: client,
      session: accountSession,
      onStateChanged: (state) {
        if (!mounted || !identical(_hostedWorkflow, workflow)) return;
        if (state == HostedWorkflowState.leaseLost) {
          setState(() {
            _hostedLeaseReloadSuggested = true;
            if (!_statusIsError) {
              _setStatus(
                'Editing lock expired or was taken by another session. '
                'Save to reconnect, or reload the latest online plan.',
                isError: false,
              );
            }
          });
          return;
        }
        if (state != HostedWorkflowState.conflict) return;
        setState(() {
          _hostedSaveBlocked = true;
          _hostedLeaseReloadSuggested = true;
          _setStatus(_onlineConflictMessage, isError: true);
        });
        ScaffoldMessenger.of(context).hideCurrentSnackBar();
      },
    );
    return workflow;
  }

  bool _blockEditWhileLiveSyncing() {
    if (_hostedReloadInFlight) return true;
    if (!_isLiveSyncActive) return false;
    if (_liveSync.isObserving) {
      unawaited(_resumeFromLiveSync(triggeredByEdit: true));
    }
    return true;
  }

  Future<bool> _handleLiveSyncRemoteRevision(
    HostedLiveSyncUpdate update,
  ) async {
    if (!mounted ||
        _hostedPlan?.id != update.plan.id ||
        _hostedReloadInFlight ||
        _fileActionPending) {
      return false;
    }
    final statusMessage = _liveSync.reason == HostedObserveReason.aiLiveSync
        ? 'Updated by assistant (rev ${update.revision})'
        : 'Updated from online plan (rev ${update.revision})';
    return _hotReloadHostedPlanBytes(
      update.plan,
      update.download,
      statusMessage: statusMessage,
    );
  }

  void _handleLiveSyncPollError(Object error) {
    if (!mounted) return;
    if (_isAuthExpiredError(error)) {
      _handleHostedSessionExpired();
      return;
    }
    if (!_liveSync.isObserving) return;
    final detail = error is AccountException ? error.message : '$error';
    final prefix = _liveSync.reason == HostedObserveReason.aiLiveSync
        ? 'AI live sync could not reach the server'
        : 'Live updates could not reach the server';
    setState(() => _setStatus('$prefix ($detail); retrying…', isError: true));
  }

  /// Replaces the open core document handle in place with [download] while
  /// preserving the active floor (by ID, name fallback, or first level), the
  /// 2D pan/zoom viewport transform, and the 3D camera pose.
  bool _hotReloadHostedPlanBytes(
    HostedPlan plan,
    HostedPlanDownload download, {
    required String statusMessage,
  }) {
    final session = _session;
    if (session == null || !mounted) return false;
    final previousLevelName = _levels
        .where((level) => level.id == _levelId)
        .firstOrNull
        ?.name;
    _livePropertyEdits.cancel();
    _cancelAssetPose();
    _cancelDrag();
    _clearRoomPlacement();
    final result = session.open(PlanBytes(plan.title, download.bytes));
    if (!result.succeeded) {
      setState(
        () => _setStatus(
          'Could not load updated online plan: ${_describe(result.code)}',
          isError: true,
        ),
      );
      return false;
    }
    session.detachFile(plan.title);
    final effectiveRevision = download.revision.isNotEmpty
        ? download.revision
        : plan.revision;
    setState(() {
      _hotReloadGeneration++;
      _clipboardCount = 0;
      _modelPreviewErrors = const {};
      _clearPendingLocationMovesFields();
      _hostedPlan = HostedPlan(
        id: plan.id,
        title: plan.title,
        revision: effectiveRevision,
        updatedAt: plan.updatedAt,
      );
      _setStatus(statusMessage, isError: false);
    });
    _refresh(hotReloadFallbackLevelName: previousLevelName);
    return true;
  }

  Future<bool> _enterLiveSync() async {
    final hosted = _hostedPlan;
    final client = _hostedPlanClient;
    final accountSession = _accountSession;
    final session = _session;
    if (hosted == null ||
        client == null ||
        accountSession == null ||
        session == null ||
        _isLiveSyncActive) {
      return false;
    }
    _livePropertyEdits.flush();
    if (!_acceptAssetPose()) return false;
    _cancelDrag();
    _clearRoomPlacement();
    _clearPendingLocationMovesFields();
    final workflow = _hostedWorkflow;
    final hadLostOrConflictBeforeSave =
        workflow == null ||
        workflow.state == HostedWorkflowState.leaseLost ||
        workflow.state == HostedWorkflowState.conflict;
    final needsSave = session.isDirty || (_dirty && _hostedSaveBlocked);

    final entered = await _liveSync.enter(
      client: client,
      session: accountSession,
      plan: hosted,
      readCurrentRevision: () =>
          _hostedWorkflow?.expectedRevision ??
          _hostedPlan?.revision ??
          hosted.revision,
      isDirty: needsSave,
      saveBeforeObserve: _saveHostedPlan,
      releaseLease: () async {
        final activeWorkflow = _hostedWorkflow;
        if (activeWorkflow == null) return true;
        // Evaluate best-effort semantics from the workflow's CURRENT state
        // after any pre-observe save (which may have recovered a fresh lease).
        final isLostOrConflict =
            activeWorkflow.state == HostedWorkflowState.leaseLost ||
            activeWorkflow.state == HostedWorkflowState.conflict;
        final outcome = await activeWorkflow.releaseWithOutcome(
          bestEffort: isLostOrConflict,
        );
        if (outcome == HostedLeaseReleaseOutcome.failedLeasePreserved) {
          if (mounted) {
            setState(
              () => _setStatus(
                'Could not release the editing lock to enter AI live sync. '
                'Try again after the connection recovers.',
                isError: true,
              ),
            );
          }
          return false;
        }
        // Both `confirmed` and `detachedLocally` cleared local lease state;
        // dispose and clear `_hostedWorkflow` so a detached workflow is never
        // left installed.
        await activeWorkflow.dispose(releaseRemote: false);
        if (mounted && identical(_hostedWorkflow, activeWorkflow)) {
          _hostedWorkflow = null;
          _hostedSaveBlocked = false;
          _hostedLeaseReloadSuggested = false;
        }
        return true;
      },
      onRemoteRevision: _handleLiveSyncRemoteRevision,
      onPollError: _handleLiveSyncPollError,
      pollImmediately: !needsSave && hadLostOrConflictBeforeSave,
    );
    if (entered && mounted) {
      _activateSelectTool();
      final rev = _liveSync.currentRevision;
      setState(() {
        _hostedSaveBlocked = false;
        _hostedLeaseReloadSuggested = false;
        _setStatus(
          rev.isEmpty
              ? 'AI live sync active — watching for external edits'
              : 'AI live sync active (rev $rev) — watching for external edits',
          isError: false,
        );
      });
    }
    return entered;
  }

  Future<bool> _resumeFromLiveSync({
    bool triggeredByEdit = false,
    bool force = false,
  }) async {
    if (!_liveSync.isObserving) return false;
    final observeReason = _liveSync.reason;
    final originatingSession = _accountSession;
    final originatingRevision = _accountSessionChanges.value;
    final originatingAccountGen = _accountClientGeneration;
    bool isStillCurrent() =>
        mounted &&
        identical(_accountSession, originatingSession) &&
        _accountSessionChanges.value == originatingRevision &&
        _accountClientGeneration == originatingAccountGen;
    try {
      final outcome = await _liveSync.resume(
        createWorkflow: _hostedWorkflowFor,
        isStillCurrent: isStillCurrent,
        force: force,
        applyLatestRevision: (update) async {
          if (!isStillCurrent() ||
              _hostedPlan?.id != update.plan.id ||
              _hostedReloadInFlight ||
              _fileActionPending) {
            return false;
          }
          final statusMessage = force
              ? 'Took over editing (updated to rev ${update.revision})'
              : observeReason == HostedObserveReason.viewOnly
              ? 'Editing enabled (updated to rev ${update.revision})'
              : 'Resumed editing (updated to rev ${update.revision})';
          return _hotReloadHostedPlanBytes(
            update.plan,
            update.download,
            statusMessage: statusMessage,
          );
        },
      );
      if (outcome == null) return false;
      if (!isStillCurrent()) {
        await outcome.workflow.dispose();
        return false;
      }
      setState(() {
        _hostedWorkflow = outcome.workflow;
        _hostedPlan = outcome.plan;
        _hostedSaveBlocked = false;
        _hostedLeaseReloadSuggested = false;
        if (!outcome.revisionAdvanced) {
          final statusMessage = force
              ? 'Took over editing — ready for your changes'
              : observeReason == HostedObserveReason.viewOnly
              ? 'Editing enabled — ready for your changes'
              : (triggeredByEdit
                    ? 'Resumed editing — ready for your changes'
                    : 'Resumed editing');
          _setStatus(statusMessage, isError: false);
        }
      });
      return true;
    } on Object catch (error) {
      if (mounted &&
          identical(_accountSession, originatingSession) &&
          _accountSessionChanges.value == originatingRevision &&
          _accountClientGeneration == originatingAccountGen) {
        if (_isAuthExpiredError(error)) {
          _handleHostedSessionExpired();
          return false;
        }
        final isLeaseHeld =
            error is AccountException && error.code == 'lease-held';
        if (isLeaseHeld &&
            observeReason == HostedObserveReason.viewOnly &&
            !force) {
          _liveSync.markLockedElsewhere();
        }
        if (triggeredByEdit &&
            observeReason != HostedObserveReason.aiLiveSync) {
          _activateSelectTool();
        }
        final String message;
        if (isLeaseHeld) {
          message = observeReason == HostedObserveReason.aiLiveSync
              ? 'Another session or assistant is currently editing this plan. '
                    'Staying in AI live sync — try Resume editing again shortly.'
              : 'Another tab or device is currently editing this plan. '
                    'Click Take over to edit here.';
        } else {
          final detail = error is AccountException ? error.message : '$error';
          message = observeReason == HostedObserveReason.aiLiveSync
              ? 'Could not resume editing ($detail). Still in AI live sync.'
              : 'Could not start editing ($detail). Still in view-only mode.';
        }
        setState(() => _setStatus(message, isError: true));
      }
      return false;
    }
  }

  /// Passive recovery after `lease-not-held` or `revision-conflict`:
  /// - Clean documents preserve 1-click recovery.
  /// - Dirty documents route through the leave/recovery decision flow
  ///   (Save as, Discard, or Cancel) before touching the lease or replacing
  ///   the open document.
  /// - Blocks mutations throughout the async reload and re-validates document
  ///   identity, generation, and revision immediately before replacing bytes.
  Future<bool> _reloadLatestHostedPlan() async {
    final hosted = _hostedPlan;
    final client = _hostedPlanClient;
    final accountSession = _accountSession;
    final session = _session;
    if (hosted == null ||
        client == null ||
        accountSession == null ||
        session == null ||
        _hostedReloadInFlight ||
        _fileActionPending) {
      return false;
    }
    return _fileWorkflow.run(() async {
      final currentHosted = _hostedPlan;
      final currentSession = _session;
      if (!mounted ||
          currentHosted == null ||
          currentHosted.id != hosted.id ||
          currentSession == null) {
        return false;
      }
      final wasDirty = _dirty || currentSession.isDirty;
      if (wasDirty) {
        final allowed = await _fileWorkflow.confirmLeaving(
          ask: _askToReloadDirtyHostedPlan,
        );
        if (!allowed || !mounted || _hostedPlan?.id != hosted.id) {
          return false;
        }
      }
      return _performHostedReload(
        hosted: currentHosted,
        client: client,
        accountSession: accountSession,
        session: currentSession,
        allowReplacingDirty: wasDirty,
      );
    });
  }

  Future<bool> _performHostedReload({
    required HostedPlan hosted,
    required HostedPlanClient client,
    required AccountSession accountSession,
    required PlanSession session,
    required bool allowReplacingDirty,
  }) async {
    _hostedReloadInFlight = true;
    _livePropertyEdits.cancel();
    _cancelAssetPose();
    _cancelDrag();
    _clearRoomPlacement();
    setState(() {});
    final startHandle = session.handle;
    final startGeneration = session.generation;
    final startDocState = session.readDocumentState();
    if (startDocState == null) {
      _hostedReloadInFlight = false;
      if (mounted) {
        setState(
          () => _setStatus(
            'Could not verify current plan state before reloading.',
            isError: true,
          ),
        );
      }
      return false;
    }
    final originatingRevision = _accountSessionChanges.value;
    final originatingAccountGen = _accountClientGeneration;
    bool canReplaceDocument() {
      if (!mounted ||
          !identical(_accountSession, accountSession) ||
          _accountSessionChanges.value != originatingRevision ||
          _accountClientGeneration != originatingAccountGen ||
          _hostedPlan?.id != hosted.id) {
        return false;
      }
      if (!identical(_session, session) ||
          session.handle != startHandle ||
          session.generation != startGeneration) {
        return false;
      }
      final currentState = session.readDocumentState();
      if (currentState == null) return false;
      if (currentState.documentRevision != startDocState.documentRevision ||
          currentState.assetRevision != startDocState.assetRevision) {
        return false;
      }
      if (!allowReplacingDirty && (currentState.dirty || session.isDirty)) {
        return false;
      }
      return true;
    }

    final previous = _hostedWorkflow;
    _liveSync.stop();
    _clearPendingLocationMovesFields();
    try {
      if (previous != null) {
        await previous.releaseWithOutcome(bestEffort: true);
        await previous.dispose(releaseRemote: false);
        if (mounted && identical(_hostedWorkflow, previous)) {
          _hostedWorkflow = null;
        }
      }
      if (!canReplaceDocument()) return false;
      final candidate = _hostedWorkflowFor(client, accountSession);
      try {
        final checkout = await candidate.checkout(hosted);
        if (!canReplaceDocument()) {
          await candidate.dispose();
          return false;
        }
        final updatedPlan = HostedPlan(
          id: hosted.id,
          title: checkout.plan.title,
          revision: checkout.download.revision,
          updatedAt: DateTime.now(),
        );
        final applied = _hotReloadHostedPlanBytes(
          updatedPlan,
          checkout.download,
          statusMessage:
              'Reloaded latest online plan (rev ${checkout.download.revision})',
        );
        if (!applied) {
          await candidate.dispose();
          return false;
        }
        setState(() {
          _hostedWorkflow = candidate;
          _hostedSaveBlocked = false;
          _hostedLeaseReloadSuggested = false;
        });
        return true;
      } on AccountException catch (error) {
        await candidate.dispose();
        if (error.code != 'lease-held') rethrow;
        final remote = await client
            .getPlan(accountSession, hosted.id)
            .timeout(_liveSync.requestTimeout);
        final download = await client
            .downloadPlan(accountSession, hosted.id)
            .timeout(_liveSync.downloadTimeout);
        if (!canReplaceDocument()) return false;
        final rev = download.revision.isNotEmpty
            ? download.revision
            : remote.revision;
        final updatedPlan = HostedPlan(
          id: remote.id.isNotEmpty ? remote.id : hosted.id,
          title: remote.title.isNotEmpty ? remote.title : hosted.title,
          revision: rev,
          updatedAt: remote.updatedAt,
        );
        final applied = _hotReloadHostedPlanBytes(
          updatedPlan,
          download,
          statusMessage:
              'Reloaded latest online plan (rev $rev); viewing read-only '
              'while another session holds the editing lock',
        );
        if (!applied) return false;
        _activateSelectTool();
        setState(() {
          _hostedWorkflow = null;
          _hostedSaveBlocked = false;
          _hostedLeaseReloadSuggested = false;
        });
        _liveSync.startObservingDetached(
          client: client,
          session: accountSession,
          plan: updatedPlan,
          currentRevision: rev,
          reason: HostedObserveReason.lockedElsewhere,
          onRemoteRevision: _handleLiveSyncRemoteRevision,
          onPollError: _handleLiveSyncPollError,
        );
        return true;
      }
    } on Object catch (error) {
      if (mounted) {
        final detail = error is AccountException ? error.message : '$error';
        setState(
          () => _setStatus(
            'Could not reload latest online plan ($detail).',
            isError: true,
          ),
        );
      }
      return false;
    } finally {
      _hostedReloadInFlight = false;
      if (mounted) setState(() {});
    }
  }

  Widget? _hostedLiveSyncControl() {
    final hosted = _hostedPlan;
    if (hosted == null ||
        _hostedPlanClient == null ||
        _accountSession == null) {
      return null;
    }
    final revision = _isLiveSyncActive
        ? _liveSync.currentRevision
        : (_hostedWorkflow?.expectedRevision ?? hosted.revision);
    return Builder(
      builder: (context) => HostedLiveSyncPill(
        phase: _liveSync.phase,
        reason: _liveSync.reason,
        revision: revision,
        compact: EditorCompactScope.of(context),
        hasError: _liveSync.lastError != null,
        onEnterLiveSync:
            _fileActionPending || _hostedSaveInFlight || _hostedReloadInFlight
            ? null
            : () => unawaited(_enterLiveSync()),
        onResumeEditing: _fileActionPending || _hostedReloadInFlight
            ? null
            : () => unawaited(_resumeFromLiveSync()),
        onTakeOverEditing: _fileActionPending || _hostedReloadInFlight
            ? null
            : () => unawaited(_resumeFromLiveSync(force: true)),
      ),
    );
  }

  Widget? _hostedStatusAction() {
    if (_hostedPlan == null ||
        _isLiveSyncActive ||
        _hostedReloadInFlight ||
        !_hostedLeaseReloadSuggested) {
      return null;
    }
    return FilledButton.tonal(
      key: const ValueKey('reload-latest-online-plan'),
      onPressed: () => unawaited(_reloadLatestHostedPlan()),
      style: FilledButton.styleFrom(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
        minimumSize: const Size(0, 28),
        tapTargetSize: MaterialTapTargetSize.shrinkWrap,
        textStyle: const TextStyle(fontSize: 12, fontWeight: FontWeight.w600),
      ),
      child: const Text('Reload latest online plan'),
    );
  }

  String _onlineRecoveryMessage(Object error) {
    if (error is AccountException && error.code == 'revision-conflict') {
      return _onlineConflictMessage;
    }
    if (error is AccountException && error.code == 'lease-held') {
      return 'This online plan is open in another tab or session. Close it '
          'there, or wait about a minute for it to expire, then Save again. '
          'Your edits are still open.';
    }
    final detail = error is AccountException ? error.message : '$error';
    return 'Could not reach the online plan ($detail). Your edits are still '
        'open; Save again to retry.';
  }

  Future<void> _detachHosted() async {
    _liveSync.stop();
    _assetItemController.reset();
    final previous = _hostedWorkflow;
    final hadHostedPlan = _hostedPlan != null;
    _hostedWorkflow = null;
    _hostedPlan = null;
    _hostedSaveBlocked = false;
    _hostedLeaseReloadSuggested = false;
    _activePlanPropertyId = null;
    _activePlanPropertyLookupFailed = false;
    _pendingPropertyDiscovery = false;
    if (hadHostedPlan) {
      _pendingPropertyId = _serverSwitched ? null : _propertyHint;
    }
    if (previous != null) {
      await previous.release();
      await previous.dispose();
    }
  }

  /// Retries a pending property link for an already-adopted [_hostedPlan] whose
  /// initial `linkPlanProperty` call failed. Returns null on success or an
  /// error detail string on failure.
  Future<String?> _retryPendingHostedPropertyLink(HostedPlan plan) async {
    final accountSession = _accountSession;
    final propertyClient = _propertyPlannerClient;
    if (accountSession == null ||
        propertyClient == null ||
        _activePlanPropertyId != null ||
        (_pendingPropertyId == null && !_pendingPropertyDiscovery)) {
      return null;
    }
    try {
      var targetId = _pendingPropertyId;
      if (targetId == null) {
        final overview = await propertyClient.propertyOverview(
          accountSession,
          propertyHint: _serverSwitched ? null : _propertyHint,
        );
        targetId = overview.property.id;
        if (mounted && _hostedPlan?.id == plan.id) {
          _pendingPropertyId = targetId;
          _pendingPropertyDiscovery = false;
        }
      }
      await propertyClient.linkPlanProperty(accountSession, plan.id, targetId);
      if (mounted && _hostedPlan?.id == plan.id) {
        _activePlanPropertyId = targetId;
        _pendingPropertyId = null;
        _pendingPropertyDiscovery = false;
      }
      return null;
    } on Object catch (error) {
      return error is AccountException ? error.message : '$error';
    }
  }

  /// Saves the online plan. After a lost lease or an unconfirmed save it
  /// first reconnects, which succeeds only while nobody else has saved.
  Future<bool> _saveHostedPlan() async {
    final workflow = _hostedWorkflow;
    final session = _session;
    final hosted = _hostedPlan;
    if (session == null || hosted == null) return false;
    if (_liveSync.isObserving) {
      final rev = _liveSync.currentRevision;
      final modeLabel = _liveSync.reason == HostedObserveReason.aiLiveSync
          ? 'AI live sync is active'
          : 'View-only mode is active';
      setState(
        () => _setStatus(
          rev.isEmpty
              ? '$modeLabel — plan is synced online'
              : '$modeLabel (rev $rev) — plan is synced online',
          isError: false,
        ),
      );
      return true;
    }
    if (workflow == null) {
      setState(
        () => _setStatus(
          'this plan is no longer connected online. Your edits are still '
          'open; use Save as to keep them',
          isError: true,
        ),
      );
      return false;
    }
    final hasPendingPropertyRetry =
        _activePlanPropertyId == null &&
        _propertyPlannerClient != null &&
        (_pendingPropertyId != null || _pendingPropertyDiscovery);
    final originatingAccountSession = _accountSession;
    final originatingAccountSessionRev = _accountSessionChanges.value;
    final originatingAccountGen = _accountResetGeneration;
    final originatingClientGen = _accountClientGeneration;
    final originatingWorkflow = workflow;
    final originatingPlanSession = session;
    final originatingPropertyClient = _propertyPlannerClient;
    final originatingPlanId = hosted.id;
    bool isSaveContextCurrent() =>
        mounted &&
        _accountResetGeneration == originatingAccountGen &&
        _accountClientGeneration == originatingClientGen &&
        _accountSessionChanges.value == originatingAccountSessionRev &&
        identical(_accountSession, originatingAccountSession) &&
        identical(_hostedWorkflow, originatingWorkflow) &&
        identical(_session, originatingPlanSession) &&
        identical(_propertyPlannerClient, originatingPropertyClient) &&
        _hostedPlan?.id == originatingPlanId;

    final saveGen = ++_hostedSaveGen;
    _hostedSaveInFlight = true;
    try {
      if (!session.isDirty &&
          hasPendingPropertyRetry &&
          !_hostedSaveBlocked &&
          workflow.state == HostedWorkflowState.ready) {
        final linkError = await _retryPendingHostedPropertyLink(hosted);
        if (!isSaveContextCurrent()) return false;
        setState(
          () => _setStatus(
            linkError == null
                ? 'saved online and linked to property'
                : 'plan is saved online, but could not link to property '
                      '($linkError). Save again to retry',
            isError: linkError != null,
          ),
        );
        _refresh();
        return linkError == null;
      }
      if (_hostedSaveBlocked ||
          workflow.state == HostedWorkflowState.leaseLost ||
          workflow.state == HostedWorkflowState.conflict) {
        try {
          await workflow.recover();
        } on Object catch (error) {
          if (isSaveContextCurrent()) {
            final reloadable =
                workflow.state == HostedWorkflowState.conflict ||
                workflow.state == HostedWorkflowState.leaseLost ||
                (error is AccountException &&
                    (error.code == 'revision-conflict' ||
                        error.code == 'lease-not-held' ||
                        error.code == 'lease-held'));
            setState(() {
              _hostedSaveBlocked = true;
              if (reloadable) _hostedLeaseReloadSuggested = true;
              _setStatus(_onlineRecoveryMessage(error), isError: true);
            });
            if (reloadable) {
              ScaffoldMessenger.of(context).hideCurrentSnackBar();
            } else {
              ScaffoldMessenger.of(context)
                  .showSnackBar(SnackBar(content: Text(_status)));
            }
          }
          return false;
        }
        if (!isSaveContextCurrent()) return false;
        _hostedSaveBlocked = false;
        _hostedLeaseReloadSuggested = false;
      }
      final result = await workflow.save(PlanSessionHostedDocument(session));
      if (!isSaveContextCurrent()) return false;
      _hostedSaveBlocked = false;
      _hostedLeaseReloadSuggested = false;
      final savedPlan = HostedPlan(
        id: hosted.id,
        title: _hostedPlan!.title,
        revision: result.revision,
        updatedAt: DateTime.now(),
      );
      _hostedPlan = savedPlan;
      String? linkError;
      var linkedNow = false;
      if (hasPendingPropertyRetry) {
        linkError = await _retryPendingHostedPropertyLink(savedPlan);
        if (!isSaveContextCurrent()) return false;
        linkedNow = linkError == null && _activePlanPropertyId != null;
      }
      final base = linkedNow
          ? 'saved online and linked to property'
          : 'saved online';
      final pendingHydrationNote = _pendingHydrationSaveNote;
      final suffix = [
        if (linkError != null) 'could not link to property ($linkError)',
        if (!result.localDocumentClean)
          'edits made while saving are not saved yet',
        if (pendingHydrationNote != null) pendingHydrationNote,
      ].join('; ');
      setState(
        () => _setStatus(
          suffix.isEmpty ? base : '$base; $suffix',
          isError:
              !result.localDocumentClean ||
              linkError != null ||
              _assetHydration.hasFailedForSave,
        ),
      );
      _refresh();
      final cleanSave = result.localDocumentClean && linkError == null;
      if (cleanSave && isSaveContextCurrent() && !_isLiveSyncActive) {
        unawaited(_checkPendingLocationMovesAfterSave(savedPlan));
      }
      return cleanSave;
    } on Object catch (error) {
      if (isSaveContextCurrent()) {
        final reloadable =
            workflow.state == HostedWorkflowState.conflict ||
            workflow.state == HostedWorkflowState.leaseLost ||
            (error is AccountException &&
                (error.code == 'revision-conflict' ||
                    error.code == 'lease-not-held'));
        setState(() {
          _hostedSaveBlocked = true;
          if (reloadable) _hostedLeaseReloadSuggested = true;
          _setStatus(
            workflow.state == HostedWorkflowState.conflict
                ? _onlineConflictMessage
                : workflow.state == HostedWorkflowState.leaseLost
                ? 'The editing lock was lost (another session may have edited '
                      'this plan). Save again to reconnect, or reload the '
                      'latest online plan.'
                : 'could not confirm the online save '
                      '(${error is AccountException ? error.message : error}). '
                      'Your edits are still open; Save again to retry',
            isError: true,
          );
        });
        if (reloadable) {
          ScaffoldMessenger.of(context).hideCurrentSnackBar();
        } else {
          ScaffoldMessenger.of(context)
              .showSnackBar(SnackBar(content: Text(_status)));
        }
        _refresh();
      }
      return false;
    } finally {
      if (_hostedSaveGen == saveGen) {
        _hostedSaveInFlight = false;
      }
    }
  }

  /// Whether copies are files on disk rather than browser downloads.
  bool get _copiesAreFiles => _bridge?.supportsPaths ?? false;

  /// Writes the current authoritative encoding to a file or browser download
  /// without marking its Rust revision saved or binding it as the hosted
  /// plan's target.
  Future<bool> _saveLocalRecoveryCopy() async {
    final session = _session;
    if (_hostedPlan == null || session == null || _handle == 0) return false;
    final target = await _fileDialogs.savePlan('${_hostedPlan!.title}.domo');
    if (target == null || !mounted) return false;
    final verb = target is PlanPathTarget ? 'save' : 'download';
    try {
      final snapshot = session.captureForSave();
      final bool stored;
      final String name;
      switch (target) {
        case PlanPathTarget(:final path):
          await writePlanCopy(path, snapshot.bytes);
          stored = true;
          name = path;
        case PlanByteTarget():
          stored = await target.write(snapshot.bytes);
          name = target.name;
      }
      if (!mounted) return stored;
      setState(
        () => _setStatus(
          stored
              ? '${verb}ed a copy to $name; the online plan is ${_dirty ? 'not saved yet' : 'saved'}'
              : 'downloaded $name, but this browser cannot confirm it was kept',
          isError: false,
        ),
      );
      return stored;
    } on Object catch (error) {
      if (mounted) {
        setState(
          () => _setStatus('could not $verb a copy: $error', isError: true),
        );
      }
      return false;
    }
  }

  void _deleteLevel(String id) {
    // The document contract permits deletion only from the active level's
    // controls. Keep the guard here even though inactive layer menus omit it.
    if (id != _levelId) return;
    _cancelDrag();
    _gesture({'kind': 'deleteLevel', 'levelId': id}, 'delete level');
  }

  /// Adds a storey above the highest one and returns its id when created.
  String? _addLevel() {
    _cancelDrag();
    final id = _mintId();
    final elevation = _levels.isEmpty ? 0.0 : _levels.last.elevationMm + 3000.0;
    final code = _execute({
      'operations': [
        {
          'operationId': _mintId(),
          'entityId': id,
          'kind': 'createEntity',
          'entity': {
            'type': 'level',
            'id': id,
            'name': 'Level ${_levels.length + 1}',
            'elevationMm': elevation,
            'floorThicknessMm': 200.0,
            'defaultWallHeightMm': 2500.0,
            'defaultCeilingHeightMm': 2500.0,
          },
        },
      ],
    }, 'add level');
    if (code == ok) {
      _activateLevel(id);
      return id;
    }
    return null;
  }

  Future<bool> _openFile() async {
    final source = await _fileDialogs.openPlan();
    if (source == null || !mounted) return false;
    // Reopening must see the last chosen mode even if its write was queued.
    await _userConfig.flush();
    if (!mounted) return false;
    final session = _session;
    if (session == null) return false;
    final result = session.open(source);
    if (!result.succeeded) {
      setState(
        () => _setStatus(
          'could not open: ${_describe(result.code)}',
          isError: true,
        ),
      );
      return false;
    }
    await _detachHosted();
    setState(() {
      _resetForPlanReplacement();
      _startCardDismissedForPlan = true;
      _pendingPropertyId = _serverSwitched ? null : _propertyHint;
      _setStatus('opened ${source.name}', isError: false);
    });
    _refresh();
    return true;
  }

  /// Plain Save:
  /// - If this is an online plan, saves to that online plan.
  /// - If the plan is bound to a local file (opened from disk or explicitly
  ///   saved to a confirmed local target), rewrites that file silently.
  /// - Otherwise, when signed in to an online service, defaults to saving to
  ///   online storage; when signed out, asks where to save locally.
  Future<bool> _saveFile() async {
    if (_hostedPlan != null) return _saveHostedPlan();
    final session = _session;
    if (session == null || _handle == 0) return false;
    final target = session.boundTarget;
    if (target != null) return _storePlan(session, target);
    if (_onlineAvailable) return _promptAndSaveAsOnlinePlan();
    return _saveAsFile();
  }

  /// Save As asks where to write, every time, and the plan adopts the
  /// chosen file on success.
  Future<bool> _saveAsFile() async {
    if (_hostedPlan != null) return _saveLocalRecoveryCopy();
    final session = _session;
    if (session == null || _handle == 0) return false;
    final custom = _customPlanTitle?.trim();
    final suggested = custom != null && custom.isNotEmpty
        ? (custom.endsWith('.domo') ? custom : '$custom.domo')
        : _filePath?.split('/').last ?? 'plan.domo';
    final target = await _fileDialogs.savePlan(suggested);
    if (target == null || !mounted) return false;
    return _storePlan(session, target);
  }

  /// Writes every level as a `.usdz` 3D scene where the user chooses. The
  /// plan itself, its file and its saved state are unchanged.
  Future<bool> _exportUsdz() async {
    final session = _session;
    final dialogs = _fileDialogs;
    if (session == null || _handle == 0 || dialogs is! ExportDialogs) {
      return false;
    }
    final exporter = dialogs as ExportDialogs;
    final name = _filePath?.split('/').last ?? 'plan.domo';
    final base = name.endsWith('.domo')
        ? name.substring(0, name.length - 5)
        : name;
    final target = await exporter.saveUsdz('$base.usdz');
    if (target == null || !mounted) return false;
    final reply = session.core.exportUsdz(_handle);
    if (!reply.succeeded) {
      final detail = session.core.lastError(_handle) ?? 'no detail';
      setState(
        () => _setStatus(
          'could not export: ${_describe(reply.code)} — ${_readableError(detail)}',
          isError: true,
        ),
      );
      return false;
    }
    final stored = await target.write(reply.bytes!);
    if (!mounted) return stored;
    // Export warnings, which name models replaced with placeholder boxes.
    final notes = (jsonDecode(reply.text ?? '[]') as List).cast<String>();
    final where = stored
        ? 'exported 3D scene to ${target.name}'
        : 'downloaded ${target.name}';
    setState(
      () => _setStatus(
        notes.isEmpty ? where : '$where; warnings: ${notes.join('; ')}',
        isError: false,
      ),
    );
    return stored;
  }

  /// Stores into [target]. A failed or unconfirmed save leaves the plan
  /// dirty and its current file untouched.
  Future<bool> _storePlan(PlanSession session, PlanTarget target) async {
    final hadChanges = _dirty;
    final rememberView = _userConfig.rememberedViewModes.containsKey(
      _planPreferencesKey,
    );

    try {
      final result = await session.save(target);
      if (!mounted) return false;
      // A legacy plan's Save As changes its local file key, not its format.
      if (result.succeeded && _documentId == null && _levelId != null) {
        _rememberActiveLevel(_levelId!);
        if (rememberView && !_benchmarking) {
          // Save As changes a legacy file's local key. Carry its opt-in to
          // the new destination, without changing the original file's hint.
          _userConfig
              .saveRememberedViewMode(_planPreferencesKey, _viewMode)
              .catchError((Object _) {});
        }
      }
      setState(() {
        if (result.succeeded) {
          _dirty = false;
          _customPlanTitle = null;
          final pendingNote = _pendingHydrationSaveNote;
          _setStatus(
            pendingNote == null
                ? 'saved to ${target.name}'
                : 'saved to ${target.name}; $pendingNote',
            isError: _assetHydration.hasFailedForSave,
          );
        } else if (result.unconfirmed) {
          // Not a save: leaving would discard the only certain copy.
          _setStatus(
            hadChanges
                ? 'downloaded ${target.name}; this browser cannot confirm it '
                      'was kept, so the plan stays unsaved. Check the '
                      "download, then choose Don't save to leave"
                : 'downloaded ${target.name}; this browser cannot confirm it '
                      'was kept',
            isError: false,
          );
        } else {
          _setStatus(
            'could not save: ${_describe(result.code)} — ${_readableError(result.detail ?? 'no detail')}',
            isError: true,
          );
        }
      });
      return result.succeeded;
    } finally {
      _refresh();
    }
  }

  Future<bool> _newPlan({bool initial = false}) async {
    final session = _session;
    if (session == null) return false;
    final result = session.create();
    if (!result.succeeded) {
      setState(
        () => _setStatus(
          'could not create a plan: ${_describe(result.code)}',
          isError: true,
        ),
      );
      return false;
    }
    await _detachHosted();
    setState(() {
      _resetForPlanReplacement();
      _startCardDismissedForPlan = false;
      _pendingPropertyId = _serverSwitched ? null : _propertyHint;
      _setStatus(initial ? 'Ready' : 'new plan created', isError: false);
    });
    _refresh();
    return true;
  }

  /// Honest save suffix when placed proxy models are still loading or failed
  /// to hydrate at the moment the user saves.
  String? get _pendingHydrationSaveNote {
    if (!_assetHydration.hasPendingForSave) return null;
    if (_assetHydration.hasInFlightForSave) {
      final n = _assetHydration.pendingCount;
      return '$n ${n == 1 ? 'model is' : 'models are'} still loading; save again once ready to embed';
    }
    final failed = _assetHydration.failedCount;
    return '$failed ${failed == 1 ? 'model' : 'models'} failed to load; retry and save again to embed';
  }

  /// Shared UI baseline after the session successfully replaces a plan.
  void _resetForPlanReplacement() {
    _assetHydration.beginPlan(_handle);
    _pendingMeasuredProxies.clear();
    _pendingRoomCommitHydrations.clear();
    _activeRoomHydrationKey = null;
    _assetItemController.reset();
    _customPlanTitle = null;
    _activePlanPropertyLookupFailed = false;
    _inspectorPinned = null;
    _pendingScanLaunchTokens.clear();
    _pendingScanLaunchContext.clear();
    _postPlacementScanPrompt = null;
    _clearPendingLocationMovesFields();
    _totalStaircaseCount = 0;
    _totalConstructionBodyCount = 0;
    _selection.clear();
    _clearRoomPlacement();
    _placing = null;
    _wallChainTool = false;
    _catalogDrawerOpen = false;
    _mobilePanel = MobileStudioPanel.none;
    _dirty = false;
    _fitRequested = true;
    _resetLevelView = true;
    // The native clipboard dies with the replaced plan session (issue 0113).
    _clipboardCount = 0;
    _hoverPlanMm = null;
    _showGrid = true;
    _snapGrid = true;
    _snapObject = true;
    _snapAngle = true;
    _snapPreview = null;
    _snapFailed = false;
    _snapStartQueried = false;
    _snapRawStart = null;
  }

  /// Adds the next wall of a rectangle, one side per press.
  void _addWall() {
    final levelId = _levelId;
    if (levelId == null) {
      return;
    }
    const corners = [
      Offset(0, 0),
      Offset(5000, 0),
      Offset(5000, 4000),
      Offset(0, 4000),
    ];
    final i = _walls.length % corners.length;
    final a = corners[i];
    final b = corners[(i + 1) % corners.length];
    final id = _mintId();
    _execute({
      'operations': [
        {
          'operationId': _mintId(),
          'entityId': id,
          'kind': 'createEntity',
          'entity': {
            'type': 'wall',
            'id': id,
            'levelId': levelId,
            'startMm': [a.dx, a.dy],
            'endMm': [b.dx, b.dy],
            'thicknessMm': 200.0,
            'heightMm': 2500.0,
          },
        },
      ],
    }, 'add wall');
  }

  /// Sends a wall the core must REFUSE, so the refusal path is visible in the
  /// running app and not only in a test.
  void _addInvalidWall() {
    final levelId = _levelId;
    if (levelId == null) {
      return;
    }
    final id = _mintId();
    _execute({
      'operations': [
        {
          'operationId': _mintId(),
          'entityId': id,
          'kind': 'createEntity',
          'entity': {
            'type': 'wall',
            'id': id,
            'levelId': levelId,
            'startMm': [1000.0, 1000.0],
            'endMm': [1000.0, 1000.0],
            'thicknessMm': -50.0,
            'heightMm': 2500.0,
          },
        },
      ],
    }, 'zero-length wall of negative thickness');
  }

  void _changeHistory({bool redo = false}) {
    if (_fileActionPending) return;
    if (_blockEditWhileLiveSyncing()) return;
    _livePropertyEdits.flush();
    if (!_acceptAssetPose()) return;
    _cancelDrag();
    final bridge = _bridge;
    if (bridge == null || _handle == 0) {
      return;
    }
    try {
      final action = redo ? 'redo' : 'undo';
      final reply = redo ? bridge.redo(_handle) : bridge.undo(_handle);
      if (!reply.succeeded) {
        setState(
          () => _setStatus(
            '$action failed: ${_describe(reply.code)}',
            isError: true,
          ),
        );
        return;
      }
      final response = jsonDecode(reply.text!) as Map<String, Object?>;
      final batch = response['batch_id'] as String;
      setState(() {
        if (batch.isNotEmpty) {
          _postPlacementScanPrompt = null;
        }
        _setStatus(
          batch.isEmpty ? 'nothing left to $action' : '$action applied',
          isError: false,
        );
      });
    } finally {
      _refresh();
    }
  }

  /// Panics inside Rust, on this thread, on purpose.
  ///
  /// The release profile sets `panic = "unwind"` precisely so this returns a
  /// status code instead of aborting. If that decision were ever reversed, the
  /// window would vanish here rather than the counter going up.
  void _panic() {
    final bridge = _bridge;
    if (bridge == null) {
      return;
    }
    final code = bridge.debugPanic();
    setState(() {
      _panicsSurvived++;
      _setStatus(
        'Rust panicked and returned ${_describe(code)}; the app is still here '
        '($_panicsSurvived survived)',
        isError: code != panicContained,
      );
    });
    _refresh();
  }

  @override
  Widget build(BuildContext context) {
    if (_pendingLocateRefDeferred &&
        !_fileActionPending &&
        !_locateRefInFlight &&
        ModalRoute.of(context)?.isCurrent == true) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _resumeDeferredLocateRef();
      });
    }
    final accountClient = _accountClient;
    final error = _loadError;
    if (error != null) {
      return Scaffold(
        body: Center(
          child: Padding(
            padding: const EdgeInsets.all(32),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                const Icon(Icons.link_off, size: 48),
                const SizedBox(height: 16),
                Text(
                  _bridge?.failure == null
                      ? 'The core did not load.'
                      : 'The core stopped.',
                  style: const TextStyle(fontSize: 18),
                ),
                const SizedBox(height: 8),
                SelectableText(error, textAlign: TextAlign.center),
              ],
            ),
          ),
        ),
      );
    }
    final hasUnsaved = _dirty || _pendingMeasuredProxies.isNotEmpty;
    final dialogs = _fileDialogs;
    if (dialogs is UnsavedChangesGuard) {
      (dialogs as UnsavedChangesGuard).setUnsavedChanges(hasUnsaved);
    }
    if (_bridge == null) {
      // The browser fetches and compiles the core asynchronously.
      return const Scaffold(
        body: Center(
          child: CircularProgressIndicator(semanticsLabel: 'Loading the core'),
        ),
      );
    }

    final saveGoesOnline =
        _hostedPlan != null ||
        (_onlineAvailable && _session?.boundTarget == null);
    final mobileOverlay = _buildMobileOverlaySheet(context);

    return AbsorbPointer(
      absorbing:
          (_fileActionPending && !_hostedSaveInFlight) || _hostedReloadInFlight,
      child: EditorShell(
        isOnline: _hostedPlan != null,
        liveSyncControl: _hostedLiveSyncControl(),
        fileName: _hostedPlan == null
            ? '${_customPlanTitle ?? _filePath?.split('/').last ?? 'Untitled plan'}${hasUnsaved ? ' • Unsaved' : ''}'
            : '${_hostedPlan!.title}${_hostedSaveBlocked
                  ? ' • Not saved online'
                  : hasUnsaved
                  ? ' • Unsaved'
                  : ''}',
        editableTitle: _currentPlanTitle,
        onRenamePlan: _isLiveSyncActive || _hostedReloadInFlight
            ? null
            : _renamePlan,
        onNew: _requestNewPlan,
        onOpen: _requestOpenFile,
        onNewOnline: _onlineAvailable ? _requestNewOnlinePlan : null,
        newOnlineTooltip: _propertyPlannerClient != null
            ? 'New property plan'
            : 'New online plan',
        onOpenOnline: _onlineAvailable ? _requestOpenOnlinePlan : null,
        onSave: _requestSaveFile,
        saveTooltip: saveGoesOnline ? 'Save plan online' : 'Save plan to file',
        onSaveAs: _requestSaveAsFile,
        saveAsLabel: _hostedPlan != null
            ? _copiesAreFiles
                  ? 'Save a copy (.domo)…'
                  : 'Download a copy (.domo)'
            : _onlineAvailable
            ? 'Save as local file (.domo)…'
            : 'Save as…',
        onSaveAsOnline: _onlineAvailable ? _requestSaveAsOnlinePlan : null,
        onExportUsdz: _fileDialogs is ExportDialogs ? _requestExportUsdz : null,
        onAssets: _openAssetLibrary,
        roomAction: _roomImportAction(),
        onPreferences: _openPreferences,
        account: accountClient == null
            ? null
            : AccountButton(
                // A new server or expired session gets a fresh control, never the old session.
                key: ValueKey(
                  '$_accountClientGeneration:$_accountResetGeneration',
                ),
                client: accountClient,
                restoreOnInit:
                    _accountResetGeneration == 0 && _restoreAccountOnInit,
                onSessionChanged: _accountSessionChanged,
                beforeSignIn: accountClient.signInLeavesEditor
                    ? _beforeAccountSignIn
                    : null,
                onSignOut: _signOutFromAccount,
              ),
        propertyPlans: _propertyPlans(),
        viewMode: _effectiveViewMode,
        onViewModeChanged: _changeViewMode,
        onUndo:
            !_isLiveSyncActive &&
                !_hostedReloadInFlight &&
                (_undoDepth > 0 || _poseHasChanges)
            ? _changeHistory
            : null,
        onRedo: !_isLiveSyncActive && !_hostedReloadInFlight && _redoDepth > 0
            ? () => _changeHistory(redo: true)
            : null,
        topCenter: TopCatalogSearchBox(
          controller: _catalogSearchController,
          focusNode: _catalogSearchFocus,
          onTap: () => _openCatalogBucket(_catalogBucketId),
          onChanged: (value) {
            setState(() {
              _startCardDismissedForPlan = true;
              _catalogDrawerOpen = true;
              if (value.trim().isNotEmpty) {
                _catalogBucketId = 'all';
              }
            });
            _ensureDrawerCatalogDiscovered();
          },
          onClear: () {
            _catalogSearchController.clear();
            setState(() {});
          },
        ),
        leftRail: StudioToolRail(
          activeTool: _activeRailTool,
          canAddStairs: _canAddStairs,
          doorMechanism: _doorMechanism,
          windowMechanism: _windowMechanism,
          drawerOpen: _catalogDrawerOpen,
          activeBucketId: _catalogBucketId,
          activeChord: _activeChord,
          onSelect: _activateSelectTool,
          onWalls: () {
            setState(() => _catalogDrawerOpen = false);
            _activateWallDrawingTool();
          },
          onDoors: _activateDoorTool,
          onDoorMechanismChanged: (type) => _activateDoorTool(mechanism: type),
          onWindows: _activateWindowTool,
          onWindowMechanismChanged: (type) =>
              _activateWindowTool(mechanism: type),
          onStairs: _activateStairsTool,
          onBucketTap: (bucketId) =>
              _openCatalogBucket(bucketId, toggle: true, clearSearch: true),
          onOpenLibrary: _openAssetLibrary,
        ),
        leftDrawer: _catalogDrawerOpen
            ? StudioCatalogDrawer(
                activeBucketId: _catalogBucketId,
                onBucketChanged: (bucketId) =>
                    _openCatalogBucket(bucketId, clearSearch: true),
                searchController: _catalogSearchController,
                searchFocusNode: _drawerSearchFocus,
                onSearchChanged: (value) {
                  setState(() {
                    if (value.trim().isNotEmpty) {
                      _catalogBucketId = 'all';
                    }
                  });
                },
                embedded: _embeddedModels,
                catalogModels: [
                  ...parametricCatalogModels(),
                  ...savedPresetLibraryModels(
                    _userConfig.savedParametricPresets,
                  ),
                  ..._drawerCatalogModels,
                ],
                catalogLoading: _drawerCatalogLoading,
                catalogError: _drawerCatalogError,
                onRetryDiscover: () =>
                    _ensureDrawerCatalogDiscovered(force: true),
                onPreview: _previewLibraryModel,
                recentDigests: _recentAssetDigests,
                activeDigest: _placing == 'asset'
                    ? _assetChoice?.model.selectionKey
                    : null,
                onSelectModel: _armLibraryModel,
                onClose: () => setState(() {
                  _catalogDrawerOpen = false;
                  if (_mobilePanel == MobileStudioPanel.furnish) {
                    _mobilePanel = MobileStudioPanel.none;
                  }
                }),
                onOpenFullLibrary: _openAssetLibrary,
                onImportModel: (_modelUploads || modelDirectoryImportAvailable)
                    ? _quickImportModel
                    : null,
              )
            : null,
        floatingBottomLeft: _viewOptions(context),
        mobileBottomDock: MobileStudioDock(
          activeTool: _activeRailTool,
          openPanel: _effectiveMobilePanel,
          onSelect: () {
            setState(() {
              _mobilePanel = MobileStudioPanel.none;
              _catalogDrawerOpen = false;
            });
            _activateSelectTool();
          },
          onToggleBuild: () => _toggleMobilePanel(MobileStudioPanel.build),
          onToggleFurnish: () => _toggleMobilePanel(MobileStudioPanel.furnish),
          onToggleView: () => _toggleMobilePanel(MobileStudioPanel.view),
        ),
        mobileOverlaySheet: mobileOverlay,
        tools: Row(
          children: [
            _tool('Select', Icons.near_me_outlined, null),
            const SizedBox(width: 8),
            _wallsTool(),
            const SizedBox(width: 8),
            _stairsTool(),
            const SizedBox(width: 8),
            _tool('Doors', Icons.door_front_door_outlined, 'door'),
            PopupMenuButton<String>(
              key: const ValueKey('door-type-menu'),
              tooltip: 'Choose door type',
              icon: const Icon(Icons.arrow_drop_down),
              onSelected: (type) {
                if (!_acceptAssetPose()) return;
                _cancelDrag();
                setState(() {
                  _startCardDismissedForPlan = true;
                  _clearRoomPlacement();
                  _wallChainTool = false;
                  _doorMechanism = type;
                  _placing = 'door';
                  _hoverCursor = SystemMouseCursors.basic;
                  _hoverOnOpeningHost = _openingHostUnder(_hoverPlanMm);
                });
              },
              itemBuilder: (_) => const [
                PopupMenuItem(value: 'doorHinged', child: Text('Hinged door')),
                PopupMenuItem(
                  value: 'doorSliding',
                  child: Text('Sliding door'),
                ),
                PopupMenuItem(value: 'doorGarage', child: Text('Garage door')),
              ],
            ),
            const SizedBox(width: 8),
            _tool('Windows', Icons.window_outlined, 'window'),
            PopupMenuButton<String>(
              key: const ValueKey('window-type-menu'),
              tooltip: 'Choose window type',
              icon: const Icon(Icons.arrow_drop_down),
              onSelected: (type) {
                if (!_acceptAssetPose()) return;
                _cancelDrag();
                setState(() {
                  _startCardDismissedForPlan = true;
                  _clearRoomPlacement();
                  _wallChainTool = false;
                  _windowMechanism = type;
                  _placing = 'window';
                  _hoverCursor = SystemMouseCursors.basic;
                  _hoverOnOpeningHost = _openingHostUnder(_hoverPlanMm);
                });
              },
              itemBuilder: (_) => const [
                PopupMenuItem(
                  value: 'windowSideHung',
                  child: Text('Side-hung window'),
                ),
                PopupMenuItem(
                  value: 'windowDoubleSwing',
                  child: Text('Double-swing window'),
                ),
                PopupMenuItem(value: 'windowLift', child: Text('Lift window')),
              ],
            ),
          ],
        ),
        viewOptions: _viewOptions(context),
        inspectorOpen: _effectiveInspectorOpen,
        onToggleInspector: () => setState(() {
          _inspectorPinned = !_effectiveInspectorOpen;
        }),
        inspector: _controls(context),
        canvas: _workspace(
          Stack(
            children: [
              Positioned.fill(child: _canvas(context)),
              // The tool hint sits at the bottom right; on compact viewports,
              // hide it while a mobile tray or active-tool pill is visible so
              // the two never overlap.
              if (!_shouldShowStartCard || _drawingWarnings.isNotEmpty)
                Positioned(
                  left: 44,
                  right: 16,
                  bottom: 10,
                  child: Builder(
                    builder: (context) {
                      if (EditorCompactScope.of(context) &&
                          mobileOverlay != null) {
                        return const SizedBox.shrink();
                      }
                      return IgnorePointer(
                        child: Align(
                          alignment: Alignment.bottomRight,
                          child: DecoratedBox(
                            decoration: BoxDecoration(
                              color: Theme.of(context).colorScheme.surface
                                  .withValues(alpha: 0.85),
                              borderRadius: BorderRadius.circular(6),
                            ),
                            child: Padding(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 8,
                                vertical: 4,
                              ),
                              child: Text(
                                _wallChainTool
                                    ? (_chain.anchor == null
                                          ? 'Click or drag to start a wall chain'
                                          : 'Click or drag to continue the chain · Enter/double-click/right-click to finish · Esc to cancel the preview')
                                    : _placing == null
                                    ? 'Drag empty space to select · Shift-click to add · Drag selection to move'
                                    : _placing == 'asset'
                                    ? 'Click to place ${_assetChoice?.model.name ?? 'model'} · Esc to cancel'
                                    : _placing == 'room'
                                    ? 'Move to snap ${_roomFragment?.name ?? 'room'} · Click to place · R rotate 90° · [/] rotate 15° · Shift free · Esc cancel'
                                    : _placing == 'staircase'
                                    ? 'Click or drag from this floor’s upper end toward the lower end · Esc to cancel'
                                    : 'Click a wall to place a $_placing',
                                style: Theme.of(context).textTheme.labelSmall,
                              ),
                            ),
                          ),
                        ),
                      );
                    },
                  ),
                ),
              if (_drawingWarnings.isNotEmpty)
                Positioned(
                  top: 26,
                  left: 44,
                  right: 16,
                  // Bounded on both sides, so a narrow canvas wraps the
                  // summary instead of letting it spill past the left edge.
                  child: Align(
                    alignment: Alignment.topRight,
                    child: WarningsBanner(
                      warnings: _drawingWarnings,
                      wallOverlapCount: _wallOverlapCount,
                      warningTargets: _warningEntities,
                      onHighlightChanged: (ids) {
                        if (mounted)
                          setState(() => _highlightedWarningIds = ids);
                      },
                    ),
                  ),
                ),
              if (_placing == 'room') _roomPlacementHud(context),
              if (_placing != 'room' &&
                  _postPlacementScanPrompt != null &&
                  _pendingLocationMoves == null &&
                  _canScanFromPhotos &&
                  _accountSession != null)
                _postPlacementScanBar(context, _postPlacementScanPrompt!),
              if (_placing != 'room' &&
                  _pendingLocationMoves != null &&
                  _hasIdleHostedWriter &&
                  !_fileActionPending &&
                  _hostedPlan!.id == _pendingMovesPlanId)
                _pendingLocationMovesBar(context, _pendingLocationMoves!),
              if (_activeChord case final prefix?)
                Positioned(
                  left: 16,
                  right: 16,
                  bottom: 58,
                  child: Align(
                    alignment: Alignment.bottomCenter,
                    child: ChordShortcutHud(
                      prefix: prefix,
                      canAddStairs: _canAddStairs,
                      canScanRoom:
                          _canScanFromPhotos ||
                          widget.roomFragmentPicker != null ||
                          roomFragmentImportAvailable ||
                          _hostedRoomDraftClient != null,
                      onCancel: () => _setChordPrefix(null),
                    ),
                  ),
                ),
            ],
          ),
        ),
        canvasOverlay: _shouldShowStartCard
            ? EditorStartCard(
                canScanFromPhotos: _canScanFromPhotos,
                requiresSignInToScan: _requiresSignInToScan,
                readyRoomCount: _hostedRoomDraftCount,
                scanLabel: _effectiveRoomSource?.label,
                onScanFromPhotos: _canScanFromPhotos ? _startRoomScan : null,
                onOpenReadyRooms:
                    (_accountSession != null && _hostedRoomDraftClient != null)
                    ? _onRoomToolPressed
                    : null,
                onDrawManually: _activateWallDrawingTool,
                onOpenPlan: _onlineAvailable
                    ? _requestOpenOnlinePlan
                    : _requestOpenFile,
                onImportRoomFile:
                    (!_canScanFromPhotos &&
                        (widget.roomFragmentPicker != null ||
                            roomFragmentImportAvailable))
                    ? _importRoomFragment
                    : null,
                onDismiss: () => setState(() {
                  _startCardDismissedForPlan = true;
                }),
              )
            : null,
        showStatusBar: false,
        onDismissStatus: () => setState(() {
          _hostedLeaseReloadSuggested = false;
          _setStatus('Ready', isError: false);
        }),
        statusAction: _hostedStatusAction(),
        status: _status.isEmpty ? 'Ready' : _status,
        statusIsError: _statusIsError,
      ),
    );
  }

  Widget? _buildMobileOverlaySheet(BuildContext context) {
    switch (_effectiveMobilePanel) {
      case MobileStudioPanel.build:
        return MobileBuildTray(
          activeTool: _activeRailTool,
          canAddStairs: _canAddStairs,
          doorMechanism: _doorMechanism,
          windowMechanism: _windowMechanism,
          onWalls: _activateWallDrawingTool,
          onDoors: _activateDoorTool,
          onDoorMechanismChanged: (type) => _activateDoorTool(mechanism: type),
          onWindows: _activateWindowTool,
          onWindowMechanismChanged: (type) =>
              _activateWindowTool(mechanism: type),
          onStairs: _activateStairsTool,
          roomAction: _roomImportAction(),
          propertyPlans: _propertyPlans(),
          onClose: () => setState(() => _mobilePanel = MobileStudioPanel.none),
        );
      case MobileStudioPanel.furnish:
        return MobileFurnishSheet(
          activeBucketId: _catalogBucketId,
          onBucketChanged: (bucketId) =>
              _openCatalogBucket(bucketId, clearSearch: true),
          searchController: _catalogSearchController,
          searchFocusNode: _drawerSearchFocus,
          onSearchChanged: (value) {
            setState(() {
              if (value.trim().isNotEmpty) {
                _catalogBucketId = 'all';
              }
            });
          },
          embedded: _embeddedModels,
          catalogModels: [
            ...parametricCatalogModels(),
            ...savedPresetLibraryModels(_userConfig.savedParametricPresets),
            ..._drawerCatalogModels,
          ],
          catalogLoading: _drawerCatalogLoading,
          catalogError: _drawerCatalogError,
          onRetryDiscover: () => _ensureDrawerCatalogDiscovered(force: true),
          onPreview: _previewLibraryModel,
          recentDigests: _recentAssetDigests,
          activeDigest: _placing == 'asset'
              ? _assetChoice?.model.selectionKey
              : null,
          onSelectModel: (model) =>
              _armLibraryModel(model, closeMobileSheet: true),
          onClose: () => setState(() {
            _mobilePanel = MobileStudioPanel.none;
            _catalogDrawerOpen = false;
          }),
          onOpenFullLibrary: () {
            setState(() {
              _mobilePanel = MobileStudioPanel.none;
              _catalogDrawerOpen = false;
            });
            _openAssetLibrary();
          },
          onImportModel: (_modelUploads || modelDirectoryImportAvailable)
              ? () => _quickImportModel(closeMobileSheet: true)
              : null,
        );
      case MobileStudioPanel.view:
        return MobileViewTray(
          showGrid: _showGrid,
          snapGrid: _snapGrid,
          snapObject: _snapObject,
          snapAngle: _snapAngle,
          onZoomOut: () => _zoomView(1 / 1.25),
          onFit: () => setState(() => _fitRequested = true),
          onZoomIn: () => _zoomView(1.25),
          onToggleGrid: () => setState(() => _showGrid = !_showGrid),
          onToggleSnapGrid: () => _toggleSnap('grid'),
          onToggleSnapObject: () => _toggleSnap('object'),
          onToggleSnapAngle: () => _toggleSnap('angle'),
          onClose: () => setState(() => _mobilePanel = MobileStudioPanel.none),
        );
      case MobileStudioPanel.none:
        if (_placing == 'room') return null;
        if (_wallChainTool) {
          return MobileActiveToolPill(
            icon: Icons.polyline_outlined,
            message: _chain.anchor == null
                ? 'Tap or drag to draw walls'
                : 'Continue wall chain or tap Done',
            onDone: _activateSelectTool,
          );
        }
        if (_placing == 'asset') {
          final name = _assetChoice?.model.name ?? 'item';
          final wallOnly = _threeDPlacementSpec?.isWallOnly ?? false;
          return MobileActiveToolPill(
            icon: Icons.chair_outlined,
            message: _effectiveViewMode == '3d'
                ? (wallOnly
                      ? 'Tap a wall to place $name'
                      : 'Tap floor or wall to place $name')
                : 'Tap plan to place $name',
            secondaryLabel: 'Change',
            onSecondary: () => _toggleMobilePanel(MobileStudioPanel.furnish),
            onDone: _activateSelectTool,
          );
        }
        if (_placing == 'door') {
          return MobileActiveToolPill(
            icon: Icons.door_front_door_outlined,
            message: 'Tap a wall to place door',
            secondaryLabel: 'Type',
            onSecondary: () => _toggleMobilePanel(MobileStudioPanel.build),
            onDone: _activateSelectTool,
          );
        }
        if (_placing == 'window') {
          return MobileActiveToolPill(
            icon: Icons.window_outlined,
            message: 'Tap a wall to place window',
            secondaryLabel: 'Type',
            onSecondary: () => _toggleMobilePanel(MobileStudioPanel.build),
            onDone: _activateSelectTool,
          );
        }
        if (_placing == 'staircase') {
          return MobileActiveToolPill(
            icon: Icons.stairs_outlined,
            message: 'Drag from upper end to lower end',
            onDone: _activateSelectTool,
          );
        }
        return null;
    }
  }

  Widget _viewOptions(BuildContext context) {
    Widget compactButton({
      Key? key,
      required VoidCallback onPressed,
      required String tooltip,
      required IconData icon,
      bool? isSelected,
    }) {
      final selected = isSelected == true;
      return IconButton(
        key: key,
        onPressed: onPressed,
        tooltip: tooltip,
        isSelected: isSelected,
        visualDensity: VisualDensity.compact,
        constraints: const BoxConstraints.tightFor(width: 30, height: 30),
        padding: EdgeInsets.zero,
        style: IconButton.styleFrom(
          backgroundColor: selected
              ? PlannerColors.primarySubtle
              : Colors.transparent,
          foregroundColor: selected
              ? PlannerColors.primarySubtleInk
              : PlannerColors.inkSecondary,
          shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(7)),
        ),
        icon: Icon(icon, size: 16),
      );
    }

    Widget pillGroup(List<Widget> children) => DecoratedBox(
      decoration: BoxDecoration(
        color: PlannerColors.surfaceMuted,
        borderRadius: BorderRadius.circular(9),
        border: Border.all(color: PlannerColors.hairline),
      ),
      child: Padding(
        padding: const EdgeInsets.all(2),
        child: Row(mainAxisSize: MainAxisSize.min, children: children),
      ),
    );

    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        pillGroup([
          compactButton(
            onPressed: () => _zoomView(1 / 1.25),
            tooltip: 'Zoom out',
            icon: Icons.remove,
          ),
          compactButton(
            onPressed: () => setState(() => _fitRequested = true),
            tooltip: 'Fit plan',
            icon: Icons.fit_screen,
          ),
          compactButton(
            onPressed: () => _zoomView(1.25),
            tooltip: 'Zoom in',
            icon: Icons.add,
          ),
        ]),
        const SizedBox(width: 6),
        pillGroup([
          compactButton(
            onPressed: () => setState(() => _showGrid = !_showGrid),
            tooltip: _showGrid
                ? 'Hide grid and rulers'
                : 'Show grid and rulers',
            isSelected: _showGrid,
            icon: Icons.grid_4x4,
          ),
          compactButton(
            key: const ValueKey('snap-grid'),
            onPressed: () => _toggleSnap('grid'),
            tooltip: 'Grid snapping (new walls)',
            isSelected: _snapGrid,
            icon: Icons.grid_on,
          ),
          compactButton(
            key: const ValueKey('snap-object'),
            onPressed: () => _toggleSnap('object'),
            tooltip: 'Object snapping (new walls)',
            isSelected: _snapObject,
            icon: Icons.adjust,
          ),
          compactButton(
            key: const ValueKey('snap-angle'),
            onPressed: () => _toggleSnap('angle'),
            tooltip: 'Angle snapping (new walls)',
            isSelected: _snapAngle,
            icon: Icons.change_history,
          ),
        ]),
      ],
    );
  }

  Widget _workspace(Widget plan) {
    if (_graphicsPolicy.disabledReason case final reason?) {
      // Never mount ThreeDView: saved modes and implicit 3D actions must not
      // initialize a browser GPU surface while safe mode is active.
      if (_safe2dBannerDismissed) return plan;
      return Column(
        children: [
          Material(
            key: const ValueKey('safe-2d-banner'),
            color: Theme.of(context).colorScheme.secondaryContainer,
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Row(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      const Padding(
                        padding: EdgeInsets.only(top: 2),
                        child: Icon(Icons.info_outline),
                      ),
                      const SizedBox(width: 12),
                      Expanded(child: SelectableText(reason)),
                      IconButton(
                        key: const ValueKey('dismiss-safe-2d-banner'),
                        tooltip: 'Dismiss',
                        visualDensity: VisualDensity.compact,
                        onPressed: () =>
                            setState(() => _safe2dBannerDismissed = true),
                        icon: const Icon(Icons.close, size: 18),
                      ),
                    ],
                  ),
                  if (_web3dFailure case final details?)
                    ExpansionTile(
                      title: const Text('3D diagnostics'),
                      children: [
                        ConstrainedBox(
                          constraints: const BoxConstraints(maxHeight: 120),
                          child: SingleChildScrollView(
                            child: SelectableText(details),
                          ),
                        ),
                      ],
                    ),
                ],
              ),
            ),
          ),
          Expanded(child: plan),
        ],
      );
    }
    // A different view mode changes the plan pane's size, whichever path
    // changed it; keeping the old zoom would crop the plan, so frame the
    // content again on the next layout.
    if (_viewMode != _laidOutViewMode) {
      _laidOutViewMode = _viewMode;
      if (_pendingFocusBoundsMm == null) {
        _fitRequested = true;
      }
    }
    return LayoutBuilder(
      builder: (context, constraints) {
        final split = _viewMode == 'split';
        final vertical =
            _userConfig.splitOrientation == SplitOrientation.vertical;
        final divider =
            math.max(
              0.0,
              (vertical ? constraints.maxWidth : constraints.maxHeight) - 4,
            ) /
            2;
        final levels = _levelView.paintOrder;
        final elevation =
            _levels.where((l) => l.id == _levelId).firstOrNull?.elevationMm ??
            0.0;
        return Stack(
          children: [
            Positioned(
              key: const ValueKey('workspace-2d'),
              left: 0,
              top: 0,
              width: split && vertical ? divider : constraints.maxWidth,
              height: split && !vertical ? divider : constraints.maxHeight,
              // Clipped: the plan's overlays must stay inside its half of a
              // split, or they show through the 3D pane's toolbar.
              child: Offstage(
                offstage: _viewMode == '3d',
                child: ClipRect(child: plan),
              ),
            ),
            if (split)
              Positioned(
                key: const ValueKey('workspace-divider'),
                left: vertical ? divider : 0,
                top: vertical ? 0 : divider,
                width: vertical ? 4 : constraints.maxWidth,
                height: vertical ? constraints.maxHeight : 4,
                child: const ColoredBox(color: Color(0xFFB6C5CE)),
              ),
            Positioned(
              key: const ValueKey('workspace-3d'),
              left: split && vertical ? divider + 4 : 0,
              right: 0,
              bottom: 0,
              top: split && !vertical ? divider + 4 : 0,
              child: Offstage(
                offstage: _viewMode == '2d',
                child: ThreeDView(
                  key: _threeDKey,
                  core: _bridge!,
                  handle: _handle,
                  handleReloadRevision: _hotReloadGeneration,
                  revision: _documentRevision,
                  poseRevision: _posePreviewRevision,
                  assetRevision: _assetRevision,
                  levelIds: levels.map((l) => l.id).toList(),
                  ghostedIds: [
                    for (final level in levels)
                      if (_levelView.visibility[level.id] ==
                          LevelVisibility.ghosted)
                        level.id,
                  ],
                  floorElevationMm: elevation,
                  active: _viewMode != '2d',
                  selectedIds: _selection.ids.toList()..sort(),
                  floatingOverlay: _build3dAssetItemOverlay(),
                  placement: _threeDPlacementSpec,
                  units: _userConfig.unitSystem,
                  renderQualityMode: _userConfig.renderQualityMode,
                  adaptiveRendering: _userConfig.adaptiveRendering,
                  onRenderQualityModeChanged: _changeRenderQualityMode,
                  onPick: _pickIn3d,
                  onPlace: _placeAssetIn3d,
                  onCancelPlacement: _cancelAssetPlacement,
                  onToggleWallMount: () => setState(
                    () => _assetPlaceWallMount = !_assetPlaceWallMount,
                  ),
                  onRotatePlacement: _rotateAssetPlacement,
                  onUnavailable: _on3dUnavailable,
                  onFrameOccluded: _handle3dFrameOccluded,
                  onUndo:
                      !_isLiveSyncActive &&
                          !_hostedReloadInFlight &&
                          (_undoDepth > 0 || _poseHasChanges)
                      ? _changeHistory
                      : null,
                  onRedo:
                      !_isLiveSyncActive &&
                          !_hostedReloadInFlight &&
                          _redoDepth > 0
                      ? () => _changeHistory(redo: true)
                      : null,
                ),
              ),
            ),
          ],
        );
      },
    );
  }

  Widget _tool(String label, IconData icon, String? placing) {
    return ChoiceChip(
      avatar: Icon(icon, size: 18),
      label: Text(label),
      tooltip: switch (placing) {
        null =>
          'Select: drag empty space to select objects; drag selection to move',
        'door' => 'Place a door: click a wall',
        'window' => 'Place a window: click a wall',
        _ => label,
      },
      selected: !_wallChainTool && _placing == placing,
      showCheckmark: false,
      onSelected: (_) {
        if (!_acceptAssetPose()) return;
        _cancelDrag();
        setState(() {
          if (placing != null) {
            _startCardDismissedForPlan = true;
          }
          _clearRoomPlacement();
          _wallChainTool = false;
          _chain.clear();
          _placing = placing;
          _hoverCursor = SystemMouseCursors.basic;
          _hoverOnOpeningHost = _openingHostUnder(_hoverPlanMm);
        });
      },
    );
  }

  void _activateWallDrawingTool() {
    if (_hostedReloadInFlight) return;
    if (_isLiveSyncActive) {
      unawaited(_resumeFromLiveSync(triggeredByEdit: true));
    }
    if (!_acceptAssetPose()) return;
    _cancelDrag();
    setState(() {
      _startCardDismissedForPlan = true;
      _clearRoomPlacement();
      _placing = null;
      _wallChainTool = true;
      _catalogDrawerOpen = false;
      _mobilePanel = MobileStudioPanel.none;
      _hoverCursor = SystemMouseCursors.basic;
      _chain.clear();
    });
    _canvasFocus.requestFocus();
  }

  /// The explicit, creation-only Walls chain tool. Unlike Select it never
  /// selects, drags endpoints/bodies, or
  /// marquees, and re-arming it (even while already selected) starts a fresh
  /// chain session per R6.5.10 (a tool switch is a finish event).
  Widget _wallsTool() {
    return ChoiceChip(
      key: const ValueKey('wall-chain-tool'),
      avatar: const Icon(Icons.polyline_outlined, size: 18),
      label: const Text('Walls'),
      tooltip:
          'Draw connected walls: click or drag point to point; '
          'Enter or double-click to finish',
      selected: _wallChainTool,
      showCheckmark: false,
      onSelected: (_) => _activateWallDrawingTool(),
    );
  }

  bool get _canAddStairs {
    final active = _levels.where((l) => l.id == _levelId).firstOrNull;
    return active != null &&
        _levels.any((l) => l.elevationMm < active.elevationMm);
  }

  Widget _stairsTool() => ChoiceChip(
    key: const ValueKey('add-stairs-tool'),
    avatar: const Icon(Icons.stairs_outlined, size: 18),
    label: const Text('Stairs'),
    tooltip: _canAddStairs
        ? 'Draw downstairs to the nearest level below; hold Ctrl for 15° increments'
        : 'Add a level below this floor before drawing stairs',
    selected: _placing == 'staircase',
    showCheckmark: false,
    onSelected: !_canAddStairs
        ? null
        : (_) {
            if (!_acceptAssetPose()) return;
            _cancelDrag();
            setState(() {
              _startCardDismissedForPlan = true;
              _clearRoomPlacement();
              _wallChainTool = false;
              _chain.clear();
              _placing = 'staircase';
              _hoverCursor = SystemMouseCursors.basic;
              _inspectorTabs.index = 1;
            });
            _canvasFocus.requestFocus();
          },
  );

  Map<String, Object?> _stairDrawingRequest(Offset start, Offset end) {
    final endpoint = HardwareKeyboard.instance.isControlPressed
        ? constrainStairDrawingEnd(start, end)
        : end;
    return {
      'upperLevelId': _levelId,
      'startMm': [start.dx, start.dy],
      'endMm': [endpoint.dx, endpoint.dy],
    };
  }

  void _updateStairPreview(Offset end) {
    final start = _stairStart ?? _dragFrom, core = _bridge;
    if (start == null || core == null) return;
    if (start == end) {
      setState(() => _stairPreview = const []);
      return;
    }
    final reply = core.stairPreview(
      _handle,
      jsonEncode(_stairDrawingRequest(start, end)),
    );
    final graphics = reply.succeeded
        ? (jsonDecode(reply.text!) as List<Object?>)
              .map((v) => PlanConstruction.fromJson(v as Map<String, Object?>))
              .toList()
        : <PlanConstruction>[];
    setState(() => _stairPreview = graphics);
  }

  List<StairResizeHandle> get _stairHandles {
    if (_wallChainTool ||
        _placing != null ||
        _poseAssetId != null ||
        _selection.ids.length != 1)
      return const [];
    final item = _derived.construction
        .where((s) => s.id == _selected && s.kind == 'staircase')
        .firstOrNull;
    return item == null ? const [] : stairResizeHandles(item.outline, _view);
  }

  StairResizeHandle? _stairHandleAt(Offset screen, {bool touch = false}) {
    final radius = touch ? 24.0 : 12.0;
    final handles =
        _stairHandles
            .where((h) => (h.position - screen).distance <= radius)
            .toList()
          ..sort(
            (a, b) => (a.position - screen).distanceSquared.compareTo(
              (b.position - screen).distanceSquared,
            ),
          );
    return handles.firstOrNull;
  }

  /// Plan cursor for the active tool: drawing tools use a crosshair, point
  /// placements an add cursor (forbidden off a wall for openings), and Select
  /// the hover-derived cursor.
  MouseCursor get _planCursor {
    if (_wallChainTool || _placing == 'staircase') {
      return SystemMouseCursors.precise;
    }
    return switch (_placing) {
      'door' || 'window' =>
        _hoverOnOpeningHost
            ? SystemMouseCursors.copy
            : SystemMouseCursors.forbidden,
      'asset' => SystemMouseCursors.copy,
      'room' =>
        (_roomPreview?.valid ?? false)
            ? SystemMouseCursors.copy
            : SystemMouseCursors.forbidden,
      _ => _hoverCursor,
    };
  }

  MouseCursor _stairResizeCursor(StairResizeHandle h) {
    if (h.edge == 'lower' || h.edge == 'upper') return SystemMouseCursors.move;
    final d = h.direction;
    if (d.dx.abs() > d.dy.abs() * 2) return SystemMouseCursors.resizeLeftRight;
    if (d.dy.abs() > d.dx.abs() * 2) return SystemMouseCursors.resizeUpDown;
    return d.dx * d.dy >= 0
        ? SystemMouseCursors.resizeUpLeftDownRight
        : SystemMouseCursors.resizeUpRightDownLeft;
  }

  Map<String, Object?>? get _stairResizeRequest {
    final from = _dragFrom, to = _dragTo;
    if (_resizingStairId == null ||
        _stairResizeEdge == null ||
        from == null ||
        to == null)
      return null;
    final delta = to - from;
    return {
      'staircaseId': _resizingStairId,
      'levelId': _levelId,
      'edge': _stairResizeEdge,
      'deltaMm': [delta.dx, delta.dy],
      'snapAngle': HardwareKeyboard.instance.isControlPressed,
    };
  }

  void _updateStairResizePreview() {
    final request = _stairResizeRequest, core = _bridge;
    if (request == null || core == null) return;
    final reply = core.stairPreview(_handle, jsonEncode(request));
    setState(
      () => _stairPreview = reply.succeeded
          ? (jsonDecode(reply.text!) as List<Object?>)
                .map(
                  (v) => PlanConstruction.fromJson(v as Map<String, Object?>),
                )
                .toList()
          : const [],
    );
  }

  List<FurnitureResizeHandle> get _furnitureHandles {
    if (_wallChainTool ||
        _placing != null ||
        _poseAssetId != null ||
        _selection.ids.length != 1) {
      return const [];
    }
    final asset = _activeAssets
        .where(
          (a) =>
              a.id == _selected &&
              a.isParametric &&
              _visibleLayers.contains(a.layer),
        )
        .firstOrNull;
    if (asset == null) return const [];
    final overrideCorners =
        _furnitureResizePreview != null &&
            _furnitureResizePreview!.instanceId == asset.id
        ? _furnitureResizePreview!.cornersMm
        : null;
    return furnitureResizeHandles(
      asset,
      _view,
      overrideCornersMm: overrideCorners,
    );
  }

  FurnitureResizeHandle? _furnitureHandleAt(
    Offset screen, {
    bool touch = false,
  }) {
    final radius = touch ? 24.0 : 12.0;
    final handles =
        _furnitureHandles
            .where((h) => (h.position - screen).distance <= radius)
            .toList()
          ..sort(
            (a, b) => (a.position - screen).distanceSquared.compareTo(
              (b.position - screen).distanceSquared,
            ),
          );
    return handles.firstOrNull;
  }

  MouseCursor _furnitureResizeCursor(FurnitureResizeHandle h) {
    final d = h.direction;
    if (d.dx.abs() > d.dy.abs() * 2) return SystemMouseCursors.resizeLeftRight;
    if (d.dy.abs() > d.dx.abs() * 2) return SystemMouseCursors.resizeUpDown;
    return d.dx * d.dy >= 0
        ? SystemMouseCursors.resizeUpLeftDownRight
        : SystemMouseCursors.resizeUpRightDownLeft;
  }

  void _updateFurnitureResizePreview(Offset pointerMm) {
    final id = _resizingFurnitureId;
    final edge = _furnitureResizeEdge;
    if (id == null || edge == null || !_finite(pointerMm)) return;
    final effective = pointerMm + _furnitureGrabOffsetMm;
    if (!_finite(effective)) return;
    final snapMm = HardwareKeyboard.instance.isAltPressed ? null : 10.0;
    _furnitureResizeSnapMm = snapMm;
    final raw = _assetRequest({
      'kind': 'resizeParametricPreview',
      'instanceId': id,
      'edge': edge,
      'pointerMm': [effective.dx, effective.dy],
      if (snapMm != null) 'snapMm': snapMm,
    });
    if (raw is! Map<String, Object?>) return;
    final dims = (raw['dimensionsMm'] as List?)?.cast<num>();
    final cornersRaw = raw['cornersMm'] as List?;
    if (dims == null ||
        dims.length < 2 ||
        cornersRaw == null ||
        cornersRaw.length != 4) {
      return;
    }
    final corners = [
      for (final c in cornersRaw)
        Offset(((c as List)[0] as num).toDouble(), (c[1] as num).toDouble()),
    ];
    List<Offset>? outline;
    if (raw['outline'] case final List rawOutline when rawOutline.length >= 3) {
      outline = [
        for (final pt in rawOutline)
          if (pt is List && pt.length >= 2 && pt[0] is num && pt[1] is num)
            Offset((pt[0] as num).toDouble(), (pt[1] as num).toDouble()),
      ];
      if (outline.length < 3) outline = null;
    }
    setState(() {
      _furnitureResizePreview = FurnitureResizePreview(
        instanceId: id,
        edge: edge,
        cornersMm: corners,
        widthMm: dims[0].toDouble(),
        depthMm: dims[1].toDouble(),
        clamped: raw['clamped'] == true,
        outlineNormalized: outline,
      );
      _dragPreviewActive = true;
      _posePreviewRevision++;
    });
  }

  /// Canvas navigation uses the same transform as painting and gestures.
  ///
  /// Coordinates are converted through the SAME transform the painter used, so
  /// a wall lands where the pointer was. Keeping two mappings in step by hand
  /// is how a drawing tool ends up half a wall off at some zoom levels.
  void _zoomView(double factor) {
    setState(
      () => _applyView(_view.zoomAt(factor, _canvasSize.center(Offset.zero))),
    );
  }

  /// Reproject transient input when navigation changes the camera. The
  /// gesture anchor stays in plan space; the cursor stays in screen space.
  /// Call within setState, or while laying out an already scheduled frame.
  void _applyView(PlanViewport view) {
    _view = view;
    _selection.observeContext(_selectionContext);
    if (_activePointer != null &&
        _mode != _DragMode.pan &&
        _pointerPosition != null) {
      _dragTo = view.toPlan(_pointerPosition!);
      if ((_mode == _DragMode.draw ||
              _mode == _DragMode.staircase ||
              _mode == _DragMode.stairResize ||
              _mode == _DragMode.furnitureResize ||
              _editingDrag ||
              _mode == _DragMode.opening) &&
          _dragClassified &&
          !_snapReevalScheduled) {
        _snapReevalScheduled = true;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          _snapReevalScheduled = false;
          if (!mounted || !_dragClassified || _pointerPosition == null) return;
          final cursor = _view.toPlan(_pointerPosition!);
          if (_mode == _DragMode.draw) {
            _evaluateCreationSnap(cursor);
          } else if (_mode == _DragMode.staircase) {
            _updateStairPreview(cursor);
          } else if (_mode == _DragMode.stairResize) {
            _updateStairResizePreview();
          } else if (_mode == _DragMode.furnitureResize) {
            _updateFurnitureResizePreview(cursor);
          } else if (_editingDrag) {
            _evaluateEditSnap(cursor);
          } else if (_mode == _DragMode.opening) {
            _updateOpeningTarget(cursor);
          }
        });
      }
    } else if (_wallChainTool &&
        _chain.anchor != null &&
        _chainHoverScreen != null &&
        !_chainHoverReevalScheduled) {
      // Camera changes must reevaluate the IDLE chain hover preview too, not
      // only an active drag: the previous native winner may no longer apply
      // once the view moved.
      _chainHoverReevalScheduled = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _chainHoverReevalScheduled = false;
        if (mounted &&
            _wallChainTool &&
            _chain.anchor != null &&
            _chainHoverScreen != null) {
          _evaluateChainHover(_chainHoverScreen!);
        }
      });
    }
    if (_placing == 'staircase' &&
        _stairStart != null &&
        _activePointer == null &&
        _stairHoverScreen != null &&
        !_stairPreviewReevalScheduled) {
      _stairPreviewReevalScheduled = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _stairPreviewReevalScheduled = false;
        if (mounted &&
            _placing == 'staircase' &&
            _stairStart != null &&
            _stairHoverScreen != null) {
          _updateStairPreview(_view.toPlan(_stairHoverScreen!));
        }
      });
    }
    // A view change moves walls/plan coordinates under a still pointer;
    // reproject active hover previews so the ghost never lags behind clicks.
    if ((_placing == 'door' || _placing == 'window') &&
        _openingHoverScreen != null &&
        !_openingHoverReevalScheduled) {
      _openingHoverReevalScheduled = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _openingHoverReevalScheduled = false;
        final screen = _openingHoverScreen;
        if (!mounted || screen == null) return;
        final at = _view.toPlan(screen);
        if (!_finite(at)) return;
        _hoverPlanMm = at;
        final preview = _computeOpeningPlacementPreview(at);
        final onHost = preview?.onWall ?? false;
        if (preview != _openingPlacementPreview ||
            onHost != _hoverOnOpeningHost) {
          setState(() {
            _openingPlacementPreview = preview;
            _hoverOnOpeningHost = onHost;
          });
        }
      });
    }
    if (_activePointer == null &&
        _lastCanvasHoverScreen != null &&
        (_placing == 'asset' || (_wallChainTool && _chain.anchor == null)) &&
        !_hoverPreviewReevalScheduled) {
      _hoverPreviewReevalScheduled = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _hoverPreviewReevalScheduled = false;
        final screen = _lastCanvasHoverScreen;
        if (!mounted || screen == null || _activePointer != null) return;
        if (_placing == 'asset') {
          final at = _view.toPlan(screen);
          if (_finite(at) && at != _hoverPlanMm) {
            setState(() => _hoverPlanMm = at);
          }
        } else if (_wallChainTool && _chain.anchor == null) {
          _evaluateWallStartHover(screen);
        }
      });
    }
    if (_placing == 'room' && _roomFragment != null && _activePointer == null) {
      final screen = _roomHoverScreen;
      final at = screen != null ? view.toPlan(screen) : _roomCursorMm;
      if (at != null && _finite(at)) {
        _hoverPlanMm = at;
        _scheduleRoomPreview(at, screen: screen);
      }
    }
  }

  void _toggleSnap(String kind) {
    setState(() {
      switch (kind) {
        case 'grid':
          _snapGrid = !_snapGrid;
          break;
        case 'object':
          _snapObject = !_snapObject;
          break;
        case 'angle':
          _snapAngle = !_snapAngle;
          break;
      }
    });
    _reevaluateCreationSnap();
  }

  void _reevaluateCreationSnap() {
    if (_mode == _DragMode.draw &&
        _dragClassified &&
        _pointerPosition != null) {
      _evaluateCreationSnap(_view.toPlan(_pointerPosition!));
    } else if (_wallChainTool &&
        _chain.anchor != null &&
        _chainHoverScreen != null) {
      _evaluateChainHover(_chainHoverScreen!);
    }
  }

  void _cancelDrag({bool clearSelection = false}) {
    _clearDragPreview();
    final chainPending = _wallChainTool && _chain.anchor != null;
    if (_activePointer == null &&
        _navigationStart == null &&
        !clearSelection &&
        !chainPending &&
        _stairStart == null &&
        _stairPreview.isEmpty) {
      return;
    }
    final poseBeforeDrag = _poseDragInitial;
    _poseDragInitial = null;
    _assetRotationDrag = null;
    if (poseBeforeDrag != null && _poseAssetId != null) {
      _previewAssetPose(poseBeforeDrag);
    }
    setState(() {
      if (_activePointer != null && _selectionBeforeDrag != null) {
        _selection.restoreSelection(_selectionBeforeDrag!);
      }
      if (_panStart != null) _applyView(_panStart!);
      if (_navigationStart != null) _applyView(_navigationStart!);
      _releasedGestureTouches.addAll(_touches.keys);
      _touches.clear();
      _navigationStart = null;
      _navigationCentroid = null;
      _trackpadPointer = null;
      _panStart = null;
      _activePointer = null;
      _dragFrom = null;
      _dragTo = null;
      _stairStart = null;
      _stairPreview = const [];
      _stairHoverScreen = null;
      _resizingStairId = null;
      _stairResizeEdge = null;
      _resizingFurnitureId = null;
      _furnitureResizeEdge = null;
      _furnitureGrabOffsetMm = Offset.zero;
      _furnitureResizeSnapMm = 10.0;
      _furnitureResizePreview = null;
      _dragWall = null;
      _dragOpening = null;
      _openingTargetHost = null;
      _pointerPosition = null;
      _pointerDownPosition = null;
      _dragClassified = false;
      _selectionBeforeDrag = null;
      _mode = _DragMode.none;
      _snapPreview = null;
      _snapFailed = false;
      _snapStartQueried = false;
      _snapRawStart = null;
      _snapAltDisabled = false;
      // R6.5.10 cancel: discards only the uncommitted chain preview;
      // committed segments are already independent batches and unaffected.
      _chain.clear();
      _chainHoverAt = null;
      _chainHoverScreen = null;
      _chainHoverReevalScheduled = false;
      _lastChainClickTime = null;
      _lastChainClickScreen = null;
      if (clearSelection) _selection.clear();
    });
  }

  static bool _finite(Offset value) => value.dx.isFinite && value.dy.isFinite;

  void _startTrackpad(PointerPanZoomStartEvent event) {
    if (_fileActionPending ||
        !_finite(event.localPosition) ||
        _navigationStart != null)
      return;
    _cancelDrag();
    _canvasFocus.requestFocus();
    _navigationStart = _view;
    _trackpadPointer = event.pointer;
    _trackpadScale = 1;
    _navigationCentroid = event.localPosition;
  }

  void _updateTrackpad(PointerPanZoomUpdateEvent event) {
    if (event.pointer != _trackpadPointer ||
        !_finite(event.localPosition) ||
        !_finite(event.localPan) ||
        !_finite(event.localPanDelta))
      return;
    // pan is a cumulative vector, not a second local position. Transform its
    // global endpoint once: adding localPan would double-count this canvas's
    // layout translation on the pinned Flutter SDK.
    final centroid = PointerEvent.transformPosition(
      event.transform,
      event.position + event.pan,
    );
    final next = _view.panZoom(
      previousCentroid: _navigationCentroid!,
      currentCentroid: centroid,
      scale: event.scale / _trackpadScale,
    );
    if (identical(next, _view)) return; // Invalid step, including scale zero.
    setState(() {
      _applyView(next);
      _trackpadScale = event.scale;
      _navigationCentroid = centroid;
    });
  }

  /// The second touch restores the interrupted edit BEFORE starting a pinch.
  bool _startSecondTouch(PointerDownEvent event) {
    if (event.kind != PointerDeviceKind.touch || _touches.length != 1)
      return false;
    final first = _touches.entries.single;
    if (first.key == event.pointer) return true;
    _cancelDrag();
    _releasedGestureTouches.remove(first.key);
    _touches[first.key] = first.value;
    _touches[event.pointer] = event.localPosition;
    _navigationStart = _view;
    return true;
  }

  bool _moveTouches(PointerMoveEvent event) {
    if (_touches.length != 2 || !_touches.containsKey(event.pointer))
      return false;
    final oldPoints = _touches.values.toList(growable: false);
    final other = _touches.entries
        .firstWhere((entry) => entry.key != event.pointer)
        .value;
    final oldDistance = (oldPoints[0] - oldPoints[1]).distance;
    final newDistance = (event.localPosition - other).distance;
    // Coincident fingers cannot define a scale step. Discard it whole.
    final next = _view.panZoom(
      previousCentroid: (oldPoints[0] + oldPoints[1]) / 2,
      currentCentroid: (event.localPosition + other) / 2,
      scale: newDistance / oldDistance,
    );
    if (!identical(next, _view)) {
      setState(() {
        _applyView(next);
        _touches[event.pointer] = event.localPosition;
      });
    }
    return true;
  }

  Widget _canvas(BuildContext context) {
    return LayoutBuilder(
      builder: (context, constraints) {
        final size = constraints.biggest;
        final inspectorOpen = _effectiveInspectorOpen;
        final inspectorChanged = inspectorOpen != _lastCanvasInspectorOpen;
        _lastCanvasInspectorOpen = inspectorOpen;
        if (_pendingFocusBoundsMm != null && !size.isEmpty) {
          final targetBounds = _pendingFocusBoundsMm!;
          _pendingFocusBoundsMm = null;
          _pendingCenterPlanMm = null;
          _fitRequested = false;
          _applyView(PlanViewport.fit(size, targetBounds));
        } else if (_fitRequested && !size.isEmpty) {
          _applyView(PlanViewport.fit(size, _contentBounds));
          _fitRequested = false;
          _pendingCenterPlanMm = null;
        } else if (size != _canvasSize) {
          // Opening or closing the right-hand inspector changes only the right
          // edge of the canvas; keep the viewport anchored so geometry beneath
          // the pointer never jumps mid-click or mid-drag.
          final onlyInspectorResized =
              inspectorChanged &&
              !_canvasSize.isEmpty &&
              (size.height - _canvasSize.height).abs() < 0.5;
          if (!onlyInspectorResized) {
            // Resize around the same plan-space centre, without fitting content.
            final shift = Offset(
              (size.width - _canvasSize.width) / 2,
              (size.height - _canvasSize.height) / 2,
            );
            _applyView(_view.pan(shift));
            _panStart = _panStart?.pan(shift);
          }
        }
        if (_pendingCenterPlanMm != null && !size.isEmpty) {
          final target = _pendingCenterPlanMm!;
          _pendingCenterPlanMm = null;
          _applyView(
            _view.pan(size.center(Offset.zero) - _view.toScreen(target)),
          );
        }
        _canvasSize = size;
        return Focus(
          focusNode: _canvasFocus,
          autofocus: true,
          onFocusChange: (focused) {
            if (!focused) _cancelDrag();
          },
          onKeyEvent: (node, event) {
            if (_fileActionPending) return KeyEventResult.handled;
            if (event is! KeyDownEvent && event is! KeyRepeatEvent)
              return KeyEventResult.ignored;
            final key = event.logicalKey;
            final history = EditorWorkflows.heldHistoryShortcut(key);
            final clipboard = EditorWorkflows.heldClipboardShortcut(key);
            if (history != null) {
              _changeHistory(redo: history == HistoryShortcut.redo);
            } else if (clipboard == ClipboardShortcut.copy) {
              _copySelection(cut: false);
            } else if (clipboard == ClipboardShortcut.cut) {
              _copySelection(cut: true);
            } else if (clipboard == ClipboardShortcut.paste) {
              _pasteClipboard();
            } else if (key == LogicalKeyboardKey.enter && _wallChainTool) {
              // R6.5.10 finish event: ends the chain after any already-
              // committed segments, never adding a trailing one. Fires even
              // mid-drag — the in-flight preview is cancelled first.
              _finishChain();
            } else if (key == LogicalKeyboardKey.escape) {
              if (_activeChord != null ||
                  event.timeStamp == _chordEscapeTimestamp) {
                _chordEscapeTimestamp = null;
                _setChordPrefix(null);
                return KeyEventResult.handled;
              }
              _cancelAssetPose();
              if (_placing == 'room') {
                setState(() {
                  _clearRoomPlacement();
                  _setStatus('Cancelled room placement', isError: false);
                });
                return KeyEventResult.handled;
              }
              if (_placing == 'asset') {
                setState(() {
                  _placing = null;
                  _assetChoice = null;
                  _resetAssetPlacementOptions();
                });
              }
              // R6.5.9: a pending chain anchor (even with no active pointer)
              // is an ACTIVE gesture, not idle — Escape must cancel its
              // preview and retain whatever was selected before the chain
              // tool was armed, never fall through to idle's selection-clear.
              final chainActive = _wallChainTool && _chain.anchor != null;
              _cancelDrag(
                clearSelection:
                    _activePointer == null &&
                    _navigationStart == null &&
                    !chainActive,
              );
            } else if (_placing == 'room' &&
                key == LogicalKeyboardKey.bracketLeft) {
              _rotateRoomPreview(15);
            } else if (_placing == 'room' &&
                key == LogicalKeyboardKey.bracketRight) {
              _rotateRoomPreview(-15);
            } else if (key == LogicalKeyboardKey.delete ||
                key == LogicalKeyboardKey.backspace) {
              _cancelDrag();
              _deleteSelected();
            } else if (key == LogicalKeyboardKey.equal ||
                key == LogicalKeyboardKey.numpadAdd) {
              _zoomView(1.25);
            } else if (key == LogicalKeyboardKey.minus ||
                key == LogicalKeyboardKey.numpadSubtract) {
              _zoomView(1 / 1.25);
            } else {
              final step = _view.gridStepMm * _view.zoom;
              final delta = switch (key) {
                LogicalKeyboardKey.arrowLeft => Offset(-step, 0),
                LogicalKeyboardKey.arrowRight => Offset(step, 0),
                LogicalKeyboardKey.arrowUp => Offset(0, -step),
                LogicalKeyboardKey.arrowDown => Offset(0, step),
                _ => null,
              };
              if (delta == null) return KeyEventResult.ignored;
              setState(() => _applyView(_view.pan(delta)));
            }
            return KeyEventResult.handled;
          },
          child: Listener(
            key: const ValueKey('plan-input'),
            onPointerPanZoomStart: _startTrackpad,
            onPointerPanZoomUpdate: _updateTrackpad,
            onPointerPanZoomEnd: (event) {
              if (event.pointer != _trackpadPointer ||
                  !_finite(event.localPosition))
                return;
              _trackpadPointer = null;
              _navigationStart = null;
              _navigationCentroid = null;
            },
            onPointerSignal: (event) {
              if (event is PointerScrollEvent) {
                final keyboard = HardwareKeyboard.instance;
                setState(
                  () => _applyView(
                    _view.wheel(
                      event.scrollDelta,
                      event.localPosition,
                      zooming: EditorWorkflows.commandModifier(
                        control: keyboard.isControlPressed,
                        meta: keyboard.isMetaPressed,
                      ),
                      shift: keyboard.isShiftPressed,
                    ),
                  ),
                );
              } else if (event is PointerScaleEvent) {
                // Browsers deliver a macOS trackpad pinch as ctrl+wheel,
                // which the web engine reports as a scale signal.
                setState(
                  () => _applyView(
                    _view.zoomAt(event.scale, event.localPosition),
                  ),
                );
              }
            },
            onPointerDown: (event) {
              if (!event.localPosition.dx.isFinite ||
                  !event.localPosition.dy.isFinite ||
                  !_finite(_view.toPlan(event.localPosition)))
                return;
              final keyboard = HardwareKeyboard.instance;
              final spacePan = keyboard.logicalKeysPressed.contains(
                LogicalKeyboardKey.space,
              );
              if (_poseAssetId != null &&
                  _activePointer == null &&
                  _navigationStart == null &&
                  _releasedGestureTouches.isEmpty &&
                  event.kind != PointerDeviceKind.touch &&
                  !spacePan &&
                  (event.buttons == kPrimaryButton ||
                      event.buttons == kSecondaryMouseButton) &&
                  !_assetRotationHandleHit(
                    event.localPosition,
                    touch: event.kind == PointerDeviceKind.touch,
                  )) {
                if (!_acceptAssetPose()) return;
              }
              if (_wallChainTool && event.buttons == kSecondaryMouseButton) {
                // R6.5.10 finish event: ends the chain, adds no segment.
                // Fires even mid-drag; the in-flight preview is discarded
                // and its owning pointer released, so its eventual up is
                // stale (R6.5.4).
                _finishChain();
                return;
              }
              if (_placing == 'room' &&
                  event.buttons == kSecondaryMouseButton) {
                _rotateRoomPreview(90);
                return;
              }
              if (event.buttons == kSecondaryMouseButton) {
                _assetContextMenu(event);
                return;
              }
              if (event.buttons != kPrimaryButton &&
                  event.buttons != kMiddleMouseButton)
                return;
              if (_releasedGestureTouches.isNotEmpty ||
                  _navigationStart != null)
                return;
              if (_startSecondTouch(event)) return;
              if (_activePointer != null) return;
              _canvasFocus.requestFocus();
              setState(() {
                if (event.kind == PointerDeviceKind.touch)
                  _touches[event.pointer] = event.localPosition;
                _activePointer = event.pointer;
                _pointerPosition = event.localPosition;
                _pointerDownPosition = event.localPosition;
                _dragClassified = false;
                _pointerKind = event.kind;
                _selection.observeContext(_selectionContext);
                _selection.observePointer(event.localPosition);
                _selectionBeforeDrag = _selection.snapshot;
                final at = _view.toPlan(event.localPosition);
                _hoverPlanMm = at;
                _dragFrom = at;
                _dragTo = at;
                _snapRawStart = at;
                _snapStartQueried = false;
                _mode = _classifyGrab(at, event);
                // R6.4.2: Alt latches for the WHOLE chain gesture, sampled
                // once at the chain's first segment and preserved through
                // every continuation until finish/cancel. Select editing
                // drags keep resampling on every press.
                if (!_wallChainTool || _chain.anchor == null) {
                  _snapAltDisabled = HardwareKeyboard.instance.isAltPressed;
                }
                _panStart = _mode == _DragMode.pan ? _view : null;
              });
            },
            onPointerMove: (event) {
              if (!event.localPosition.dx.isFinite ||
                  !event.localPosition.dy.isFinite ||
                  !event.delta.dx.isFinite ||
                  !event.delta.dy.isFinite ||
                  !_finite(_view.toPlan(event.localPosition)))
                return;
              if (_moveTouches(event)) return;
              if (event.pointer != _activePointer) return;
              _selection.observePointer(event.localPosition);
              final draw = _mode == _DragMode.draw;
              setState(() {
                if (_touches.containsKey(event.pointer))
                  _touches[event.pointer] = event.localPosition;
                _pointerPosition = event.localPosition;
                _classifyDisplacement(event.localPosition);
                if (_mode == _DragMode.pan) {
                  _applyView(_view.pan(event.delta));
                } else {
                  _dragTo = _view.toPlan(event.localPosition);
                }
              });
              if (draw && _dragClassified)
                _evaluateCreationSnap(_view.toPlan(event.localPosition));
              if (_editingDrag && _dragClassified)
                _evaluateEditSnap(_view.toPlan(event.localPosition));
              if (_mode == _DragMode.opening && _dragClassified)
                _updateOpeningTarget(_view.toPlan(event.localPosition));
              if (_mode == _DragMode.assetRotate && _dragClassified)
                _updateAssetRotation(_view.toPlan(event.localPosition));
              if (_dragClassified) _scheduleDragPreview();
              if (_mode == _DragMode.staircase && _dragClassified)
                _updateStairPreview(_view.toPlan(event.localPosition));
              if (_mode == _DragMode.stairResize && _dragClassified)
                _updateStairResizePreview();
              if (_mode == _DragMode.furnitureResize && _dragClassified)
                _updateFurnitureResizePreview(
                  _view.toPlan(event.localPosition),
                );
            },
            onPointerUp: (event) {
              if (!event.localPosition.dx.isFinite ||
                  !event.localPosition.dy.isFinite ||
                  !_finite(_view.toPlan(event.localPosition)))
                return;
              if (_releasedGestureTouches.remove(event.pointer)) return;
              if (_touches.length == 2 && _touches.containsKey(event.pointer)) {
                _touches.remove(event.pointer);
                _releasedGestureTouches.addAll(_touches.keys);
                _touches.clear();
                _navigationStart = null;
                return;
              }
              if (event.pointer != _activePointer) return;
              _selection.observePointer(event.localPosition);
              _touches.remove(event.pointer);
              _activePointer = null;
              _panStart = null;
              _classifyDisplacement(event.localPosition);
              if (_mode != _DragMode.pan) {
                _dragTo = _view.toPlan(event.localPosition);
              }
              if (_mode == _DragMode.draw && _dragClassified)
                _evaluateCreationSnap(_view.toPlan(event.localPosition));
              if (_editingDrag && _dragClassified)
                _evaluateEditSnap(_view.toPlan(event.localPosition));
              if (_mode == _DragMode.opening && _dragClassified)
                _updateOpeningTarget(_view.toPlan(event.localPosition));
              if (_mode == _DragMode.assetRotate && _dragClassified)
                _updateAssetRotation(_view.toPlan(event.localPosition));
              _pointerPosition = null;
              _finishDrag(event.localPosition, event.timeStamp);
            },
            onPointerCancel: (event) {
              if (!_finite(event.localPosition)) return;
              if (event.pointer == _activePointer ||
                  _touches.containsKey(event.pointer) ||
                  event.pointer == _trackpadPointer)
                _cancelDrag();
              _releasedGestureTouches.remove(event.pointer);
            },
            child: MouseRegion(
              key: const ValueKey('plan-cursor-region'),
              cursor: _planCursor,
              onHover: (event) {
                final at = _view.toPlan(event.localPosition);
                if (!_finite(at)) return;
                _lastCanvasHoverScreen = event.localPosition;
                _hoverPlanMm = at;
                if (_placing == 'room') {
                  _scheduleRoomPreview(at, screen: event.localPosition);
                  return;
                }
                if (_placing == 'asset') {
                  setState(() => _hoverPlanMm = at);
                  return;
                }
                if (_placing == 'door' || _placing == 'window') {
                  _openingHoverScreen = event.localPosition;
                  final preview = _computeOpeningPlacementPreview(at);
                  final onHost = preview?.onWall ?? false;
                  if (preview != _openingPlacementPreview ||
                      onHost != _hoverOnOpeningHost) {
                    setState(() {
                      _openingPlacementPreview = preview;
                      _hoverOnOpeningHost = onHost;
                    });
                  }
                  return;
                }
                if (_placing == 'staircase' &&
                    _stairStart != null &&
                    _activePointer == null) {
                  _stairHoverScreen = event.localPosition;
                  _updateStairPreview(at);
                  return;
                }
                if (_poseAssetId != null) {
                  final next = _assetRotationHandleHit(event.localPosition)
                      ? SystemMouseCursors.grab
                      : SystemMouseCursors.basic;
                  if (next != _hoverCursor) setState(() => _hoverCursor = next);
                  return;
                }
                if (_activePointer != null ||
                    _wallChainTool ||
                    _placing != null)
                  return;
                final hits = _hitsAt(at);
                final stairHandle = _stairHandleAt(event.localPosition);
                if (stairHandle != null) {
                  final cursor = _stairResizeCursor(stairHandle);
                  if (cursor != _hoverCursor)
                    setState(() => _hoverCursor = cursor);
                  return;
                }
                final furnitureHandle = _furnitureHandleAt(event.localPosition);
                if (furnitureHandle != null) {
                  final cursor = _furnitureResizeCursor(furnitureHandle);
                  if (cursor != _hoverCursor) {
                    setState(() => _hoverCursor = cursor);
                  }
                  return;
                }
                final opening = _derived.openings
                    .where(
                      (o) =>
                          hits?.any(
                            (hit) =>
                                hit.kind == 'opening' && hit.entityId == o.id,
                          ) ??
                          false,
                    )
                    .firstOrNull;
                final host = _walls
                    .where((w) => w.id == opening?.hostWallId)
                    .firstOrNull;
                MouseCursor next = SystemMouseCursors.basic;
                if (opening != null &&
                    host != null &&
                    _resizeEdgeAt(at, opening, host) != null) {
                  final axis =
                      _view.toScreen(host.end) - _view.toScreen(host.start);
                  if (axis.dx.abs() > axis.dy.abs() * 2) {
                    next = SystemMouseCursors.resizeLeftRight;
                  } else if (axis.dy.abs() > axis.dx.abs() * 2) {
                    next = SystemMouseCursors.resizeUpDown;
                  } else {
                    next = axis.dx * axis.dy >= 0
                        ? SystemMouseCursors.resizeUpLeftDownRight
                        : SystemMouseCursors.resizeUpRightDownLeft;
                  }
                }
                if (next != _hoverCursor) setState(() => _hoverCursor = next);
              },
              onExit: (_) {
                final hadPreview =
                    _placing == 'asset' ||
                    _openingPlacementPreview != null ||
                    _wallStartPreview != null;
                _lastCanvasHoverScreen = null;
                _hoverPlanMm = null;
                _stairHoverScreen = null;
                _openingHoverScreen = null;
                if (hadPreview) {
                  setState(() {
                    _openingPlacementPreview = null;
                    _wallStartPreview = null;
                    if (_chain.anchor == null) _snapPreview = null;
                  });
                }
              },
              child: ColoredBox(
                color: const Color(0xFFFAFAF7),
                child: CustomPaint(
                  key: _paintKey,
                  painter: PlanPainter(
                    _walls,
                    _derived,
                    _selected,
                    _draft ?? _chainPreview,
                    view: _view,
                    units: _userConfig.unitSystem,
                    showGrid: _showGrid,
                    backgroundLevels: _backgroundLevels,
                    assets: _activeAssets,
                    rotatingAssetId: _poseAssetId,
                    groupPreview:
                        _mode == _DragMode.group &&
                            _dragClassified &&
                            _dragFrom != null &&
                            _dragTo != null
                        ? (_selection.ids, _dragTo! - _dragFrom!)
                        : null,
                    modelPreviews: _modelPreviews,
                    constructionPreview: _stairPreview,
                    roomPreview: _roomPreview,
                    roomCommitPulse: _roomCommitPulse,
                    clearanceOverlay: _resolveClearanceOverlay(),
                    resizingStairId: _resizingStairId,
                    visibleLayers: Set<String>.of(_visibleLayers),
                    viewConfig: _viewConfig,
                    showStairResizeHandles:
                        !_wallChainTool &&
                        _placing == null &&
                        _poseAssetId == null,
                    furnitureResizePreview: _furnitureResizePreview,
                    showFurnitureResizeHandles:
                        !_wallChainTool &&
                        _placing == null &&
                        _poseAssetId == null,
                    assetPreview:
                        _mode == _DragMode.asset &&
                            _dragClassified &&
                            _dragFrom != null &&
                            _dragTo != null
                        ? (_dragWall!, _dragTo! - _dragFrom!)
                        : null,
                    assetPlacementPreview: _assetPlacementPreview,
                    openingPlacementPreview:
                        (_placing == 'door' || _placing == 'window') &&
                            _activePointer == null
                        ? _openingPlacementPreview
                        : null,
                    wallStartPreview:
                        _wallChainTool &&
                            _chain.anchor == null &&
                            _activePointer == null
                        ? _wallStartPreview
                        : null,
                    selectedJoin: _selectedJoinPosition,
                    selectedIds: _selection.ids,
                    selectedJoins: _selectedJoinPositions,
                    marqueeRect: _marqueeRect,
                    editPreview: _editPreview,
                    openingPreview: _openingPreview,
                    warningIds: _highlightedWarningIds,
                    doorSwingPreview: _doorSwingPreview,
                    snapPoint: _snapPreview?.point,
                    snapGuide: _snapPreview?.guide,
                  ),
                  child: _modelDropHover
                      ? IgnorePointer(
                          child: Container(
                            key: const ValueKey('model-drop-overlay'),
                            color: PlannerColors.primary.withValues(
                              alpha: 0.08,
                            ),
                            alignment: Alignment.center,
                            child: Container(
                              padding: const EdgeInsets.symmetric(
                                horizontal: 18,
                                vertical: 12,
                              ),
                              decoration: BoxDecoration(
                                color: PlannerColors.surface,
                                borderRadius: BorderRadius.circular(12),
                                border: Border.all(
                                  color: PlannerColors.primary,
                                  width: 1.5,
                                ),
                              ),
                              child: const Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  Icon(
                                    Icons.upload_file_outlined,
                                    color: PlannerColors.primary,
                                  ),
                                  SizedBox(width: 8),
                                  Text(
                                    'Drop 3D model (.glb, .usdz, .usd, .obj, .zip) to import',
                                    style: TextStyle(
                                      fontSize: 13,
                                      fontWeight: FontWeight.w600,
                                      color: PlannerColors.ink,
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        )
                      : const SizedBox.expand(),
                ),
              ),
            ),
          ),
        );
      },
    );
  }

  bool _assetRotationHandleHit(Offset screen, {bool touch = false}) {
    final asset = _activeAssets.where((a) => a.id == _poseAssetId).firstOrNull;
    return asset != null &&
        (assetRotationHandlePosition(asset, _view) - screen).distance <=
            (touch ? 22 : 14);
  }

  void _updateAssetRotation(Offset at) {
    final drag = _assetRotationDrag, initial = _poseDragInitial;
    if (drag == null || initial == null || _poseAssetId == null) return;
    _previewAssetPose([
      ...initial.take(5),
      drag.update(
        at,
        zoom: _view.zoom,
        snapTo15Degrees: HardwareKeyboard.instance.isShiftPressed,
      ),
    ]);
  }

  /// Decides what this drag will do from what is under the cursor.
  ///
  /// Endpoints win over bodies, because they are smaller targets and the
  /// gesture people reach for most often is nudging a corner. A modifier or a
  /// non-primary button pans, so navigation never competes with drawing.
  _DragMode _classifyGrab(Offset at, PointerDownEvent e) {
    if (e.buttons == kMiddleMouseButton ||
        HardwareKeyboard.instance.logicalKeysPressed.contains(
          LogicalKeyboardKey.space,
        )) {
      return _DragMode.pan;
    }
    if (_wallChainTool) {
      // Creation-only: no hit-testing, selection, endpoint/body drag, or
      // marquee. The chain's fixed anchor (R6.5.10), not the raw press
      // point, is the segment start once a chain is already underway.
      final anchor = _chain.anchor;
      if (anchor != null) {
        _dragFrom = anchor;
        _snapRawStart = anchor;
        // The anchor is already the exact accepted endpoint (R6.5.10): a
        // continuation drag must not re-query native snapping for it, only
        // for the moving end.
        _snapStartQueried = true;
      }
      return _DragMode.draw;
    }
    if (_placing == 'staircase') {
      _dragFrom = _stairStart ?? at;
      return _DragMode.staircase;
    }
    if (_placing != null) return _DragMode.place;
    if (_poseAssetId != null) {
      _showSelectionInspector();
      final asset = _activeAssets
          .where((a) => a.id == _poseAssetId)
          .firstOrNull;
      if (_poseDraftValid &&
          asset != null &&
          _assetRotationHandleHit(
            e.localPosition,
            touch: e.kind == PointerDeviceKind.touch,
          )) {
        _poseDragInitial = List.of(_poseDraft!);
        _assetRotationDrag = AssetRotationDrag(
          center: asset.position,
          start: at,
          angleDeg: _poseDraft![5],
        );
        return _DragMode.assetRotate;
      }
      // A touch click-away accepts on release, so a second finger can still
      // interrupt it to start navigation without committing the draft.
      return e.kind == PointerDeviceKind.touch
          ? _DragMode.poseAccept
          : _DragMode.none;
    }
    final stairHandle = _stairHandleAt(
      e.localPosition,
      touch: e.kind == PointerDeviceKind.touch,
    );
    if (stairHandle != null) {
      _resizingStairId = _selected;
      _stairResizeEdge = stairHandle.edge;
      _showSelectionInspector();
      return _DragMode.stairResize;
    }
    final furnitureHandle = _furnitureHandleAt(
      e.localPosition,
      touch: e.kind == PointerDeviceKind.touch,
    );
    if (furnitureHandle != null) {
      final handlePlan = _view.toPlan(furnitureHandle.position);
      _resizingFurnitureId = _selected;
      _furnitureResizeEdge = furnitureHandle.edge;
      _furnitureGrabOffsetMm = _finite(handlePlan)
          ? handlePlan - at
          : Offset.zero;
      _furnitureResizeSnapMm = HardwareKeyboard.instance.isAltPressed
          ? null
          : 10.0;
      _showSelectionInspector();
      return _DragMode.furnitureResize;
    }
    final selectedDoor = _derived.openings
        .where((o) => o.id == _selected && o.isDoor)
        .firstOrNull;
    final doorHost = _walls
        .where((w) => w.id == selectedDoor?.hostWallId)
        .firstOrNull;
    if (selectedDoor != null &&
        selectedDoor.mechanism != 'doorSliding' &&
        selectedDoor.mechanism != 'doorGarage' &&
        doorHost != null &&
        _screenDistanceToSegment(
              _view.toScreen(at),
              _view.toScreen(doorHost.start),
              _view.toScreen(doorHost.end),
            ) >
            doorHost.thicknessMm * _view.zoom / 2 + 3 &&
        (selectedDoor.tip - selectedDoor.hinge).distance > 0 &&
        _screenDistanceToSegment(
              _view.toScreen(at),
              _view.toScreen(selectedDoor.hinge),
              _view.toScreen(selectedDoor.tip),
            ) <
            9) {
      _dragOpening = selectedDoor.id;
      return _DragMode.openingSwing;
    }
    final hits = _hitsAt(at);
    if (hits == null) return _DragMode.none;
    final modified = (_modifierMask & toggleModifierMask) != 0;
    // Select never creates walls: plain marquee replaces, modifiers add.
    if (hits.isEmpty) {
      return _DragMode.marquee;
    }
    final hit = hits.first;
    _showSelectionInspector();
    if (!modified &&
        _selection.ids.length > 1 &&
        _selection.ids.contains(hit.entityId)) {
      return _DragMode.group;
    }
    if (modified) {
      // R7.2.6: a modifier drag over an entity edits only when it is the
      // EXISTING primary; otherwise it emits no edit at all. This is
      // deliberately NOT `_DragMode.marquee` — starting on a real (if
      // non-primary) entity is a different gesture from starting on empty
      // canvas, and must stay the inert no-op R7.2.6 specifies, not a
      // rectangle selection.
      if (hit.entityId != _selection.primary) return _DragMode.selectOnly;
    } else {
      _selection.selectForDrag(hit.entityId);
    }
    if (hit.kind == 'join-node') {
      final member = _joins[hit.entityId]?.firstOrNull;
      if (member == null) return _DragMode.none;
      _dragWall = member.$1.id;
      _dragIsStart = member.$2;
      return _DragMode.endpoint;
    }
    if (hit.kind == 'opening') {
      _dragOpening = hit.entityId;
      final opening = _derived.openings
          .where((o) => o.id == hit.entityId)
          .firstOrNull;
      final host = _walls.where((w) => w.id == opening?.hostWallId).firstOrNull;
      final resizeStart = opening == null || host == null
          ? null
          : _resizeEdgeAt(at, opening, host);
      if (resizeStart != null) {
        _openingResizeStart = resizeStart;
        return _DragMode.openingResize;
      }
      return _DragMode.opening;
    }
    if (hit.kind == 'placeholder-box') {
      if (_isEditableMeasuredProxy(hit.entityId)) {
        _dragWall = hit.entityId;
        return _DragMode.asset;
      }
      return _DragMode.selectOnly;
    }
    if (hit.kind == 'staircase') return _DragMode.group;
    if (hit.kind == 'asset-footprint') {
      _dragWall = hit.entityId;
      return _DragMode.asset;
    }
    _dragWall = hit.entityId;
    if (hit.kind == 'free-endpoint') {
      final wall = _walls.firstWhere((wall) => wall.id == hit.entityId);
      _dragIsStart = hit.closest == wall.start;
      return _DragMode.endpoint;
    }
    return _DragMode.body;
  }

  Offset? get _selectedJoinPosition {
    final member = _joins[_selected]?.firstOrNull;
    return member == null
        ? null
        : (member.$2 ? member.$1.start : member.$1.end);
  }

  Map<String, Offset> get _selectedJoinPositions => {
    for (final id in _selection.ids)
      if (_joins[id]?.firstOrNull case final member?)
        id: member.$2 ? member.$1.start : member.$1.end,
  };

  /// One native query serves press, click and opening-host targeting. A null
  /// result is an error, never empty space on which drawing may begin.
  List<_PlanHit>? _hitsAt(Offset at) {
    final bridge = _bridge;
    final level = _levelId;
    if (bridge == null || level == null || !_finite(at)) return null;
    final radiusPx = _pointerKind == PointerDeviceKind.touch ? 24.0 : 12.0;
    final request = jsonEncode({
      'levelId': level,
      'pointMm': [at.dx, at.dy],
      // The core also accepts an exact `radiusPx`/`zoom` pair (ED-0112), but
      // the pointer above is a rounded `toPlan` result: an exact radius with
      // a rounded pointer loses clicks exactly on the boundary, so the
      // rounded radius is sent until the pointer is exact too (issue 0012).
      'radiusMm': radiusPx / _view.zoom,
    });
    {
      final reply = bridge.hitTest(_handle, request);
      if (!reply.succeeded) {
        _setStatus('hit test failed: ${_describe(reply.code)}', isError: true);
        return null;
      }
      final assetHits = _assetRequest({
        'kind': 'hit',
        'levelId': level,
        'pointMm': [at.dx, at.dy],
        'radiusMm':
            (_pointerKind == PointerDeviceKind.touch ? 24.0 : 12.0) /
            _view.zoom,
        'visibleLayers': _visibleLayers.toList(),
      }) as List<Object?>?;
      if (assetHits == null) return null;
      final hits = [...(jsonDecode(reply.text!) as List<Object?>), ...assetHits]
          .map((entry) {
            final hit = entry as Map<String, Object?>;
            final point = (hit['closestMm'] as List<Object?>).cast<num>();
            return _PlanHit(
              hit['class'] as String,
              hit['entityId'] as String,
              Offset(point[0].toDouble(), point[1].toDouble()),
            );
          })
          .toList();
      if (_pendingMeasuredProxies.isNotEmpty) {
        final hitRadiusMm = radiusPx / _view.zoom;
        for (final proxy in _pendingMeasuredProxies.values) {
          if (proxy.levelId != level || !_visibleLayers.contains(proxy.layer)) {
            continue;
          }
          final closest = hitTestOrientedProxy(
            pointMm: at,
            radiusMm: hitRadiusMm,
            centerMm: proxy.position,
            widthMm: proxy.widthMm,
            depthMm: proxy.depthMm,
            rotationDeg: proxy.rotationDeg,
          );
          if (closest != null) {
            hits.add(_PlanHit('placeholder-box', proxy.id, closest));
          }
        }
      }
      return hits;
    }
  }

  /// The R7.3 marquee query: entity IDs whose interaction shape intersects
  /// the rectangle from `a` to `b` (plan mm, either order), in the core's
  /// marquee-key order. Called ONCE, on release — see `_marqueeRect`.
  List<String>? _marqueeAt(Offset a, Offset b) {
    final bridge = _bridge;
    final level = _levelId;
    if (bridge == null || level == null || !_finite(a) || !_finite(b)) {
      return null;
    }
    final request = jsonEncode({
      'levelId': level,
      'corner1Mm': [a.dx, a.dy],
      'corner2Mm': [b.dx, b.dy],
    });
    final reply = bridge.marquee(_handle, request);
    if (!reply.succeeded) {
      _setStatus('marquee failed: ${_describe(reply.code)}', isError: true);
      return null;
    }
    final response = jsonDecode(reply.text!) as Map<String, Object?>;
    final ids = (response['entityIds'] as List<Object?>).cast<String>();
    if (_pendingMeasuredProxies.isNotEmpty) {
      final rect = Rect.fromPoints(a, b);
      final out = List<String>.of(ids);
      for (final proxy in _pendingMeasuredProxies.values) {
        if (proxy.levelId != level || !_visibleLayers.contains(proxy.layer)) {
          continue;
        }
        if (proxyIntersectsRect(
          rectMm: rect,
          centerMm: proxy.position,
          widthMm: proxy.widthMm,
          depthMm: proxy.depthMm,
          rotationDeg: proxy.rotationDeg,
        )) {
          out.add(proxy.id);
        }
      }
      return out;
    }
    return ids;
  }

  /// R6.5.1: classification uses screen displacement, never plan-space length.
  /// Once the threshold has been crossed, returning to the start stays a drag.
  void _classifyDisplacement(Offset position) {
    final start = _pointerDownPosition;
    if (start != null && (position - start).distance > 5) {
      _dragClassified = true;
    }
  }

  /// One native snap query — the single request/response path shared by the
  /// active-drag preview below, chain click commits, and the idle chain
  /// hover preview, so all three read the same native winner and guide
  /// instead of drifting apart. Returns null on an ACTUAL bridge failure
  /// (surfaced via status here), which is distinct from an empty candidate
  /// list: a miss still returns the raw point unchanged (R6.6.1 — snapping
  /// is input quantization only, never a reason to invent geometry). Callers
  /// must never mutate state from a null result.
  ({Offset point, (Offset, Offset)? guide, bool snapped})? _queryNativeSnap(
    Offset raw, {
    Offset? anchorMm,
    Offset? previousDirectionMm,
    (Offset, Offset)? previousSegmentMm,
    List<String> excludedWallIds = const [],
    List<String> excludedJoinIds = const [],
    bool angleTargets = true,
    bool? altDisabled,
  }) {
    final bridge = _bridge;
    final level = _levelId;
    if (bridge == null || level == null || !_finite(raw)) return null;
    final a = _view.toPlan(Offset.zero);
    final z = _view.toPlan(Offset(_canvasSize.width, _canvasSize.height));
    final radiusPx = _pointerKind == PointerDeviceKind.touch ? 24.0 : 12.0;
    final request = <String, Object?>{
      'levelId': level,
      'pointMm': [raw.dx, raw.dy],
      // See `_hitsAt`: the rounded radius, until the pointer is exact too.
      'radiusMm': radiusPx / _view.zoom,
      'visibleRectMm': [
        math.min(a.dx, z.dx),
        math.min(a.dy, z.dy),
        math.max(a.dx, z.dx),
        math.max(a.dy, z.dy),
      ],
      if (anchorMm != null) 'anchorMm': [anchorMm.dx, anchorMm.dy],
      // Native code adds angle targets relative to the accepted segment,
      // alongside the global family; the editor does not enumerate angles.
      if (previousDirectionMm != null)
        'previousDirection': [previousDirectionMm.dx, previousDirectionMm.dy],
      if (previousSegmentMm != null)
        'previousSegmentMm': [
          [previousSegmentMm.$1.dx, previousSegmentMm.$1.dy],
          [previousSegmentMm.$2.dx, previousSegmentMm.$2.dy],
        ],
      if (excludedWallIds.isNotEmpty) 'excludedWallIds': excludedWallIds,
      if (excludedJoinIds.isNotEmpty) 'excludedJoinIds': excludedJoinIds,
      'gridSpacingMm': _view.gridStepMm,
      'gridEnabled': _snapGrid,
      'objectEnabled': _snapObject,
      // R6.2.1 puts both angle families in wall-chain creation ONLY, so an
      // edit drag passes an anchor for the R6.1.3 exclusions without turning
      // that anchor into a ray origin.
      'angleEnabled': angleTargets && _snapAngle,
      'altDisabled': altDisabled ?? _snapAltDisabled,
    };
    {
      final reply = bridge.snap(_handle, jsonEncode(request));
      if (!reply.succeeded) {
        final detail = bridge.lastError(_handle);
        _setStatus('snap failed: ${detail ?? reply.code}', isError: true);
        return null;
      }
      final response = jsonDecode(reply.text!) as Map<String, Object?>;
      final candidates = response['candidates'] as List<Object?>? ?? const [];
      if (candidates.isEmpty) return (point: raw, guide: null, snapped: false);
      final candidate = candidates.first as Map<String, Object?>;
      final pointMm = (candidate['pointMm'] as List<Object?>).cast<num>();
      final point = Offset(pointMm[0].toDouble(), pointMm[1].toDouble());
      if (!_finite(point)) return null;
      final guideMm = candidate['guideMm'] as List<Object?>?;
      final guide = guideMm == null
          ? null
          : (
              Offset(
                ((guideMm[0] as List<Object?>)[0] as num).toDouble(),
                ((guideMm[0] as List<Object?>)[1] as num).toDouble(),
              ),
              Offset(
                ((guideMm[1] as List<Object?>)[0] as num).toDouble(),
                ((guideMm[1] as List<Object?>)[1] as num).toDouble(),
              ),
            );
      return (point: point, guide: guide, snapped: true);
    }
  }

  /// Queries native snapping for the active new-wall pointer, caching its
  /// authoritative point and optional guide for the next frame.
  bool _queryCreationSnap(Offset cursor, {bool isStart = false}) {
    final bridge = _bridge;
    final level = _levelId;
    if (bridge == null || level == null || !_finite(cursor)) return false;
    final result = _queryNativeSnap(
      cursor,
      anchorMm: !isStart ? _dragFrom : null,
      previousDirectionMm: _wallChainTool ? _chain.previousDirection : null,
      previousSegmentMm: _wallChainTool ? _chain.previousSegment : null,
    );
    if (result == null) {
      setState(() {
        _snapPreview = null;
        _snapFailed = true;
      });
      return false;
    }
    setState(() {
      if (isStart) _dragFrom = result.point;
      _dragTo = result.point;
      _snapPreview = !result.snapped
          ? null
          : _SnapPreview(result.point, result.guide);
      _snapFailed = false;
    });
    if (isStart) _snapStartQueried = true;
    return true;
  }

  bool _evaluateCreationSnap(Offset cursor) {
    if (!_dragClassified || !_finite(cursor)) return false;
    if (!_snapStartQueried &&
        _snapRawStart != null &&
        !_queryCreationSnap(_snapRawStart!, isStart: true)) {
      return false;
    }
    return _queryCreationSnap(cursor);
  }

  /// Reevaluates the IDLE chain hover preview (no active pointer) against
  /// the current view/prefs — the same `_queryNativeSnap` path an active
  /// drag uses, so the preview always shows the native winner and guide,
  /// never a raw, un-snapped hover point.
  void _evaluateChainHover(Offset screenPosition) {
    final anchor = _chain.anchor;
    if (!_wallChainTool || anchor == null || !_finite(screenPosition)) return;
    final raw = _view.toPlan(screenPosition);
    if (!_finite(raw)) return;
    final result = _queryNativeSnap(
      raw,
      anchorMm: anchor,
      previousDirectionMm: _chain.previousDirection,
      previousSegmentMm: _chain.previousSegment,
    );
    if (!mounted) return;
    setState(() {
      if (result == null) {
        _chainHoverAt = null;
        _snapPreview = null;
      } else {
        _chainHoverAt = result.point;
        _snapPreview = !result.snapped
            ? null
            : _SnapPreview(result.point, result.guide);
      }
    });
  }

  /// The in-progress wall, or null when the drag is too short to be one.
  (Offset, Offset)? get _draft {
    if (_mode != _DragMode.draw || !_dragClassified) return null;
    final a = _dragFrom, b = _dragTo;
    if (_snapFailed || a == null || b == null || a == b) return null;
    return (a, b);
  }

  /// The chain's hover preview between segments (no active pointer): the
  /// fixed anchor to the last observed hover position. A live drag already
  /// paints through `_draft` (dragFrom is the anchor while chaining).
  (Offset, Offset)? get _chainPreview {
    if (!_wallChainTool || _activePointer != null) return null;
    final anchor = _chain.anchor;
    final hover = _chainHoverAt;
    if (anchor == null || hover == null || !_finite(hover) || hover == anchor) {
      return null;
    }
    return (anchor, hover);
  }

  /// The rubber-band rectangle being dragged out, or null otherwise.
  ///
  /// VIEW-ONLY, like `_draft`: pure Dart geometry, no native query while this
  /// is shown. `_finishDrag` issues exactly one `domowik_plan_marquee` call,
  /// at release.
  (Offset, Offset)? get _marqueeRect {
    if (_mode != _DragMode.marquee || !_dragClassified) return null;
    final a = _dragFrom, b = _dragTo;
    if (a == null || b == null) return null;
    return (a, b);
  }

  /// Whether this gesture edits existing geometry, which is what decides
  /// that the moved wall excludes its own features (R6.1.3).
  bool get _editingDrag =>
      _mode == _DragMode.endpoint || _mode == _DragMode.body;

  static double _screenDistanceToSegment(Offset p, Offset a, Offset b) {
    final axis = b - a;
    if (axis.distanceSquared == 0) return (p - a).distance;
    final t =
        (((p - a).dx * axis.dx + (p - a).dy * axis.dy) / axis.distanceSquared)
            .clamp(0.0, 1.0);
    return (p - (a + axis * t)).distance;
  }

  Wall? get _openingHost {
    final opening = _derived.openings
        .where((o) => o.id == _dragOpening)
        .firstOrNull;
    return _walls
        .where((wall) => wall.id == (_openingTargetHost ?? opening?.hostWallId))
        .firstOrNull;
  }

  double? _onWall(Wall wall, Offset at) {
    final axis = wall.end - wall.start;
    final d2 = axis.distanceSquared;
    if (!d2.isFinite || d2 <= 0) return null;
    final u =
        ((at - wall.start).dx * axis.dx + (at - wall.start).dy * axis.dy) / d2;
    return u.isFinite ? u : null;
  }

  bool? _resizeEdgeAt(Offset at, Aperture opening, Wall host) {
    if (opening.u == null || opening.widthMm == null) return null;
    final length = (host.end - host.start).distance;
    final t = _onWall(host, at);
    if (length <= 0 || t == null) return null;
    final left =
        (t - opening.u! + opening.widthMm! / (2 * length)).abs() *
        length *
        _view.zoom;
    final right =
        (t - opening.u! - opening.widthMm! / (2 * length)).abs() *
        length *
        _view.zoom;
    return math.min(left, right) <= 8 ? left <= right : null;
  }

  void _updateOpeningTarget(Offset cursor) {
    if (_mode != _DragMode.opening || !_dragClassified) return;
    final opening = _derived.openings
        .where((o) => o.id == _dragOpening)
        .firstOrNull;
    if (opening == null) return;
    final hits = _hitsAt(cursor);
    if (hits == null) return;
    final candidate = hits
        .where(
          (hit) =>
              hit.kind == 'region' &&
              hit.closest == cursor &&
              hit.entityId != opening.hostWallId,
        )
        .firstOrNull;
    setState(() => _openingTargetHost = candidate?.entityId);
  }

  /// Project pointer displacement onto the opening's own host axis. The
  /// grabbed point keeps its offset from the opening centre while dragging.
  double? get _openingDragU {
    if (_mode != _DragMode.opening || !_dragClassified) return null;
    final from = _dragFrom, to = _dragTo;
    final opening = _derived.openings
        .where((o) => o.id == _dragOpening)
        .firstOrNull;
    if (from == null || to == null || opening?.u == null) return null;
    final host = _openingHost;
    if (host == null) return null;
    if (host.id != opening!.hostWallId) return _onWall(host, to);
    final axis = host.end - host.start;
    final lengthSquared = axis.distanceSquared;
    if (lengthSquared <= 0 || !lengthSquared.isFinite) return null;
    final u =
        opening.u! +
        (to - from).dx * axis.dx / lengthSquared +
        (to - from).dy * axis.dy / lengthSquared;
    return u.isFinite ? u : null;
  }

  (double, double)? get _openingResize {
    if (_mode != _DragMode.openingResize || !_dragClassified) return null;
    final opening = _derived.openings
        .where((o) => o.id == _dragOpening)
        .firstOrNull;
    final host = _openingHost;
    final from = _dragFrom, to = _dragTo;
    if (opening?.u == null ||
        opening?.widthMm == null ||
        host == null ||
        from == null ||
        to == null)
      return null;
    final length = (host.end - host.start).distance;
    if (length <= 0) return null;
    final movement = _onWall(host, host.start + to - from);
    if (movement == null) return null;
    final original = opening!;
    final lo = original.u! - original.widthMm! / (2 * length);
    final hi = original.u! + original.widthMm! / (2 * length);
    final moving = (_openingResizeStart ? lo : hi) + movement;
    final fixed = _openingResizeStart ? hi : lo;
    if ((_openingResizeStart && moving >= fixed) ||
        (!_openingResizeStart && moving <= fixed))
      return null;
    return ((moving + fixed) / 2, (moving - fixed).abs() * length);
  }

  String? get _doorSwingSide {
    if (!_dragClassified ||
        (_mode != _DragMode.openingSwing && _mode != _DragMode.opening) ||
        _openingTargetHost != null)
      return null;
    final opening = _derived.openings
        .where((o) => o.id == _dragOpening && o.isDoor)
        .firstOrNull;
    final host = _openingHost;
    final from = _dragFrom, to = _dragTo;
    if (opening == null ||
        opening.mechanism == 'doorSliding' ||
        opening.mechanism == 'doorGarage' ||
        host == null ||
        from == null ||
        to == null ||
        opening.u == null)
      return null;
    final axis = host.end - host.start;
    if (axis.distance <= 0) return null;
    final movement = to - from;
    final cross = axis.dx * movement.dy - axis.dy * movement.dx;
    if (cross.abs() / axis.distance * _view.zoom <= 5) return null;
    final centre = host.start + axis * opening.u!;
    final side = axis.dx * (to.dy - centre.dy) - axis.dy * (to.dx - centre.dx);
    return side >= 0 ? 'Left' : 'Right';
  }

  (String, Offset)? get _doorSwingPreview {
    final side = _doorSwingSide;
    final opening = _derived.openings
        .where((o) => o.id == _dragOpening)
        .firstOrNull;
    final host = _openingHost;
    if (side == null ||
        opening == null ||
        host == null ||
        side == opening.opensToward)
      return null;
    final axis = host.end - host.start;
    final unit = axis / axis.distance;
    final fromHinge = opening.tip - opening.hinge;
    final along = unit * (fromHinge.dx * unit.dx + fromHinge.dy * unit.dy);
    return (opening.id, opening.hinge + along * 2 - fromHinge);
  }

  (String, Offset, Offset, double)? get _openingPreview {
    final u = _openingDragU;
    final resize = _openingResize;
    final opening = _derived.openings
        .where((o) => o.id == _dragOpening)
        .firstOrNull;
    if ((u == null && resize == null) || opening?.widthMm == null) return null;
    final host = _openingHost;
    if (host == null) return null;
    final axis = host.end - host.start;
    final candidateU = resize?.$1 ?? u!;
    final width = resize?.$2 ?? opening!.widthMm!;
    if (candidateU == opening!.u &&
        width == opening.widthMm &&
        host.id == opening.hostWallId)
      return null;
    if (candidateU * axis.distance <= width / 2 ||
        (1 - candidateU) * axis.distance <= width / 2)
      return null;
    return (
      opening.id,
      host.start + axis * (candidateU - width / (2 * axis.distance)),
      host.start + axis * (candidateU + width / (2 * axis.distance)),
      host.thicknessMm,
    );
  }

  /// Live axes of the moved wall and its directly attached neighbors. This is
  /// a transient guide; the core still resolves joins and topology on commit.
  List<(Offset, Offset, double)>? get _editPreview {
    if (_mode == _DragMode.group && _dragClassified) {
      final from = _dragFrom, to = _dragTo;
      if (from == null || to == null) return null;
      final delta = to - from;
      final moving = _selection.ids;
      final ends = <(String, bool)>{
        for (final wall in _walls)
          if (moving.contains(wall.id)) ...[(wall.id, true), (wall.id, false)],
      };
      for (final members in _joins.values) {
        if (members.any((m) => moving.contains(m.$1.id))) {
          ends.addAll(members.map((m) => (m.$1.id, m.$2)));
        }
      }
      return [
        for (final wall in _walls)
          if (ends.contains((wall.id, true)) || ends.contains((wall.id, false)))
            (
              wall.start +
                  (ends.contains((wall.id, true)) ? delta : Offset.zero),
              wall.end +
                  (ends.contains((wall.id, false)) ? delta : Offset.zero),
              wall.thicknessMm,
            ),
      ];
    }
    if (!_editingDrag || !_dragClassified || _snapFailed) return null;
    final id = _dragWall;
    final from = _dragFrom;
    final to = _dragTo;
    if (id == null || from == null || to == null) return null;
    final wall = _walls.where((candidate) => candidate.id == id).firstOrNull;
    if (wall == null) return null;
    if (to == from) return null;
    final delta = to - from;
    final moved = <String, (Offset?, Offset?)>{};
    void moveNode(bool start, Offset position) {
      for (final members in _joins.values) {
        if (!members.any(
          (member) => member.$1.id == id && member.$2 == start,
        )) {
          continue;
        }
        for (final member in members) {
          final previous = moved[member.$1.id] ?? (null, null);
          moved[member.$1.id] = member.$2
              ? (position, previous.$2)
              : (previous.$1, position);
        }
      }
    }

    if (_mode == _DragMode.body) {
      moveNode(true, wall.start + delta);
      moveNode(false, wall.end + delta);
      moved[id] = (wall.start + delta, wall.end + delta);
    } else {
      moveNode(_dragIsStart, to);
      moved[id] = _dragIsStart ? (to, null) : (null, to);
    }
    return [
      for (final candidate in _walls)
        if (moved[candidate.id] case final ends?)
          (
            ends.$1 ?? candidate.start,
            ends.$2 ?? candidate.end,
            candidate.thicknessMm,
          ),
    ];
  }

  /// The joins whose NODE this gesture moves.
  ///
  /// Only the nodes: the core derives patch exclusion from the wall list
  /// itself, because it knows the patch deforms whichever end is held and a
  /// front end cannot be relied on to work that out. A body drag carries both
  /// of the wall's nodes (R3.4.2); an endpoint drag carries only the one it
  /// grabbed, and the node at the far end stays where it is.
  List<String> get _movedJoinIds {
    final wallId = _dragWall;
    if (wallId == null) return const [];
    final body = _mode == _DragMode.body;
    return [
      for (final entry in _joins.entries)
        if (entry.value.any(
          (member) =>
              member.$1.id == wallId && (body || member.$2 == _dragIsStart),
        ))
          entry.key,
    ];
  }

  /// One native snap query for an endpoint or body drag.
  ///
  /// The editor holds no rule of its own here (ED-0101): it states which wall
  /// the gesture is moving and which of its nodes travel, and the core decides
  /// what remains a legal target. A failed query suppresses the commit rather
  /// than falling back to raw coordinates, exactly as the creation path does.
  bool _queryEditSnap(Offset cursor, {bool isStart = false}) {
    final wallId = _dragWall;
    if (!_editingDrag || wallId == null || !_finite(cursor)) return false;
    final result = _queryNativeSnap(
      cursor,
      // R6.1.3: the fixed endpoint is the anchor, so every candidate sitting
      // exactly on it — which is every acceptance producing a zero-length
      // wall (R3.0.5) — is filtered before ranking.
      anchorMm: _mode == _DragMode.endpoint
          ? _opposite(wallId, _dragIsStart)
          : null,
      excludedWallIds: [wallId],
      excludedJoinIds: _movedJoinIds,
      angleTargets: false,
    );
    if (result == null) {
      setState(() {
        _snapPreview = null;
        _snapFailed = true;
      });
      return false;
    }
    setState(() {
      if (isStart) _dragFrom = result.point;
      _dragTo = result.point;
      _snapPreview = !result.snapped
          ? null
          : _SnapPreview(result.point, result.guide);
      _snapFailed = false;
    });
    if (isStart) _snapStartQueried = true;
    return true;
  }

  /// Evaluates an edit drag, snapping the grab point as well as the cursor.
  ///
  /// Both ends go through the same query because R6.0.4 makes snapping a pure
  /// function of the pointer: measuring a body translation from a RAW grab to
  /// a SNAPPED release would invent a displacement the user never made, and
  /// would turn a drag that came back to where it started into an edit.
  bool _evaluateEditSnap(Offset cursor) {
    if (!_dragClassified || !_finite(cursor)) return false;
    final raw = _snapRawStart;
    if (!_snapStartQueried &&
        raw != null &&
        !_queryEditSnap(raw, isStart: true)) {
      return false;
    }
    return _queryEditSnap(cursor);
  }

  /// Ends the chain (double-click, Enter, right-click, tool switch): clears
  /// the pending anchor/preview after any already-committed segments,
  /// without adding a trailing one. Fires even mid-drag: `_cancelDrag`
  /// discards the in-flight preview and releases its owning pointer FIRST,
  /// so the eventual up for that pointer is stale and discarded entirely
  /// (R6.5.4), never completing a trailing segment — and, being the same
  /// path every other cancel uses, it also restores pre-gesture selection,
  /// rolls back an in-progress pan, and suppresses the released touch
  /// exactly like Escape/focus-loss/second-touch do. A no-op when nothing
  /// is pending (`_cancelDrag`'s own early-return guard covers that).
  void _finishChain() {
    _cancelDrag();
  }

  void _finishDrag(Offset logicalPosition, Duration timeStamp) {
    _clearDragPreview();
    final mode = _mode;
    final classified = _dragClassified;
    final draft = _draft;
    final from = _dragFrom;
    final to = _dragTo;
    final wall = _dragWall;
    final opening = _dragOpening;
    final openingU = _openingDragU;
    final openingResize = _openingResize;
    final targetHost = _openingTargetHost;
    final swingSide = _doorSwingSide;
    final before = _selectionBeforeDrag;
    // Only `draw` mode may create a chain segment. `_wallChainTool` can also
    // classify as `pan` (middle-click/space), which must keep panning, never
    // be diverted into a wall commit.
    final chaining = _wallChainTool && mode == _DragMode.draw;
    final snapFailed = _snapFailed;
    final stairResizeRequest = _stairResizeRequest;
    final resizingFurnitureId = _resizingFurnitureId;
    final furnitureResizeEdge = _furnitureResizeEdge;
    final furnitureGrabOffset = _furnitureGrabOffsetMm;
    final furnitureResizeSnapMm = _furnitureResizeSnapMm;
    setState(() {
      _dragFrom = null;
      _dragTo = null;
      _mode = _DragMode.none;
      _dragWall = null;
      _dragOpening = null;
      _openingTargetHost = null;
      _pointerDownPosition = null;
      _dragClassified = false;
      _selectionBeforeDrag = null;
      _snapPreview = null;
      _snapFailed = false;
      _snapStartQueried = false;
      _snapRawStart = null;
      _assetRotationDrag = null;
      _poseDragInitial = null;
      _resizingStairId = null;
      _stairResizeEdge = null;
      _resizingFurnitureId = null;
      _furnitureResizeEdge = null;
      _furnitureGrabOffsetMm = Offset.zero;
      _furnitureResizeSnapMm = 10.0;
      _furnitureResizePreview = null;
      if (mode == _DragMode.stairResize) _stairPreview = const [];
    });

    if (mode == _DragMode.stairResize) {
      if (classified && from != to && stairResizeRequest != null) {
        _gesture({
          'kind': 'resizeStaircase',
          'request': stairResizeRequest,
        }, 'resize stairs');
      }
      return;
    }
    if (mode == _DragMode.furnitureResize) {
      if (classified &&
          to != null &&
          from != to &&
          resizingFurnitureId != null &&
          furnitureResizeEdge != null) {
        final effective = to + furnitureGrabOffset;
        if (_finite(effective)) {
          _assetMutation({
            'kind': 'resizeParametricCommit',
            'instanceId': resizingFurnitureId,
            'edge': furnitureResizeEdge,
            'pointerMm': [effective.dx, effective.dy],
            if (furnitureResizeSnapMm != null) 'snapMm': furnitureResizeSnapMm,
          }, 'Resize furniture');
        }
      }
      return;
    }

    // Releasing the handle keeps a draft only, including a click without drag.
    if (mode == _DragMode.staircase) {
      if (from == null || to == null) return;
      if (!classified && _stairStart == null) {
        setState(() => _stairStart = from);
        return;
      }
      final existing = _derived.construction.map((s) => s.id).toSet();
      final code = _gesture({
        'kind': 'addDescendingStaircase',
        'request': _stairDrawingRequest(from, to),
      }, 'add staircase');
      setState(() {
        _stairStart = null;
        _stairPreview = const [];
        if (code == ok) {
          _expandedStaircaseId = _derived.construction
              .where((s) => s.kind == 'staircase' && !existing.contains(s.id))
              .firstOrNull
              ?.id;
          _inspectorTabs.index = 1;
        }
      });
      return;
    }

    // Releasing the handle keeps a draft only, including a click without drag.
    // In particular, it must not fall through to object selection or history.
    if (mode == _DragMode.assetRotate) return;
    if (mode == _DragMode.poseAccept) {
      if (!classified && _acceptAssetPose() && to != null) {
        _selectAt(to, logicalPosition);
      }
      return;
    }

    if (chaining) {
      _finishChainGesture(
        classified,
        from,
        to,
        snapFailed,
        timeStamp,
        logicalPosition,
      );
      return;
    }

    if (mode != _DragMode.pan && mode != _DragMode.none && !classified) {
      final at = to ?? from;
      if (before != null) _selection.restoreSelection(before);
      if (at != null &&
          !_placeRoomAt(at, kind: _pointerKind) &&
          !_placeAssetAt(at) &&
          !_placeOpeningAt(at))
        _selectAt(at, logicalPosition);
      return;
    }

    switch (mode) {
      case _DragMode.staircase:
      case _DragMode.stairResize:
      case _DragMode.furnitureResize:
        return;
      case _DragMode.asset:
        final asset = _activeAssets.where((a) => a.id == wall).firstOrNull;
        if (asset != null && from != null && to != null && from != to) {
          _setAsset(asset, position: asset.position + to - from);
        }
        _flushReadyProxies();
        return;
      case _DragMode.pan:
        if (_placing == 'room' && _roomFragment != null) {
          final at = _view.toPlan(logicalPosition);
          if (_finite(at)) {
            _hoverPlanMm = at;
            _scheduleRoomPreview(at, screen: logicalPosition);
          }
        }
        return;
      case _DragMode.assetRotate:
      case _DragMode.poseAccept:
      case _DragMode.none:
      case _DragMode.place:
      case _DragMode.selectOnly:
        return;
      case _DragMode.marquee:
        // ONE native query, here at release — not per pointer move.
        if (from != null && to != null) {
          final ids = _marqueeAt(from, to);
          if (ids != null) {
            if (ids.isNotEmpty) _showSelectionInspector();
            setState(
              () => _selection.marquee(
                ids,
                additive: (_modifierMask & toggleModifierMask) != 0,
              ),
            );
          }
        }
        return;
      case _DragMode.group:
        if (from != null && to != null && from != to) {
          final delta = to - from;
          final realIds = <String>[];
          var movedProxies = false;
          for (final id in _selection.ids) {
            final proxy = _pendingMeasuredProxies[id];
            if (proxy != null) {
              proxy.position = Offset(
                roundPositionMm(proxy.position.dx + delta.dx),
                roundPositionMm(proxy.position.dy + delta.dy),
              );
              movedProxies = true;
            } else {
              realIds.add(id);
            }
          }
          if (movedProxies) {
            setState(() {});
            _flushReadyProxies();
          }
          if (realIds.isNotEmpty) {
            _gesture({
              'kind': 'translateSelection',
              'entityIds': realIds,
              'delta': [delta.dx, delta.dy],
            }, 'move selection');
          }
        }
        return;
      case _DragMode.opening:
        final current = _derived.openings
            .where((candidate) => candidate.id == opening)
            .firstOrNull;
        if (opening == null || openingU == null || current == null) return;
        final host = _walls
            .where((w) => w.id == current.hostWallId)
            .firstOrNull;
        if (targetHost != null && targetHost != current.hostWallId) {
          final newId = _mintId();
          final code = _gesture({
            'kind': 'rehostOpening',
            'openingId': opening,
            'hostWallId': targetHost,
            'newId': newId,
            'u': openingU,
          }, 'move opening to wall');
          if (code == ok) setState(() => _selection.selectForDrag(newId));
        } else if (swingSide != null &&
            swingSide != current.opensToward &&
            from != null &&
            to != null &&
            host != null &&
            (to - from).distance > 0 &&
            (openingU - current.u!).abs() *
                    (host.end - host.start).distance *
                    _view.zoom <=
                5) {
          _gesture({
            'kind': 'setOpening',
            'openingId': opening,
            'opensToward': swingSide,
          }, 'change door swing');
        } else if (openingU != current.u) {
          _gesture({
            'kind': 'moveOpening',
            'openingId': opening,
            'u': openingU,
          }, 'move opening');
        }
        return;
      case _DragMode.openingResize:
        final current = _derived.openings
            .where((o) => o.id == opening)
            .firstOrNull;
        if (opening != null &&
            openingResize != null &&
            current != null &&
            (openingResize.$1 != current.u ||
                openingResize.$2 != current.widthMm)) {
          _gesture({
            'kind': 'setOpening',
            'openingId': opening,
            'u': openingResize.$1,
            'widthMm': openingResize.$2,
          }, 'resize opening');
        }
        return;
      case _DragMode.openingSwing:
        final current = _derived.openings
            .where((o) => o.id == opening)
            .firstOrNull;
        if (opening != null &&
            swingSide != null &&
            swingSide != current?.opensToward) {
          _gesture({
            'kind': 'setOpening',
            'openingId': opening,
            'opensToward': swingSide,
          }, 'change door swing');
        }
        return;
      case _DragMode.endpoint:
        // `to` already carries the native winner; a refused query leaves the
        // gesture with no authoritative point, so it commits nothing.
        if (wall != null && from != null && to != null && to != from) {
          if (snapFailed) return;
          _moveEndpoint(wall, _dragIsStart, to);
        }
        return;
      case _DragMode.body:
        if (wall != null && from != null && to != null && to != from) {
          if (snapFailed) return;
          _moveWall(wall, from, to);
        }
        return;
      case _DragMode.draw:
        if (draft == null) {
          return;
        }
        _createWall(draft.$1, draft.$2);
    }
  }

  /// The endpoint that is NOT being dragged, which is what the axis snap for a
  /// dragged endpoint must measure against.
  Offset _opposite(String wallId, bool draggingStart) {
    final w = _walls.firstWhere((w) => w.id == wallId);
    return draggingStart ? w.end : w.start;
  }

  /// Live presentation preview for an armed furniture/appliance item under
  /// the cursor prior to clicking. Only measured catalog models show a scaled
  /// footprint; custom unmeasured models render an honest reticle instead of
  /// copying an edited instance or inventing a synthetic size.
  AssetPlacementPreview? get _assetPlacementPreview {
    if (_placing != 'asset' || _activePointer != null) return null;
    final choice = _assetChoice;
    final at = _hoverPlanMm;
    if (choice == null || at == null || !_finite(at)) return null;
    final pDims = choice.model.parametricDimensionsMm;
    final dims = choice.model.catalog?.dimensionsMm;
    final hasValidParametric = hasTrustworthyModelDimensions(pDims);
    final hasValidCatalog = hasTrustworthyModelDimensions(dims);
    final double? widthMm = hasValidParametric
        ? pDims![0]
        : hasValidCatalog
        ? dims![0].toDouble()
        : null;
    final double? depthMm = hasValidParametric
        ? pDims![1]
        : hasValidCatalog
        ? dims![1].toDouble()
        : null;
    return AssetPlacementPreview(
      centerMm: Offset(roundPositionMm(at.dx), roundPositionMm(at.dy)),
      widthMm: widthMm,
      depthMm: depthMm,
      name: choice.model.name,
      previewKey: choice.model.selectionKey,
    );
  }

  /// Live presentation preview for a door or window under the cursor before
  /// clicking a wall. Uses the exact same host lookup, projected `u`, and
  /// strict endpoint clearance rule as [_placeOpeningAt] so the preview never
  /// silently shifts or shrinks a placement that the core would refuse.
  double _defaultOpeningWidthMm(String kind, String mechanism) {
    if (kind != 'door') return 1200.0;
    if (mechanism == 'doorGarage') return 2500.0;
    return 900.0;
  }

  double _defaultOpeningHeightMm(String kind, String mechanism) {
    if (kind != 'door') return 1400.0;
    if (mechanism == 'doorGarage') return 2150.0;
    return 2100.0;
  }

  OpeningPlacementPreview? _computeOpeningPlacementPreview(Offset at) {
    final kind = _placing;
    if (kind == null || (kind != 'door' && kind != 'window')) return null;
    final mechanism = kind == 'door' ? _doorMechanism : _windowMechanism;
    final defaultWidth = _defaultOpeningWidthMm(kind, mechanism);
    final hits = _hitsAt(at);
    final host = hits == null ? null : _openingHostIn(hits);
    if (host == null) {
      return OpeningPlacementPreview(
        kind: kind,
        mechanism: mechanism,
        cursorMm: at,
        widthMm: defaultWidth,
      );
    }
    final ab = host.end - host.start;
    final len = ab.distance;
    if (len < 1.0) {
      return OpeningPlacementPreview(
        kind: kind,
        mechanism: mechanism,
        cursorMm: at,
        widthMm: defaultWidth,
      );
    }
    final dir = ab / len;
    final u =
        (((at - host.start).dx * ab.dx + (at - host.start).dy * ab.dy) /
                (len * len))
            .clamp(0.0, 1.0);
    final centerDist = u * len;
    final half = defaultWidth / 2;
    final fits = centerDist - half > 0.0 && centerDist + half < len;
    final blockedReason = len <= defaultWidth
        ? 'Wall too short for ${kind == 'door' ? 'door' : 'window'}'
        : 'Too close to wall end';
    final displayStart = host.start + dir * (centerDist - half).clamp(0.0, len);
    final displayEnd = host.start + dir * (centerDist + half).clamp(0.0, len);
    return OpeningPlacementPreview(
      kind: kind,
      mechanism: mechanism,
      cursorMm: at,
      widthMm: defaultWidth,
      startMm: displayStart,
      endMm: displayEnd,
      thicknessMm: host.thicknessMm,
      fits: fits,
      blockedReason: fits ? null : blockedReason,
    );
  }

  /// Whether `at` is over a wall that can host the opening being placed.
  bool _openingHostUnder(Offset? at) {
    if (at == null || (_placing != 'door' && _placing != 'window')) {
      return false;
    }
    final hits = _hitsAt(at);
    return hits != null && _openingHostIn(hits) != null;
  }

  Wall? _openingHostIn(List<_PlanHit> hits) {
    final host = hits.where((hit) => hit.kind == 'region').firstOrNull;
    return _walls.where((wall) => wall.id == host?.entityId).firstOrNull;
  }

  /// Places a door or window at the point on the wall nearest `at`.
  ///
  /// `u` is the parameter along the host's centre line, which is what R4.0.5
  /// stores — the click is projected onto the wall rather than used directly,
  /// so an opening always sits ON its host however imprecise the click was.
  bool _placeOpeningAt(Offset at) {
    final kind = _placing;
    if (kind == null) return false;
    final hits = _hitsAt(at);
    if (hits == null) return true;
    final best = _openingHostIn(hits);
    if (best == null) {
      setState(
        () => _setStatus('click on a wall to place a $kind', isError: true),
      );
      return true;
    }
    final ab = best.end - best.start;
    final len2 = ab.dx * ab.dx + ab.dy * ab.dy;
    final u = len2 == 0
        ? 0.5
        : (((at - best.start).dx * ab.dx + (at - best.start).dy * ab.dy) / len2)
              .clamp(0.0, 1.0);
    final mechanism = kind == 'door' ? _doorMechanism : _windowMechanism;
    _gesture({
      'kind': 'addOpening',
      'hostWallId': best.id,
      'opening': kind,
      'u': u,
      'widthMm': _defaultOpeningWidthMm(kind, mechanism),
      'heightMm': _defaultOpeningHeightMm(kind, mechanism),
      'sillMm': kind == 'door' ? 0.0 : 900.0,
      'mechanism': mechanism,
    }, 'place $kind');
    setState(() {
      _placing = null;
      _openingPlacementPreview = null;
      _hoverOnOpeningHost = false;
    });
    return true;
  }

  /// Cycles native-ranked entity IDs without reimplementing geometry ranking.
  void _selectAt(Offset at, Offset logicalPosition) {
    final hits = _hitsAt(at);
    if (hits == null) return;
    _clickSelect(hits.map((hit) => hit.entityId), logicalPosition);
  }

  /// A selection click on ranked [ids]; shared by the plan and the 3D view.
  void _clickSelect(Iterable<String> ids, Offset logicalPosition) {
    setState(() {
      _selection.click(ids, logicalPosition, _selectionContext);
      if (_selection.ids.isNotEmpty) _showSelectionInspector();
      _setStatus(
        _selection.ids.isEmpty
            ? 'nothing selected'
            : _selected == null
            ? '${_selection.ids.length} selected; no primary'
            : _joins.containsKey(_selected)
            ? 'selected a joined corner'
            : _derived.openings.any((opening) => opening.id == _selected)
            ? 'selected an opening'
            : _activeAssets.any((asset) => asset.id == _selected)
            ? 'selected a model footprint'
            : _derived.construction.any(
                (item) => item.kind == 'staircase' && item.id == _selected,
              )
            ? 'selected stairs'
            : '${_selection.ids.length} selected; primary wall',
        isError: false,
      );
    });
  }

  /// A click in the 3D view selects what it hit, switching to that entity's
  /// level when needed; a double click also centres the plan on the hit.
  void _pickIn3d(ScenePick pick) {
    // A plan gesture in flight owns selection until it finishes.
    if (_activePointer != null || !_acceptAssetPose()) return;
    final id = pick.entityId, level = pick.levelId;
    if (id != null && level != null && level != _levelId) {
      _activateLevel(level);
      if (_levelId != level) return; // The switch was refused.
    }
    _clickSelect(id == null ? const [] : [id], pick.position);
    final at = pick.planMm;
    if (pick.open && at != null && _viewMode != '3d' && !_canvasSize.isEmpty) {
      setState(() {
        _pendingCenterPlanMm = at;
        _applyView(
          _view.pan(_canvasSize.center(Offset.zero) - _view.toScreen(at)),
        );
      });
    }
  }

  void _createWall(Offset from, Offset to) {
    final levelId = _levelId;
    if (levelId == null) return;
    // Through the GESTURE call, not a hand-built batch. Drawing a wall across
    // another splits it, the split lands in the same batch, and the openings
    // on the crossed wall are remapped or the whole edit is refused. Building
    // the operations here would silently skip all of that.
    // `heightMm` is deliberately OMITTED: R2.1 has the gesture resolve the
    // active level's CURRENT `defaultWallHeightMm` at commit time, so a
    // level with a non-default wall height draws walls at that height
    // without this client tracking it. An explicit height override would
    // still win if a future control ever supplies one.
    _gesture({
      'kind': 'addWall',
      'levelId': levelId,
      'start': [from.dx, from.dy],
      'end': [to.dx, to.dy],
      'thicknessMm': 200.0,
    }, 'draw wall');
  }

  /// Advances (or starts) the Walls chain tool for one completed gesture —
  /// either a classified drag or an unclassified click — per R6.5.10/R3.1.1.
  void _finishChainGesture(
    bool classified,
    Offset? from,
    Offset? to,
    bool snapFailed,
    Duration timeStamp,
    Offset logicalPosition,
  ) {
    if (classified) {
      _lastChainClickTime = null;
      _lastChainClickScreen = null;
      if (snapFailed ||
          from == null ||
          to == null ||
          !_finite(from) ||
          !_finite(to) ||
          from == to) {
        return; // Cancelled/degenerate/failed-snap drag: anchor unmoved.
      }
      _createChainSegment(from, to);
      return;
    }

    // R6.5.1/R6.5.10: an unclassified release is a click. The first click of
    // a chain establishes the anchor with zero operations; every later click
    // completes a segment from that fixed anchor. A double-click's second
    // click is a finish event, not a zero-length segment.
    final lastTime = _lastChainClickTime;
    final lastScreen = _lastChainClickScreen;
    final isDoubleClick =
        lastTime != null &&
        lastScreen != null &&
        (timeStamp - lastTime) <= kDoubleTapTimeout &&
        (logicalPosition - lastScreen).distance <= kDoubleTapSlop;
    _lastChainClickTime = timeStamp;
    _lastChainClickScreen = logicalPosition;
    if (isDoubleClick) {
      _lastChainClickTime = null;
      _lastChainClickScreen = null;
      _finishChain();
      return;
    }

    final raw = to ?? from;
    if (raw == null || !_finite(raw)) return;
    final anchor = _chain.anchor;
    if (anchor == null) {
      // No previousDirection yet: this click IS the chain's first anchor.
      final result = _queryNativeSnap(raw);
      if (result == null) return; // Native failure surfaced; suppress start.
      if (!_finite(result.point)) return;
      setState(() {
        _chain.start(result.point);
        _snapPreview = !result.snapped
            ? null
            : _SnapPreview(result.point, result.guide);
      });
      return;
    }
    final result = _queryNativeSnap(
      raw,
      anchorMm: anchor,
      previousDirectionMm: _chain.previousDirection,
      previousSegmentMm: _chain.previousSegment,
    );
    if (result == null) return; // Native failure surfaced; suppress commit.
    if (!_finite(result.point) || result.point == anchor) {
      return; // No zero-length click-click segment.
    }
    _createChainSegment(anchor, result.point);
  }

  /// Sends one chain segment through the ordinary `addWall` gesture (the
  /// same batch/undo boundary as splits/joins it triggers). The chain only
  /// advances past the accepted endpoint on success — a rejected segment
  /// must not move the anchor or `previousDirection` (R6.5.10). A first
  /// segment reached via a drag (no prior click establishing an anchor)
  /// initializes the chain's start from its actual snapped `from` first, so
  /// `previousDirection` is set rather than staying null.
  void _createChainSegment(Offset from, Offset to) {
    final levelId = _levelId;
    if (levelId == null) return;
    final code = _gesture({
      'kind': 'addWall',
      'levelId': levelId,
      'start': [from.dx, from.dy],
      'end': [to.dx, to.dy],
      'thicknessMm': 200.0,
    }, 'chain wall segment');
    if (code == ok) {
      setState(() {
        if (_chain.anchor == null) _chain.start(from);
        _chain.accept(to);
        _snapPreview = null;
        _chainHoverAt = null;
      });
    }
  }

  void _deleteSelected() {
    final id = _selected;
    if (id != null && _pendingMeasuredProxies.containsKey(id)) {
      setState(() {
        final removed = _pendingMeasuredProxies.remove(id);
        if (_poseAssetId == id) {
          _poseAssetId = null;
          _poseInitial = null;
          _poseDraft = null;
        }
        _selection.clear();
        if (removed != null) {
          _assetHydration.detachInstance(id, cancelIfOrphaned: true);
          _setStatus('Removed ${removed.name}', isError: false);
        }
      });
      return;
    }
    if (_activeAssets.any((a) => a.id == id)) {
      _assetMutation({'kind': 'delete', 'instanceId': id}, 'Delete model');
      return;
    }
    if (_derived.openings.any((opening) => opening.id == id)) {
      _gesture({'kind': 'deleteOpening', 'openingId': id}, 'delete opening');
      return;
    }
    if (_derived.construction.any(
      (item) => item.kind == 'staircase' && item.id == id,
    )) {
      _livePropertyEdits.cancel();
      _gesture({'kind': 'deleteStaircase', 'staircaseId': id}, 'delete stairs');
      return;
    }
    if (_joins.containsKey(id)) {
      setState(
        () => _setStatus(
          'Select a wall to delete it; a joined corner is not a wall.',
          isError: true,
        ),
      );
      return;
    }
    if (id == null) {
      _setStatus(
        _selection.ids.isEmpty ? 'nothing selected' : 'no primary selected',
        isError: true,
      );
      setState(() {});
      return;
    }
    // Deleting a wall drops its join memberships and cascades its openings
    // (R3.1.8); a bare deleteEntity would leave both dangling.
    _gesture({'kind': 'deleteWall', 'wallId': id}, 'delete wall');
  }

  /// Captures the selected models for pasting (issue 0113).
  ///
  /// Only assets are captured: a selection that also holds walls, openings or
  /// room faces contributes its models alone, and one without a model is
  /// inert with a message. Cut captures and deletes in ONE native batch, so a
  /// refusal leaves the document and the clipboard unchanged; the anchor is
  /// the selection's primary when it is part of the captured set.
  void _copySelection({required bool cut}) {
    final selected = _selection.ids;
    final assets = _activeAssets
        .where(
          (a) =>
              selected.contains(a.id) &&
              !_pendingMeasuredProxies.containsKey(a.id),
        )
        .toList();
    if (assets.isEmpty) {
      setState(
        () => _setStatus(
          cut ? 'Select a model to cut' : 'Select a model to copy',
          isError: true,
        ),
      );
      return;
    }
    final primary = _selected;
    final anchor = assets.any((a) => a.id == primary)
        ? primary!
        : assets.first.id;
    final result = _assetMutation({
      'kind': cut ? 'cut' : 'copy',
      'instanceIds': [for (final a in assets) a.id],
      'referenceId': anchor,
    }, cut ? 'Cut model' : 'Copy model') as Map<String, Object?>?;
    if (result == null) return;
    final count = result['clipboardCount'] as int? ?? assets.length;
    final label = count == 1 ? '1 model' : '$count models';
    setState(
      () => _setStatus(cut ? 'Cut $label' : 'Copied $label', isError: false),
    );
  }

  /// Creates the clipboard's instances on the ACTIVE level, anchored at the
  /// pointer (issue 0113).
  ///
  /// The menu supplies its own point; a shortcut uses the last canvas-hover
  /// position, falling back to the canvas centre. The native core refuses
  /// whole when the clipboard is empty, the level is gone or any captured
  /// model's bytes are no longer embedded. Selection follows the new anchor.
  void _pasteClipboard({Offset? at}) {
    if (_clipboardCount == 0) {
      setState(() => _setStatus('The clipboard is empty', isError: true));
      return;
    }
    final levelId = _levelId;
    if (levelId == null) return;
    final target = at ?? _hoverPlanMm ?? _viewportCentreMm;
    if (target == null) return;
    final response = _assetMutation({
      'kind': 'paste',
      'levelId': levelId,
      // Whole-millimetre placement resolution (roundPositionMm).
      'positionMm': [roundPositionMm(target.dx), roundPositionMm(target.dy)],
    }, 'Paste') as Map<String, Object?>?;
    if (response == null) return;
    final id = response['instanceId'] as String?;
    if (id == null) return;
    final count = response['clipboardCount'] as int? ?? _clipboardCount;
    final label = count == 1 ? '1 model' : '$count models';
    _showSelectionInspector();
    setState(() {
      _selection.selectForDrag(id);
      _setStatus('Pasted $label', isError: false);
    });
  }

  /// The plan-space point at the centre of the canvas, the paste fallback.
  Offset? get _viewportCentreMm => _canvasSize.isEmpty
      ? null
      : _view.toPlan(Offset(_canvasSize.width / 2, _canvasSize.height / 2));

  /// Moves one endpoint of a wall.
  ///
  /// R3.4.2 makes this move the whole JOIN NODE when the endpoint is joined —
  /// every member endpoint travels together in one batch, because moving only
  /// this wall's end would tear the corner apart and leave a join whose
  /// members disagree.
  void _moveEndpoint(String wallId, bool isStart, Offset to) {
    _gesture({
      'kind': 'moveWall',
      'wallId': wallId,
      if (isStart) 'start': [to.dx, to.dy] else 'end': [to.dx, to.dy],
    }, 'drag endpoint');
  }

  /// Translates a wall, carrying both of its nodes.
  void _moveWall(String wallId, Offset from, Offset to) {
    final w = _walls.firstWhere((w) => w.id == wallId);
    final d = to - from;
    _gesture({
      'kind': 'moveWall',
      'wallId': wallId,
      'start': [w.start.dx + d.dx, w.start.dy + d.dy],
      'end': [w.end.dx + d.dx, w.end.dy + d.dy],
    }, 'move wall');
  }

  /// Sends one gesture and refreshes.
  /// One row per room face, each with the name the core resolved and a button
  /// that sets it.
  ///
  /// Rooms are listed by FACE rather than by record because that is what a
  /// person points at: they want to name the room they can see. What happens
  /// underneath differs — a face with no record needs one created, a face with
  /// one needs it updated — and [`_nameRoom`] asks the core for the right
  /// command rather than deciding here.
  Future<void> _openPropertyRoomInventory(
    String roomId,
    String roomName,
  ) async {
    final client = _propertyPlannerClient;
    final session = _accountSession;
    final planId = _hostedPlan?.id;
    final levelId = _levelId;
    final propertyContextRevision = _propertyContextChanges.value;
    final accountSessionRevision = _accountSessionChanges.value;
    if (client == null ||
        session == null ||
        planId == null ||
        levelId == null) {
      return;
    }
    bool isCurrent() =>
        mounted &&
        identical(_accountSession, session) &&
        _accountSessionChanges.value == accountSessionRevision &&
        _propertyContextChanges.value == propertyContextRevision &&
        _hostedPlan?.id == planId &&
        !_dirty &&
        _levelId == levelId &&
        _derived.roomRecords.any(
          (record) => record.id == roomId && record.isAssociated,
        );
    await showDialog<void>(
      context: context,
      builder: (_) => PropertyRoomInventoryDialog(
        client: client,
        session: session,
        planId: planId,
        roomId: roomId,
        roomName: roomName,
        readOnly: !_canEditHostedAssociations,
        isContextCurrent: isCurrent,
        sessionChanges: _accountSessionChanges,
        contextChanges: _propertyContextChanges,
      ),
    );
    _assetItemController.invalidatePlanContext();
  }

  bool get _canShowAssetItemCard =>
      _propertyPlannerClient != null &&
      _accountSession != null &&
      _hostedPlan != null &&
      _activePlanPropertyId != null;

  bool get _canEditHostedAssociations =>
      !_isLiveSyncActive && !_hostedReloadInFlight;

  Future<void> _openAssetItemLinkPicker(AssetFootprint asset) async {
    if (!_canEditHostedAssociations) return;
    final client = _propertyPlannerClient;
    final session = _accountSession;
    final planId = _hostedPlan?.id;
    final levelId = _levelId;
    final propertyContextRevision = _propertyContextChanges.value;
    final accountSessionRevision = _accountSessionChanges.value;
    if (client == null ||
        session == null ||
        planId == null ||
        _activePlanPropertyId == null) {
      return;
    }
    await _assetItemController.ensurePlanContext(
      client: client,
      session: session,
      planId: planId,
    );
    if (!mounted ||
        !_canEditHostedAssociations ||
        !identical(_accountSession, session) ||
        _hostedPlan?.id != planId ||
        _accountSessionChanges.value != accountSessionRevision) {
      return;
    }
    final roomHint = _assetItemController.enclosingRoomLocation(
      asset,
      _derived.rooms,
    );
    final currentCard = _assetItemController.cardFor(asset.id);
    bool isCurrent() =>
        mounted &&
        _canEditHostedAssociations &&
        identical(_accountSession, session) &&
        _accountSessionChanges.value == accountSessionRevision &&
        _propertyContextChanges.value == propertyContextRevision &&
        _hostedPlan?.id == planId &&
        _levelId == levelId;
    final picked = await showAssetItemLinkPickerDialog(
      context,
      client: client,
      session: session,
      planId: planId,
      assetName: asset.name,
      preferredLocationId: roomHint.locationId,
      preferredLocationName: roomHint.locationName,
      currentItemId: currentCard?.itemId,
      isContextCurrent: isCurrent,
      sessionChanges: _accountSessionChanges,
      contextChanges: _propertyContextChanges,
    );
    if (picked == null || !isCurrent()) return;
    await _assetItemController.linkAsset(
      client: client,
      session: session,
      planId: planId,
      assetInstanceId: asset.id,
      item: picked,
    );
  }

  Widget? _buildSelectedAssetItemCard(AssetFootprint asset) {
    if (!_canShowAssetItemCard ||
        _pendingMeasuredProxies.containsKey(asset.id)) {
      return null;
    }
    final client = _propertyPlannerClient!;
    final session = _accountSession!;
    final planId = _hostedPlan!.id;
    _assetItemController.ensureAssetLoaded(
      client: client,
      session: session,
      planId: planId,
      assetInstanceId: asset.id,
    );
    return ListenableBuilder(
      listenable: _assetItemController,
      builder: (context, _) => HomeHeroAssetItemCard(
        card: _assetItemController.cardFor(asset.id),
        loading: _assetItemController.isLoading(asset.id),
        working: _assetItemController.isWorking(asset.id),
        error: _assetItemController.errorFor(asset.id),
        onOpenItem: (item) async {
          await _assetItemController.openItem(
            client: client,
            assetInstanceId: asset.id,
            item: item,
          );
        },
        onLink: _canEditHostedAssociations
            ? () => _openAssetItemLinkPicker(asset)
            : null,
        onUnlink: _canEditHostedAssociations
            ? () {
                if (!_canEditHostedAssociations) return;
                unawaited(
                  _assetItemController.unlinkAsset(
                    client: client,
                    session: session,
                    planId: planId,
                    assetInstanceId: asset.id,
                  ),
                );
              }
            : null,
        onRetry: () => _assetItemController.loadAssetCard(
          client: client,
          session: session,
          planId: planId,
          assetInstanceId: asset.id,
        ),
      ),
    );
  }

  Widget? _build3dAssetItemOverlay() {
    if (!_canShowAssetItemCard) return null;
    final selectedAsset = _activeAssets
        .where((a) => a.id == _selected)
        .firstOrNull;
    if (selectedAsset == null ||
        _pendingMeasuredProxies.containsKey(selectedAsset.id)) {
      return null;
    }
    final client = _propertyPlannerClient!;
    final session = _accountSession!;
    final planId = _hostedPlan!.id;
    _assetItemController.ensureAssetLoaded(
      client: client,
      session: session,
      planId: planId,
      assetInstanceId: selectedAsset.id,
    );
    return ListenableBuilder(
      listenable: _assetItemController,
      builder: (context, _) {
        final card = _assetItemController.cardFor(selectedAsset.id);
        if (card == null || !card.linked) return const SizedBox.shrink();
        return HomeHero3dAssetPill(
          card: card,
          onOpenItem: (item) async {
            await _assetItemController.openItem(
              client: client,
              assetInstanceId: selectedAsset.id,
              item: item,
            );
          },
          onInspect: () {
            setState(() {
              _inspectorPinned = true;
              _showSelectionInspector();
            });
          },
        );
      },
    );
  }

  List<Widget> _roomPanel(ThemeData theme) {
    if (_derived.rooms.isEmpty) return const [];
    final homeless = _derived.roomRecords
        .where((r) => r.status != 'associated' && r.status != 'superseded')
        .length;
    return [
      const SizedBox(height: 8),
      for (var i = 0; i < _derived.rooms.length; i++)
        Padding(
          key: ValueKey('room-row-$i'),
          padding: const EdgeInsets.symmetric(vertical: 2),
          child: Row(
            children: [
              Expanded(
                child: Text(
                  _derived.rooms[i].label ?? 'Unnamed room',
                  style: _derived.rooms[i].label == null
                      ? theme.textTheme.bodySmall
                      : theme.textTheme.bodyMedium,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              Text(
                _userConfig.unitSystem.area(
                  _derived.rooms[i].areaMm2,
                  metricText: _derived.rooms[i].displayAreaM2,
                ),
                style: theme.textTheme.bodySmall,
              ),
              IconButton(
                key: ValueKey('focus-room-$i'),
                tooltip: 'Focus room',
                style: IconButton.styleFrom(
                  tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                  minimumSize: const Size(28, 28),
                  padding: EdgeInsets.zero,
                ),
                icon: const Icon(Icons.center_focus_strong_outlined, size: 18),
                onPressed: () => _focusRoomInView(_derived.rooms[i]),
              ),
              IconButton(
                key: ValueKey('name-room-$i'),
                tooltip: _derived.rooms[i].recordId == null
                    ? 'Name this room'
                    : 'Rename this room',
                style: IconButton.styleFrom(
                  tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                  minimumSize: const Size(28, 28),
                  padding: EdgeInsets.zero,
                ),
                icon: const Icon(Icons.label_outline, size: 18),
                onPressed: () => _nameRoom(_derived.rooms[i]),
              ),
              IconButton(
                key: ValueKey('paint-room-$i'),
                tooltip: _derived.rooms[i].recordId == null
                    ? 'Name this room to paint its walls'
                    : 'Paint walls',
                style: IconButton.styleFrom(
                  tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                  minimumSize: const Size(28, 28),
                  padding: EdgeInsets.zero,
                ),
                icon: const Icon(Icons.format_paint_outlined, size: 18),
                onPressed: _derived.rooms[i].recordId == null
                    ? null
                    : () => _paintRoom(_derived.rooms[i]),
              ),
              IconButton(
                key: ValueKey('floor-finish-room-$i'),
                tooltip: _derived.rooms[i].recordId == null
                    ? 'Name this room to choose floor finish'
                    : 'Floor finish',
                style: IconButton.styleFrom(
                  tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                  minimumSize: const Size(28, 28),
                  padding: EdgeInsets.zero,
                ),
                icon: const Icon(Icons.grid_view_outlined, size: 18),
                onPressed: _derived.rooms[i].recordId == null
                    ? null
                    : () => _setRoomFloorFinish(_derived.rooms[i]),
              ),
              if (_propertyPlannerClient != null &&
                  _hostedPlan != null &&
                  _derived.rooms[i].recordId != null &&
                  _derived.roomRecords.any(
                    (record) =>
                        record.id == _derived.rooms[i].recordId &&
                        record.isAssociated &&
                        record.name != null &&
                        record.name!.trim().isNotEmpty,
                  ))
                IconButton(
                  key: ValueKey('room-homehero-${_derived.rooms[i].recordId}'),
                  tooltip: _dirty
                      ? 'Save the online plan before linking inventory'
                      : 'HomeHero inventory and location link',
                  icon: const Icon(Icons.inventory_2_outlined, size: 18),
                  onPressed: _dirty || _accountSession == null
                      ? null
                      : () => _openPropertyRoomInventory(
                          _derived.rooms[i].recordId!,
                          _derived.rooms[i].label ?? 'Room',
                        ),
                ),
            ],
          ),
        ),
      if (homeless > 0)
        Padding(
          padding: const EdgeInsets.only(top: 4),
          child: Text(
            '$homeless room record(s) seed no face on this level.',
            style: theme.textTheme.bodySmall,
          ),
        ),
      const Divider(height: 20),
      PlanViewPresetSection(
        header: Text('2D Layers', style: theme.textTheme.titleSmall),
        config: _viewConfig,
        onChanged: (next) => setState(() => _viewConfig = next),
      ),
      const SizedBox(height: 6),
      Wrap(
        spacing: 6,
        runSpacing: 6,
        children: [
          for (final (layerKey, label) in const [
            ('furniture', 'Furniture'),
            ('lighting', 'Lighting'),
            ('electrical', 'Electrical'),
          ])
            FilterChip(
              key: ValueKey('layer-toggle-$layerKey'),
              label: Text(label),
              selected: _visibleLayers.contains(layerKey),
              onSelected: (on) {
                setState(() {
                  if (on) {
                    _visibleLayers.add(layerKey);
                  } else {
                    _visibleLayers.remove(layerKey);
                  }
                });
              },
            ),
          FilterChip(
            key: const ValueKey('toggle-clearances'),
            label: const Text('Clearances'),
            selected: _showClearances,
            onSelected: (on) {
              setState(() {
                _showClearances = on;
                _clearanceCacheKey = null;
                _clearanceCacheResult = null;
              });
            },
          ),
        ],
      ),
    ];
  }

  List<Widget> _staircasePanel(ThemeData theme) => [
    const Divider(height: 24),
    Text('Stairs', style: theme.textTheme.titleSmall),
    if (_derived.construction.every((item) => item.kind != 'staircase'))
      const Padding(
        padding: EdgeInsets.symmetric(vertical: 8),
        child: Text('Use Stairs to draw down to the level below.'),
      ),
    for (final item in _derived.construction.where(
      (item) => item.kind == 'staircase',
    ))
      ExpansionTile(
        // Expansion stores a bool; the inspector and text scrollables store
        // doubles. Separate PageStorage paths prevent their values colliding.
        key: PageStorageKey('stair-card-${item.id}'),
        initiallyExpanded: _expandedStaircaseId == item.id,
        maintainState: true,
        childrenPadding: const EdgeInsets.symmetric(vertical: 8),
        leading: const Icon(Icons.stairs),
        title: Text(item.name),
        subtitle: Text(item.direction),
        onExpansionChanged: (expanded) =>
            setState(() => _expandedStaircaseId = expanded ? item.id : null),
        children: [
          if (item.staircase != null)
            StaircasePropertiesForm(
              key: ValueKey('stair-properties-$_handle-$_levelId-${item.id}'),
              name: item.name,
              properties: item.staircase!,
              revision: _documentRevision,
              units: _userConfig.unitSystem,
              enabled: !_fileActionPending,
              liveEdits: _livePropertyEdits,
              onChanged: (changes) =>
                  _gesture({
                    'kind': 'setStaircase',
                    'staircaseId': item.id,
                    ...changes,
                  }, 'edit staircase') ==
                  ok,
            ),
          Align(
            alignment: Alignment.centerRight,
            child: Tooltip(
              message: 'Remove stairs; keep the independent floor opening',
              child: TextButton.icon(
                icon: const Icon(Icons.delete_outline, size: 18),
                label: const Text('Remove stairs'),
                onPressed: () {
                  _livePropertyEdits.cancel();
                  _gesture({
                    'kind': 'deleteStaircase',
                    'staircaseId': item.id,
                  }, 'remove staircase');
                },
              ),
            ),
          ),
        ],
      ),
  ];

  /// Names or renames one room face.
  ///
  /// ED-0101 in one method. The editor decides only what the USER is trying to
  /// do — name the room they clicked — and sends a gesture. Which of the three
  /// R5.2.2 commands that becomes follows from whether the face already has an
  /// effective record, and the core owns everything after that: whether the
  /// supplied seed is strictly inside, which record wins a tie-break, what
  /// status each one ends up with. Even the SEED comes from the core, as the
  /// face's `seedCandidateMm`; picking a point here would be a containment
  /// test in the view, and it would put a record in a wall the first time
  /// someone named an L-shaped room.
  Future<void> _nameRoom(Ring room) async {
    final levelId = _levelId;
    if (levelId == null) return;
    final existing = room.recordId;
    final name = await _askForRoomName(
      existing == null ? '' : (room.label == 'Room' ? '' : room.label ?? ''),
      isNew: existing == null,
    );
    if (!mounted || name == null) return;

    if (existing != null) {
      _gesture({
        'kind': 'setRoom',
        'roomId': existing,
        'name': name,
      }, 'rename room');
      return;
    }
    final seed = room.seedCandidateMm;
    if (seed == null) {
      setState(
        () => _setStatus('that room has no interior to seed', isError: true),
      );
      return;
    }
    _gesture({
      'kind': 'addRoom',
      'levelId': levelId,
      'seed': [seed.dx, seed.dy],
      'name': name,
    }, 'name room');
  }

  /// Asks for a room name. Returns null when cancelled, which is not the same
  /// as returning the empty string: the empty string is a legal name.
  Future<String?> _askForRoomName(String initial, {required bool isNew}) {
    final controller = TextEditingController(text: initial);
    return showDialog<String>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(isNew ? 'Name this room' : 'Rename this room'),
        content: TextField(
          key: const ValueKey('room-name-field'),
          controller: controller,
          autofocus: true,
          decoration: const InputDecoration(labelText: 'Room name'),
          onSubmitted: (value) => Navigator.pop(context, value),
        ),
        actions: [
          TextButton(
            key: const ValueKey('room-name-cancel'),
            onPressed: () => Navigator.pop(context),
            child: const Text('Cancel'),
          ),
          FilledButton(
            key: const ValueKey('room-name-save'),
            onPressed: () => Navigator.pop(context, controller.text),
            child: const Text('Save'),
          ),
        ],
      ),
    );
  }

  int _gesture(Map<String, Object?> request, String what) {
    if (_blockEditWhileLiveSyncing()) return rejected;
    if (!_acceptAssetPose()) return invalidArgument;
    final bridge = _bridge;
    if (bridge == null || _handle == 0) return invalidArgument;
    try {
      final code = bridge.edit(_handle, jsonEncode(request)).code;
      if (code == ok) {
        _setStatus('$what accepted', isError: false);
      } else {
        final detail = _readableError(_lastError(bridge));
        const levelDeletionPrefix =
            'command rejected: level deletion rejected: ';
        if (request['kind'] == 'deleteLevel' &&
            code == rejected &&
            detail.startsWith(levelDeletionPrefix)) {
          final reason = detail
              .substring(levelDeletionPrefix.length)
              .replaceFirst(RegExp(r'^level '), '');
          _setStatus('Cannot delete level: $reason', isError: true);
        } else {
          _setStatus(
            '$what refused: ${_describe(code)} — $detail',
            isError: true,
          );
        }
      }
      return code;
    } finally {
      _refresh();
    }
  }

  Future<void> _alignActiveLevel() async {
    final bridge = _bridge;
    final activeId = _levelId;
    if (bridge == null || activeId == null || _levels.length < 2) return;
    final movingInfo = _levels.where((l) => l.id == activeId).firstOrNull;
    if (movingInfo == null) return;
    final refInfos = _levels.where((l) => l.id != activeId).toList();
    if (refInfos.isEmpty) return;

    // Default reference to the floor directly below (or nearest by elevation).
    refInfos.sort((a, b) {
      final aBelow = a.elevationMm < movingInfo.elevationMm;
      final bBelow = b.elevationMm < movingInfo.elevationMm;
      if (aBelow != bBelow) return aBelow ? -1 : 1;
      return (a.elevationMm - movingInfo.elevationMm).abs().compareTo(
        (b.elevationMm - movingInfo.elevationMm).abs(),
      );
    });
    final movingOpt = AlignFloorLevelOption(
      id: movingInfo.id,
      name: movingInfo.name,
      elevationMm: movingInfo.elevationMm,
      walls: _wallsByLevel[movingInfo.id] ?? const [],
    );
    final refOpts = [
      for (final info in refInfos)
        AlignFloorLevelOption(
          id: info.id,
          name: info.name,
          elevationMm: info.elevationMm,
          walls: _wallsByLevel[info.id] ?? const [],
        ),
    ];

    // Snapshot handle, document identity, and revision so preview, Apply, and
    // visibility restoration never act on a stale or replaced plan.
    final openedHandle = _handle;
    final openedDocumentId = _documentId;
    final openedRevision = _documentRevision;
    bool isSamePlan() =>
        mounted &&
        _bridge == bridge &&
        _handle == openedHandle &&
        _documentId == openedDocumentId;
    bool isSameDocumentRevision() =>
        isSamePlan() &&
        _documentRevision == openedRevision &&
        _levelId == activeId;

    // Ghost the selected reference floor while the alignment dialog is open,
    // restoring prior visibility cleanly if cancelled or switched.
    final priorVis = <String, LevelVisibility>{};
    String? ghostedRefId;
    void ghostReference(String refId) {
      if (!isSamePlan() || ghostedRefId == refId) return;
      if (ghostedRefId != null && priorVis.containsKey(ghostedRefId)) {
        _setLevelVisibility(ghostedRefId!, priorVis[ghostedRefId!]!);
      }
      priorVis.putIfAbsent(
        refId,
        () => _levelView.visibility[refId] ?? LevelVisibility.hidden,
      );
      _setLevelVisibility(refId, LevelVisibility.ghosted);
      ghostedRefId = refId;
    }

    ghostReference(refOpts.first.id);
    Map<String, Object?>? req;
    try {
      req = await showDialog<Map<String, Object?>>(
        context: context,
        builder: (_) => AlignFloorDialog(
          movingLevel: movingOpt,
          referenceLevels: refOpts,
          initialReferenceId: refOpts.first.id,
          previewBuilder: (r) => isSameDocumentRevision()
              ? queryAlignLevelPreview(bridge, openedHandle, r)
              : null,
          onReferenceChanged: ghostReference,
        ),
      );
    } finally {
      if (isSamePlan()) {
        for (final entry in priorVis.entries) {
          if (_levelView.visibility.containsKey(entry.key) &&
              entry.key != _levelId) {
            _setLevelVisibility(entry.key, entry.value);
          }
        }
      }
    }
    if (req == null || !mounted) return;
    if (!isSameDocumentRevision()) {
      _setStatus(
        'Align floor cancelled: plan changed while dialog was open',
        isError: true,
      );
      return;
    }
    _gesture({'kind': 'alignLevel', 'request': req}, 'Align floor');
  }

  Widget _controls(BuildContext context) {
    final selectedAsset = _activeAssets
        .where((a) => a.id == _selected)
        .firstOrNull;
    final theme = Theme.of(context);
    final flags = _levelView.visibility;
    final selected = _walls.where((wall) => wall.id == _selected).firstOrNull;
    final selectedWalls = _walls
        .where((wall) => _selection.ids.contains(wall.id))
        .toList();
    final bulkWalls =
        selectedWalls.length > 1 &&
        selectedWalls.length == _selection.ids.length;
    final selectedOpening = _derived.openings
        .where((o) => o.id == _selected)
        .firstOrNull;
    final selectedStair = _derived.construction
        .where((item) => item.kind == 'staircase' && item.id == _selected)
        .firstOrNull;
    final floorPanel = ListView(
      key: const PageStorageKey('floor-inspector'),
      padding: const EdgeInsets.all(16),
      children: [
        Row(
          children: [
            Text('Level', style: theme.textTheme.titleSmall),
            const Spacer(),
            if (_levels.length >= 2)
              IconButton(
                key: const ValueKey('align-active-level-button'),
                onPressed: _alignActiveLevel,
                icon: const Icon(Icons.align_horizontal_center, size: 18),
                tooltip: 'Align floor with another storey',
              ),
            IconButton(
              onPressed: _addLevel,
              icon: const Icon(Icons.add, size: 18),
              tooltip: 'Add a storey above',
            ),
          ],
        ),
        // The level rows are DRAGGABLE (issue 0115): the panel presents the
        // document-carried list order, and a drag submits one whole-list
        // `orderLevels` gesture. Everything else here keeps its proven
        // shape — a plain list rather than radios for the active level, and
        // the tier/visibility menus below. The nested shrink-wrap list is
        // non-scrolling (its parent ListView owns the scroll), and the drag
        // only starts from the explicit handle so taps stay activation.
        ReorderableListView(
          shrinkWrap: true,
          buildDefaultDragHandles: false,
          physics: const NeverScrollableScrollPhysics(),
          padding: EdgeInsets.zero,
          header: const Text(
            'Drag the handle to reorder floors',
            style: TextStyle(fontSize: 11, height: 1.5),
          ),
          onReorderItem: _reorderLevels,
          children: [
            // A plain list rather than radios: `RadioListTile`'s group API is
            // deprecated in this Flutter, and a selectable row says the same
            // thing without adopting a widget that is on its way out. The
            // PANEL lists the document-carried order; every elevation-based
            // behaviour keeps reading `_levels`.
            for (final level in _levelView.panelLevels)
              ListTile(
                key: ValueKey('level-${level.id}'),
                dense: true,
                contentPadding: EdgeInsets.zero,
                selected:
                    level.id == _levelId ||
                    _highlightedWarningIds.contains(level.id),
                selectedTileColor: _highlightedWarningIds.contains(level.id)
                    ? Colors.amber.shade200
                    : null,
                leading: Icon(
                  level.id == _levelId ? Icons.layers : Icons.layers_outlined,
                  size: 18,
                ),
                title: Text(level.name),
                subtitle: Text(
                  level.id == _levelId
                      ? 'Active'
                      : _visibilityLabel(flags[level.id]!),
                ),
                onTap: () => _activateLevel(level.id),
                trailing: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    ReorderableDragStartListener(
                      key: ValueKey('level-drag-${level.id}'),
                      // The row index in the panel's presentation order,
                      // which onReorder maps back through panelLevels.
                      index: _levelView.panelLevels.indexOf(level),
                      child: const Icon(Icons.drag_handle, size: 18),
                    ),
                    PopupMenuButton<String>(
                      key: ValueKey('level-options-${level.id}'),
                      tooltip: 'Edit options for ${level.name}',
                      icon: const Icon(Icons.more_vert, size: 18),
                      onSelected: (action) {
                        switch (action) {
                          case 'properties':
                            _editLevelProperties(level);
                            break;
                          case 'align':
                            _alignActiveLevel();
                            break;
                          case 'delete':
                            _deleteLevel(level.id);
                            break;
                        }
                      },
                      itemBuilder: (_) => [
                        PopupMenuItem(
                          key: ValueKey('edit-level-${level.id}'),
                          value: 'properties',
                          child: const Text('Edit properties'),
                        ),
                        if (level.id == _levelId && _levels.length >= 2)
                          const PopupMenuItem(
                            key: ValueKey('align-active-level-menu'),
                            value: 'align',
                            child: Text('Align floor'),
                          ),
                        if (level.id == _levelId) ...[
                          const PopupMenuDivider(),
                          const PopupMenuItem(
                            key: ValueKey('delete-active-level'),
                            value: 'delete',
                            child: Text('Delete floor'),
                          ),
                        ],
                      ],
                    ),
                    PopupMenuButton<LevelVisibility>(
                      key: ValueKey('level-visibility-${level.id}'),
                      tooltip: 'Visibility: ${level.name}',
                      enabled: level.id != _levelId,
                      initialValue: flags[level.id],
                      icon: Icon(switch (flags[level.id]!) {
                        LevelVisibility.visible => Icons.visibility_outlined,
                        LevelVisibility.ghosted => Icons.layers_outlined,
                        LevelVisibility.hidden => Icons.visibility_off_outlined,
                      }, size: 18),
                      onSelected: (value) =>
                          _setLevelVisibility(level.id, value),
                      itemBuilder: (_) => [
                        for (final visibility in LevelVisibility.values)
                          PopupMenuItem(
                            value: visibility,
                            child: Text(_visibilityLabel(visibility)),
                          ),
                      ],
                    ),
                  ],
                ),
              ),
          ],
        ),
        const Divider(height: 32),
        Text('On this level', style: theme.textTheme.titleSmall),
        const SizedBox(height: 8),
        _counter('Walls', '${_walls.length}'),
        _counter('Openings', '${_derived.openings.length}'),
        _counter('Rooms', '${_derived.rooms.length}'),
        _counter(
          'Floor area',
          _userConfig.unitSystem.area(_derived.floorAreaMm2),
        ),
        ..._staircasePanel(theme),
        ..._roomPanel(theme),
      ],
    );
    final selectionPanel = ListView(
      key: const PageStorageKey('selection-inspector'),
      controller: _selectionScroll,
      padding: const EdgeInsets.all(16),
      children: [
        _counter('Selected', '${_selection.ids.length}'),
        if (!bulkWalls &&
            _selected != null &&
            _levelId != null &&
            !_joins.containsKey(_selected)) ...[
          const SizedBox(height: 4),
          OutlinedButton.icon(
            key: const ValueKey('focus-selected-entity'),
            onPressed: () => focusEntity(_levelId!, _selected!),
            icon: const Icon(Icons.center_focus_strong_outlined, size: 18),
            label: const Text('Focus in view'),
          ),
          const SizedBox(height: 8),
        ],
        if (!bulkWalls && _selection.ids.isNotEmpty && _selected == null) ...[
          const Text('No primary selected'),
          Text(
            'Click an object to make it the primary before editing or deleting.',
            style: theme.textTheme.bodySmall,
          ),
          const SizedBox(height: 8),
        ],
        if (bulkWalls) ...[
          Text('${selectedWalls.length} walls selected'),
          OutlinedButton.icon(
            key: const ValueKey('edit-walls-dimensions'),
            onPressed: () => _editWallsProperties(selectedWalls),
            icon: const Icon(Icons.tune, size: 18),
            label: const Text('Edit height and thickness'),
          ),
          OutlinedButton.icon(
            key: const ValueKey('edit-walls-colors'),
            onPressed: () => _editWallColors(selectedWalls),
            icon: const Icon(Icons.palette_outlined, size: 18),
            label: const Text('Edit color'),
          ),
        ] else if (_joins.containsKey(_selected)) ...[
          const Text('Joined corner'),
          Text(
            '${_joins[_selected]!.length} connected wall ends',
            style: theme.textTheme.bodySmall,
          ),
          const SizedBox(height: 8),
          Text(
            'Drag this corner to move all connected ends together.',
            style: theme.textTheme.bodySmall,
          ),
        ] else if (selectedStair != null) ...[
          Text(selectedStair.name),
          const Text(
            'Drag to move; use side handles for width, or end handles for length and angle. Hold Ctrl for 15° increments. The floor opening follows.',
          ),
          Tooltip(
            message: 'Delete stairs; keep the independent floor opening',
            child: OutlinedButton.icon(
              key: const ValueKey('delete-staircase'),
              onPressed: _fileActionPending ? null : _deleteSelected,
              icon: const Icon(Icons.delete_outline, size: 18),
              label: const Text('Delete stairs'),
            ),
          ),
        ] else if (selectedAsset != null) ...[
          if (_buildSelectedAssetItemCard(selectedAsset) case final card?) card,
          Text(selectedAsset.name),
          if (_poseAssetId == selectedAsset.id)
            AssetPoseControls(
              units: _userConfig.unitSystem,
              key: ValueKey('pose-${selectedAsset.id}'),
              initial: _poseInitial!,
              rotationZDeg: _poseDraft?[5],
              onValidityChanged: (valid) =>
                  setState(() => _poseDraftValid = valid),
              onPreview: _previewAssetPose,
              onApply: _applyAssetPose,
              onCancel: _cancelAssetPose,
            )
          else
            OutlinedButton.icon(
              key: const ValueKey('pose-asset'),
              onPressed: () => _rotateAsset(selectedAsset),
              icon: const Icon(Icons.threed_rotation, size: 18),
              label: const Text('Position and rotate in 3D'),
            ),
          if (_pendingMeasuredProxies[selectedAsset.id] case final proxy?) ...[
            Builder(
              builder: (_) {
                final hydration = _assetHydration.entryForKey(proxy.digest);
                final isFailed = hydration?.state == VisualResourceState.failed;
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      isFailed
                          ? 'Model download failed · Move or resize freely, or retry.'
                          : 'Loading 3D model… · Move or rotate this measured proxy now.',
                      key: const ValueKey('pending-proxy-status'),
                      style: theme.textTheme.bodySmall,
                    ),
                    if (isFailed) ...[
                      const SizedBox(height: 6),
                      OutlinedButton.icon(
                        key: const ValueKey('retry-asset-hydration'),
                        onPressed: () {
                          unawaited(
                            _assetHydration.retry(proxy.digest) ??
                                _enqueueCatalogModelHydration(
                                  proxy.catalog,
                                  instanceId: proxy.id,
                                  affectsSave: true,
                                ),
                          );
                        },
                        icon: const Icon(Icons.refresh, size: 18),
                        label: const Text('Retry download'),
                      ),
                    ],
                  ],
                );
              },
            ),
          ] else if (selectedAsset.isPlaceholder)
            Text(
              'Placeholder box · Use Replace model… to attach a 3D model or switch to parametric furniture.',
              style: theme.textTheme.bodySmall,
            )
          else if (_modelPreviewErrors[selectedAsset.previewKey]
              case final error?)
            Text(
              'Model preview unavailable: $error',
              style: theme.textTheme.bodySmall,
            ),
          if (selectedAsset.isParametric) ...[
            ParametricInspectorPanel(
              key: ValueKey('parametric-panel-${selectedAsset.id}'),
              asset: selectedAsset,
              units: _userConfig.unitSystem,
              disabled: _poseAssetId != null,
              savedPresets: _userConfig.savedParametricPresets,
              onUpdateSpec: (spec) =>
                  _updateParametricAsset(selectedAsset, spec),
              onApplyFinish: (colors) =>
                  _applyAssetColors(selectedAsset, colors),
              onApplySavedPreset: (saved) =>
                  _applySavedParametricPreset(selectedAsset, saved),
              onSavePreset: (name) =>
                  unawaited(_saveCurrentParametricPreset(selectedAsset, name)),
              onDeletePreset: (id) =>
                  unawaited(_deleteSavedParametricPreset(id)),
              onEditCustomColors: () => _editAssetColors(selectedAsset),
              onReplaceModel: () => _replaceAsset(selectedAsset),
            ),
            _counter(
              'Rotation',
              '${selectedAsset.rotationDeg.toStringAsFixed(1)}°',
            ),
          ] else ...[
            _counter(
              'Width',
              _userConfig.unitSystem.length(selectedAsset.widthMm),
            ),
            _counter(
              'Depth',
              _userConfig.unitSystem.length(selectedAsset.depthMm),
            ),
            if (selectedAsset.heightMm != null)
              _counter(
                'Height',
                _userConfig.unitSystem.length(selectedAsset.heightMm!),
              ),
            _counter(
              'Rotation',
              '${selectedAsset.rotationDeg.toStringAsFixed(1)}°',
            ),
            OutlinedButton.icon(
              key: const ValueKey('edit-asset'),
              onPressed: _poseAssetId != null
                  ? null
                  : () => _editAsset(selectedAsset),
              icon: const Icon(Icons.tune, size: 18),
              label: const Text('Edit model properties'),
            ),
            OutlinedButton.icon(
              key: const ValueKey('edit-asset-colors'),
              onPressed:
                  _poseAssetId != null ||
                      _pendingMeasuredProxies.containsKey(selectedAsset.id)
                  ? null
                  : () => _editAssetColors(selectedAsset),
              icon: const Icon(Icons.palette_outlined, size: 18),
              label: const Text('Edit colors'),
            ),
            OutlinedButton.icon(
              key: const ValueKey('resize-asset'),
              onPressed: _poseAssetId != null
                  ? null
                  : () => _resizeAsset(selectedAsset),
              icon: const Icon(Icons.open_in_full, size: 18),
              label: const Text('Resize model'),
            ),
            OutlinedButton.icon(
              key: const ValueKey('replace-asset-model'),
              onPressed:
                  _poseAssetId != null ||
                      _pendingMeasuredProxies.containsKey(selectedAsset.id)
                  ? null
                  : () => _replaceAsset(selectedAsset),
              icon: const Icon(Icons.swap_horiz, size: 18),
              label: const Text('Replace model…'),
            ),
          ],
          OutlinedButton.icon(
            key: const ValueKey('delete-asset'),
            onPressed: _poseAssetId != null ? null : _deleteSelected,
            icon: const Icon(Icons.delete_outline, size: 18),
            label: const Text('Delete model'),
          ),
        ] else if (selectedOpening != null) ...[
          Text(selectedOpening.isDoor ? 'Door' : 'Window'),
          if (selectedOpening.isDoor) ...[
            DropdownButtonFormField<String>(
              key: ValueKey(
                'door-style-${selectedOpening.id}-${selectedOpening.doorStyle}',
              ),
              initialValue: selectedOpening.doorStyle,
              decoration: const InputDecoration(labelText: 'Style'),
              isExpanded: true,
              items: const [
                DropdownMenuItem(value: 'solid', child: Text('Solid')),
                DropdownMenuItem(
                  value: 'glass',
                  child: Text('Glass (transparent)'),
                ),
              ],
              onChanged: (value) {
                if (value != null)
                  _gesture({
                    'kind': 'setDoorAppearance',
                    'openingId': selectedOpening.id,
                    'color': selectedOpening.color,
                    'doorStyle': value,
                  }, 'Change door style');
              },
            ),
            OutlinedButton.icon(
              key: const ValueKey('edit-door-color'),
              onPressed: () => _editDoorColor(selectedOpening),
              icon: const Icon(Icons.palette_outlined, size: 18),
              label: const Text('Edit color'),
            ),
          ] else ...[
            OutlinedButton.icon(
              key: const ValueKey('toggle-window-sill'),
              onPressed: () {
                final hasSill = selectedOpening.windowSill != null;
                _gesture({
                  'kind': 'setWindowSill',
                  'openingId': selectedOpening.id,
                  'windowSill': hasSill
                      ? null
                      : const {
                          'leftProjectionMm': 50.0,
                          'rightProjectionMm': 50.0,
                          'overhangMm': 30.0,
                          'thicknessMm': 30.0,
                        },
                }, hasSill ? 'Remove window sill' : 'Add window sill');
              },
              icon: Icon(
                selectedOpening.windowSill != null
                    ? Icons.horizontal_rule
                    : Icons.add_box_outlined,
                size: 18,
              ),
              label: Text(
                selectedOpening.windowSill != null
                    ? 'Remove window sill'
                    : 'Add window sill',
              ),
            ),
          ],
          DropdownButtonFormField<String>(
            key: const ValueKey('opening-mechanism'),
            isExpanded: true,
            initialValue:
                selectedOpening.mechanism ??
                (selectedOpening.isDoor ? 'doorHinged' : 'windowSideHung'),
            decoration: const InputDecoration(labelText: 'Type'),
            items: [
              for (final (value, label)
                  in selectedOpening.isDoor
                      ? [
                          ('doorHinged', 'Hinged door'),
                          ('doorSliding', 'Sliding door'),
                          ('doorGarage', 'Garage door'),
                        ]
                      : [
                          ('windowSideHung', 'Side-hung window'),
                          ('windowDoubleSwing', 'Double-swing window'),
                          ('windowLift', 'Lift window'),
                        ])
                DropdownMenuItem(value: value, child: Text(label)),
            ],
            onChanged: (value) {
              if (value != null)
                _gesture({
                  'kind': 'setOpening',
                  'openingId': selectedOpening.id,
                  'mechanism': value,
                }, 'change opening type');
            },
          ),
          if (selectedOpening.mechanism == 'doorHinged' ||
              selectedOpening.mechanism == 'windowSideHung' ||
              selectedOpening.mechanism == null)
            DropdownButtonFormField<String>(
              key: const ValueKey('opening-hinge'),
              isExpanded: true,
              initialValue: selectedOpening.hingeEnd ?? 'nearStart',
              decoration: const InputDecoration(labelText: 'Hinge side'),
              items: const [
                DropdownMenuItem(
                  value: 'nearStart',
                  child: Text('At wall start'),
                ),
                DropdownMenuItem(value: 'nearEnd', child: Text('At wall end')),
              ],
              onChanged: (value) {
                if (value != null)
                  _gesture({
                    'kind': 'setOpening',
                    'openingId': selectedOpening.id,
                    'hinge': value,
                  }, 'change hinge side');
              },
            ),
          if (selectedOpening.isDoor &&
              selectedOpening.mechanism != 'doorSliding' &&
              selectedOpening.mechanism != 'doorGarage')
            DropdownButtonFormField<String>(
              key: const ValueKey('opening-swing-side'),
              isExpanded: true,
              initialValue: selectedOpening.opensToward ?? 'Left',
              decoration: const InputDecoration(
                labelText: 'Swings toward wall side',
              ),
              items: const [
                DropdownMenuItem(value: 'Left', child: Text('Left side')),
                DropdownMenuItem(value: 'Right', child: Text('Right side')),
              ],
              onChanged: (value) {
                if (value != null)
                  _gesture({
                    'kind': 'setOpening',
                    'openingId': selectedOpening.id,
                    'opensToward': value,
                  }, 'change swing side');
              },
            ),
          _counter(
            'Width',
            selectedOpening.widthMm == null
                ? '—'
                : _userConfig.unitSystem.length(selectedOpening.widthMm!),
          ),
          _counter(
            'Height',
            selectedOpening.heightMm == null
                ? '—'
                : _userConfig.unitSystem.length(selectedOpening.heightMm!),
          ),
          _counter(
            'Sill',
            selectedOpening.sillMm == null
                ? '—'
                : _userConfig.unitSystem.length(selectedOpening.sillMm!),
          ),
          const SizedBox(height: 8),
          OutlinedButton.icon(
            key: const ValueKey('edit-opening-size'),
            onPressed: selectedOpening.widthMm == null
                ? null
                : () => _editOpeningProperties(selectedOpening),
            icon: const Icon(Icons.tune, size: 18),
            label: const Text('Edit opening size'),
          ),
          OutlinedButton.icon(
            key: const ValueKey('delete-opening'),
            onPressed: _deleteSelected,
            icon: const Icon(Icons.delete_outline, size: 18),
            label: const Text('Delete opening'),
          ),
        ] else if (selected == null)
          Text(
            'Click a wall to see its dimensions. Drag its ends to reshape it.',
            style: theme.textTheme.bodySmall,
          )
        else ...[
          _counter('Length', _userConfig.unitSystem.length(selected.lengthMm)),
          _counter(
            'Thickness',
            _userConfig.unitSystem.length(selected.thicknessMm),
          ),
          _counter('Height', _userConfig.unitSystem.length(selected.heightMm)),
          const SizedBox(height: 8),
          OutlinedButton.icon(
            key: const ValueKey('edit-wall-dimensions'),
            onPressed: () => _editWallProperties(selected),
            icon: const Icon(Icons.tune, size: 18),
            label: const Text('Edit dimensions'),
          ),
          OutlinedButton.icon(
            key: const ValueKey('edit-wall-color'),
            onPressed: () => _editWallColors([selected]),
            icon: const Icon(Icons.palette_outlined, size: 18),
            label: const Text('Edit color'),
          ),
          OutlinedButton.icon(
            onPressed: _deleteSelected,
            icon: const Icon(Icons.delete_outline, size: 18),
            label: const Text('Delete wall'),
          ),
        ],
        const Divider(height: 32),
        const EditorWorkflowHints(),
        const Divider(height: 32),
        ExpansionTile(
          key: const PageStorageKey('editor-developer-diagnostics'),
          tilePadding: EdgeInsets.zero,
          title: const Text(
            'Developer diagnostics',
            style: TextStyle(fontSize: 13),
          ),
          children: [
            _counter('Bridge ABI', '$_abi'),
            _counter('Open plans', '$_openPlans'),
            _counter('Outstanding buffers', '$_outstandingBuffers'),
            _counter('Panics survived', '$_panicsSurvived'),
            const SizedBox(height: 8),
            OutlinedButton.icon(
              onPressed: _addWall,
              icon: const Icon(Icons.add),
              label: const Text('Add demo rectangle wall'),
            ),
            OutlinedButton.icon(
              onPressed: _addInvalidWall,
              icon: const Icon(Icons.block),
              label: const Text('Send invalid wall'),
            ),
            OutlinedButton.icon(
              onPressed: _panic,
              icon: const Icon(Icons.bolt),
              label: const Text('Panic inside Rust'),
            ),
          ],
        ),
      ],
    );
    return Column(
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 16, 16, 4),
          child: Align(
            alignment: Alignment.centerLeft,
            child: Text('Your plan', style: theme.textTheme.titleLarge),
          ),
        ),
        TabBar(
          controller: _inspectorTabs,
          tabs: const [
            Tab(key: ValueKey('inspector-selection-tab'), text: 'Selection'),
            Tab(key: ValueKey('inspector-floor-tab'), text: 'Floor'),
          ],
        ),
        // Keep both lists mounted so tab changes preserve draft placement and scroll.
        Expanded(
          child: IndexedStack(
            index: _inspectorTabs.index,
            children: [selectionPanel, floorPanel],
          ),
        ),
      ],
    );
  }

  void _inspectorTabChanged() {
    if (mounted) setState(() {});
  }

  void _showSelectionInspector() {
    _inspectorTabs.index = 0;
    if (_selectionScroll.hasClients) _selectionScroll.jumpTo(0);
  }

  Widget _counter(String label, String value) {
    return InspectorMetric(label: label, value: value);
  }

  static String _visibilityLabel(LevelVisibility visibility) =>
      switch (visibility) {
        LevelVisibility.visible => 'Visible',
        LevelVisibility.ghosted => 'Ghosted',
        LevelVisibility.hidden => 'Hidden',
      };
}
