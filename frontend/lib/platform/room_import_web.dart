import 'dart:typed_data';

import '../room_placement.dart';
import 'browser_files.dart';

bool get roomFragmentImportAvailable => true;

/// Opens the browser file picker for one `.domo-room.json` fragment file,
/// rejecting payloads above [maxRoomFragmentBytes] before reading bytes.
Future<(String, Uint8List)?> pickRoomFragmentFile() async {
  final file = await pickFile(
    '.json,.domo-room.json',
    maxBytes: maxRoomFragmentBytes,
  );
  if (file == null) return null;
  if (file.bytes.length > maxRoomFragmentBytes) {
    throw const FormatException(
      'Room fragment exceeds the 256 KiB v1 size limit',
    );
  }
  return (file.name, file.bytes);
}
