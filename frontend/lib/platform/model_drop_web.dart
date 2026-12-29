import 'dart:js_interop';

import 'package:flutter/foundation.dart';
import 'package:flutter/painting.dart';

import 'model_drop.dart';
import 'model_import_types.dart';

extension type _DropWindow(JSObject _) implements JSObject {
  external void addEventListener(String type, JSFunction listener);
  external void removeEventListener(String type, JSFunction listener);
}

extension type _DragEvent(JSObject _) implements JSObject {
  external void preventDefault();
  external _DataTransfer? get dataTransfer;
  external double get clientX;
  external double get clientY;
}

extension type _DataTransfer(JSObject _) implements JSObject {
  external set dropEffect(String value);
  external _DropFileList? get files;
  external JSArray<JSString>? get types;
}

extension type _DropFileList(JSObject _) implements JSObject {
  external int get length;
  external _DropFile? item(int index);
}

extension type _DropFile(JSObject _) implements JSObject {
  external String get name;
  external int get size;
  external JSPromise<JSArrayBuffer> arrayBuffer();
}

@JS('window')
external _DropWindow get _window;

bool _hasFiles(_DragEvent event) {
  final types = event.dataTransfer?.types?.toDart;
  if (types == null) return false;
  for (final t in types) {
    if (t.toDart == 'Files') return true;
  }
  return false;
}

class _WebDropSubscription implements ModelDropSubscription {
  _WebDropSubscription({
    required this.onHoverChanged,
    required this.onDrop,
    required this.onError,
    this.canAcceptDrop,
    this.captureDropContext,
  }) {
    _onDragEnter = _handleDragEnter.toJS;
    _onDragOver = _handleDragOver.toJS;
    _onDragLeave = _handleDragLeave.toJS;
    _onDrop = _handleDrop.toJS;
    _window.addEventListener('dragenter', _onDragEnter);
    _window.addEventListener('dragover', _onDragOver);
    _window.addEventListener('dragleave', _onDragLeave);
    _window.addEventListener('drop', _onDrop);
  }

  final ValueChanged<bool> onHoverChanged;
  final ValueChanged<DroppedModelFile> onDrop;
  final ValueChanged<String> onError;
  final bool Function(Offset clientPosition)? canAcceptDrop;
  final Object? Function(Offset clientPosition)? captureDropContext;

  late final JSFunction _onDragEnter;
  late final JSFunction _onDragOver;
  late final JSFunction _onDragLeave;
  late final JSFunction _onDrop;
  int _depth = 0;
  bool _hovering = false;
  bool _disposed = false;

  void _setHover(bool value) {
    if (_hovering == value) return;
    _hovering = value;
    onHoverChanged(value);
  }

  bool _acceptsAt(Offset clientPos) => canAcceptDrop?.call(clientPos) ?? true;

  void _handleDragEnter(_DragEvent event) {
    if (_disposed || !_hasFiles(event)) return;
    _depth++;
    final accepted = _acceptsAt(Offset(event.clientX, event.clientY));
    event.preventDefault();
    event.dataTransfer?.dropEffect = accepted ? 'copy' : 'none';
    _setHover(accepted);
  }

  void _handleDragOver(_DragEvent event) {
    if (_disposed || !_hasFiles(event)) return;
    final accepted = _acceptsAt(Offset(event.clientX, event.clientY));
    event.preventDefault();
    event.dataTransfer?.dropEffect = accepted ? 'copy' : 'none';
    _setHover(accepted);
  }

  void _handleDragLeave(_DragEvent event) {
    if (_disposed || _depth == 0) return;
    _depth--;
    if (_depth == 0) _setHover(false);
  }

  void _handleDrop(_DragEvent event) {
    if (_disposed || !_hasFiles(event)) return;
    event.preventDefault();
    _depth = 0;
    _setHover(false);

    final clientPos = Offset(event.clientX, event.clientY);
    Object? dropContext;
    if (captureDropContext != null) {
      dropContext = captureDropContext!(clientPos);
      if (dropContext == null) return;
    } else if (!_acceptsAt(clientPos)) {
      return;
    }

    final files = event.dataTransfer?.files;
    if (files == null || files.length == 0) return;
    _DropFile? target;
    for (var i = 0; i < files.length; i++) {
      final candidate = files.item(i);
      if (candidate != null && isSupportedModelFileName(candidate.name)) {
        target = candidate;
        break;
      }
    }
    if (target == null) {
      onError(
        'Drop a supported 3D model file (.glb, .usd, .usda, .usdc, .usdz, .obj, or .zip).',
      );
      return;
    }
    if (target.size <= 0 || target.size > maxModelImportBytes) {
      onError(
        '${target.name} is empty or exceeds the ${maxModelImportBytes ~/ (1024 * 1024)} MiB import limit.',
      );
      return;
    }
    final name = target.name;
    target.arrayBuffer().toDart.then(
      (buffer) {
        if (_disposed) return;
        final bytes = Uint8List.view(buffer.toDart);
        if (bytes.isEmpty || bytes.length > maxModelImportBytes) {
          onError('$name could not be read within the import size limit.');
          return;
        }
        onDrop(
          DroppedModelFile(
            name: name,
            bytes: bytes,
            clientPosition: clientPos,
            dropContext: dropContext,
          ),
        );
      },
      onError: (Object err) {
        if (!_disposed) onError('Could not read dropped file $name: $err');
      },
    );
  }

  @override
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    _window.removeEventListener('dragenter', _onDragEnter);
    _window.removeEventListener('dragover', _onDragOver);
    _window.removeEventListener('dragleave', _onDragLeave);
    _window.removeEventListener('drop', _onDrop);
  }
}

ModelDropSubscription registerModelDropListener({
  required ValueChanged<bool> onHoverChanged,
  required ValueChanged<DroppedModelFile> onDrop,
  required ValueChanged<String> onError,
  bool Function(Offset clientPosition)? canAcceptDrop,
  Object? Function(Offset clientPosition)? captureDropContext,
}) => _WebDropSubscription(
  onHoverChanged: onHoverChanged,
  onDrop: onDrop,
  onError: onError,
  canAcceptDrop: canAcceptDrop,
  captureDropContext: captureDropContext,
);
