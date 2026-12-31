import 'dart:convert';
import 'dart:js_interop';

import '../account.dart';
import '../hosted_api.dart';
import '../property_planner.dart';

/// The page's server is set by the deployment, never by a preference.
const serverPreferenceAvailable = false;

/// The browser has no process environment to override the server.
String? serverUrlOverride() => null;

/// The account client when the deployment names a server, through
/// `<meta name="domowik-server-url">` or a `DOMOWIK_SERVER_URL` define; null
/// otherwise, which leaves the editor anonymous and local. The session is a
/// same-origin cookie, so the server must be the page's own origin.
/// [savedServerUrl] is a desktop preference and is ignored here.
AccountClient? createAccountClient({String? savedServerUrl}) {
  final configured =
      _document
          .querySelector('meta[name="domowik-server-url"]')
          ?.getAttribute('content') ??
      const String.fromEnvironment(serverUrlSetting);
  if (configured.trim().isEmpty) return null;
  try {
    final server = ServerEndpoint(Uri.base.resolve(configured).origin);
    if (server.origin.origin != Uri.base.origin) return null;
    return BrowserAccountClient(server);
  } on FormatException {
    return null;
  }
}

/// Removes [paramNames] from the current browser URL via `history.replaceState`
/// without reloading the page.
void removeBrowserQueryParams(Set<String> paramNames) {
  final nextRelative = relativeUriWithoutQueryParams(_baseUri(), paramNames);
  if (nextRelative == null) return;
  final safe = validatedSameOriginRelativePath(nextRelative);
  if (safe == null) return;
  try {
    _replaceState(safe);
  } catch (_) {}
}

/// Sign-in in the hosted editor: the server runs the sign-in and sets an
/// HttpOnly session cookie; the editor only learns the session's CSRF token.
class BrowserAccountClient extends HostedPlanProtocol
    implements
        AccountClient,
        PropertyPlannerClient,
        UnloadLeaseReleaser,
        RoomDraftChangeSource,
        RoomDraftEventSource,
        RoomDraftPlacementAcknowledger,
        SameOriginNavigationClient {
  BrowserAccountClient(
    this.server, {
    void Function(String url)? navigate,
    Uri Function()? currentUri,
    void Function(String url)? replaceHistoryState,
  }) : _navigate = navigate ?? _assign,
       _currentUri = currentUri ?? _baseUri,
       _replaceHistoryState = replaceHistoryState ?? _replaceState;

  @override
  final ServerEndpoint server;
  final void Function(String url) _navigate;
  final Uri Function() _currentUri;
  final void Function(String url) _replaceHistoryState;
  final Map<(String, String), AccountSession> _unloadLeases = {};
  JSFunction? _pageHideListener;
  bool _initialRestoreChecked = false;

  @override
  void registerUnloadLease(
    AccountSession session,
    String planId,
    String leaseId,
  ) {
    _unloadLeases[(planId, leaseId)] = session;
    if (_pageHideListener == null) {
      final listener = ((JSAny? _) => _releaseAllOnPageHide()).toJS;
      _pageHideListener = listener;
      _window.addEventListener('pagehide', listener);
    }
  }

  @override
  void unregisterUnloadLease(String planId, String leaseId) {
    _unloadLeases.remove((planId, leaseId));
    if (_unloadLeases.isEmpty && _pageHideListener != null) {
      _window.removeEventListener('pagehide', _pageHideListener!);
      _pageHideListener = null;
    }
  }

  /// Synchronously fires `keepalive: true` release requests during `pagehide`
  /// so closing a browser tab or window releases writer leases immediately
  /// instead of holding them until server expiry.
  void _releaseAllOnPageHide() {
    if (_unloadLeases.isEmpty) return;
    final entries = _unloadLeases.entries.toList();
    _unloadLeases.clear();
    if (_pageHideListener != null) {
      _window.removeEventListener('pagehide', _pageHideListener!);
      _pageHideListener = null;
    }
    for (final entry in entries) {
      final (planId, leaseId) = entry.key;
      final session = entry.value;
      final url = server.api(
        '${HostedPlanProtocol.planPath(planId)}/lease/release',
      );
      final headers = {
        ...credentials(session, mutation: true),
        'Content-Type': 'application/json',
      };
      final body = jsonEncode({'leaseId': leaseId});
      try {
        _fetch(
          url.toString(),
          _Init(
            method: 'POST',
            credentials: 'same-origin',
            redirect: 'error',
            keepalive: true,
            headers: headers.jsify()! as JSObject,
            body: body.toJS,
          ),
        ).toDart.ignore();
      } catch (_) {
        // Best-effort during page teardown; lease expiry remains the fallback.
      }
    }
  }

  @override
  void Function() subscribeRoomDraftChanges(void Function() onChange) {
    try {
      final channel = _BroadcastChannel('domowik-room-drafts');
      final listener = ((JSAny? _) => onChange()).toJS;
      channel.addEventListener('message', listener);
      var closed = false;
      return () {
        if (closed) return;
        closed = true;
        try {
          channel.removeEventListener('message', listener);
          channel.close();
        } catch (_) {}
      };
    } catch (_) {
      return () {};
    }
  }

  @override
  void Function() subscribeRoomDraftEvents(
    void Function(RoomDraftPublishedEvent event) onEvent,
  ) {
    try {
      final channel = _BroadcastChannel('domowik-room-drafts');
      final listener = ((JSAny? rawEvent) {
        final parsed = RoomDraftPublishedEvent.tryParse(
          _messageEventData(rawEvent),
        );
        if (parsed != null) {
          onEvent(parsed);
        }
      }).toJS;
      channel.addEventListener('message', listener);
      var closed = false;
      return () {
        if (closed) return;
        closed = true;
        try {
          channel.removeEventListener('message', listener);
          channel.close();
        } catch (_) {}
      };
    } catch (_) {
      return () {};
    }
  }

  @override
  void sendRoomDraftPlacementHandoff({
    required String draftId,
    required String launchToken,
    required RoomDraftPlacementHandoffState state,
  }) {
    final type = switch (state) {
      RoomDraftPlacementHandoffState.claiming =>
        'room-draft-placement-claiming',
      RoomDraftPlacementHandoffState.accepted => 'room-draft-placement-ack',
      RoomDraftPlacementHandoffState.declined => 'room-draft-placement-nack',
    };
    try {
      final channel = _BroadcastChannel('domowik-room-drafts');
      channel.postMessage(
        {'type': type, 'draftId': draftId, 'launchToken': launchToken}.jsify(),
      );
      channel.close();
    } catch (_) {}
  }

  @override
  String get leaseMode => 'browser';

  @override
  bool get signInLeavesEditor => true;

  /// The cookie travels by itself; writes add the session's CSRF token.
  @override
  Map<String, String> credentials(
    AccountSession session, {
    required bool mutation,
  }) => {if (mutation) 'X-Domowik-CSRF': session.token};

  /// A request before there is a session.
  Future<HostedResponse> _anonymous(
    String method,
    String path, {
    String? csrf,
    Map<String, String>? query,
  }) => transport(
    HostedRequest(
      method,
      server.api(path, query),
      headers: {if (csrf != null) 'X-Domowik-CSRF': csrf},
    ),
  );

  @override
  Future<AccountSession?> restore() async {
    if (!_initialRestoreChecked) {
      _initialRestoreChecked = true;
      if (shouldSkipInitialSessionRestore(_currentUri())) {
        return null;
      }
    }
    final response = await _anonymous('GET', 'auth/session');
    if (response.status == 401) return null;
    return AccountSession(token: _field(response, 'csrfToken'));
  }

  @override
  Future<AccountSession?> signIn() async {
    final uri = _currentUri();
    final propertyHint = validatedPropertyHint(uri.queryParameters['property']);
    final locateRef = validatedLocateRef(uri.queryParameters['ref']);
    final query = <String, String>{
      if (propertyHint != null) 'property': propertyHint,
      if (locateRef != null) 'ref': locateRef,
    };
    HostedResponse response = await _anonymous(
      'POST',
      'auth/sign-in',
      csrf: '1',
      query: query.isEmpty ? null : query,
    );
    // Older hosted servers reject the newer `ref` parameter with
    // `400 invalid-sign-in`; retry without `ref` so sign-in never breaks
    // during a client-first rollout.
    if (locateRef != null &&
        response.status == 400 &&
        response.refused().code == 'invalid-sign-in') {
      final fallbackQuery = <String, String>{
        if (propertyHint != null) 'property': propertyHint,
      };
      response = await _anonymous(
        'POST',
        'auth/sign-in',
        csrf: '1',
        query: fallbackQuery.isEmpty ? null : fallbackQuery,
      );
    }
    // The page leaves (unless an unsaved-changes prompt keeps it); the
    // session is restored when the editor loads again.
    _navigate(_field(response, 'authorizationUrl'));
    return null;
  }

  @override
  Future<void> signOut(AccountSession session) =>
      requestNoContent(session, 'POST', 'auth/logout');

  @override
  Future<AccountProfile> profile(AccountSession session) async {
    final plans = requestJson(session, 'GET', 'plans')..ignore();
    final me = await requestJson(session, 'GET', 'auth/me');
    return AccountProfile.fromJson(me, await plans);
  }

  @override
  Future<PlannerPropertyOverview> propertyOverview(
    AccountSession session, {
    String? propertyHint,
  }) async => PlannerPropertyOverview.fromJson(
    await requestJson(
      session,
      'GET',
      'homehero/property',
      query: propertyHint == null ? null : {'propertyId': propertyHint},
    ),
  );

  @override
  Future<PlannerPlanContext> planPropertyContext(
    AccountSession session,
    String planId,
  ) async => PlannerPlanContext.fromJson(
    await requestJson(
      session,
      'GET',
      '${HostedPlanProtocol.planPath(planId)}/property',
    ),
  );

  @override
  Future<void> linkPlanProperty(
    AccountSession session,
    String planId,
    String propertyId,
  ) => requestNoContent(
    session,
    'PUT',
    '${HostedPlanProtocol.planPath(planId)}/property',
    json: {'propertyId': propertyId},
  );

  @override
  Future<void> unlinkPlanProperty(AccountSession session, String planId) =>
      requestNoContent(
        session,
        'DELETE',
        '${HostedPlanProtocol.planPath(planId)}/property',
      );

  @override
  Future<void> linkRoomLocation(
    AccountSession session,
    String planId,
    String roomId,
    String locationId,
  ) => requestNoContent(
    session,
    'PUT',
    '${_roomPath(planId, roomId)}/location',
    json: {'locationId': locationId},
  );

  @override
  Future<void> unlinkRoomLocation(
    AccountSession session,
    String planId,
    String roomId,
  ) => requestNoContent(
    session,
    'DELETE',
    '${_roomPath(planId, roomId)}/location',
  );

  @override
  Future<PlannerRoomInventory> roomInventory(
    AccountSession session,
    String planId,
    String roomId,
  ) async => PlannerRoomInventory.fromJson(
    await requestJson(session, 'GET', '${_roomPath(planId, roomId)}/inventory'),
  );

  @override
  Future<PlannerAssetItemCard> fetchAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async => PlannerAssetItemCard.fromJson(
    await requestJson(
      session,
      'GET',
      '${_assetPath(planId, assetInstanceId)}/item',
    ),
  );

  @override
  Future<PlannerAssetItemCard> linkAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
    String itemId,
  ) async => PlannerAssetItemCard.fromJson(
    await requestJson(
      session,
      'PUT',
      '${_assetPath(planId, assetInstanceId)}/item',
      json: {'itemId': itemId},
    ),
  );

  @override
  Future<void> unlinkAssetItem(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async {
    final response = await request(
      session,
      'DELETE',
      '${_assetPath(planId, assetInstanceId)}/item',
    );
    if (!response.ok) throw response.refused();
  }

  @override
  Future<List<PlannerAssetItemDetail>> fetchPropertyItems(
    AccountSession session,
    String planId, {
    String? locationId,
  }) async => PlannerAssetItemDetail.listFromJson(
    await requestJson(
      session,
      'GET',
      '${HostedPlanProtocol.planPath(planId)}/property/items',
      query: locationId == null || locationId.isEmpty
          ? null
          : {'locationId': locationId},
    ),
  );

  @override
  Future<PlannerCurrentHomeStatus> setCurrentHomePlan(
    AccountSession session,
    String planId, {
    String? expectedPropertyId,
  }) async => PlannerCurrentHomeStatus.fromJson(
    await requestJson(
      session,
      'PUT',
      '${HostedPlanProtocol.planPath(planId)}/current-home',
      query: expectedPropertyId == null || expectedPropertyId.isEmpty
          ? null
          : {'propertyId': expectedPropertyId},
    ),
  );

  @override
  Future<void> clearCurrentHomePlan(
    AccountSession session,
    String planId, {
    String? expectedPropertyId,
  }) async {
    final response = await request(
      session,
      'DELETE',
      '${HostedPlanProtocol.planPath(planId)}/current-home',
      query: expectedPropertyId == null || expectedPropertyId.isEmpty
          ? null
          : {'propertyId': expectedPropertyId},
    );
    if (!response.ok) throw response.refused();
  }

  @override
  Future<PlannerLocateTarget> resolveLocateRef(
    AccountSession session,
    String locateRef,
  ) async {
    final valid = validatedLocateRef(locateRef);
    if (valid == null) {
      throw const AccountException('Invalid deep-link target reference');
    }
    return PlannerLocateTarget.fromJson(
      await requestJson(
        session,
        'GET',
        'locate-ref/${Uri.encodeComponent(valid)}',
      ),
    );
  }

  @override
  Future<PlannerAssetLocationBinding> fetchAssetLocation(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async => PlannerAssetLocationBinding.fromJson(
    await requestJson(
      session,
      'GET',
      '${_assetPath(planId, assetInstanceId)}/location',
    ),
  );

  @override
  Future<PlannerAssetLocationBinding> linkAssetLocation(
    AccountSession session,
    String planId,
    String assetInstanceId,
    String locationId,
  ) async => PlannerAssetLocationBinding.fromJson(
    await requestJson(
      session,
      'PUT',
      '${_assetPath(planId, assetInstanceId)}/location',
      json: {'locationId': locationId},
    ),
  );

  @override
  Future<void> unlinkAssetLocation(
    AccountSession session,
    String planId,
    String assetInstanceId,
  ) async {
    final response = await request(
      session,
      'DELETE',
      '${_assetPath(planId, assetInstanceId)}/location',
    );
    if (!response.ok) throw response.refused();
  }

  @override
  Future<PlannerPendingLocationMoves> fetchPendingLocationMoves(
    AccountSession session,
    String planId,
  ) async {
    try {
      return PlannerPendingLocationMoves.fromJson(
        await requestJson(
          session,
          'GET',
          '${HostedPlanProtocol.planPath(planId)}/homehero-moves',
        ),
      );
    } on AccountException catch (error) {
      if (error.statusCode == 404) {
        return const PlannerPendingLocationMoves.empty();
      }
      rethrow;
    }
  }

  @override
  Future<PlannerReconcileLocationMovesResult> reconcileLocationMoves(
    AccountSession session,
    String planId, {
    required String requestId,
    required int planRevision,
    required List<PlannerReconcileMoveInput> moves,
  }) async => PlannerReconcileLocationMovesResult.fromJson(
    await requestJson(
      session,
      'POST',
      '${HostedPlanProtocol.planPath(planId)}/homehero-moves/reconcile',
      json: {
        'requestId': requestId,
        'planRevision': planRevision,
        'moves': [for (final mv in moves) mv.toJson()],
      },
    ),
  );

  @override
  Future<bool> openItemUri(Uri uri) async {
    final safe = validatedHomeHeroItemUri(uri.toString());
    if (safe == null) return false;
    _openWindow(safe.toString(), '_blank', 'noopener,noreferrer');
    return true;
  }

  @override
  bool get supportsSameOriginRoomLaunch => true;

  @override
  Future<bool> openSameOriginRoomSource(String relativePath) async {
    final safe = validatedSameOriginRelativePath(relativePath);
    if (safe == null) return false;
    _openWindow(safe, '_blank', 'noopener,noreferrer');
    return true;
  }

  @override
  Future<bool> navigateSameOrigin(String relativePath) async {
    final safe = validatedSameOriginRelativePath(relativePath);
    if (safe == null) return false;
    _navigate(safe);
    return true;
  }

  @override
  void replaceBrowserQueryParamRemoval(Set<String> paramNames) {
    final nextRelative = relativeUriWithoutQueryParams(
      _currentUri(),
      paramNames,
    );
    if (nextRelative == null) return;
    final safe = validatedSameOriginRelativePath(nextRelative);
    if (safe == null) return;
    try {
      _replaceHistoryState(safe);
    } catch (_) {}
  }

  static String _roomPath(String planId, String roomId) =>
      '${HostedPlanProtocol.planPath(planId)}/rooms/${Uri.encodeComponent(roomId)}';

  static String _assetPath(String planId, String assetInstanceId) =>
      '${HostedPlanProtocol.planPath(planId)}/assets/${Uri.encodeComponent(assetInstanceId)}';

  /// Same-origin `fetch`: the cookie is sent and redirects are refused.
  @override
  Future<HostedResponse> transport(HostedRequest request) async {
    try {
      final body = request.text?.toJS ?? request.bytes?.toJS;
      final response = await _fetch(
        request.url.toString(),
        _Init(
          method: request.method,
          credentials: 'same-origin',
          redirect: 'error',
          headers: request.headers.jsify()! as JSObject,
          body: body,
        ),
      ).toDart;
      final bytes = (await response.arrayBuffer().toDart).toDart.asUint8List();
      final headers = response.headers;
      return HostedResponse(
        response.status,
        bytes,
        (name) => headers.get(name),
      );
    } catch (_) {
      throw AccountException('Could not reach ${server.origin}');
    }
  }

  static String _field(HostedResponse response, String name) {
    final decoded = response.json;
    if (response.ok && decoded is Map && decoded[name] is String) {
      return decoded[name] as String;
    }
    throw response.refused();
  }
}

void _assign(String url) => _location.assign(url);

void _replaceState(String url) => _history.replaceState(null, '', url);

Uri _baseUri() => Uri.base;

Object? _messageEventData(JSAny? rawEvent) {
  if (rawEvent == null || !rawEvent.isA<JSObject>()) return null;
  final data = _MessageEvent(rawEvent as JSObject).data;
  return data?.dartify();
}

@JS('fetch')
external JSPromise<_Response> _fetch(String url, _Init init);

extension type _Init._(JSObject _) implements JSObject {
  external factory _Init({
    String method,
    String credentials,
    String redirect,
    JSObject headers,
    JSAny? body,
    bool? keepalive,
  });
}

extension type _Response(JSObject _) implements JSObject {
  external int get status;
  external _Headers get headers;
  external JSPromise<JSArrayBuffer> arrayBuffer();
}

extension type _Headers(JSObject _) implements JSObject {
  external String? get(String name);
}

@JS('document')
external _Document get _document;

extension type _Document(JSObject _) implements JSObject {
  external _Element? querySelector(String selector);
}

extension type _Element(JSObject _) implements JSObject {
  external String? getAttribute(String name);
}

@JS('location')
external _Location get _location;

@JS('history')
external _History get _history;

@JS('window')
external _Window get _window;

@JS('window.open')
external JSAny? _openWindow(String url, String target, String features);

extension type _Window(JSObject _) implements JSObject {
  external void addEventListener(String type, JSFunction listener);
  external void removeEventListener(String type, JSFunction listener);
}

extension type _Location(JSObject _) implements JSObject {
  external void assign(String url);
}

extension type _History(JSObject _) implements JSObject {
  external void replaceState(JSAny? data, String unused, String? url);
}

extension type _MessageEvent(JSObject _) implements JSObject {
  external JSAny? get data;
}

@JS('BroadcastChannel')
extension type _BroadcastChannel._(JSObject _) implements JSObject {
  external factory _BroadcastChannel(String name);
  external void addEventListener(String type, JSFunction listener);
  external void removeEventListener(String type, JSFunction listener);
  external void postMessage(JSAny? message);
  external void close();
}
