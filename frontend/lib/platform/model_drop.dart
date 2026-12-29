import 'package:flutter/foundation.dart';
import 'package:flutter/painting.dart';

import 'model_drop_native.dart'
    if (dart.library.js_interop) 'model_drop_web.dart'
    as impl;

/// Soft preflight threshold matching the hosted plan sync budget. Models above
/// this size still import and place locally without blocking, with a warning.
const int hostedSyncRecommendedMaxBytes = 16 * 1024 * 1024;

const Set<String> supportedModelExtensions = {
  '.glb',
  '.usd',
  '.usda',
  '.usdc',
  '.usdz',
  '.obj',
  '.zip',
};

/// Returns true when [fileName] ends with a supported 3D model extension.
bool isSupportedModelFileName(String fileName) {
  final lower = fileName.trim().toLowerCase();
  for (final ext in supportedModelExtensions) {
    if (lower.endsWith(ext)) return true;
  }
  return false;
}

/// Returns a non-blocking preflight notice when an imported model exceeds the
/// hosted sync size cap, or null when comfortably within sync limits.
String? modelImportSizePreflightWarning(
  String fileName,
  int byteLength, {
  bool placed = false,
}) {
  if (byteLength <= hostedSyncRecommendedMaxBytes) return null;
  final mib = (byteLength / (1024 * 1024)).toStringAsFixed(1);
  final verb = placed ? 'Placed' : 'Imported';
  return '$fileName is $mib MiB (over 16 MiB). $verb locally; compress before hosted sync.';
}

/// A 3D model file dropped onto the editor viewport.
class DroppedModelFile {
  const DroppedModelFile({
    required this.name,
    required this.bytes,
    this.clientPosition,
    this.dropContext,
  });

  final String name;
  final Uint8List bytes;
  final Offset? clientPosition;

  /// Opaque target context captured synchronously on drop before reading file
  /// bytes, so async I/O cannot redirect a drop onto a different plan or floor.
  final Object? dropContext;
}

/// Active viewport file-drop listener handle.
abstract interface class ModelDropSubscription {
  void dispose();
}

/// Registers a bounded viewport file-drop listener (active on browser hosts;
/// harmless no-op on hosts without browser drag-and-drop events).
ModelDropSubscription registerModelDropListener({
  required ValueChanged<bool> onHoverChanged,
  required ValueChanged<DroppedModelFile> onDrop,
  required ValueChanged<String> onError,
  bool Function(Offset clientPosition)? canAcceptDrop,
  Object? Function(Offset clientPosition)? captureDropContext,
}) => impl.registerModelDropListener(
  onHoverChanged: onHoverChanged,
  onDrop: onDrop,
  onError: onError,
  canAcceptDrop: canAcceptDrop,
  captureDropContext: captureDropContext,
);
