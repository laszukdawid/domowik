import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/platform/account_native.dart';
import 'package:domowik_editor/sha256.dart';
import 'package:flutter_test/flutter_test.dart';

/// A stand-in for the Domowik server's desktop sign-in routes.
class FakeServer {
  late final HttpServer _server;
  String? challenge;
  bool refuseToken = false;
  final revoked = <String>[];

  Uri get origin => Uri.parse('http://127.0.0.1:${_server.port}');

  Future<void> start() async {
    _server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    _server.listen(_handle);
  }

  Future<void> stop() => _server.close(force: true);

  Future<void> _handle(HttpRequest request) async {
    final response = request.response;
    final path = request.uri.path;
    if (request.method == 'GET' && path == '/api/v1/auth/desktop') {
      final q = request.uri.queryParameters;
      expect(q['code_challenge_method'], 'S256');
      expect(q['redirect_uri'], startsWith('http://127.0.0.1:'));
      challenge = q['code_challenge'];
      response
        ..statusCode = HttpStatus.found
        ..headers.set(
          HttpHeaders.locationHeader,
          '${q['redirect_uri']}?code=one-time-code&state=${q['state']}',
        );
    } else if (request.method == 'POST' &&
        path == '/api/v1/auth/desktop/token') {
      final body = jsonDecode(
        await utf8.decoder.bind(request).join(),
      ) as Map<String, dynamic>;
      final sent = base64Url
          .encode(sha256(ascii.encode(body['codeVerifier'] as String)))
          .replaceAll('=', '');
      if (refuseToken ||
          request.headers.value('x-domowik-csrf') == null ||
          body['code'] != 'one-time-code' ||
          sent != challenge) {
        response
          ..statusCode = HttpStatus.unauthorized
          ..write(jsonEncode({'message': 'signing in could not be completed'}));
      } else {
        response
          ..statusCode = HttpStatus.created
          ..write(
            jsonEncode({
              'id': 'token-id',
              'name': 'desktop',
              'token': 'dmk_secret',
              'expiresInSeconds': 2592000,
            }),
          );
      }
    } else if (request.method == 'GET' &&
        (path == '/api/v1/auth/me' || path == '/api/v1/plans')) {
      if (request.headers.value('authorization') != 'Bearer dmk_secret') {
        response.statusCode = HttpStatus.unauthorized;
      } else {
        response.write(
          path == '/api/v1/auth/me'
              ? '{"userId":"u","username":"ann@example.com","planLimit":1}'
              : '[{"id":"p","title":"Flat","revision":"1","storedBytes":10,'
                    '"journalLen":0,"updatedAtEpoch":1793059200}]',
        );
      }
    } else if (request.method == 'DELETE' &&
        path == '/api/v1/tokens/token-id') {
      revoked.add(request.headers.value('authorization')!);
      response.statusCode = HttpStatus.noContent;
    } else {
      response.statusCode = HttpStatus.notFound;
    }
    await response.close();
  }
}

/// A browser that follows the server's redirect to the app's loopback.
Future<void> followingBrowser(Uri url) async {
  final client = HttpClient();
  try {
    final response = await (await client.getUrl(url)).close();
    await response.drain<void>();
  } finally {
    client.close(force: true);
  }
}

void main() {
  test('accepts only an HTTPS origin, or HTTP on loopback', () {
    expect(
      ServerEndpoint('https://planner.example').api('auth/me').toString(),
      'https://planner.example/api/v1/auth/me',
    );
    expect(ServerEndpoint('http://127.0.0.1:8080/').origin.port, 8080);
    for (final url in [
      'http://planner.example',
      'https://planner.example/api',
      'https://planner.example?x=1',
      'https://user@planner.example',
      'ftp://planner.example',
      'planner.example',
    ]) {
      expect(() => ServerEndpoint(url), throwsFormatException, reason: url);
    }
  });

  group('native sign-in', () {
    late FakeServer server;
    setUp(() async {
      server = FakeServer();
      await server.start();
    });
    tearDown(() => server.stop());

    test('signs in through the browser and signs out', () async {
      final client = NativeAccountClient(
        ServerEndpoint(server.origin.toString()),
        openBrowser: followingBrowser,
      );
      final session = (await client.signIn())!;
      expect(session.token, 'dmk_secret');
      expect(session.tokenId, 'token-id');
      final profile = await client.profile(session);
      expect(profile.email, 'ann@example.com');
      expect(profile.planLimit, 1);
      expect(profile.plans.single.title, 'Flat');
      expect(
        profile.plans.single.updatedAt,
        DateTime.fromMillisecondsSinceEpoch(1793059200000),
      );
      await expectLater(
        client.profile(const AccountSession(token: 'stale')),
        throwsA(isA<AccountException>()),
      );
      await client.signOut(session);
      expect(server.revoked, ['Bearer dmk_secret']);
    });

    test('reports a refused code', () async {
      server.refuseToken = true;
      final client = NativeAccountClient(
        ServerEndpoint(server.origin.toString()),
        openBrowser: followingBrowser,
      );
      await expectLater(
        client.signIn(),
        throwsA(
          isA<AccountException>().having(
            (e) => e.message,
            'message',
            contains('signing in could not be completed'),
          ),
        ),
      );
    });

    test(
      'ignores a callback for another sign-in and gives up in time',
      () async {
        final client = NativeAccountClient(
          ServerEndpoint(server.origin.toString()),
          timeout: const Duration(milliseconds: 300),
          openBrowser: (url) async {
            final redirect = Uri.parse(url.queryParameters['redirect_uri']!);
            await followingBrowser(
              redirect.replace(
                queryParameters: {'code': 'x', 'state': 'other'},
              ),
            );
          },
        );
        await expectLater(client.signIn(), throwsA(isA<AccountException>()));
      },
    );

    test('reports a browser that cannot be opened', () async {
      final client = NativeAccountClient(
        ServerEndpoint(server.origin.toString()),
        openBrowser: (_) async =>
            throw const AccountException('Could not open the web browser'),
      );
      await expectLater(client.signIn(), throwsA(isA<AccountException>()));
    });
  });

  for (final scheme in ['http', 'https']) {
    test('an answer cut short over $scheme is reported, not thrown', () async {
      final server = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
      server.listen((socket) {
        socket.first.then((_) async {
          socket.write(
            'HTTP/1.1 200 OK\r\nContent-Length: 128\r\n'
            'Connection: close\r\n\r\n{"username":',
          );
          await socket.close();
        });
      });
      addTearDown(server.close);
      final client = NativeAccountClient(
        ServerEndpoint('$scheme://127.0.0.1:${server.port}'),
      );
      await expectLater(
        client.profile(const AccountSession(token: 'dmk_secret')),
        throwsA(isA<AccountException>()),
      );
    });
  }

  test('the desktop server: override, then preference, then the default', () {
    expect(effectiveServerUrl(), defaultServerUrl);
    expect(defaultServerUrl, 'https://planner.homehero.pro');
    expect(effectiveServerUrl(saved: ''), '');
    expect(effectiveServerUrl(saved: 'https://a.example'), 'https://a.example');
    expect(
      effectiveServerUrl(override: '', saved: 'https://a.example'),
      '',
      reason: 'an empty override turns accounts off',
    );
    expect(
      effectiveServerUrl(override: ' https://b.example ', saved: ''),
      'https://b.example',
    );
    expect(
      ServerEndpoint('https://Planner.Example/').canonical,
      ServerEndpoint('https://planner.example').canonical,
    );
  });

  test(
    'the desktop client follows the preference and makes no request',
    () {
      expect(createAccountClient(savedServerUrl: ''), isNull);
      expect(createAccountClient(savedServerUrl: 'ftp://nope'), isNull);
      final client = createAccountClient(
        savedServerUrl: 'https://planner.example',
      )!;
      expect(client.server.canonical, 'https://planner.example');
      expect(client.signInLeavesEditor, isFalse);
      expect(
        createAccountClient()!.server.canonical,
        'https://planner.homehero.pro',
      );
    },
    skip: Platform.environment.containsKey(serverUrlSetting)
        ? '$serverUrlSetting overrides the preference here'
        : false,
  );

  group('desktop plan requests', () {
    late RecordingServer server;
    late NativeAccountClient client;
    const session = AccountSession(token: 'dmk_secret', tokenId: 't1');
    var status = 200;
    var answer = '';
    Map<String, String> headers = {};
    List<int>? bytes;

    setUp(() async {
      status = 200;
      answer = '';
      headers = {};
      bytes = null;
      server = RecordingServer((request, response) async {
        response.statusCode = status;
        headers.forEach(response.headers.set);
        if (bytes != null) {
          response.add(bytes!);
        } else {
          response.write(answer);
        }
      });
      await server.start();
      client = NativeAccountClient(ServerEndpoint(server.origin.toString()));
    });
    tearDown(() => server.stop());

    test('authenticate with the token alone and take api leases', () async {
      answer = '{"leaseId":"l1","revision":"7","expiresInSeconds":90}';
      final lease = await client.acquireLease(session, 'p 1');
      expect(lease.leaseId, 'l1');
      expect(lease.revision, '7');
      expect(lease.mode, 'api');
      final sent = server.received.single;
      expect(sent.method, 'POST');
      expect(sent.path, '/api/v1/plans/p%201/lease');
      expect(sent.headers.value('authorization'), 'Bearer dmk_secret');
      expect(sent.headers.value('x-domowik-csrf'), isNull);
      expect(sent.headers.value('cookie'), isNull);
      expect(sent.headers.value('origin'), isNull);
      expect(sent.headers.contentType?.mimeType, 'application/json');
      expect(jsonDecode(utf8.decode(sent.body)), {'mode': 'api'});
    });

    test('upload, download and save keep revisions exact', () async {
      final package = Uint8List.fromList([1, 2, 3, 0, 255]);
      answer = _plan;
      final imported = await client.importPlan(session, 'My flat', package);
      expect(imported.id, 'p1');
      expect(imported.revision, '7');
      final upload = server.received.last;
      expect(upload.path, '/api/v1/plans/import');
      expect(upload.query, {'title': 'My flat'});
      expect(upload.headers.contentType?.mimeType, 'application/octet-stream');
      expect(upload.body, package);

      bytes = package;
      headers = {'x-domowik-revision': '7'};
      final download = await client.downloadPlan(session, 'p1');
      expect(download.bytes, package);
      expect(download.revision, '7');

      bytes = null;
      headers = {};
      answer = _plan.replaceFirst('"7"', '"8"');
      final saved = await client.savePlanContent(
        session,
        'p1',
        'l1',
        '7',
        package,
      );
      expect(saved.revision, '8');
      final save = server.received.last;
      expect(save.method, 'PUT');
      expect(save.path, '/api/v1/plans/p1/content');
      expect(save.headers.value('x-domowik-lease'), 'l1');
      expect(save.headers.value('if-match'), '"7"');
      expect(save.body, package);

      status = 204;
      answer = '';
      await client.releaseLease(session, 'p1', 'l1');
      expect(jsonDecode(utf8.decode(server.received.last.body)), {
        'leaseId': 'l1',
      });
    });

    test('a download without its revision is refused', () async {
      bytes = [1, 2, 3];
      await expectLater(
        client.downloadPlan(session, 'p1'),
        throwsA(isA<AccountException>()),
      );
    });

    test('refusals keep the status and error code', () async {
      status = 409;
      answer = '{"code":"revision-conflict","message":"changed"}';
      await expectLater(
        client.savePlanContent(session, 'p1', 'l1', '7', Uint8List(1)),
        throwsA(
          isA<AccountException>()
              .having((e) => e.statusCode, 'status', 409)
              .having((e) => e.code, 'code', 'revision-conflict'),
        ),
      );
      status = 409;
      answer = '{"code":"lease-held","message":"held"}';
      await expectLater(
        client.acquireLease(session, 'p1'),
        throwsA(
          isA<AccountException>().having((e) => e.code, 'code', 'lease-held'),
        ),
      );
    });

    test('redirects are refused, not followed', () async {
      status = 302;
      headers = {'location': '${server.origin}/elsewhere'};
      await expectLater(
        client.listPlans(session),
        throwsA(
          isA<AccountException>().having((e) => e.statusCode, 'status', 302),
        ),
      );
      expect(server.received, hasLength(1));
    });

    test('an oversized answer is refused', () async {
      bytes = Uint8List(NativeAccountClient.maxResponseBytes + 1);
      await expectLater(
        client.listPlans(session),
        throwsA(
          isA<AccountException>().having(
            (e) => e.message,
            'message',
            contains('too large'),
          ),
        ),
      );
    });

    test('a slow answer times out', () async {
      final stalled = RecordingServer((request, response) async {
        await Future<void>.delayed(const Duration(seconds: 2));
      });
      await stalled.start();
      addTearDown(stalled.stop);
      await expectLater(
        NativeAccountClient(
          ServerEndpoint(stalled.origin.toString()),
          responseTimeout: const Duration(milliseconds: 200),
        ).listPlans(session),
        throwsA(
          isA<AccountException>().having(
            (e) => e.message,
            'message',
            contains('did not answer'),
          ),
        ),
      );
    });

    test('signing out an expired token still signs out', () async {
      status = 401;
      await client.signOut(session);
      expect(server.received.single.method, 'DELETE');
      expect(server.received.single.path, '/api/v1/tokens/t1');
      status = 404;
      await client.signOut(session);
      expect(server.received, hasLength(2));
      status = 500;
      await expectLater(
        client.signOut(session),
        throwsA(isA<AccountException>()),
      );
    });

    test(
      'deletes an online plan with bearer auth and encodes its id',
      () async {
        status = 204;
        await client.deletePlan(session, 'plan/42');
        final sent = server.received.single;
        expect(sent.method, 'DELETE');
        expect(sent.path, '/api/v1/plans/plan%2F42');
        expect(sent.headers.value('authorization'), 'Bearer dmk_secret');
        expect(sent.body, isEmpty);

        status = 404;
        answer = '{"code":"plan-not-found","message":"missing"}';
        await expectLater(
          client.deletePlan(session, 'plan/42'),
          throwsA(
            isA<AccountException>()
                .having((e) => e.statusCode, 'status', 404)
                .having((e) => e.code, 'code', 'plan-not-found'),
          ),
        );
      },
    );

    test(
      'places a room draft on the server with lease, revision, and encoded ids',
      () async {
        status = 200;
        answer = jsonEncode({
          'placementId': 'placement-1',
          'revision': '8',
          'roomRecordId': 'room-rec-1',
          'placedItemIds': ['asset-1'],
          'roomAssets': {'fallback': 1},
        });
        final result = await client.placeRoomDraft(
          session,
          'plan/42',
          'draft/9',
          leaseId: 'lease-1',
          expectedRevision: '7',
          levelId: 'level-1',
          placement: {'kind': 'origin'},
        );
        final sent = server.received.single;
        expect(sent.method, 'POST');
        expect(sent.path, '/api/v1/plans/plan%2F42/room-drafts/draft%2F9/place');
        expect(sent.headers.value('authorization'), 'Bearer dmk_secret');
        final body = jsonDecode(utf8.decode(sent.body)) as Map;
        expect(body['leaseId'], 'lease-1');
        expect(body['expectedRevision'], '7');
        expect(body['levelId'], 'level-1');
        expect(body['preferParametric'], isTrue);
        expect(body['placement'], {'kind': 'origin'});
        expect(result.placementId, 'placement-1');
        expect(result.revision, '8');
        expect(result.roomRecordId, 'room-rec-1');
        expect(result.placedItemIds, ['asset-1']);
        expect(result.fallbackAssetCount, 1);
      },
    );
  });

  group('desktop token persistence and revocation', () {
    late FakeServer server;
    late Directory tempDir;
    late FileDesktopTokenStore store;

    setUp(() async {
      server = FakeServer();
      await server.start();
      tempDir = await Directory.systemTemp.createTemp('domowik-tokens-');
      store = FileDesktopTokenStore(File('${tempDir.path}/auth/tokens.json'));
    });

    tearDown(() async {
      await server.stop();
      if (await tempDir.exists()) {
        await tempDir.delete(recursive: true);
      }
    });

    test('resolves platform token storage paths safely', () {
      expect(
        desktopTokenFilePath(
          operatingSystem: 'linux',
          environment: {'XDG_CONFIG_HOME': '/tmp/xdg', 'HOME': '/home/alice'},
        ),
        '/tmp/xdg/domowik/auth/tokens.json',
      );
      expect(
        desktopTokenFilePath(
          operatingSystem: 'linux',
          environment: {'HOME': '/home/alice'},
        ),
        '/home/alice/.config/domowik/auth/tokens.json',
      );
      expect(
        desktopTokenFilePath(
          operatingSystem: 'macos',
          environment: {'HOME': '/Users/alice'},
        ),
        '/Users/alice/Library/Application Support/domowik/auth/tokens.json',
      );
      expect(
        desktopTokenFilePath(
          operatingSystem: 'windows',
          environment: {'LOCALAPPDATA': r'C:\Users\alice\AppData\Local'},
        ),
        r'C:\Users\alice\AppData\Local/domowik/auth/tokens.json',
      );
      expect(
        desktopTokenFilePath(operatingSystem: 'linux', environment: const {}),
        isNull,
      );
    });

    test('persists desktop token with owner-only permissions across restarts and revokes on sign-out', () async {
      final now = DateTime.utc(2026, 11, 27, 12);
      final endpoint = ServerEndpoint(server.origin.toString());
      final firstRun = NativeAccountClient(
        endpoint,
        openBrowser: followingBrowser,
        tokenStore: store,
        clock: () => now,
      );
      expect(await firstRun.restore(), isNull);

      final signedIn = (await firstRun.signIn())!;
      expect(signedIn.token, 'dmk_secret');
      expect(signedIn.tokenId, 'token-id');
      expect(await store.file.exists(), isTrue);
      expect(
        tempDir
            .listSync(recursive: true)
            .where((entity) => entity.path.endsWith('.tmp')),
        isEmpty,
      );
      if (!Platform.isWindows) {
        final fileStat = await store.file.stat();
        final dirStat = await store.file.parent.stat();
        expect(fileStat.mode & 0x1ff, 0x180, reason: '0600 owner-only file');
        expect(dirStat.mode & 0x1ff, 0x1c0, reason: '0700 owner-only dir');
      }

      // Simulate app restart with a fresh client instance and no browser call.
      final secondRun = NativeAccountClient(
        endpoint,
        openBrowser: (_) async =>
            fail('restore must not open browser when token is valid'),
        tokenStore: store,
        clock: () => now.add(const Duration(days: 1)),
      );
      final restored = await secondRun.restore();
      expect(restored, isNotNull);
      expect(restored!.token, 'dmk_secret');
      expect(restored.tokenId, 'token-id');

      await secondRun.signOut(restored);
      expect(server.revoked, ['Bearer dmk_secret']);
      expect(await store.read(endpoint.canonical), isNull);
      expect(await store.file.exists(), isFalse);
    });

    test('cleans up persisted token locally even when offline or server fails on sign-out', () async {
      final endpoint = ServerEndpoint(server.origin.toString());
      final client = NativeAccountClient(
        endpoint,
        openBrowser: followingBrowser,
        tokenStore: store,
      );
      final session = (await client.signIn())!;
      expect(await store.read(endpoint.canonical), isNotNull);

      // Stop server so revocation fails with a network error.
      await server.stop();

      // Restoring while offline keeps the saved token instead of wiping it.
      final offlineRestored = await client.restore();
      expect(offlineRestored?.token, session.token);
      expect(await store.read(endpoint.canonical), isNotNull);

      // Explicit sign-out while offline still deletes the local token file.
      await expectLater(
        client.signOut(session),
        throwsA(isA<AccountException>()),
      );
      expect(await store.read(endpoint.canonical), isNull);
      expect(await store.file.exists(), isFalse);
      expect(await client.restore(), isNull);
    });

    test('surfaces local-signout-failed when offline and local credential deletion fails', () async {
      final endpoint = ServerEndpoint(server.origin.toString());
      final client = NativeAccountClient(
        endpoint,
        openBrowser: followingBrowser,
        tokenStore: store,
      );
      final session = (await client.signIn())!;
      await server.stop();

      final unwritableClient = NativeAccountClient(
        endpoint,
        tokenStore: _UnwritableDesktopTokenStore(
          StoredDesktopSession(token: session.token, tokenId: session.tokenId),
        ),
      );
      await expectLater(
        unwritableClient.signOut(session),
        throwsA(
          isA<AccountException>().having(
            (e) => e.code,
            'code',
            'local-signout-failed',
          ),
        ),
      );

      if (!Platform.isWindows && !await _isPosixRoot()) {
        final chmodReadOnly = await Process.run('chmod', [
          '500',
          store.file.parent.path,
        ]);
        expect(chmodReadOnly.exitCode, 0);
        try {
          await expectLater(
            client.signOut(session),
            throwsA(
              isA<AccountException>().having(
                (e) => e.code,
                'code',
                'local-signout-failed',
              ),
            ),
          );
        } finally {
          await Process.run('chmod', ['700', store.file.parent.path]);
        }
        expect(await store.read(endpoint.canonical), isNotNull);
      }

      // Once the directory is writable (or when root bypasses 0500), offline
      // sign-out deletes the local token (throwing only the unconfirmed server
      // revocation error) and a subsequent offline restart restores null.
      await expectLater(
        client.signOut(session),
        throwsA(
          isA<AccountException>().having(
            (e) => e.code,
            'code',
            isNot('local-signout-failed'),
          ),
        ),
      );
      expect(await store.read(endpoint.canonical), isNull);
      expect(
        await NativeAccountClient(endpoint, tokenStore: store).restore(),
        isNull,
      );
    });

    test('parses startup local-only and auth_error URL flags generically', () {
      expect(
        shouldSkipInitialSessionRestore(Uri.parse('https://planner.example/')),
        isFalse,
      );
      expect(
        shouldSkipInitialSessionRestore(
          Uri.parse('https://planner.example/?local=1'),
        ),
        isTrue,
      );
      expect(
        shouldSkipInitialSessionRestore(
          Uri.parse('https://planner.example/?auth_error=access_denied'),
        ),
        isTrue,
      );
      expect(
        startupAuthErrorMessage(Uri.parse('https://planner.example/?local=1')),
        isNull,
      );
      expect(
        startupAuthErrorMessage(
          Uri.parse('https://planner.example/?auth_error=access-denied'),
        ),
        contains('declined or this account is not eligible yet'),
      );
      expect(
        startupAuthErrorMessage(
          Uri.parse('https://planner.example/?auth_error=invalid_state'),
        ),
        contains('request expired'),
      );
      expect(
        startupAuthErrorMessage(
          Uri.parse('https://planner.example/?auth_error=upstream_error'),
        ),
        contains('temporarily unavailable'),
      );
    });

    test('clears expired or server-rejected tokens during restore and isolates servers', () async {
      final now = DateTime.utc(2026, 11, 27, 12);
      final endpoint = ServerEndpoint(server.origin.toString());
      const otherOrigin = 'https://other.planner.example';
      await store.write(
        otherOrigin,
        const StoredDesktopSession(
          token: 'dmk_other',
          tokenId: 'other-id',
          expiresAtEpoch: 4000000000,
        ),
      );

      final client = NativeAccountClient(
        endpoint,
        openBrowser: followingBrowser,
        tokenStore: store,
        clock: () => now,
      );
      await client.signIn();

      // Past the 30-day token expiry: restore drops it locally without using it.
      final expiredClient = NativeAccountClient(
        endpoint,
        tokenStore: store,
        clock: () => now.add(const Duration(days: 31)),
      );
      expect(await expiredClient.restore(), isNull);
      expect(await store.read(endpoint.canonical), isNull);
      expect((await store.read(otherOrigin))?.token, 'dmk_other');

      // Store a stale/revoked token whose /auth/me returns 401: restore clears it.
      await store.write(
        endpoint.canonical,
        const StoredDesktopSession(token: 'dmk_revoked', tokenId: 'revoked-id'),
      );
      expect(await client.restore(), isNull);
      expect(await store.read(endpoint.canonical), isNull);
      expect((await store.read(otherOrigin))?.token, 'dmk_other');
    });
  });
}

/// One request a [RecordingServer] received.
typedef Received = ({
  String method,
  String path,
  Map<String, String> query,
  HttpHeaders headers,
  List<int> body,
});

/// A server that records each request and answers with [reply].
class RecordingServer {
  RecordingServer(this.reply);

  final Future<void> Function(Received request, HttpResponse response) reply;
  final received = <Received>[];
  late final HttpServer _server;

  Uri get origin => Uri.parse('http://127.0.0.1:${_server.port}');

  Future<void> start() async {
    _server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    _server.listen((request) async {
      final body = await request.fold<List<int>>(
        [],
        (all, c) => all..addAll(c),
      );
      final r = (
        method: request.method,
        path: request.uri.path,
        query: request.uri.queryParameters,
        headers: request.headers,
        body: body,
      );
      received.add(r);
      await reply(r, request.response);
      await request.response.close();
    });
  }

  Future<void> stop() => _server.close(force: true);
}

const _plan =
    '{"id":"p1","title":"Flat","revision":"7","updatedAtEpoch":1793059200}';

Future<bool> _isPosixRoot() async {
  if (Platform.isWindows) return false;
  try {
    final result = await Process.run('id', ['-u']);
    return result.exitCode == 0 && (result.stdout as String).trim() == '0';
  } on ProcessException {
    return false;
  }
}

class _UnwritableDesktopTokenStore implements DesktopTokenStore {
  _UnwritableDesktopTokenStore(this._persisted);

  final StoredDesktopSession _persisted;

  @override
  Future<StoredDesktopSession?> read(String serverOrigin) async => _persisted;

  @override
  Future<void> write(String serverOrigin, StoredDesktopSession session) async {}

  @override
  Future<void> delete(
    String serverOrigin, {
    String? matchingToken,
    String? matchingTokenId,
  }) async {
    throw const FileSystemException('Directory is read-only');
  }
}
