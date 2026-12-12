// Cross-platform `.domo-room.json` fragment picker (native channel on desktop,
// browser `<input type="file">` on web).
export 'room_import_native.dart'
    if (dart.library.js_interop) 'room_import_web.dart';
