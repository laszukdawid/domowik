@TestOn('browser')
library;

import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'package:domowik_editor/account.dart';
import 'package:domowik_editor/platform/account_web.dart';
import 'package:flutter_test/flutter_test.dart';

@JS('globalThis.fetch')
external JSFunction get _fetch;
@JS('globalThis.fetch')
external set _fetch(JSFunction value);

@JS('Response')
extension type _Response._(JSObject _) implements JSObject {
  external factory _Response(JSAny? body, JSObject init);
}

@JS('document.head.insertAdjacentHTML')
external void _insertHtml(String position, String html);
@JS('document.querySelector')
external _Element? _query(String selector);

extension type _Element(JSObject _) implements JSObject {
  external void remove();
}

@JS('Event')
extension type _Event._(JSObject _) implements JSObject {
  external factory _Event(String type);
}

@JS('window.dispatchEvent')
external bool _dispatchWindowEvent(_Event event);

/// One request the editor sent.
typedef Sent = ({
  String url,
  String method,
  String? csrf,
  String credentials,
  String redirect,
  bool? keepalive,
  String? lease,
  String? ifMatch,
  String? contentType,
  String? jsonBody,
  Uint8List? binaryBody,
});

/// Replaces `fetch` with one answering `status` and `body`, or the body
/// [byPath] gives the URL's path, recording calls.
List<Sent> answer(
  int status,
  String? body, {
  Map<String, String>? byPath,
  Map<String, String>? responseHeaders,
  Uint8List? binaryResponse,
}) {
  final sent = <Sent>[];
  final original = _fetch;
  var pendingBinaryResponse = binaryResponse;
  addTearDown(() => _fetch = original);
  _fetch = ((JSString url, JSObject init) {
    final headers = init['headers'] as JSObject;
    final requestBody = init['body'];
    final isBytes = requestBody is JSUint8Array;
    sent.add((
      url: url.toDart,
      method: (init['method'] as JSString).toDart,
      csrf: (headers['X-Domowik-CSRF'] as JSString?)?.toDart,
      credentials: (init['credentials'] as JSString).toDart,
      redirect: (init['redirect'] as JSString).toDart,
      keepalive: (init['keepalive'] as JSBoolean?)?.toDart,
      lease: (headers['X-Domowik-Lease'] as JSString?)?.toDart,
      ifMatch: (headers['If-Match'] as JSString?)?.toDart,
      contentType: (headers['Content-Type'] as JSString?)?.toDart,
      jsonBody: requestBody is JSString ? requestBody.toDart : null,
      binaryBody: isBytes ? requestBody.toDart : null,
    ));
    final reply = byPath?[Uri.parse(url.toDart).path] ?? body;
    final responseBody = pendingBinaryResponse?.toJS ?? reply?.toJS;
    pendingBinaryResponse = null;
    return Future.value(
      _Response(
        responseBody,
        {
              'status': status,
              if (responseHeaders != null) 'headers': responseHeaders,
            }.jsify()!
            as JSObject,
      ),
    ).toJS;
  }).toJS;
  return sent;
}

void main() {
  final origin = Uri.base.origin;

  test('signing in is off unless the page names its own origin', () {
    void removeMeta() => _query('meta[name="domowik-server-url"]')?.remove();
    addTearDown(removeMeta);
    expect(createAccountClient(), isNull);

    _insertHtml('beforeend', '<meta name="domowik-server-url" content="/">');
    expect(createAccountClient()!.server.origin.origin, origin);
    removeMeta();

    _insertHtml(
      'beforeend',
      '<meta name="domowik-server-url" content="https://other.example">',
    );
    expect(createAccountClient(), isNull);
    removeMeta();

    _insertHtml('beforeend', '<meta name="domowik-server-url" content="">');
    expect(createAccountClient(), isNull);
  });

  group('browser session', () {
    final server = ServerEndpoint(origin);

    test('restores a signed-in session, or none', () async {
      final client = BrowserAccountClient(server);
      final sent = answer(200, '{"userId":"u","username":"a","csrfToken":"c"}');
      final session = await client.restore();
      expect(session!.token, 'c');
      expect(sent.single.url, '$origin/api/v1/auth/session');
      expect(sent.single.credentials, 'same-origin');

      answer(401, '{"code":"unauthenticated","message":"sign in"}');
      expect(await client.restore(), isNull);
    });

    test('sends the browser to the server sign-in', () async {
      final visited = <String>[];
      final client = BrowserAccountClient(server, navigate: visited.add);
      final sent = answer(
        200,
        '{"authorizationUrl":"https://idp.example/authorize?state=s"}',
      );
      expect(await client.signIn(), isNull);
      expect(visited, ['https://idp.example/authorize?state=s']);
      expect(sent.single.method, 'POST');
      expect(sent.single.url, '$origin/api/v1/auth/sign-in');
      expect(sent.single.csrf, isNotNull);

      answer(503, '{"code":"sign-in-unavailable","message":"not configured"}');
      await expectLater(
        client.signIn(),
        throwsA(
          isA<AccountException>().having(
            (e) => e.message,
            'message',
            contains('not configured'),
          ),
        ),
      );
    });

    test(
      'forwards a valid property hint during sign-in and ignores invalid ones',
      () async {
        final visited = <String>[];
        final withValidHint = BrowserAccountClient(
          server,
          navigate: visited.add,
          currentUri: () => Uri.parse('$origin/?property=prop-42_ok'),
        );
        final validSent = answer(
          200,
          '{"authorizationUrl":"https://idp.example/authorize?state=s1"}',
        );
        expect(await withValidHint.signIn(), isNull);
        expect(
          validSent.single.url,
          '$origin/api/v1/auth/sign-in?property=prop-42_ok',
        );

        final withBadHint = BrowserAccountClient(
          server,
          navigate: visited.add,
          currentUri: () => Uri.parse('$origin/?property=bad/hint'),
        );
        final badSent = answer(
          200,
          '{"authorizationUrl":"https://idp.example/authorize?state=s2"}',
        );
        expect(await withBadHint.signIn(), isNull);
        expect(badSent.single.url, '$origin/api/v1/auth/sign-in');

        const validRef = 'locref_0123456789abcdef0123456789abcdef';
        final withPropertyAndRef = BrowserAccountClient(
          server,
          navigate: visited.add,
          currentUri: () =>
              Uri.parse('$origin/?property=prop-42_ok&ref=$validRef'),
        );
        final bothSent = answer(
          200,
          '{"authorizationUrl":"https://idp.example/authorize?state=s3"}',
        );
        expect(await withPropertyAndRef.signIn(), isNull);
        expect(
          bothSent.single.url,
          '$origin/api/v1/auth/sign-in?property=prop-42_ok&ref=$validRef',
        );

        // Older server rejects `ref` with 400 invalid-sign-in; client retries
        // cleanly without `ref` so sign-in still succeeds.
        final fallbackSent = <String>[];
        final originalFetch = _fetch;
        addTearDown(() => _fetch = originalFetch);
        var attempts = 0;
        _fetch = ((JSString url, JSObject init) {
          fallbackSent.add(url.toDart);
          attempts++;
          if (attempts == 1) {
            return Future.value(
              _Response(
                '{"code":"invalid-sign-in","message":"invalid sign-in parameters"}'
                    .toJS,
                {'status': 400}.jsify()! as JSObject,
              ),
            ).toJS;
          }
          return Future.value(
            _Response(
              '{"authorizationUrl":"https://idp.example/authorize?state=s4"}'
                  .toJS,
              {'status': 200}.jsify()! as JSObject,
            ),
          ).toJS;
        }).toJS;
        final fallbackClient = BrowserAccountClient(
          server,
          navigate: visited.add,
          currentUri: () =>
              Uri.parse('$origin/?property=prop-42_ok&ref=$validRef'),
        );
        expect(await fallbackClient.signIn(), isNull);
        expect(fallbackSent, [
          '$origin/api/v1/auth/sign-in?property=prop-42_ok&ref=$validRef',
          '$origin/api/v1/auth/sign-in?property=prop-42_ok',
        ]);
      },
    );

    test('reads the account and its plans', () async {
      final client = BrowserAccountClient(server);
      final sent = answer(
        200,
        null,
        byPath: {
          '/api/v1/auth/me':
              '{"userId":"u","username":"ann@example.com","planLimit":1}',
          '/api/v1/plans': '[{"id":"p","title":"Flat","updatedAtEpoch":0}]',
        },
      );
      final profile = await client.profile(const AccountSession(token: 'c'));
      expect(profile.email, 'ann@example.com');
      expect(profile.planLimit, 1);
      expect(profile.plans.single.title, 'Flat');
      expect(sent.map((s) => s.url), {
        '$origin/api/v1/plans',
        '$origin/api/v1/auth/me',
      });
      expect(sent.every((s) => s.method == 'GET' && s.csrf == null), isTrue);

      answer(401, '{"code":"unauthenticated","message":"sign in"}');
      await expectLater(
        client.profile(const AccountSession(token: 'c')),
        throwsA(isA<AccountException>()),
      );
    });

    test(
      'optional hosted library preserves plan IDs and string revisions',
      () async {
        final client = BrowserAccountClient(server);
        final sent = answer(
          200,
          '[{"id":"p-1","title":"Flat","revision":"9007199254740993",'
          '"updatedAtEpoch":10}]',
        );
        final plans = await client.listPlans(
          const AccountSession(token: 'csrf'),
        );
        expect(plans.single.id, 'p-1');
        expect(plans.single.revision, '9007199254740993');
        expect(sent.single.method, 'GET');
        expect(sent.single.csrf, isNull);
      },
    );

    test('signs out with the session CSRF token', () async {
      final client = BrowserAccountClient(server);
      final sent = answer(204, null);
      await client.signOut(const AccountSession(token: 'c'));
      expect(sent.single.method, 'POST');
      expect(sent.single.url, '$origin/api/v1/auth/logout');
      expect(sent.single.csrf, 'c');

      answer(403, '{"code":"csrf-mismatch","message":"wrong token"}');
      await expectLater(
        client.signOut(const AccountSession(token: 'stale')),
        throwsA(isA<AccountException>()),
      );
    });

    test(
      'hosted transport sends same-origin CSRF and browser lease mode',
      () async {
        final client = BrowserAccountClient(server);
        final sent = answer(
          201,
          null,
          byPath: {
            '/api/v1/plans':
                '{"id":"p1","title":"New","revision":"1",'
                '"updatedAtEpoch":10}',
            '/api/v1/plans/import':
                '{"id":"p2","title":"Copy","revision":"3",'
                '"updatedAtEpoch":20}',
            '/api/v1/plans/p1/lease':
                '{"leaseId":"l1","revision":"7","mode":"browser",'
                '"expiresInSeconds":90}',
            '/api/v1/plans/p1/lease/renew':
                '{"leaseId":"l1","revision":"7","mode":"browser",'
                '"expiresInSeconds":90}',
          },
        );
        final account = const AccountSession(token: 'csrf-token');
        final created = await client.createPlan(account, 'New');
        final imported = await client.importPlan(
          account,
          'Copy',
          Uint8List.fromList([4, 5]),
        );
        final lease = await client.acquireLease(account, 'p1');
        await client.renewLease(account, 'p1', lease.leaseId);
        expect(created.id, 'p1');
        expect(created.revision, '1');
        expect(imported.id, 'p2');
        expect(lease.revision, '7');
        expect(sent.map((r) => r.method), ['POST', 'POST', 'POST', 'POST']);
        expect(sent.map((r) => r.csrf), everyElement('csrf-token'));
        expect(sent[0].jsonBody, '{"title":"New"}');
        expect(sent[1].url, '$origin/api/v1/plans/import?title=Copy');
        expect(sent[1].binaryBody, [4, 5]);
        expect(sent[2].jsonBody, '{"mode":"browser"}');
        expect(sent.every((r) => r.credentials == 'same-origin'), isTrue);
        expect(sent.every((r) => r.redirect == 'error'), isTrue);
      },
    );

    test(
      'download revision and conditional hosted save headers are preserved',
      () async {
        final client = BrowserAccountClient(server);
        final sent = answer(
          200,
          '{"id":"p1","title":"Flat","revision":"8",'
          '"updatedAtEpoch":30}',
          responseHeaders: {'X-Domowik-Revision': '7'},
          binaryResponse: Uint8List.fromList([1, 2, 3]),
        );
        final account = const AccountSession(token: 'csrf-token');
        final download = await client.downloadPlan(account, 'p1');
        expect(download.bytes, [1, 2, 3]);
        expect(download.revision, '7');
        final saved = await client.savePlanContent(
          account,
          'p1',
          'lease-9',
          '7',
          Uint8List.fromList([6, 7]),
        );
        expect(saved.revision, '8');
        expect(sent[0].method, 'GET');
        expect(sent[0].csrf, isNull);
        expect(sent[1].method, 'PUT');
        expect(sent[1].csrf, 'csrf-token');
        expect(sent[1].lease, 'lease-9');
        expect(sent[1].ifMatch, '"7"');
        expect(sent[1].binaryBody, [6, 7]);
        expect(sent.every((r) => r.credentials == 'same-origin'), isTrue);
        expect(sent.every((r) => r.redirect == 'error'), isTrue);
      },
    );

    test(
      'lease release uses CSRF and stale writers retain refusal details',
      () async {
        final client = BrowserAccountClient(server);
        final sent = answer(204, null);
        await client.releaseLease(
          const AccountSession(token: 'csrf-token'),
          'p1',
          'lease-9',
        );
        expect(sent.single.method, 'POST');
        expect(sent.single.csrf, 'csrf-token');
        expect(sent.single.jsonBody, '{"leaseId":"lease-9"}');

        answer(409, '{"code":"revision-conflict","message":"stale"}');
        await expectLater(
          client.savePlanContent(
            const AccountSession(token: 'csrf-token'),
            'p1',
            'lease-9',
            '7',
            Uint8List.fromList([6]),
          ),
          throwsA(
            isA<AccountException>()
                .having((error) => error.statusCode, 'status', 409)
                .having((error) => error.code, 'code', 'revision-conflict'),
          ),
        );
      },
    );

    test(
      'property reads and explicit links stay on the account session origin',
      () async {
        final client = BrowserAccountClient(server);
        const account = AccountSession(token: 'session-csrf');
        final overviewRequests = answer(
          200,
          '{"property":{"id":"property-1","name":"Home"},'
          '"locations":[{"id":"location-1","name":"Kitchen"}],"plans":[]}',
        );
        final overview = await client.propertyOverview(
          account,
          propertyHint: 'property-1',
        );
        expect(overview.property.name, 'Home');
        expect(overview.locations.single.id, 'location-1');
        expect(
          overviewRequests.single.url,
          '$origin/api/v1/homehero/property?propertyId=property-1',
        );
        expect(overviewRequests.single.method, 'GET');
        expect(overviewRequests.single.csrf, isNull);
        expect(overviewRequests.single.credentials, 'same-origin');
        expect(overviewRequests.single.redirect, 'error');

        final planRequests = answer(204, null);
        await client.linkPlanProperty(account, 'plan-1', 'property-1');
        expect(planRequests.single.url, '$origin/api/v1/plans/plan-1/property');
        expect(planRequests.single.method, 'PUT');
        expect(planRequests.single.csrf, 'session-csrf');
        expect(planRequests.single.jsonBody, '{"propertyId":"property-1"}');

        final roomRequests = answer(204, null);
        await client.linkRoomLocation(
          account,
          'plan-1',
          'room-1',
          'location-1',
        );
        expect(
          roomRequests.single.url,
          '$origin/api/v1/plans/plan-1/rooms/room-1/location',
        );
        expect(roomRequests.single.csrf, 'session-csrf');
        expect(roomRequests.single.jsonBody, '{"locationId":"location-1"}');

        final inventoryRequests = answer(
          200,
          '{"property":{"id":"property-1","name":"Home"},'
          '"location":{"id":"location-1","name":"Kitchen"},'
          '"roomId":"room-1","items":[{"id":"item/1","name":"Mixer",'
          '"detailsUrl":"https://console.homehero.pro/view/item%2F1"}]}',
        );
        final inventory = await client.roomInventory(
          account,
          'plan-1',
          'room-1',
        );
        expect(inventory.items.single.id, 'item/1');
        expect(inventoryRequests.single.method, 'GET');
        expect(inventoryRequests.single.csrf, isNull);

        final assetCardRequests = answer(
          200,
          '{"linked":true,"assetInstanceId":"asset-1","itemId":"item-dw",'
          '"stale":false,"item":{"id":"item-dw","name":"Dishwasher",'
          '"brand":"Bosch","warrantyStatus":"active","attachmentCount":2,'
          '"hasPdf":true,"detailsUrl":"https://console.homehero.pro/view/item-dw"}}',
        );
        final card = await client.fetchAssetItem(account, 'plan-1', 'asset-1');
        expect(card.linked, isTrue);
        expect(card.item?.name, 'Dishwasher');
        expect(
          assetCardRequests.single.url,
          '$origin/api/v1/plans/plan-1/assets/asset-1/item',
        );
        expect(assetCardRequests.single.method, 'GET');
        expect(assetCardRequests.single.csrf, isNull);

        final linkAssetRequests = answer(
          200,
          '{"linked":true,"assetInstanceId":"asset-1","itemId":"item-dw",'
          '"stale":false,"item":{"id":"item-dw","name":"Dishwasher",'
          '"brand":"Bosch","warrantyStatus":"active","attachmentCount":2,'
          '"hasPdf":true,"detailsUrl":"https://console.homehero.pro/view/item-dw"}}',
        );
        final linkedCard = await client.linkAssetItem(
          account,
          'plan-1',
          'asset-1',
          'item-dw',
        );
        expect(linkedCard.linked, isTrue);
        expect(linkedCard.item?.id, 'item-dw');
        expect(linkedCard.item?.name, 'Dishwasher');
        expect(
          linkAssetRequests.single.url,
          '$origin/api/v1/plans/plan-1/assets/asset-1/item',
        );
        expect(linkAssetRequests.single.method, 'PUT');
        expect(linkAssetRequests.single.csrf, 'session-csrf');
        expect(linkAssetRequests.single.jsonBody, '{"itemId":"item-dw"}');

        final unlinkAssetRequests = answer(204, null);
        await client.unlinkAssetItem(account, 'plan-1', 'asset-1');
        expect(
          unlinkAssetRequests.single.url,
          '$origin/api/v1/plans/plan-1/assets/asset-1/item',
        );
        expect(unlinkAssetRequests.single.method, 'DELETE');
        expect(unlinkAssetRequests.single.csrf, 'session-csrf');

        final propertyItemsRequests = answer(
          200,
          '{"items":[{"id":"item-dw","name":"Dishwasher",'
          '"locationId":"loc-1","locationName":"Kitchen",'
          '"detailsUrl":"https://console.homehero.pro/view/item-dw"}]}',
        );
        final propertyItems = await client.fetchPropertyItems(
          account,
          'plan-1',
          locationId: 'loc-1',
        );
        expect(propertyItems.single.id, 'item-dw');
        expect(
          propertyItemsRequests.single.url,
          '$origin/api/v1/plans/plan-1/property/items?locationId=loc-1',
        );
        expect(propertyItemsRequests.single.method, 'GET');
        expect(propertyItemsRequests.single.csrf, isNull);
      },
    );

    test('pagehide fires keepalive lease release for active leases and skips unregistered ones', () {
      final client = BrowserAccountClient(server);
      const account = AccountSession(token: 'csrf-token');
      final sent = answer(204, null);

      client.registerUnloadLease(account, 'p1', 'lease-9');
      _dispatchWindowEvent(_Event('pagehide'));
      expect(sent, hasLength(1));
      expect(sent.single.method, 'POST');
      expect(sent.single.url, '$origin/api/v1/plans/p1/lease/release');
      expect(sent.single.csrf, 'csrf-token');
      expect(sent.single.credentials, 'same-origin');
      expect(sent.single.redirect, 'error');
      expect(sent.single.keepalive, isTrue);
      expect(sent.single.contentType, 'application/json');
      expect(sent.single.jsonBody, '{"leaseId":"lease-9"}');

      // A second pagehide does not re-send the already released lease.
      _dispatchWindowEvent(_Event('pagehide'));
      expect(sent, hasLength(1));

      // Explicitly unregistering removes the lease so pagehide sends nothing.
      client.registerUnloadLease(account, 'p2', 'lease-10');
      client.unregisterUnloadLease('p2', 'lease-10');
      _dispatchWindowEvent(_Event('pagehide'));
      expect(sent, hasLength(1));
    });

    test('deletes a plan with same-origin CSRF credentials', () async {
      final client = BrowserAccountClient(server);
      final sent = answer(204, null);
      await client.deletePlan(
        const AccountSession(token: 'csrf-token'),
        'plan/1',
      );
      expect(sent, hasLength(1));
      expect(sent.single.method, 'DELETE');
      expect(sent.single.url, '$origin/api/v1/plans/plan%2F1');
      expect(sent.single.csrf, 'csrf-token');
      expect(sent.single.credentials, 'same-origin');
      expect(sent.single.redirect, 'error');
    });

    test('skips initial ambient session restore on ?local=1 or ?auth_error= while keeping explicit signIn working', () async {
      final visited = <String>[];
      final localClient = BrowserAccountClient(
        server,
        navigate: visited.add,
        currentUri: () => Uri.parse('$origin/?local=1'),
      );
      final localRestoreSent = answer(
        200,
        '{"userId":"u","username":"a","csrfToken":"c"}',
      );
      expect(await localClient.restore(), isNull);
      expect(localRestoreSent, isEmpty);

      final localSignInSent = answer(
        200,
        '{"authorizationUrl":"https://idp.example/authorize?state=local"}',
      );
      expect(await localClient.signIn(), isNull);
      expect(visited.last, 'https://idp.example/authorize?state=local');
      expect(localSignInSent.single.url, '$origin/api/v1/auth/sign-in');

      final errorClient = BrowserAccountClient(
        server,
        navigate: visited.add,
        currentUri: () =>
            Uri.parse('$origin/?property=prop-7&auth_error=access-denied'),
      );
      final errorRestoreSent = answer(
        200,
        '{"userId":"u","username":"a","csrfToken":"c"}',
      );
      expect(await errorClient.restore(), isNull);
      expect(errorRestoreSent, isEmpty);

      final errorSignInSent = answer(
        200,
        '{"authorizationUrl":"https://idp.example/authorize?state=retry"}',
      );
      expect(await errorClient.signIn(), isNull);
      expect(visited.last, 'https://idp.example/authorize?state=retry');
      expect(
        errorSignInSent.single.url,
        '$origin/api/v1/auth/sign-in?property=prop-7',
      );
    });
  });
}
