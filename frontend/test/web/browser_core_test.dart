@TestOn('browser')
library;

import 'dart:convert';

import 'package:domowik_editor/core/domowik_core.dart';
import 'package:domowik_editor/core/web_core.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  late DomowikCore core;
  setUpAll(() async {
    core = await WebCore.instantiate(await fetchBytes('domowik_bridge.wasm'));
  });

  test('the browser core is the ABI 28 bridge and round-trips a plan', () {
    expect(core.abiVersion(), 28);
    final plan = core.createDefault();
    expect(plan.code, ok);
    final snapshot = jsonDecode(core.snapshot(plan.handle).text!) as Map;
    final level = (snapshot['levels'] as List).single['id'];
    final edit = core.edit(
      plan.handle,
      jsonEncode({
        'kind': 'addWall',
        'levelId': level,
        'start': [0, 0],
        'end': [4000, 0],
        'thicknessMm': 200,
        'heightMm': 2500,
      }),
    );
    expect(edit.code, ok, reason: core.lastError(plan.handle));
    final encoded = core.encode(plan.handle);
    expect(encoded.code, ok);
    final reopened = core.openBytes(encoded.bytes!);
    expect(reopened.code, ok);
    final walls =
        (jsonDecode(core.snapshot(reopened.handle).text!) as Map)['walls']
            as List;
    expect(walls, hasLength(1));
    final usdz = core.exportUsdz(plan.handle);
    expect(usdz.code, ok, reason: core.lastError(plan.handle));
    expect(String.fromCharCodes(usdz.bytes!.take(2)), 'PK');
    expect(jsonDecode(usdz.text!), isEmpty);
    expect(core.close(plan.handle), ok);
    expect(core.close(reopened.handle), ok);
    expect(core.outstandingBuffers(), 0);
    expect(core.openPlans(), 0);
  });

  test(
    'door color and glass style use one undoable browser-core edit and scene',
    () {
      final plan = core.createDefault();
      expect(plan.code, ok);
      try {
        Map snapshot() => jsonDecode(core.snapshot(plan.handle).text!) as Map;
        void edit(Map<String, Object?> request) => expect(
          core.edit(plan.handle, jsonEncode(request)).code,
          ok,
          reason: core.lastError(plan.handle),
        );
        final level = (snapshot()['levels'] as List).single['id'];
        edit({
          'kind': 'addWall',
          'levelId': level,
          'start': [0, 0],
          'end': [4000, 0],
          'thicknessMm': 200,
          'heightMm': 2500,
        });
        final wall = (snapshot()['walls'] as List).single['id'];
        edit({
          'kind': 'addOpening',
          'hostWallId': wall,
          'opening': 'door',
          'u': 0.5,
          'widthMm': 900,
          'heightMm': 2100,
        });
        final before = snapshot();
        final id = (before['openings'] as List).single['id'];
        edit({
          'kind': 'setDoorAppearance',
          'openingId': id,
          'color': '#dcc8b4',
          'doorStyle': 'glass',
        });
        final after = snapshot();
        final opening = (after['openings'] as List).single;
        expect(opening['color'], '#DCC8B4');
        expect(opening['doorStyle'], 'glass');
        final scene = jsonDecode(
          core
              .assets(
                plan.handle,
                jsonEncode({
                  'kind': 'scene',
                  'levelIds': [level],
                }),
              )
              .text!,
        ) as Map;
        final leaf = (scene['nodes'] as List).singleWhere(
          (n) => n['id'] == 'door:$id',
        );
        expect(leaf['transparent'], isTrue);
        expect((leaf['color'] as List)[3], 0.25);
        expect(core.undo(plan.handle).code, ok);
        expect(snapshot(), before);
        expect(core.redo(plan.handle).code, ok);
        expect(snapshot(), after);
      } finally {
        expect(core.close(plan.handle), ok);
      }
      expect(core.outstandingBuffers(), 0);
    },
  );

  test('bulk wall dimensions use one undoable browser-core edit', () {
    final plan = core.createDefault();
    expect(plan.code, ok);
    Map snapshot() => jsonDecode(core.snapshot(plan.handle).text!) as Map;
    final level = (snapshot()['levels'] as List).single['id'];
    for (final y in [0, 1000]) {
      expect(
        core
            .edit(
              plan.handle,
              jsonEncode({
                'kind': 'addWall',
                'levelId': level,
                'start': [0, y],
                'end': [4000, y],
                'thicknessMm': 200,
                'heightMm': y == 0 ? 2500 : 2800,
              }),
            )
            .code,
        ok,
      );
    }
    final before = snapshot();
    final ids = (before['walls'] as List).map((w) => w['id']).toList();
    expect(
      core
          .edit(
            plan.handle,
            jsonEncode({
              'kind': 'setWalls',
              'wallIds': ids,
              'heightMm': 3000,
              'thicknessMm': 180,
            }),
          )
          .code,
      ok,
      reason: core.lastError(plan.handle),
    );
    final after = snapshot();
    for (final wall in after['walls'] as List) {
      expect(wall['heightMm'], 3000);
      expect(wall['thicknessMm'], 180);
    }
    expect(core.undo(plan.handle).code, ok);
    expect(snapshot(), before);
    expect(core.redo(plan.handle).code, ok);
    expect(snapshot(), after);
    expect(core.close(plan.handle), ok);
    expect(core.outstandingBuffers(), 0);
    expect(core.openPlans(), 0);
  });

  test('ABI 26 roomPreview snaps to door and placeRoom commits in one undoable batch', () {
    final plan = core.createDefault();
    expect(plan.code, ok);
    try {
      Map snapshot() => jsonDecode(core.snapshot(plan.handle).text!) as Map;
      final level = (snapshot()['levels'] as List).single['id'] as String;
      final living = {
        'schemaVersion': 1,
        'name': 'Living',
        'verticesMm': [
          [0.0, 0.0],
          [4000.0, 0.0],
          [4000.0, 3500.0],
          [0.0, 3500.0],
        ],
        'walls': [
          {'thicknessMm': 200.0},
          {'thicknessMm': 200.0},
          {'thicknessMm': 200.0},
          {'thicknessMm': 200.0},
        ],
        'openings': [
          {
            'kind': 'door',
            'wallIndex': 1,
            'nearJambMm': 1200.0,
            'widthMm': 900.0,
            'heightMm': 2050.0,
            'sillMm': 0.0,
          },
        ],
      };
      final preview1 = core.roomPreview(
        plan.handle,
        jsonEncode({
          'levelId': level,
          'fragment': living,
          'cursorMm': [2000.0, 1750.0],
          'rotationDeg': 0.0,
          'snap': true,
        }),
      );
      expect(preview1.code, ok, reason: core.lastError(plan.handle));
      final p1 = jsonDecode(preview1.text!) as Map<String, Object?>;
      expect(p1['valid'], isTrue);
      expect(p1['snappedTo'], 'none');

      final commit1 = core.edit(
        plan.handle,
        jsonEncode({
          'kind': 'placeRoom',
          'request': {
            'levelId': level,
            'fragment': living,
            'placement': p1['resolvedPlacement'],
          },
        }),
      );
      expect(commit1.code, ok, reason: core.lastError(plan.handle));
      final afterLiving = snapshot();

      final bedroom = {
        'schemaVersion': 1,
        'name': 'Bedroom',
        'verticesMm': [
          [0.0, 0.0],
          [3200.0, 0.0],
          [3200.0, 3500.0],
          [0.0, 3500.0],
        ],
        'walls': [
          {'thicknessMm': 120.0},
          {'thicknessMm': 120.0},
          {'thicknessMm': 120.0},
          {'thicknessMm': 120.0},
        ],
        'openings': [
          {
            'kind': 'door',
            'wallIndex': 3,
            'nearJambMm': 1400.0,
            'widthMm': 900.0,
            'heightMm': 2050.0,
            'sillMm': 0.0,
          },
        ],
      };
      final preview2 = core.roomPreview(
        plan.handle,
        jsonEncode({
          'levelId': level,
          'fragment': bedroom,
          'cursorMm': [5880.0, 1790.0],
          'rotationDeg': 0.0,
          'snap': true,
        }),
      );
      expect(preview2.code, ok, reason: core.lastError(plan.handle));
      final p2 = jsonDecode(preview2.text!) as Map<String, Object?>;
      expect(p2['valid'], isTrue);
      expect(p2['snappedTo'], 'opening');

      final commit2 = core.edit(
        plan.handle,
        jsonEncode({
          'kind': 'placeRoom',
          'request': {
            'levelId': level,
            'fragment': bedroom,
            'placement': p2['resolvedPlacement'],
          },
        }),
      );
      expect(commit2.code, ok, reason: core.lastError(plan.handle));
      expect(core.undo(plan.handle).code, ok);
      expect(snapshot(), afterLiving);
    } finally {
      expect(core.close(plan.handle), ok);
    }
    expect(core.outstandingBuffers(), 0);
    expect(core.openPlans(), 0);
  });

  test('ABI 28 clearance rejects nonexistent level UUIDs in WASM core', () {
    final plan = core.createDefault();
    expect(plan.code, ok);
    try {
      const bogusLevel = '00000000-0000-7000-8000-000000000999';
      final levelReply = core.clearance(
        plan.handle,
        jsonEncode({'levelId': bogusLevel, 'thresholdMm': 800.0}),
      );
      expect(levelReply.code, isNot(ok));
      expect(core.lastError(plan.handle), contains('not found'));

      final candReply = core.clearance(
        plan.handle,
        jsonEncode({
          'levelId': bogusLevel,
          'thresholdMm': 800.0,
          'candidate': {
            'centerMm': [2000.0, 1500.0],
            'widthMm': 600.0,
            'depthMm': 600.0,
            'heightMm': 750.0,
          },
        }),
      );
      expect(candReply.code, isNot(ok));
      expect(core.lastError(plan.handle), contains('not found'));
    } finally {
      expect(core.close(plan.handle), ok);
    }
    expect(core.outstandingBuffers(), 0);
    expect(core.openPlans(), 0);
  });
}
