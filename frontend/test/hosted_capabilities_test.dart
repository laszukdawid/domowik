import 'dart:convert';
import 'dart:io';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/platform/account_native.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('GET /api/v1/capabilities', () {
    late HttpServer server;
    late NativeAccountClient client;
    late List<({String method, String path, HttpHeaders headers})> received;
    var status = HttpStatus.ok;
    var body = '';

    setUp(() async {
      received = [];
      status = HttpStatus.ok;
      body = '';
      server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
      server.listen((request) async {
        received.add((
          method: request.method,
          path: request.uri.path,
          headers: request.headers,
        ));
        request.response
          ..statusCode = status
          ..write(body);
        await request.response.close();
      });
      client = NativeAccountClient(
        ServerEndpoint('http://127.0.0.1:${server.port}'),
      );
    });

    tearDown(() => server.close(force: true));

    test(
      'parses enabled photoCapture capability without authentication',
      () async {
        body = jsonEncode({
          'version': 1,
          'roomDraftSource': {
            'enabled': true,
            'kind': 'photoCapture',
            'launchPath': '/capture/',
            'signInPath': '/api/v1/auth/sign-in?target=capture',
            'label': 'Scan room from photos',
          },
        });

        final HostedCapabilitiesClient capsClient = client;
        final caps = await capsClient.getCapabilities();

        expect(received, hasLength(1));
        expect(received.single.method, 'GET');
        expect(received.single.path, '/api/v1/capabilities');
        expect(received.single.headers.value('authorization'), isNull);
        expect(received.single.headers.value('x-domowik-csrf'), isNull);
        expect(received.single.headers.value('cookie'), isNull);

        expect(caps.version, 1);
        expect(caps.roomDraftSource.enabled, isTrue);
        expect(caps.roomDraftSource.kind, 'photoCapture');
        expect(caps.roomDraftSource.isPhotoCapture, isTrue);
        expect(caps.roomDraftSource.launchPath, '/capture/');
        expect(caps.roomDraftSource.safeLaunchPath, '/capture/');
        expect(
          caps.roomDraftSource.signInPath,
          '/api/v1/auth/sign-in?target=capture',
        );
        expect(
          caps.roomDraftSource.safeSignInPath,
          '/api/v1/auth/sign-in?target=capture',
        );
        expect(caps.roomDraftSource.label, 'Scan room from photos');
      },
    );

    test('parses disabled capability cleanly', () async {
      body = jsonEncode({
        'version': 2,
        'roomDraftSource': {'enabled': false},
      });

      final caps = await client.getCapabilities();
      expect(caps.version, 2);
      expect(caps.roomDraftSource.enabled, isFalse);
      expect(caps.roomDraftSource.isPhotoCapture, isFalse);
      expect(caps.roomDraftSource.safeLaunchPath, isNull);
      expect(caps.roomDraftSource.safeSignInPath, isNull);
    });

    test(
      'falls back to disabled on 404, 405, and 500 without throwing',
      () async {
        for (final code in [
          HttpStatus.notFound,
          HttpStatus.methodNotAllowed,
          HttpStatus.internalServerError,
        ]) {
          status = code;
          body = '{"code":"not-found","message":"missing"}';
          final caps = await client.getCapabilities();
          expect(caps.version, 1, reason: 'HTTP $code');
          expect(caps.roomDraftSource.enabled, isFalse, reason: 'HTTP $code');
          expect(
            caps.roomDraftSource.isPhotoCapture,
            isFalse,
            reason: 'HTTP $code',
          );
        }
      },
    );

    test('falls back to disabled on malformed or non-object JSON', () async {
      for (final raw in ['{broken json', '[]', '"ok"', 'null', '']) {
        body = raw;
        final caps = await client.getCapabilities();
        expect(caps.version, 1, reason: 'body=$raw');
        expect(caps.roomDraftSource.enabled, isFalse, reason: 'body=$raw');
      }
    });

    test('falls back to disabled on network error without throwing', () async {
      final port = server.port;
      await server.close(force: true);
      final unreachable = NativeAccountClient(
        ServerEndpoint('http://127.0.0.1:$port'),
      );
      final caps = await unreachable.getCapabilities();
      expect(caps.version, 1);
      expect(caps.roomDraftSource.enabled, isFalse);
      expect(caps.roomDraftSource.isPhotoCapture, isFalse);
    });

    test(
      'listRoomDrafts parses kind and signInPath in source when present',
      () async {
        body = jsonEncode({
          'drafts': [],
          'source': {
            'enabled': true,
            'kind': 'photoCapture',
            'launchPath': '/capture/',
            'signInPath': '/api/v1/auth/sign-in?target=capture',
            'label': 'Scan room from photos',
          },
        });

        final list = await client.listRoomDrafts(
          const AccountSession(token: 'tok'),
        );
        expect(list.source.enabled, isTrue);
        expect(list.source.kind, 'photoCapture');
        expect(list.source.isPhotoCapture, isTrue);
        expect(list.source.safeLaunchPath, '/capture/');
        expect(
          list.source.safeSignInPath,
          '/api/v1/auth/sign-in?target=capture',
        );
        expect(list.source.label, 'Scan room from photos');
      },
    );

    test(
      'no server configured returns null client and makes zero requests',
      () {
        expect(
          createAccountClient(savedServerUrl: ''),
          isNull,
          reason: 'anonymous/local mode must not create a hosted client',
        );
        expect(received, isEmpty);
      },
    );
  });

  group('same-origin path and query parameter safety', () {
    test(
      'validatedSameOriginRelativePath accepts safe paths and rejects attacks',
      () {
        expect(validatedSameOriginRelativePath('/capture/'), '/capture/');
        expect(
          validatedSameOriginRelativePath(
            '/api/v1/auth/sign-in?target=capture',
          ),
          '/api/v1/auth/sign-in?target=capture',
        );
        expect(
          validatedSameOriginRelativePath('/room-source/?mode=fast&v=1'),
          '/room-source/?mode=fast&v=1',
        );

        for (final unsafe in [
          null,
          '',
          '   ',
          '//evil.com',
          '//evil.com/capture/',
          'https://evil.com',
          'https://evil.com/capture/',
          'http://evil.com/',
          'javascript:alert(1)',
          'relative/path',
          '/../secret',
          '/capture/../../etc/passwd',
          '/capture\\evil',
          r'/\evil.com',
          '/capture/?next=https://evil.com',
          '/capture/\nSet-Cookie: a=1',
          '/capture/\r\n',
          '/capture/\tfoo',
          '/capture/\x00',
          '/capture/\x7f',
          '/capture/ with space',
          '/capture/ünicode',
        ]) {
          expect(
            validatedSameOriginRelativePath(unsafe),
            isNull,
            reason: 'must reject: $unsafe',
          );
        }
      },
    );

    test('safeLaunchPathWithParams appends only sanitized params and blocks redirects', () {
      const source = HostedRoomDraftSource(
        enabled: true,
        kind: 'photoCapture',
        launchPath: '/capture/',
        signInPath: '/api/v1/auth/sign-in?target=capture',
        label: 'Scan room from photos',
      );

      expect(source.safeLaunchPathWithParams(), '/capture/');
      expect(
        source.safeLaunchPathWithParams(launchToken: 'tok_Abc-123'),
        '/capture/?launchToken=tok_Abc-123',
      );
      expect(
        source.safeLaunchPathWithParams(
          launchToken: 'tok_1',
          propertyId: 'prop-42_ok',
        ),
        '/capture/?launchToken=tok_1&property=prop-42_ok',
      );

      // Malicious or malformed tokens are dropped rather than injected.
      expect(
        source.safeLaunchPathWithParams(
          launchToken: 'ok&redirect=https://evil.com',
          propertyId: '../admin',
        ),
        '/capture/',
      );
      expect(
        source.safeLaunchPathWithParams(
          launchToken: 'a' * 129,
          propertyId: 'prop-valid',
        ),
        '/capture/?property=prop-valid',
      );
      expect(
        source.safeLaunchPathWithParams(
          launchToken: 'has space',
          propertyId: 'bad\nheader',
        ),
        '/capture/',
      );

      // Existing query parameters and percent-encoded paths are preserved.
      const existingQuery = HostedRoomDraftSource(
        enabled: true,
        launchPath: '/my%20source/?mode=quick',
      );
      expect(
        existingQuery.safeLaunchPathWithParams(launchToken: 'tok_9'),
        '/my%20source/?mode=quick&launchToken=tok_9',
      );

      // Sign-in path preserves existing query params and appends sanitized property.
      expect(
        source.safeSignInPathWithParams(propertyId: 'prop-7'),
        '/api/v1/auth/sign-in?target=capture&property=prop-7',
      );
      expect(
        source.safeSignInPathWithParams(propertyId: 'bad/hint'),
        '/api/v1/auth/sign-in?target=capture',
      );

      // Unsafe base paths or disabled sources always return null.
      for (final badPath in [
        '//evil.com/capture/',
        'https://evil.com/',
        '../x',
      ]) {
        final bad = HostedRoomDraftSource(
          enabled: true,
          kind: 'photoCapture',
          launchPath: badPath,
          signInPath: badPath,
        );
        expect(bad.safeLaunchPath, isNull, reason: badPath);
        expect(
          bad.safeLaunchPathWithParams(launchToken: 'tok_1'),
          isNull,
          reason: badPath,
        );
        expect(bad.safeSignInPath, isNull, reason: badPath);
        expect(
          bad.safeSignInPathWithParams(propertyId: 'prop-1'),
          isNull,
          reason: badPath,
        );
      }

      const disabled = HostedRoomDraftSource(
        enabled: false,
        kind: 'photoCapture',
        launchPath: '/capture/',
        signInPath: '/api/v1/auth/sign-in?target=capture',
      );
      expect(disabled.isPhotoCapture, isFalse);
      expect(disabled.safeLaunchPath, isNull);
      expect(disabled.safeLaunchPathWithParams(launchToken: 'tok_1'), isNull);
      expect(disabled.safeSignInPath, isNull);
      expect(disabled.safeSignInPathWithParams(propertyId: 'prop-1'), isNull);
    });

    test('relativeUriWithoutQueryParams strips requested params cleanly', () {
      expect(
        relativeUriWithoutQueryParams(
          Uri.parse('https://planner.example/?placeDraft=d-1'),
          const {'placeDraft'},
        ),
        '/',
      );
      expect(
        relativeUriWithoutQueryParams(
          Uri.parse('https://planner.example/?placeDraft=d-1&property=prop-42'),
          const {'placeDraft'},
        ),
        '/?property=prop-42',
      );
      expect(
        relativeUriWithoutQueryParams(
          Uri.parse(
            'https://planner.example/my%20app/?placeDraft=d-1&property=p1#view',
          ),
          const {'placeDraft'},
        ),
        '/my%20app/?property=p1#view',
      );
      expect(
        relativeUriWithoutQueryParams(
          Uri.parse('https://planner.example/?property=prop-42'),
          const {'placeDraft'},
        ),
        isNull,
      );
      expect(
        relativeUriWithoutQueryParams(
          Uri.parse('https://planner.example/'),
          const {'placeDraft'},
        ),
        isNull,
      );
    });
  });

  group('HostedRoomDraftSource & RoomDraftPublishedEvent compatibility', () {
    test(
      'legacy HostedRoomDraftSource constructor remains backwards-compatible',
      () {
        const legacy = HostedRoomDraftSource(
          enabled: true,
          launchPath: '/external-source/',
          label: 'Launch Room Source',
        );
        expect(legacy.enabled, isTrue);
        expect(legacy.kind, isNull);
        expect(legacy.isPhotoCapture, isFalse);
        expect(legacy.safeLaunchPath, '/external-source/');
        expect(legacy.safeSignInPath, isNull);
        expect(legacy.label, 'Launch Room Source');
      },
    );

    test(
      'RoomDraftPublishedEvent parses structured broadcast payloads safely',
      () {
        final full = RoomDraftPublishedEvent.tryParse({
          'type': 'room-draft-published',
          'draftId': 'draft-42',
          'name': 'Living room',
          'launchToken': 'tok_xyz',
        });
        expect(full, isNotNull);
        expect(full!.draftId, 'draft-42');
        expect(full.name, 'Living room');
        expect(full.launchToken, 'tok_xyz');

        final minimal = RoomDraftPublishedEvent.tryParse({
          'type': 'room-draft-published',
        });
        expect(minimal, isNotNull);
        expect(minimal!.draftId, isNull);
        expect(minimal.name, isNull);
        expect(minimal.launchToken, isNull);

        final legacy = RoomDraftPublishedEvent.tryParse({
          'draftId': '  draft-7  ',
          'name': '   ',
          'launchToken': 123,
        });
        expect(legacy, isNotNull);
        expect(legacy!.draftId, 'draft-7');
        expect(legacy.name, isNull);
        expect(legacy.launchToken, isNull);

        expect(
          RoomDraftPublishedEvent.tryParse({
            'type': 'room-draft-deleted',
            'draftId': 'draft-42',
          }),
          isNull,
        );
        expect(RoomDraftPublishedEvent.tryParse({}), isNull);
        expect(
          RoomDraftPublishedEvent.tryParse('room-draft-published'),
          isNull,
        );
        expect(RoomDraftPublishedEvent.tryParse(null), isNull);
      },
    );

    test('guided capture context params sanitize cleanly in launch URLs and broadcast events', () {
      const source = HostedRoomDraftSource(
        enabled: true,
        kind: 'photoCapture',
        launchPath: '/survey/',
      );
      final launch = source.safeLaunchPathWithParams(
        launchToken: 'tok_1',
        propertyId: 'prop_7',
        returnToPlanId: 'plan_11',
        targetLevelId: 'lvl_2',
        hintDoorwayId: 'door_9',
      );
      expect(launch, isNotNull);
      final uri = Uri.parse('https://planner.example$launch');
      expect(uri.path, '/survey/');
      expect(uri.queryParameters, {
        'launchToken': 'tok_1',
        'property': 'prop_7',
        'returnToPlanId': 'plan_11',
        'targetLevelId': 'lvl_2',
        'hintDoorwayId': 'door_9',
      });

      // Unsafe / non-opaque values are dropped while safe ones stay intact.
      final sanitized = source.safeLaunchPathWithParams(
        launchToken: 'tok_2',
        returnToPlanId: '../evil',
        targetLevelId: 'lvl_ok',
        hintDoorwayId: 'bad value with space',
      );
      expect(sanitized, '/survey/?launchToken=tok_2&targetLevelId=lvl_ok');

      final evt = RoomDraftPublishedEvent.tryParse({
        'type': 'room-draft-published',
        'draftId': 'draft-88',
        'launchToken': 'tok_1',
        'returnToPlanId': 'plan_11',
        'targetLevelId': 'lvl_2',
        'hintDoorwayId': 'door_9',
      });
      expect(evt, isNotNull);
      expect(evt!.returnToPlanId, 'plan_11');
      expect(evt.targetLevelId, 'lvl_2');
      expect(evt.hintDoorwayId, 'door_9');

      final badEvt = RoomDraftPublishedEvent.tryParse({
        'type': 'room-draft-published',
        'draftId': 'draft-89',
        'returnToPlanId': 'https://evil.example',
        'targetLevelId': 'lvl_ok',
        'hintDoorwayId': 'door/bad',
      });
      expect(badEvt, isNotNull);
      expect(badEvt!.returnToPlanId, isNull);
      expect(badEvt.targetLevelId, 'lvl_ok');
      expect(badEvt.hintDoorwayId, isNull);
    });
  });
}
