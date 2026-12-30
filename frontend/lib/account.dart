import 'dart:convert';
import 'dart:math';
import 'dart:typed_data';

import 'sha256.dart';

/// Signing in to a Domowik server is optional. Without a configured server the
/// editor stays an anonymous, local-only app and makes no request.
///
/// The server alone handles accounts: the editor knows only its URL and the
/// routes it serves (`/api/v1/auth/desktop` and `/api/v1/auth/desktop/token`,
/// and `/api/v1/auth/me` and `/api/v1/plans` for the account menu), never how
/// the server signs people in.
///
/// On the desktop this environment variable or build define overrides the
/// Server preference; an empty value turns accounts off.
const serverUrlSetting = 'DOMOWIK_SERVER_URL';

/// The desktop app's server when the preference was never set.
const defaultServerUrl = 'https://planner.homehero.pro';

/// The desktop app's server URL: an [override] wins, then the [saved]
/// preference, then [defaultServerUrl]. Empty means no server.
String effectiveServerUrl({String? override, String? saved}) =>
    (override ?? saved ?? defaultServerUrl).trim();

/// The configured server: an HTTPS origin, or plain HTTP on loopback for local
/// development. No path, query, fragment or credentials.
class ServerEndpoint {
  ServerEndpoint(String url) : origin = Uri.parse(url.trim()) {
    final loopback = const [
      'localhost',
      '127.0.0.1',
      '::1',
    ].contains(origin.host);
    if (!(origin.scheme == 'https' || (origin.scheme == 'http' && loopback)) ||
        origin.host.isEmpty ||
        origin.userInfo.isNotEmpty ||
        !(origin.path.isEmpty || origin.path == '/') ||
        origin.hasQuery ||
        origin.hasFragment) {
      throw const FormatException('Invalid Domowik server URL');
    }
  }

  final Uri origin;

  /// `scheme://host[:port]`, so equivalent spellings compare equal.
  String get canonical => origin.origin;

  Uri api(String path, [Map<String, String>? query]) =>
      origin.replace(path: '/api/v1/$path', queryParameters: query);
}

/// A secure random value as unpadded base64url: 32 bytes for a PKCE verifier
/// (RFC 7636), 16 for a `state`.
String nonce(int bytes) {
  final random = Random.secure();
  return base64Url
      .encode(List<int>.generate(bytes, (_) => random.nextInt(256)))
      .replaceAll('=', '');
}

/// The S256 challenge of a PKCE verifier.
String s256(String verifier) =>
    base64Url.encode(sha256(ascii.encode(verifier))).replaceAll('=', '');

/// Whether startup query parameters (`?local=1` or a non-empty
/// `?auth_error=<code>`) suppress automatic session restoration on initial load.
bool shouldSkipInitialSessionRestore(Uri uri) {
  final params = uri.queryParameters;
  if (params['local'] == '1') return true;
  final authError = params['auth_error']?.trim();
  return authError != null && authError.isNotEmpty;
}

/// A clear, deployment-agnostic message explaining why a browser sign-in
/// callback reported `?auth_error=<code>`, or null when absent.
String? startupAuthErrorMessage(Uri uri) {
  final raw = uri.queryParameters['auth_error']?.trim();
  if (raw == null || raw.isEmpty) return null;
  return switch (raw) {
    'access_denied' || 'access-denied' =>
      'Sign-in was declined or this account is not eligible yet (for example, '
          'verify your email first). Your local plan remains open.',
    'invalid_state' || 'invalid-state' || 'expired_state' || 'expired-state' =>
      'Sign-in could not be completed because the request expired. Choose Sign '
          'in to try again; your local plan remains open.',
    'upstream_error' ||
    'upstream-error' ||
    'temporarily_unavailable' ||
    'server_error' =>
      'Sign-in could not be completed because the account service is '
          'temporarily unavailable. Try Sign in again shortly; your local plan '
          'remains open.',
    'account_disabled' || 'account-disabled' =>
      'Sign-in was refused because this account is disabled. Your local plan '
          'remains open.',
    'account_deleted' || 'account-deleted' =>
      'Sign-in was refused because this account is no longer active. Your '
          'local plan remains open.',
    'auth_throttled' || 'auth-throttled' || 'rate_limited' || 'rate-limited' =>
      'Too many sign-in attempts. Wait a moment and try Sign in again; your '
          'local plan remains open.',
    _ =>
      'Sign-in could not be completed (the request expired or was invalid). '
          'Choose Sign in to try again; your local plan remains open.',
  };
}

/// A signed-in account. Desktop: an API token and its id, kept in private
/// per-user storage across restarts and revoked on sign-out. Browser: the
/// session's CSRF token (the session itself is an HttpOnly cookie) and no id.
class AccountSession {
  const AccountSession({required this.token, this.tokenId = ''});

  final String token;
  final String tokenId;
}

/// A plan kept on the server.
class HostedPlan {
  const HostedPlan({
    required this.title,
    required this.updatedAt,
    this.id = '',
    this.revision = '',
  });

  final String id;
  final String title;

  /// The server's opaque decimal revision. Keep it as a string so it remains
  /// exact even if the service later moves beyond JavaScript's safe integers.
  final String revision;
  final DateTime updatedAt;
}

/// A hosted writer lease. [revision] is the checkout revision and is
/// deliberately kept as a string for exact `If-Match` round trips.
class HostedPlanLease {
  const HostedPlanLease({
    required this.leaseId,
    required this.revision,
    this.mode = 'browser',
    this.expiresInSeconds,
  });

  final String leaseId;
  final String revision;
  final String mode;
  final int? expiresInSeconds;
}

class HostedPlanDownload {
  const HostedPlanDownload({required this.bytes, required this.revision});

  final Uint8List bytes;
  final String revision;
}

/// Optional plan operations. Kept separate from [AccountClient] so
/// account-only integrations remain compatible.
abstract interface class HostedPlanClient {
  Future<List<HostedPlan>> listPlans(AccountSession session);
  Future<HostedPlan> getPlan(AccountSession session, String planId);
  Future<HostedPlan> createPlan(AccountSession session, String title);
  Future<HostedPlan> renamePlan(
    AccountSession session,
    String planId,
    String title,
  );
  Future<void> deletePlan(AccountSession session, String planId);
  Future<HostedPlan> importPlan(
    AccountSession session,
    String title,
    Uint8List bytes,
  );
  Future<HostedPlanLease> acquireLease(
    AccountSession session,
    String planId, {
    bool force = false,
  });
  Future<HostedPlanLease> renewLease(
    AccountSession session,
    String planId,
    String leaseId,
  );
  Future<void> releaseLease(
    AccountSession session,
    String planId,
    String leaseId,
  );
  Future<HostedPlanDownload> downloadPlan(
    AccountSession session,
    String planId,
  );
  Future<HostedPlan> savePlanContent(
    AccountSession session,
    String planId,
    String leaseId,
    String expectedRevision,
    Uint8List bytes,
  );
}

final _opaqueQueryParamPattern = RegExp(r'^[A-Za-z0-9_-]{1,128}$');

/// Validates an opaque URL query parameter token or identifier (1-128 ASCII
/// letters, digits, underscores, or hyphens).
String? validatedOpaqueQueryParam(String? raw) {
  if (raw == null || !_opaqueQueryParamPattern.hasMatch(raw)) return null;
  return raw;
}

/// Validates that an optional hosted room-source launch path is strictly a
/// same-origin relative path (starts with a single `/`, no scheme, host,
/// backslash, whitespace, control character, or `..` traversal).
String? validatedSameOriginRelativePath(String? raw) {
  if (raw == null) return null;
  if (raw.codeUnits.any((c) => c < 0x20 || c >= 0x7f)) {
    return null;
  }
  final trimmed = raw.trim();
  if (trimmed.isEmpty ||
      !trimmed.startsWith('/') ||
      trimmed.startsWith('//') ||
      trimmed.contains('://') ||
      trimmed.contains('\\') ||
      trimmed.contains('..') ||
      trimmed.codeUnits.any((c) => c <= 0x20 || c >= 0x7f)) {
    return null;
  }
  return trimmed;
}

String? _appendValidatedSameOriginParams(
  String? basePath,
  Map<String, String?> params,
) {
  final safeBase = validatedSameOriginRelativePath(basePath);
  if (safeBase == null) return null;
  final extras = <String, String>{};
  for (final entry in params.entries) {
    final valid = validatedOpaqueQueryParam(entry.value);
    if (valid != null) {
      extras[entry.key] = valid;
    }
  }
  if (extras.isEmpty) return safeBase;
  final parsed = Uri.tryParse(safeBase);
  if (parsed == null || parsed.hasScheme || parsed.hasAuthority) return null;
  final merged = <String, List<String>>{
    for (final entry in parsed.queryParametersAll.entries)
      entry.key: List<String>.of(entry.value),
  };
  for (final entry in extras.entries) {
    merged[entry.key] = [entry.value];
  }
  final updated = parsed.replace(queryParameters: merged);
  return validatedSameOriginRelativePath(updated.toString());
}

/// Returns a same-origin relative URL (`path[?query][#fragment]`) with
/// [paramNames] removed from [uri]'s query string, or null when none of
/// [paramNames] were present.
String? relativeUriWithoutQueryParams(Uri uri, Set<String> paramNames) {
  if (paramNames.isEmpty || !uri.hasQuery) return null;
  final all = uri.queryParametersAll;
  if (!paramNames.any(all.containsKey)) return null;
  final kept = <String, List<String>>{
    for (final entry in all.entries)
      if (!paramNames.contains(entry.key)) entry.key: entry.value,
  };
  final path = uri.path.isEmpty ? '/' : uri.path;
  final fragment = uri.hasFragment ? '#${uri.fragment}' : '';
  if (kept.isEmpty) {
    return '$path$fragment';
  }
  final updated = uri.replace(queryParameters: kept);
  return '$path?${updated.query}$fragment';
}

/// Metadata for one immutable hosted room-fragment draft.
class HostedRoomDraftSummary {
  const HostedRoomDraftSummary({
    required this.id,
    required this.name,
    required this.vertexCount,
    required this.openingCount,
    required this.clearAreaM2,
    required this.createdAt,
    required this.expiresAt,
    this.contentSha256,
  });

  final String id;
  final String name;
  final int vertexCount;
  final int openingCount;
  final double clearAreaM2;
  final String createdAt;
  final String expiresAt;
  final String? contentSha256;
}

/// Optional server-advertised external room-source launch capability.
class HostedRoomDraftSource {
  const HostedRoomDraftSource({
    required this.enabled,
    this.kind,
    this.launchPath,
    this.signInPath,
    this.label,
  });

  final bool enabled;
  final String? kind;
  final String? launchPath;
  final String? signInPath;
  final String? label;

  bool get isPhotoCapture => enabled && kind == 'photoCapture';

  String? get safeLaunchPath =>
      enabled ? validatedSameOriginRelativePath(launchPath) : null;

  String? get safeSignInPath =>
      enabled ? validatedSameOriginRelativePath(signInPath) : null;

  /// Returns [safeLaunchPath] with sanitized optional `launchToken`,
  /// `property`, `returnToPlanId`, `targetLevelId`, and `hintDoorwayId` query
  /// parameters appended, or null when unavailable or unsafe.
  String? safeLaunchPathWithParams({
    String? launchToken,
    String? propertyId,
    String? returnToPlanId,
    String? targetLevelId,
    String? hintDoorwayId,
  }) => _appendValidatedSameOriginParams(safeLaunchPath, {
    'launchToken': launchToken,
    'property': propertyId,
    'returnToPlanId': returnToPlanId,
    'targetLevelId': targetLevelId,
    'hintDoorwayId': hintDoorwayId,
  });

  /// Returns [safeSignInPath] with a sanitized optional `property` query
  /// parameter appended, or null when unavailable or unsafe.
  String? safeSignInPathWithParams({String? propertyId}) =>
      _appendValidatedSameOriginParams(safeSignInPath, {
        'property': propertyId,
      });
}

/// Server-advertised capabilities discovered before or after sign-in.
class HostedCapabilities {
  const HostedCapabilities({
    this.version = 1,
    this.roomDraftSource = const HostedRoomDraftSource(enabled: false),
  });

  final int version;
  final HostedRoomDraftSource roomDraftSource;
}

/// Optional unauthenticated capability discovery for a Domowik server.
abstract interface class HostedCapabilitiesClient {
  Future<HostedCapabilities> getCapabilities();
}

/// Structured event emitted when another same-origin tab publishes a room draft.
class RoomDraftPublishedEvent {
  const RoomDraftPublishedEvent({
    this.draftId,
    this.name,
    this.launchToken,
    this.claimDeadlineMs,
    this.returnToPlanId,
    this.targetLevelId,
    this.hintDoorwayId,
  });

  final String? draftId;
  final String? name;
  final String? launchToken;

  /// Optional epoch-millisecond deadline after which the publishing tab will
  /// fall back to direct navigation, so a long-throttled tab will not also
  /// enter placement.
  final int? claimDeadlineMs;

  /// Optional guided multi-room / multi-floor handoff context echoed by the
  /// companion capture page.
  final String? returnToPlanId;
  final String? targetLevelId;
  final String? hintDoorwayId;

  /// Parses a message payload from the `domowik-room-drafts` broadcast channel.
  /// Returns null when [data] is not a room-draft publish message.
  static RoomDraftPublishedEvent? tryParse(Object? data) {
    if (data is! Map) return null;
    final rawType = data['type'];
    if (rawType != null && rawType != 'room-draft-published') {
      return null;
    }
    final draftId = _nonEmptyTrimmed(data['draftId']);
    if (rawType == null && draftId == null) {
      return null;
    }
    final rawDeadline = data['claimDeadlineMs'];
    final claimDeadlineMs = rawDeadline is num && rawDeadline.isFinite
        ? rawDeadline.toInt()
        : null;
    return RoomDraftPublishedEvent(
      draftId: draftId,
      name: _nonEmptyTrimmed(data['name']),
      launchToken: _nonEmptyTrimmed(data['launchToken']),
      claimDeadlineMs: claimDeadlineMs,
      returnToPlanId: validatedOpaqueQueryParam(
        _nonEmptyTrimmed(data['returnToPlanId']),
      ),
      targetLevelId: validatedOpaqueQueryParam(
        _nonEmptyTrimmed(data['targetLevelId']),
      ),
      hintDoorwayId: validatedOpaqueQueryParam(
        _nonEmptyTrimmed(data['hintDoorwayId']),
      ),
    );
  }

  static String? _nonEmptyTrimmed(Object? value) {
    if (value is! String) return null;
    final trimmed = value.trim();
    return trimmed.isEmpty ? null : trimmed;
  }
}

class HostedRoomDraftList {
  const HostedRoomDraftList({required this.drafts, required this.source});

  final List<HostedRoomDraftSummary> drafts;
  final HostedRoomDraftSource source;
}

class HostedRoomDraftDetail {
  const HostedRoomDraftDetail({required this.summary, required this.fragment});

  final HostedRoomDraftSummary summary;
  final Map<String, Object?> fragment;
}

/// Optional hosted room-fragment drafts capability. Kept separate from
/// [AccountClient] and [HostedPlanClient] so existing integrations remain
/// compatible.
abstract interface class HostedRoomDraftClient {
  Future<HostedRoomDraftList> listRoomDrafts(AccountSession session);
  Future<HostedRoomDraftDetail> getRoomDraft(
    AccountSession session,
    String draftId,
  );
  Future<void> deleteRoomDraft(AccountSession session, String draftId);

  /// Opens a validated same-origin relative path in a separate browser tab or
  /// window when supported by the host.
  Future<bool> openSameOriginRoomSource(String relativePath);
}

/// Outcome of committing an immutable hosted room draft directly on the server
/// under the active writer lease (`POST /api/v1/plans/{id}/room-drafts/{draftId}/place`).
class HostedRoomDraftPlacementResult {
  const HostedRoomDraftPlacementResult({
    required this.revision,
    required this.placementId,
    this.roomRecordId,
    this.placedItemIds = const [],
    this.fallbackAssetCount = 0,
  });

  final String revision;
  final String placementId;
  final String? roomRecordId;
  final List<String> placedItemIds;
  final int fallbackAssetCount;
}

/// Optional server-side room-draft placement capability so hosted plans record
/// placement provenance atomically inside the server commit transaction.
abstract interface class HostedRoomDraftPlacementClient {
  Future<HostedRoomDraftPlacementResult> placeRoomDraft(
    AccountSession session,
    String planId,
    String draftId, {
    required String leaseId,
    required String expectedRevision,
    required String levelId,
    required Map<String, Object?> placement,
    bool preferParametric = true,
  });
}

/// Optional: the item models a hosted room draft names, fetched with the
/// same credentials as the draft itself.
abstract interface class HostedRoomDraftAssetClient {
  /// The GLB stored for `sha256:[hex]` under [draftId]
  /// (`GET /api/v1/room-drafts/{draftId}/assets/{hex}`), or null when the
  /// server has none (404). Throws [AccountException] for any other failure,
  /// a non-GLB answer or one over 128 KiB.
  Future<Uint8List?> getRoomDraftAsset(
    AccountSession session,
    String draftId,
    String hex,
  );
}

/// Optional capability mixin indicating whether a hosted client can actually
/// launch same-origin room-source pages (true in browser hosts; false in
/// native desktop clients where `openSameOriginRoomSource` is a no-op).
abstract interface class RoomSourceLaunchCapability {
  bool get supportsSameOriginRoomLaunch;
}

/// Optional lifecycle hook for hosted room draft clients that can notify the
/// editor when another same-origin tab publishes or updates a room draft.
abstract interface class RoomDraftChangeSource {
  /// Subscribes [onChange] and returns an unsubscribe callback.
  void Function() subscribeRoomDraftChanges(void Function() onChange);
}

/// Optional lifecycle hook for hosted room draft clients that deliver
/// structured publish events from another same-origin tab.
abstract interface class RoomDraftEventSource {
  /// Subscribes [onEvent] and returns an unsubscribe callback.
  void Function() subscribeRoomDraftEvents(
    void Function(RoomDraftPublishedEvent event) onEvent,
  );
}

/// Two-phase handoff states sent by an originating browser editor tab when
/// claiming and accepting a correlated room-draft broadcast.
enum RoomDraftPlacementHandoffState { claiming, accepted, declined }

/// Optional handshake hook allowing an originating browser editor tab to
/// coordinate correlated room-draft handoff over BroadcastChannel so the
/// companion capture tab never opens a duplicate editor or gets stuck on a
/// failed fetch.
abstract interface class RoomDraftPlacementAcknowledger {
  void sendRoomDraftPlacementHandoff({
    required String draftId,
    required String launchToken,
    required RoomDraftPlacementHandoffState state,
  });
}

/// Optional browser-hosted navigation helpers for validated same-origin
/// redirects and in-place query parameter cleanup without page reloads.
abstract interface class SameOriginNavigationClient {
  /// Navigates the current browser window to a validated same-origin
  /// [relativePath]. Returns false when rejected or unsupported.
  Future<bool> navigateSameOrigin(String relativePath);

  /// Strips [paramNames] from the current browser URL via
  /// `history.replaceState` without reloading the page.
  void replaceBrowserQueryParamRemoval(Set<String> paramNames);
}

/// Optional lifecycle hook for hosted plan clients whose host tears down
/// synchronously on close without running async close handlers (a browser tab
/// or window closing). Implementations issue a best-effort keepalive lease
/// release when the page hides/unloads.
abstract interface class UnloadLeaseReleaser {
  void registerUnloadLease(
    AccountSession session,
    String planId,
    String leaseId,
  );
  void unregisterUnloadLease(String planId, String leaseId);
}

/// Who is signed in and what their account holds on the server.
class AccountProfile {
  const AccountProfile({
    required this.email,
    required this.plans,
    this.planLimit,
  });

  /// Reads the answers of `GET auth/me` and `GET plans`. [planLimit] is null
  /// when the server does not report one.
  factory AccountProfile.fromJson(Object? me, Object? plans) {
    if (me is! Map || me['username'] is! String || plans is! List) {
      throw const AccountException('The server sent an unexpected answer');
    }
    final limit = me['planLimit'];
    return AccountProfile(
      email: me['username'] as String,
      planLimit: limit is int ? limit : null,
      plans: [
        for (final plan in plans)
          if (plan is Map &&
              plan['title'] is String &&
              plan['updatedAtEpoch'] is int)
            HostedPlan(
              id: plan['id'] is String ? plan['id'] as String : '',
              title: plan['title'] as String,
              revision: plan['revision'] is String
                  ? plan['revision'] as String
                  : '',
              updatedAt: DateTime.fromMillisecondsSinceEpoch(
                (plan['updatedAtEpoch'] as int) * 1000,
              ),
            ),
      ],
    );
  }

  final String email;
  final List<HostedPlan> plans;
  final int? planLimit;
}

class AccountException implements Exception {
  const AccountException(this.message, {this.statusCode, this.code});
  final String message;
  final int? statusCode;
  final String? code;
  @override
  String toString() => message;
}

/// Signs in and out of a Domowik server.
abstract interface class AccountClient {
  ServerEndpoint get server;

  /// Whether signing in leaves the editor (a browser page navigates to the
  /// server), so unsaved work must be settled first.
  bool get signInLeavesEditor;

  /// The session already in place when the editor starts, if any.
  Future<AccountSession?> restore();

  /// Signs in. In a browser the page leaves for the server's sign-in and
  /// this returns null; the session is restored when the editor loads again.
  Future<AccountSession?> signIn();
  Future<void> signOut(AccountSession session);

  /// The signed-in account and its plans on the server.
  Future<AccountProfile> profile(AccountSession session);
}
