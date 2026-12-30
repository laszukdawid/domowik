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

  test('the browser core is the ABI 31 bridge and round-trips a plan', () {
    expect(core.abiVersion(), 31);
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

  test(
    'ABI 30 alignLevelPreview is immutable and alignLevel commits and undoes with opening and wall-attached asset',
    () {
      final plan = core.createDefault();
      expect(plan.code, ok);
      try {
        Map snapshot() => jsonDecode(core.snapshot(plan.handle).text!) as Map;
        final groundId = (snapshot()['levels'] as List).single['id'] as String;
        const upperId = '01949201-6b18-7d3a-a153-1ee2f33cc901';
        const gWallId = '01949202-6b18-7d3a-a153-1ee2f33cc902';
        const uWallId = '01949203-6b18-7d3a-a153-1ee2f33cc903';
        const uDoorId = '01949204-6b18-7d3a-a153-1ee2f33cc904';
        const uAssetId = '01949205-6b18-7d3a-a153-1ee2f33cc905';

        final setup = core.execute(
          plan.handle,
          jsonEncode({
            'operations': [
              {
                'operationId': '01949211-6b18-7d3a-a153-1ee2f33cc911',
                'entityId': upperId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'level',
                  'id': upperId,
                  'name': 'Upper',
                  'elevationMm': 2700.0,
                  'floorThicknessMm': 200.0,
                  'defaultWallHeightMm': 2500.0,
                  'defaultCeilingHeightMm': 2500.0,
                },
              },
              {
                'operationId': '01949212-6b18-7d3a-a153-1ee2f33cc912',
                'entityId': gWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': gWallId,
                  'levelId': groundId,
                  'startMm': [0.0, 0.0],
                  'endMm': [5000.0, 0.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
              {
                'operationId': '01949213-6b18-7d3a-a153-1ee2f33cc913',
                'entityId': uWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': uWallId,
                  'levelId': upperId,
                  'startMm': [1000.0, 2000.0],
                  'endMm': [1000.0, 7000.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
              {
                'operationId': '01949214-6b18-7d3a-a153-1ee2f33cc914',
                'entityId': uDoorId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'opening',
                  'id': uDoorId,
                  'hostWallId': uWallId,
                  'kind': 'door',
                  'u': 0.5,
                  'widthMm': 900.0,
                  'heightMm': 2100.0,
                  'sillMm': 0.0,
                  'depthMm': 200.0,
                  'side': 'Left',
                  'hinge': 'nearStart',
                  'opensToward': 'Left',
                  'swingDeg': 90.0,
                },
              },
              {
                'operationId': '01949215-6b18-7d3a-a153-1ee2f33cc915',
                'entityId': uAssetId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'assetInstance',
                  'id': uAssetId,
                  'levelId': upperId,
                  'digest':
                      'sha256:0000000000000000000000000000000000000000000000000000000000000000',
                  'transform': {
                    'translationMm': [900.0, 4500.0],
                    'scaleUniform': 1.0,
                    'rotationDeg': 90.0,
                  },
                  'attachment': {
                    'kind': 'wall',
                    'hostWallId': uWallId,
                    'side': 'Left',
                    'u': 0.5,
                    'elevationMm': 1200.0,
                    'insetMm': 0.0,
                  },
                },
              },
            ],
          }),
        );
        expect(setup.code, ok, reason: core.lastError(plan.handle));
        final before = snapshot();
        final stateBefore = jsonDecode(core.state(plan.handle).text!) as Map;

        final alignReq = {
          'movingLevelId': upperId,
          'referenceLevelId': groundId,
          'correspondence': {
            'kind': 'twoPoint',
            'movingAMm': [1000.0, 2000.0],
            'movingBMm': [1000.0, 7000.0],
            'referenceAMm': [0.0, 0.0],
            'referenceBMm': [5000.0, 0.0],
          },
          'elevationDeltaMm': 2850.0,
        };
        final prev = core.alignLevelPreview(plan.handle, jsonEncode(alignReq));
        expect(prev.code, ok, reason: core.lastError(plan.handle));
        final prevBody = jsonDecode(prev.text!) as Map<String, Object?>;
        expect(prevBody['valid'], isTrue);
        expect((prevBody['rotationDeg'] as num), closeTo(-90.0, 1e-6));
        expect((prevBody['affectedCounts'] as Map)['walls'], 1);
        expect((prevBody['affectedCounts'] as Map)['assetInstances'], 1);
        expect(snapshot(), before);
        expect(jsonDecode(core.state(plan.handle).text!), stateBefore);

        final applied = core.edit(
          plan.handle,
          jsonEncode({'kind': 'alignLevel', 'request': alignReq}),
        );
        expect(applied.code, ok, reason: core.lastError(plan.handle));
        final after = snapshot();
        final alignedWall = (after['walls'] as List).cast<Map>().singleWhere(
          (w) => w['id'] == uWallId,
        );
        expect((alignedWall['startMm'] as List)[0], closeTo(0.0, 1e-4));
        expect((alignedWall['endMm'] as List)[0], closeTo(5000.0, 1e-4));
        expect(
          (after['openings'] as List).any((o) => (o as Map)['id'] == uDoorId),
          isTrue,
        );
        final alignedAsset = (after['assetInstances'] as List)
            .cast<Map>()
            .singleWhere((a) => a['id'] == uAssetId);
        expect(
          (alignedAsset['transform'] as Map)['rotationDeg'],
          closeTo(0.0, 1e-4),
        );

        expect(core.undo(plan.handle).code, ok);
        expect(snapshot(), before);
      } finally {
        expect(core.close(plan.handle), ok);
      }
      expect(core.outstandingBuffers(), 0);
      expect(core.openPlans(), 0);
    },
  );

  test(
    'ABI 31 frame3d computes unobstructed occlusion-scored 3D framing in WASM',
    () {
      final plan = core.createDefault();
      expect(plan.code, ok);
      try {
        Map snapshot() => jsonDecode(core.snapshot(plan.handle).text!) as Map;
        final level = (snapshot()['levels'] as List).single['id'] as String;
        const nWallId = '01949301-6b18-7d3a-a153-1ee2f33cc901';
        const wWallId = '01949302-6b18-7d3a-a153-1ee2f33cc902';
        const fridgeId = '01949303-6b18-7d3a-a153-1ee2f33cc903';
        final setup = core.execute(
          plan.handle,
          jsonEncode({
            'operations': [
              {
                'operationId': '01949311-6b18-7d3a-a153-1ee2f33cc911',
                'entityId': nWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': nWallId,
                  'levelId': level,
                  'startMm': [0.0, 4000.0],
                  'endMm': [5000.0, 4000.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
              {
                'operationId': '01949312-6b18-7d3a-a153-1ee2f33cc912',
                'entityId': wWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': wWallId,
                  'levelId': level,
                  'startMm': [0.0, 0.0],
                  'endMm': [0.0, 4000.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
              {
                'operationId': '01949313-6b18-7d3a-a153-1ee2f33cc913',
                'entityId': fridgeId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'assetInstance',
                  'id': fridgeId,
                  'levelId': level,
                  'digest':
                      'sha256:0000000000000000000000000000000000000000000000000000000000000000',
                  'transform': {
                    'translationMm': [550.0, 3450.0],
                    'scaleUniform': 1.0,
                    'rotationDeg': 180.0,
                  },
                  'editorFootprintMm': [800.0, 700.0],
                  'editorHeightMm': 1800.0,
                },
              },
            ],
          }),
        );
        expect(setup.code, ok, reason: core.lastError(plan.handle));
        final sceneReply = core.assets(
          plan.handle,
          jsonEncode({
            'kind': 'scene',
            'levelIds': [level],
            'ghostedIds': const [],
          }),
        );
        expect(sceneReply.code, ok, reason: core.lastError(plan.handle));
        final scene = jsonDecode(sceneReply.text!) as Map<String, Object?>;
        final frameReply = core.assets(
          plan.handle,
          jsonEncode({
            'kind': 'frame3d',
            'levelIds': [level],
            'ghostedIds': const [],
            'sceneToken': scene['sceneToken'],
            'poseVersion': scene['poseVersion'],
            'entityIds': [fridgeId],
            'aspect': 16.0 / 9.0,
          }),
        );
        expect(frameReply.code, ok, reason: core.lastError(plan.handle));
        final frame =
            (jsonDecode(frameReply.text!) as Map<String, Object?>)['frame']
                as Map<String, Object?>?;
        expect(frame, isNotNull);
        expect(frame!['occluded'], isFalse);
        expect((frame['visibleProbes'] as num), greaterThanOrEqualTo(4));

        // Framing a RoomRecord whose level is hidden (absent from levelIds) must return null.
        const upperId = '01949304-6b18-7d3a-a153-1ee2f33cc904';
        const sWallId = '01949305-6b18-7d3a-a153-1ee2f33cc905';
        const eWallId = '01949306-6b18-7d3a-a153-1ee2f33cc906';
        const roomRecId = '01949307-6b18-7d3a-a153-1ee2f33cc907';
        const uWallId = '01949308-6b18-7d3a-a153-1ee2f33cc908';
        final roomSetup = core.execute(
          plan.handle,
          jsonEncode({
            'operations': [
              {
                'operationId': '01949314-6b18-7d3a-a153-1ee2f33cc914',
                'entityId': sWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': sWallId,
                  'levelId': level,
                  'startMm': [0.0, 0.0],
                  'endMm': [5000.0, 0.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
              {
                'operationId': '01949315-6b18-7d3a-a153-1ee2f33cc915',
                'entityId': eWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': eWallId,
                  'levelId': level,
                  'startMm': [5000.0, 0.0],
                  'endMm': [5000.0, 4000.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
              {
                'operationId': '01949316-6b18-7d3a-a153-1ee2f33cc916',
                'entityId': roomRecId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'roomRecord',
                  'id': roomRecId,
                  'levelId': level,
                  'seedMm': [2500.0, 2000.0],
                  'name': 'Kitchen',
                },
              },
              {
                'operationId': '01949317-6b18-7d3a-a153-1ee2f33cc917',
                'entityId': upperId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'level',
                  'id': upperId,
                  'name': 'Upper',
                  'elevationMm': 2700.0,
                  'floorThicknessMm': 200.0,
                  'defaultWallHeightMm': 2500.0,
                  'defaultCeilingHeightMm': 2500.0,
                },
              },
              {
                'operationId': '01949318-6b18-7d3a-a153-1ee2f33cc918',
                'entityId': uWallId,
                'kind': 'createEntity',
                'entity': {
                  'type': 'wall',
                  'id': uWallId,
                  'levelId': upperId,
                  'startMm': [0.0, 0.0],
                  'endMm': [3000.0, 0.0],
                  'thicknessMm': 200.0,
                  'heightMm': 2500.0,
                },
              },
            ],
          }),
        );
        expect(roomSetup.code, ok, reason: core.lastError(plan.handle));
        final upperSceneReply = core.assets(
          plan.handle,
          jsonEncode({
            'kind': 'scene',
            'levelIds': [upperId],
            'ghostedIds': const [],
          }),
        );
        expect(upperSceneReply.code, ok, reason: core.lastError(plan.handle));
        final upperScene =
            jsonDecode(upperSceneReply.text!) as Map<String, Object?>;
        final hiddenRoomReply = core.assets(
          plan.handle,
          jsonEncode({
            'kind': 'frame3d',
            'levelIds': [upperId],
            'ghostedIds': const [],
            'sceneToken': upperScene['sceneToken'],
            'poseVersion': upperScene['poseVersion'],
            'entityIds': [roomRecId],
            'aspect': 16.0 / 9.0,
          }),
        );
        expect(hiddenRoomReply.code, ok, reason: core.lastError(plan.handle));
        expect(
          (jsonDecode(hiddenRoomReply.text!) as Map<String, Object?>)['frame'],
          isNull,
        );
      } finally {
        expect(core.close(plan.handle), ok);
      }
      expect(core.outstandingBuffers(), 0);
      expect(core.openPlans(), 0);
    },
  );
}
