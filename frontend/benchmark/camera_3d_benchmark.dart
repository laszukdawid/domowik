import 'dart:convert';
import 'dart:io';

import 'package:domowik_editor/benchmark_stats.dart';
import 'package:domowik_editor/camera_3d.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('3D camera CPU path; no scene/model/renderer work', () {
    final c = Camera3D()..fit([0, 1, 0], 20);
    var checksum = 0.0;
    for (var i = 0; i < 10000; i++) {
      c.orbit(0.2, 0);
      checksum += c.matrix(16 / 9)[0];
    }
    const batches = 200;
    const opsPerBatch = 500;
    const count = batches * opsPerBatch;
    final batchNsPerOp = <double>[];
    final totalClock = Stopwatch()..start();
    for (var b = 0; b < batches; b++) {
      final batchClock = Stopwatch()..start();
      for (var i = 0; i < opsPerBatch; i++) {
        c.orbit(0.2, 0);
        checksum += c.matrix(16 / 9)[0];
      }
      batchClock.stop();
      batchNsPerOp.add(
        batchClock.elapsedTicks * 1e9 / batchClock.frequency / opsPerBatch,
      );
    }
    totalClock.stop();
    final distribution = DistributionStats.of(batchNsPerOp)!;
    // Named scope: Dart JIT arithmetic/allocation only, not a GPU frame budget.
    stdout.writeln(
      jsonEncode({
        'harness': 'camera-3d-cpu-v2',
        'runtime': Platform.version,
        'os': Platform.operatingSystemVersion,
        'processors': Platform.numberOfProcessors,
        'mode':
            'flutter-test JIT; Dart camera math only; no scene/model/GPU work',
        'updates': count,
        'batches': batches,
        'opsPerBatch': opsPerBatch,
        'meanNsPerUpdate': totalClock.elapsedMicroseconds * 1000 / count,
        'nsPerUpdate': distribution.toJson(),
        'checksum': checksum,
      }),
    );
    expect(checksum.isFinite, isTrue);
    expect(distribution.count, batches);
    expect(distribution.p50.isFinite, isTrue);
  });
}
