import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/services.dart';

import '../room_placement.dart';

const _files = MethodChannel('invalid.domowik-spike/files');

bool get roomFragmentImportAvailable => Platform.isLinux || Platform.isMacOS;

/// Picks one `.domo-room.json` file through the native file channel and reads
/// at most [maxRoomFragmentBytes] + 1 bytes before validating the cap.
Future<(String, Uint8List)?> pickRoomFragmentFile() async {
  if (!roomFragmentImportAvailable) return null;
  final path = await _files.invokeMethod<String>('openRoomFragment');
  if (path == null) return null;
  final file = File(path);
  final builder = BytesBuilder(copy: false);
  await for (final chunk in file.openRead(0, maxRoomFragmentBytes + 1)) {
    builder.add(chunk);
    if (builder.length > maxRoomFragmentBytes) {
      throw const FormatException(
        'Room fragment exceeds the 256 KiB v1 size limit',
      );
    }
  }
  final bytes = builder.takeBytes();
  final name = path.split(Platform.pathSeparator).last;
  return (name, bytes);
}
