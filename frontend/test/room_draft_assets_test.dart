import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/platform/account_native.dart';
import 'package:domowik_editor/room_placement.dart';
import 'package:flutter_test/flutter_test.dart';

const _session = AccountSession(token: 'api-token', tokenId: 'token-1');
final _hex = 'ab' * 32;

void main() {
  group('GET /api/v1/room-drafts/{id}/assets/{hex}', () {
    late HttpServer server;
    late NativeAccountClient client;
    late List<({String path, String? authorization})> received;
    var status = HttpStatus.ok;
    var type = 'model/gltf-binary';
    var body = <int>[];

    setUp(() async {
      received = [];
      status = HttpStatus.ok;
      type = 'model/gltf-binary';
      body = [0x67, 0x6c, 0x54, 0x46];
      server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
      server.listen((request) async {
        received.add((
          path: request.uri.path,
          authorization: request.headers.value('authorization'),
        ));
        request.response
          ..statusCode = status
          ..headers.set('content-type', type)
          ..add(body);
        await request.response.close();
      });
      client = NativeAccountClient(
        ServerEndpoint('http://127.0.0.1:${server.port}'),
      );
    });

    tearDown(() => server.close(force: true));

    test('returns the bytes with the draft credentials', () async {
      final HostedRoomDraftAssetClient assets = client;
      final bytes = await assets.getRoomDraftAsset(_session, 'draft 1', _hex);
      expect(bytes, body);
      expect(
        received.single.path,
        '/api/v1/room-drafts/draft%201/assets/$_hex',
      );
      expect(received.single.authorization, 'Bearer api-token');
    });

    test('a 404 is no model, not an error', () async {
      status = HttpStatus.notFound;
      type = 'application/json';
      body = '{"error":"not found"}'.codeUnits;
      expect(await client.getRoomDraftAsset(_session, 'd-1', _hex), isNull);
    });

    test(
      'refuses other failures, wrong types, oversize and bad digests',
      () async {
        status = HttpStatus.unauthorized;
        await expectLater(
          client.getRoomDraftAsset(_session, 'd-1', _hex),
          throwsA(isA<AccountException>()),
        );
        status = HttpStatus.ok;
        type = 'application/octet-stream';
        await expectLater(
          client.getRoomDraftAsset(_session, 'd-1', _hex),
          throwsA(isA<AccountException>()),
        );
        type = 'model/gltf-binary';
        body = Uint8List(128 * 1024 + 1);
        await expectLater(
          client.getRoomDraftAsset(_session, 'd-1', _hex),
          throwsA(isA<AccountException>()),
        );
        final requests = received.length;
        for (final bad in ['AB' * 32, 'ab' * 31, '../${'ab' * 31}']) {
          await expectLater(
            client.getRoomDraftAsset(_session, 'd-1', bad),
            throwsA(isA<AccountException>()),
          );
        }
        expect(
          received,
          hasLength(requests),
          reason: 'nothing sent for a bad digest',
        );
      },
    );
  });

  group('fetchRoomModels', () {
    final a = 'sha256:${'aa' * 32}';
    final b = 'sha256:${'bb' * 32}';
    final c = 'sha256:${'cc' * 32}';

    test('tries the draft first and the catalog only on a 404', () async {
      final hostedAsked = <String>[];
      final catalogAsked = <String>[];
      final models = await fetchRoomModels(
        [a, b, c],
        hosted: (hex) async {
          hostedAsked.add(hex);
          if (hex == 'cc' * 32) throw const AccountException('offline');
          return hex == 'aa' * 32 ? Uint8List.fromList([1]) : null;
        },
        catalog: (digest) async {
          catalogAsked.add(digest);
          return digest == b ? Uint8List.fromList([2]) : null;
        },
      );
      expect(hostedAsked, ['aa' * 32, 'bb' * 32, 'cc' * 32]);
      expect(catalogAsked, [b], reason: 'a failed fetch is not a 404');
      expect(models.keys, [a, b]);
    });

    test('gives up on models that do not arrive in time', () async {
      final models = await fetchRoomModels(
        [a, b],
        hosted: (hex) => hex == 'aa' * 32
            ? Future.value(Uint8List.fromList([1]))
            : Completer<Uint8List?>().future,
        budget: const Duration(milliseconds: 50),
      );
      expect(models.keys, [a], reason: 'a stalled fetch leaves a box');
    });

    test('stops adding models past the fragment total', () async {
      final big = Uint8List(maxRoomModelBytes ~/ 2 + 1);
      final models = await fetchRoomModels([
        a,
        b,
        c,
      ], catalog: (digest) async => digest == c ? Uint8List(1) : big);
      expect(models.keys, [a, c]);
    });

    test('lists unique well-formed digests without the placeholder', () {
      final fragment = RoomFragmentSource(
        fileName: 'f',
        json: {
          'items': [
            {'digest': a},
            {'digest': placeholderModelDigest},
            {'digest': a},
            {'digest': 'sha256:${'AA' * 32}'},
            {'digest': b},
            {'name': 'no digest'},
          ],
        },
        name: 'f',
        vertexCount: 4,
        openingCount: 0,
      );
      expect(fragment.modelDigests, [a, b]);
    });
  });
}
