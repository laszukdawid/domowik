// [DomowikCore] over a WebAssembly instance: the browser build (issue 0088,
// ADR 0012, PERF-04).
//
// The module is the same Rust bridge the native builds link, compiled for
// `wasm32-wasip1`, exporting the same C ABI. This file is its host:
//
// - It supplies the few WASI imports the Rust standard library uses — the
//   clock, random bytes, stderr — from browser APIs, and refuses every
//   filesystem call, so no code path can reach a file.
// - It allocates request memory inside the module (`domowik_web_alloc`),
//   copies requests in and responses out, and releases every core buffer by
//   its token before returning, exactly as the FFI host does.
// - Heavy read-only asset work (`assetsInBackground`: thumbnail/preview
//   rasterization, GLB size/materials inspection, model preparation, and scene
//   Float32Array packing) is offloaded to a dedicated browser Web Worker
//   (`asset_worker.js`) using transferable `ArrayBuffer`s — requiring no
//   `SharedArrayBuffer` or COOP/COEP headers — with graceful inline fallback
//   when Workers are unavailable or fail to initialize.
//
// A Rust panic cannot unwind on this target: it prints its message to stderr
// and traps. The instance is then unusable, so the core records the message
// as [failure] and refuses every later call. Native builds contain panics;
// the browser build does not, and says so.

import 'dart:async';
import 'dart:convert';
import 'dart:js_interop';
import 'dart:js_interop_unsafe';
import 'dart:typed_data';

import 'domowik_core.dart';

/// Fetches and instantiates the core shipped beside the page.
Future<DomowikCore> loadPlatformCore() async =>
    WebCore.instantiate(await fetchBytes('domowik_bridge.wasm'));

/// The bytes at [url], resolved against the page; throws if not found.
Future<Uint8List> fetchBytes(String url) async {
  final response = await _fetch(url.toJS).toDart;
  if (!response.ok) {
    throw StateError('Could not fetch $url: HTTP ${response.status}');
  }
  return (await response.arrayBuffer().toDart).toDart.asUint8List();
}

@JS('fetch')
external JSPromise<_Response> _fetch(JSString url);

extension type _Response(JSObject _) implements JSObject {
  external bool get ok;
  external int get status;
  external JSPromise<JSArrayBuffer> arrayBuffer();
}

@JS('WebAssembly.instantiate')
external JSPromise<_Instantiated> _instantiate(
  JSUint8Array bytes,
  JSObject imports,
);

extension type _Instantiated(JSObject _) implements JSObject {
  external JSObject get instance;
}

extension type _Memory(JSObject _) implements JSObject {
  external JSArrayBuffer get buffer;
}

@JS('Worker')
extension type _Worker._(JSObject _) implements JSObject {
  external factory _Worker(JSString scriptUrl);
  external void postMessage(JSAny? message, [JSArray<JSAny?> transfer]);
  external void terminate();
  external set onmessage(JSFunction? handler);
  external set onerror(JSFunction? handler);
}

@JS('URL')
extension type _JsUrl._(JSObject _) implements JSObject {
  external factory _JsUrl(JSString url, JSString base);
}

@JS('BigInt')
external JSBigInt _bigInt(JSNumber value);

@JS('Number')
external JSNumber _number(JSBigInt value);

@JS('crypto.getRandomValues')
external void _getRandomValues(JSUint8Array view);

@JS('Date.now')
external double _dateNow();

@JS('performance.now')
external double _performanceNow();

@JS('console.error')
external void _consoleError(JSString text);

// WASI errno values (wasi_snapshot_preview1).
const int _success = 0;
const int _badf = 8;
const int _nosys = 52;

// Worker read-only asset kinds that execute cleanly in the dedicated worker's
// shadow WASM core without mutating the main thread's authoritative Plan.
const Set<String> _workerAssetKinds = {
  'thumbnail',
  'preview',
  'size',
  'materials',
};

/// Maximum number of concurrent pending requests held in the Dart-side worker
/// bridge before shedding to inline fallback.
const int _maxPendingWorkerJobs = 64;

/// Thrown by `proc_exit`, which the bridge never calls on purpose.
class _ProcExit {
  const _ProcExit(this.code);
  final int code;
}

class _WorkerJob {
  _WorkerJob({required this.id, required this.handle, required this.completer});

  final int id;
  final int handle;
  final Completer<Object?> completer;
}

class _WorkerUnavailable implements Exception {
  const _WorkerUnavailable(this.reason);
  final String reason;
}

class WebCore implements DomowikCore {
  WebCore._(this._workerUrl);

  /// Compiles and instantiates [wasm], a `wasm32-wasip1` build of the bridge.
  ///
  /// The optional [workerUrl] overrides the relative path to `asset_worker.js`
  /// (defaults to `'asset_worker.js'`). When [enableWorker] is false, all
  /// background asset requests run via the inline fallback.
  static Future<WebCore> instantiate(
    Uint8List wasm, {
    String workerUrl = 'asset_worker.js',
    bool enableWorker = true,
  }) async {
    final core = WebCore._(workerUrl);
    core._workerDisabled = !enableWorker;
    final result = await _instantiate(wasm.toJS, core._imports()).toDart;
    core._exports = result.instance.getProperty<JSObject>('exports'.toJS);
    core._memory = core._exports.getProperty<_Memory>('memory'.toJS);
    if (enableWorker) {
      // Keep a copy only until the worker receives its transferable buffer on
      // lazy initialization (or until the worker is disabled).
      core._wasmBytes = Uint8List.fromList(wasm);
    }
    return core;
  }

  final String _workerUrl;
  late final JSObject _exports;
  late final _Memory _memory;
  final StringBuffer _stderr = StringBuffer();
  String? _failure;

  // Dedicated browser Asset Worker state (lazy-initialized).
  Uint8List? _wasmBytes;
  _Worker? _worker;
  Completer<bool>? _workerReady;
  bool _workerInitialized = false;
  bool _workerDisabled = false;
  int _nextJobId = 1;
  final Map<int, _WorkerJob> _pendingJobs = <int, _WorkerJob>{};
  final Set<String> _workerSyncedDigests = <String>{};
  final Map<int, String> _workerPlanRevision = <int, String>{};

  /// True when the dedicated browser Asset Worker is initialized and active.
  bool get isWorkerActive =>
      !_workerDisabled && _worker != null && _workerInitialized;

  @override
  String? get failure => _failure;

  // ---------------------------------------------------------------------------
  // Memory
  // ---------------------------------------------------------------------------

  /// A fresh view: growing memory detaches the previous buffer.
  ByteData get _view => _memory.buffer.toDart.asByteData();
  Uint8List get _bytes => _memory.buffer.toDart.asUint8List();

  int _u64(int address) =>
      _view.getUint32(address, Endian.little) +
      _view.getUint32(address + 4, Endian.little) * 0x100000000;

  void _setU64(int address, int value) {
    _view.setUint32(address, value % 0x100000000, Endian.little);
    _view.setUint32(address + 4, value ~/ 0x100000000, Endian.little);
  }

  JSBigInt _big(int value) => _bigInt(value.toJS);
  int _fromBig(JSAny? value) => _number(value as JSBigInt).toDartInt;

  int _alloc(int length) {
    final ptr = (_exports.callMethod<JSNumber>(
      'domowik_web_alloc'.toJS,
      length.toJS,
    )).toDartInt;
    if (ptr == 0) throw StateError('the core is out of memory');
    return ptr;
  }

  void _free(int ptr, int length) {
    _exports.callMethod<JSAny?>('domowik_web_free'.toJS, ptr.toJS, length.toJS);
  }

  /// Copies [data] into a fresh block; the caller frees it with its length.
  int _copyIn(Uint8List data) {
    final ptr = _alloc(data.length);
    _bytes.setRange(ptr, ptr + data.length, data);
    return ptr;
  }

  // ---------------------------------------------------------------------------
  // Calls
  // ---------------------------------------------------------------------------

  /// Calls an export, turning a trap into a recorded [failure].
  T _call<T extends JSAny?>(String name, List<JSAny?> args) {
    final failed = _failure;
    if (failed != null) throw _Lost(failed);
    try {
      return _exports.callMethodVarArgs<T>(name.toJS, args);
    } catch (error) {
      if (error is _Lost) rethrow;
      final panic = _stderr.toString().trim();
      _failure = panic.isEmpty ? 'the core stopped: $error' : panic;
      throw _Lost(_failure!);
    }
  }

  int _status(String name, List<JSAny?> args) {
    try {
      return _call<JSNumber>(name, args).toDartInt;
    } on _Lost {
      return panicContained;
    }
  }

  /// A call whose last argument is a `domowik_buf*`; reads and frees it.
  CoreReply _withBuf(String name, List<JSAny?> args, {bool binary = false}) {
    if (_failure != null) return const CoreReply.failed(panicContained);
    const size = 24; // data (u32, padded), len (u64), token (u64)
    final buf = _alloc(size);
    try {
      _bytes.fillRange(buf, buf + size, 0);
      final code = _status(name, [...args, buf.toJS]);
      if (code != ok) return CoreReply.failed(code);
      final data = _view.getUint32(buf, Endian.little);
      final length = _u64(buf + 8);
      final token = _u64(buf + 16);
      // The response is released however copying or decoding it ends.
      final Uint8List body;
      try {
        body = _bytes.sublist(data, data + length);
      } finally {
        _status('domowik_buffer_free', [_big(token)]);
      }
      return binary
          ? CoreReply(code, bytes: body)
          : CoreReply(code, text: utf8.decode(body));
    } finally {
      if (_failure == null) _free(buf, size);
    }
  }

  /// A call taking `(handle, req, req_len, out)`.
  CoreReply _request(
    String name,
    int handle,
    String request, {
    bool binary = false,
  }) {
    if (_failure != null) return const CoreReply.failed(panicContained);
    final data = utf8.encode(request);
    final ptr = _copyIn(data);
    try {
      return _withBuf(name, [
        _big(handle),
        ptr.toJS,
        _big(data.length),
      ], binary: binary);
    } finally {
      if (_failure == null) _free(ptr, data.length);
    }
  }

  CoreHandle _register(String name, List<JSAny?> args) {
    if (_failure != null) return const CoreHandle(panicContained, 0);
    final out = _alloc(8);
    try {
      _setU64(out, 0);
      final code = _status(name, [...args, out.toJS]);
      return CoreHandle(code, code == ok ? _u64(out) : 0);
    } finally {
      if (_failure == null) _free(out, 8);
    }
  }

  // ---------------------------------------------------------------------------
  // Dedicated Asset Worker bridge (zero SharedArrayBuffer / COOP)
  // ---------------------------------------------------------------------------

  String _resolveWorkerUrl() {
    try {
      if (globalContext.has('document')) {
        final doc = globalContext.getProperty<JSObject>('document'.toJS);
        if (doc.has('baseURI')) {
          final base = doc.getProperty<JSString>('baseURI'.toJS).toDart;
          if (base.isNotEmpty) {
            final resolved = _JsUrl(_workerUrl.toJS, base.toJS);
            return resolved.callMethod<JSString>('toString'.toJS).toDart;
          }
        }
      }
    } catch (_) {
      // Fall back to relative script path if URL/document is unavailable.
    }
    return _workerUrl;
  }

  JSArrayBuffer _ownedTransferBuffer(Uint8List data) {
    final copy = Uint8List.fromList(data);
    return copy.buffer.toJS;
  }

  Future<bool> _ensureWorkerReady() async {
    if (_workerDisabled || _failure != null) return false;
    final existing = _workerReady;
    if (existing != null) return existing.future;
    if (!globalContext.has('Worker')) {
      _disableWorker('Web Workers unavailable');
      return false;
    }
    final wasmBytes = _wasmBytes;
    if (wasmBytes == null) {
      _disableWorker('WASM bytes unavailable');
      return false;
    }
    final completer = Completer<bool>();
    _workerReady = completer;
    try {
      final worker = _Worker(_resolveWorkerUrl().toJS);
      _worker = worker;
      worker.onmessage = ((JSObject event) {
        _onWorkerMessage(event);
      }).toJS;
      worker.onerror = ((JSAny? _) {
        _disableWorker('asset worker failed to load or threw');
      }).toJS;
      final wasmBuf = _ownedTransferBuffer(wasmBytes);
      _wasmBytes = null;
      final msg = JSObject()
        ..setProperty('type'.toJS, 'init'.toJS)
        ..setProperty('wasmBytes'.toJS, wasmBuf);
      worker.postMessage(msg, <JSAny?>[wasmBuf].toJS);
      return await completer.future.timeout(
        const Duration(seconds: 5),
        onTimeout: () {
          _disableWorker('asset worker init timed out');
          return false;
        },
      );
    } catch (error) {
      _disableWorker('could not spawn asset worker: $error');
      return false;
    }
  }

  void _disableWorker(String reason) {
    _workerDisabled = true;
    _workerInitialized = false;
    _wasmBytes = null;
    final worker = _worker;
    _worker = null;
    if (worker != null) {
      try {
        worker.onmessage = null;
        worker.onerror = null;
        worker.terminate();
      } catch (_) {}
    }
    final ready = _workerReady;
    if (ready != null && !ready.isCompleted) {
      ready.complete(false);
    }
    if (_pendingJobs.isNotEmpty) {
      final jobs = _pendingJobs.values.toList();
      _pendingJobs.clear();
      for (final job in jobs) {
        if (!job.completer.isCompleted) {
          job.completer.completeError(_WorkerUnavailable(reason));
        }
      }
    }
    _workerSyncedDigests.clear();
    _workerPlanRevision.clear();
  }

  void _onWorkerMessage(JSObject event) {
    final data = event.getProperty<JSAny?>('data'.toJS);
    if (data == null || !data.isA<JSObject>()) return;
    final msg = data as JSObject;
    final type = msg.getProperty<JSString?>('type'.toJS)?.toDart;
    if (type == 'ready') {
      _workerInitialized = true;
      final ready = _workerReady;
      if (ready != null && !ready.isCompleted) ready.complete(true);
      return;
    }
    if (type == 'initError') {
      final error =
          msg.getProperty<JSString?>('error'.toJS)?.toDart ?? 'init failed';
      _disableWorker(error);
      return;
    }
    final id = msg.getProperty<JSNumber?>('id'.toJS)?.toDartInt;
    if (id == null) return;
    final job = _pendingJobs.remove(id);
    if (job == null || job.completer.isCompleted) return;
    final succeeded = msg.getProperty<JSBoolean?>('ok'.toJS)?.toDart ?? false;
    if (type == 'sceneResult') {
      if (!succeeded) {
        final error =
            msg.getProperty<JSString?>('error'.toJS)?.toDart ??
            'scene worker error';
        job.completer.completeError(_WorkerUnavailable(error));
        return;
      }
      try {
        final envelope = msg.getProperty<JSObject>('envelope'.toJS);
        job.completer.complete(_decodeSceneEnvelope(envelope));
      } catch (error) {
        job.completer.completeError(_WorkerUnavailable('$error'));
      }
      return;
    }
    if (type == 'result') {
      if (!succeeded) {
        final code =
            msg.getProperty<JSNumber?>('code'.toJS)?.toDartInt ?? rejected;
        final error = msg.getProperty<JSString?>('error'.toJS)?.toDart;
        if (code == panicContained) {
          _disableWorker(error ?? 'worker trapped');
          job.completer.completeError(
            _WorkerUnavailable(error ?? 'worker trapped'),
          );
          return;
        }
        job.completer.completeError(CoreException(code, error));
        return;
      }
      final rawBuf = msg.getProperty<JSArrayBuffer>('responseBytes'.toJS);
      final bytes = rawBuf.toDart.asUint8List();
      job.completer.complete(jsonDecode(utf8.decode(bytes)));
    }
  }

  Map<String, Object?> _decodeSceneEnvelope(JSObject envelope) {
    final metaJson = envelope.getProperty<JSString>('metaJson'.toJS).toDart;
    final scene = Map<String, Object?>.from(
      jsonDecode(metaJson) as Map<String, Object?>,
    );
    final meshKeys = envelope
        .getProperty<JSArray<JSString>>('meshKeys'.toJS)
        .toDart;
    final meshArrays = envelope
        .getProperty<JSArray<JSFloat32Array>>('meshArrays'.toJS)
        .toDart;
    final meshes = <String, Object?>{};
    final presenterMeshes = <String, Object?>{};
    for (var i = 0; i < meshKeys.length; i++) {
      final key = meshKeys[i].toDart;
      final floats = meshArrays[i].toDart;
      meshes[key] = floats;
      presenterMeshes[key] = <String, Object?>{'vertices': floats};
    }
    if (scene['instanceOnly'] != true) {
      scene['meshes'] = meshes;
    }
    scene['presenterMeshes'] = presenterMeshes;

    final nodeMeshes = envelope
        .getProperty<JSArray<JSString>>('nodeMeshes'.toJS)
        .toDart;
    final nodeTransparents = envelope
        .getProperty<JSArray<JSBoolean>>('nodeTransparents'.toJS)
        .toDart;
    final nodeMatrices = envelope
        .getProperty<JSArray<JSFloat32Array>>('nodeMatrices'.toJS)
        .toDart;
    final nodeNormalMatrices = envelope
        .getProperty<JSArray<JSFloat32Array>>('nodeNormalMatrices'.toJS)
        .toDart;
    final nodeColors = envelope
        .getProperty<JSArray<JSFloat32Array>>('nodeColors'.toJS)
        .toDart;
    scene['nodes'] = <Map<String, Object?>>[
      for (var i = 0; i < nodeMeshes.length; i++)
        <String, Object?>{
          'mesh': nodeMeshes[i].toDart,
          'transparent': nodeTransparents[i].toDart,
          'matrix': nodeMatrices[i].toDart,
          'normalMatrix': nodeNormalMatrices[i].toDart,
          'color': nodeColors[i].toDart,
        },
    ];
    return scene;
  }

  void _syncModelToWorker(String name, String digest, Uint8List bytes) {
    final worker = _worker;
    if (_workerDisabled || worker == null || !_workerInitialized) {
      return;
    }
    if (_workerSyncedDigests.contains(digest)) return;
    _workerSyncedDigests.add(digest);
    final buf = _ownedTransferBuffer(bytes);
    final msg = JSObject()
      ..setProperty('type'.toJS, 'syncModel'.toJS)
      ..setProperty('name'.toJS, name.toJS)
      ..setProperty('digest'.toJS, digest.toJS)
      ..setProperty('bytes'.toJS, buf);
    worker.postMessage(msg, <JSAny?>[buf].toJS);
  }

  bool _syncPlanToWorker(int handle) {
    final worker = _worker;
    if (_workerDisabled || worker == null) return false;
    final stateReply = state(handle);
    if (!stateReply.succeeded || stateReply.text == null) return false;
    final parsed = jsonDecode(stateReply.text!) as Map<String, Object?>;
    final revisionKey =
        '${parsed['document_revision']}:${parsed['asset_revision'] ?? 0}';
    if (_workerPlanRevision[handle] == revisionKey) return true;
    final encoded = encode(handle);
    if (encoded.code != ok || encoded.bytes == null) return false;
    final buf = _ownedTransferBuffer(encoded.bytes!);
    final msg = JSObject()
      ..setProperty('type'.toJS, 'syncPlan'.toJS)
      ..setProperty('handle'.toJS, handle.toJS)
      ..setProperty('revision'.toJS, revisionKey.toJS)
      ..setProperty('bytes'.toJS, buf);
    worker.postMessage(msg, <JSAny?>[buf].toJS);
    _workerPlanRevision[handle] = revisionKey;
    return true;
  }

  /// Cancels any queued background asset requests in the browser worker for [handle].
  void cancelBackgroundAssetsForPlan(int handle) {
    final worker = _worker;
    if (worker != null && !_workerDisabled) {
      final msg = JSObject()
        ..setProperty('type'.toJS, 'cancelPlan'.toJS)
        ..setProperty('handle'.toJS, handle.toJS);
      worker.postMessage(msg);
    }
    final matchingIds = [
      for (final entry in _pendingJobs.entries)
        if (entry.value.handle == handle) entry.key,
    ];
    for (final id in matchingIds) {
      final job = _pendingJobs.remove(id);
      if (job != null && !job.completer.isCompleted) {
        job.completer.completeError(const CoreException(canceled, 'canceled'));
      }
    }
  }

  /// Offloads model validation and dimension inspection onto the browser Asset
  /// Worker via a transferable `ArrayBuffer`, returning `{digest, name, size}`
  /// when the worker is available or null when falling back to main-thread import.
  Future<Map<String, Object?>?> prepareModelInBackground(
    String name,
    Uint8List bytes, {
    String? digest,
  }) async {
    if (!await _ensureWorkerReady()) return null;
    final worker = _worker;
    if (worker == null || _pendingJobs.length >= _maxPendingWorkerJobs) {
      return null;
    }
    final id = _nextJobId++;
    final completer = Completer<Object?>();
    _pendingJobs[id] = _WorkerJob(id: id, handle: 0, completer: completer);
    final buf = _ownedTransferBuffer(bytes);
    final msg = JSObject()
      ..setProperty('type'.toJS, 'prepareModel'.toJS)
      ..setProperty('id'.toJS, id.toJS)
      ..setProperty('name'.toJS, name.toJS)
      ..setProperty('bytes'.toJS, buf);
    if (digest != null) {
      msg.setProperty('digest'.toJS, digest.toJS);
    }
    worker.postMessage(msg, <JSAny?>[buf].toJS);
    try {
      final result = await completer.future;
      if (result is Map<String, Object?>) {
        final importedDigest = result['digest'] as String?;
        if (importedDigest != null) {
          _workerSyncedDigests.add(importedDigest);
        }
        return result;
      }
      return null;
    } on _WorkerUnavailable {
      return null;
    }
  }

  /// Terminates the dedicated browser Asset Worker if running.
  void disposeWorker() {
    _disableWorker('disposed');
  }

  Future<Object?> _runWorkerAssets(
    int handle,
    Map<String, Object?> request,
  ) async {
    if (!await _ensureWorkerReady()) {
      throw const _WorkerUnavailable('worker unavailable');
    }
    final worker = _worker;
    if (worker == null || _pendingJobs.length >= _maxPendingWorkerJobs) {
      throw const _WorkerUnavailable('worker busy or unavailable');
    }
    final hasSpec = request['spec'] != null;
    final digest = request['digest'] as String?;
    final hasInstance = request['instanceId'] != null;
    final usePlanHandle =
        !hasSpec &&
        (hasInstance ||
            digest == null ||
            !_workerSyncedDigests.contains(digest));
    if (usePlanHandle && !_syncPlanToWorker(handle)) {
      throw const _WorkerUnavailable('could not sync plan snapshot');
    }
    final id = _nextJobId++;
    final completer = Completer<Object?>();
    _pendingJobs[id] = _WorkerJob(id: id, handle: handle, completer: completer);
    final reqBytes = Uint8List.fromList(utf8.encode(jsonEncode(request)));
    final reqBuf = reqBytes.buffer.toJS;
    final msg = JSObject()
      ..setProperty('type'.toJS, 'assets'.toJS)
      ..setProperty('id'.toJS, id.toJS)
      ..setProperty('handle'.toJS, handle.toJS)
      ..setProperty('usePlanHandle'.toJS, usePlanHandle.toJS)
      ..setProperty('requestBytes'.toJS, reqBuf);
    worker.postMessage(msg, <JSAny?>[reqBuf].toJS);
    return completer.future;
  }

  Future<Object?> _prepareSceneInWorker(
    int handle,
    Uint8List sceneJsonBytes,
  ) async {
    if (!await _ensureWorkerReady()) return null;
    final worker = _worker;
    if (worker == null || _pendingJobs.length >= _maxPendingWorkerJobs) {
      return null;
    }
    final id = _nextJobId++;
    final completer = Completer<Object?>();
    _pendingJobs[id] = _WorkerJob(id: id, handle: handle, completer: completer);
    final buf = _ownedTransferBuffer(sceneJsonBytes);
    final msg = JSObject()
      ..setProperty('type'.toJS, 'prepareSceneArrays'.toJS)
      ..setProperty('id'.toJS, id.toJS)
      ..setProperty('handle'.toJS, handle.toJS)
      ..setProperty('sceneJsonBytes'.toJS, buf);
    worker.postMessage(msg, <JSAny?>[buf].toJS);
    try {
      return await completer.future;
    } on _WorkerUnavailable {
      return null;
    }
  }

  // ---------------------------------------------------------------------------
  // DomowikCore
  // ---------------------------------------------------------------------------

  @override
  int abiVersion() => _status('domowik_abi_version', const []);

  @override
  String? loadedImagePath() => null;

  @override
  bool get supportsPaths => false;

  @override
  CoreHandle createDefault() => _register('domowik_plan_create_default', []);

  @override
  CoreHandle openPath(String path) => const CoreHandle(invalidArgument, 0);

  @override
  CoreHandle openBytes(Uint8List bytes) {
    if (_failure != null) return const CoreHandle(panicContained, 0);
    final ptr = _copyIn(bytes);
    try {
      return _register('domowik_plan_open_bytes', [
        ptr.toJS,
        _big(bytes.length),
      ]);
    } finally {
      if (_failure == null) _free(ptr, bytes.length);
    }
  }

  @override
  int savePath(int handle, String path) => invalidArgument;

  @override
  CoreEncoded encode(int handle) {
    if (_failure != null) return CoreEncoded(panicContained, null, 0);
    final revision = _alloc(8);
    try {
      final reply = _withBuf('domowik_plan_encode', [
        _big(handle),
        revision.toJS,
      ], binary: true);
      return reply.succeeded
          ? CoreEncoded(ok, reply.bytes, _u64(revision))
          : CoreEncoded(reply.code, null, 0);
    } finally {
      if (_failure == null) _free(revision, 8);
    }
  }

  @override
  int markSaved(int handle, int revision) =>
      _status('domowik_plan_mark_saved', [_big(handle), _big(revision)]);

  @override
  int close(int handle) {
    _workerPlanRevision.remove(handle);
    final worker = _worker;
    if (worker != null && !_workerDisabled) {
      final msg = JSObject()
        ..setProperty('type'.toJS, 'closeHandle'.toJS)
        ..setProperty('handle'.toJS, handle.toJS);
      worker.postMessage(msg);
    }
    cancelBackgroundAssetsForPlan(handle);
    return _status('domowik_plan_close', [_big(handle)]);
  }

  @override
  CoreReply execute(int handle, String request) =>
      _request('domowik_plan_execute', handle, request);

  @override
  CoreReply edit(int handle, String request) =>
      _request('domowik_plan_edit', handle, request);

  @override
  CoreReply assets(int handle, String request) =>
      _request('domowik_plan_assets', handle, request);

  @override
  CoreReply hitTest(int handle, String request) =>
      _request('domowik_plan_hit_test', handle, request);

  @override
  CoreReply marquee(int handle, String request) =>
      _request('domowik_plan_marquee', handle, request);

  @override
  CoreReply snap(int handle, String request) =>
      _request('domowik_plan_snap', handle, request);

  @override
  CoreReply stairPreview(int handle, String request) =>
      _request('domowik_plan_stair_preview', handle, request);

  @override
  CoreReply roomPreview(int handle, String request) =>
      _request('domowik_plan_room_preview', handle, request);

  @override
  CoreReply clearance(int handle, String request) =>
      _request('domowik_plan_clearance', handle, request);

  @override
  CoreReply alignLevelPreview(int handle, String request) =>
      _request('domowik_plan_align_level_preview', handle, request);

  @override
  CoreReply queryAssetClearance(
    int handle,
    String levelId,
    String assetId, {
    double thresholdMm = 800.0,
  }) => clearance(
    handle,
    jsonEncode({
      'levelId': levelId,
      'assetId': assetId,
      'thresholdMm': thresholdMm,
    }),
  );

  @override
  CoreReply sceneFrame(int handle, String request) =>
      _request('domowik_plan_scene_frame', handle, request, binary: true);

  @override
  CoreReply exportUsdz(int handle) {
    if (_failure != null) return const CoreReply.failed(panicContained);
    const size = 24; // data (u32, padded), len (u64), token (u64)
    final out = _alloc(size);
    final notes = _alloc(size);
    try {
      _bytes.fillRange(out, out + size, 0);
      _bytes.fillRange(notes, notes + size, 0);
      final code = _status('domowik_plan_export_usdz', [
        _big(handle),
        out.toJS,
        notes.toJS,
      ]);
      if (code != ok) return CoreReply.failed(code);
      Uint8List take(int buf) {
        final data = _view.getUint32(buf, Endian.little);
        try {
          return _bytes.sublist(data, data + _u64(buf + 8));
        } finally {
          _status('domowik_buffer_free', [_big(_u64(buf + 16))]);
        }
      }

      final bytes = take(out);
      return CoreReply(code, bytes: bytes, text: utf8.decode(take(notes)));
    } finally {
      if (_failure == null) {
        _free(out, size);
        _free(notes, size);
      }
    }
  }

  @override
  CoreReply undo(int handle) => _withBuf('domowik_plan_undo', [_big(handle)]);

  @override
  CoreReply redo(int handle) => _withBuf('domowik_plan_redo', [_big(handle)]);

  @override
  CoreReply state(int handle) => _withBuf('domowik_plan_state', [_big(handle)]);

  @override
  CoreReply snapshot(int handle) =>
      _withBuf('domowik_plan_snapshot', [_big(handle)]);

  @override
  CoreReply derived(int handle, String levelId) {
    if (_failure != null) return const CoreReply.failed(panicContained);
    final id = Uint8List.fromList([...utf8.encode(levelId), 0]);
    final ptr = _copyIn(id);
    try {
      return _withBuf('domowik_plan_derived', [_big(handle), ptr.toJS]);
    } finally {
      if (_failure == null) _free(ptr, id.length);
    }
  }

  @override
  CoreReply importModel(int handle, String name, Uint8List bytes) {
    if (_failure != null) return const CoreReply.failed(panicContained);
    final nameBytes = utf8.encode(name);
    // Each block enters its own clean-up scope as soon as it exists, so a
    // failed second allocation still releases the first.
    final namePtr = _copyIn(nameBytes);
    try {
      final dataPtr = _copyIn(bytes);
      try {
        final reply = _withBuf('domowik_plan_import_model', [
          _big(handle),
          namePtr.toJS,
          _big(nameBytes.length),
          dataPtr.toJS,
          _big(bytes.length),
        ]);
        if (reply.succeeded && reply.text != null) {
          try {
            final parsed = jsonDecode(reply.text!) as Map<String, Object?>;
            final digest = parsed['digest'] as String?;
            if (digest != null) {
              _syncModelToWorker(name, digest, bytes);
            }
          } catch (_) {
            // Worker mirror is best-effort; authoritative import succeeded.
          }
        }
        return reply;
      } finally {
        if (_failure == null) _free(dataPtr, bytes.length);
      }
    } finally {
      if (_failure == null) _free(namePtr, nameBytes.length);
    }
  }

  @override
  Future<Object?> assetsInBackground(
    int handle,
    Map<String, Object?> request,
  ) async {
    final kind = request['kind'] as String?;
    // Heavy read-only model/preview decodes execute on the dedicated browser
    // Asset Worker via transferable ArrayBuffers when available.
    if (kind != null && _workerAssetKinds.contains(kind)) {
      try {
        return await _runWorkerAssets(handle, request);
      } on _WorkerUnavailable {
        // Fall through gracefully to inline execution when Workers are
        // unavailable (e.g. headless test harnesses without asset_worker.js).
      }
    }
    if (kind == 'scene') {
      // Scene derivation updates the main-thread Plan's `view_scene` and
      // `sceneToken` (needed by synchronous `pick3d`/`placement3d`/`mesh`),
      // then offloads heavy JSON parsing and Float32Array packing onto the
      // dedicated worker via transferable ArrayBuffers when available.
      await Future<void>.delayed(Duration.zero);
      final raw = _request(
        'domowik_plan_assets',
        handle,
        jsonEncode(request),
        binary: true,
      );
      if (!raw.succeeded) throw CoreException(raw.code, lastError(handle));
      final bytes = raw.bytes!;
      final packed = await _prepareSceneInWorker(handle, bytes);
      if (packed != null) return packed;
      return jsonDecode(utf8.decode(bytes));
    }
    // Mutating requests (`place`, `placeParametric`, `clearPlacementPreview`)
    // and `mesh` reads must run against the authoritative main-thread Plan.
    await Future<void>.delayed(Duration.zero);
    final reply = assets(handle, jsonEncode(request));
    if (!reply.succeeded) throw CoreException(reply.code, lastError(handle));
    return jsonDecode(reply.text!);
  }

  @override
  String? lastError(int handle) {
    if (_failure != null) return _failure;
    final reply = _withBuf('domowik_last_error', [_big(handle)]);
    return reply.succeeded ? reply.text : null;
  }

  @override
  int outstandingBuffers() => _counter('domowik_outstanding_buffers');

  @override
  int openPlans() => _counter('domowik_open_plans');

  int _counter(String name) {
    try {
      return _fromBig(_call<JSAny?>(name, const []));
    } on _Lost {
      return -1;
    }
  }

  @override
  int debugPanic() => _status('domowik_debug_panic', const []);

  // ---------------------------------------------------------------------------
  // WASI
  // ---------------------------------------------------------------------------

  JSObject _imports() {
    final wasi = JSObject();
    void define(String name, JSFunction function) =>
        wasi.setProperty(name.toJS, function);
    int unsupported() => _nosys;

    define(
      'random_get',
      ((int ptr, int length) {
        // getRandomValues fills at most 65,536 bytes per call.
        for (var at = 0; at < length; at += 65536) {
          final n = length - at < 65536 ? length - at : 65536;
          _getRandomValues(_memory.buffer.toDart.asUint8List(ptr + at, n).toJS);
        }
        return _success;
      }).toJS,
    );
    define(
      'clock_time_get',
      ((int id, JSBigInt precision, int out) {
        // 0 is the realtime clock; the others are monotonic for our purposes.
        final ms = id == 0 ? _dateNow() : _performanceNow();
        final ns = (ms * 1e6).floorToDouble();
        final high = (ns / 4294967296).floorToDouble();
        _view.setUint32(out, (ns - high * 4294967296).toInt(), Endian.little);
        _view.setUint32(out + 4, high.toInt(), Endian.little);
        return _success;
      }).toJS,
    );
    define(
      'environ_sizes_get',
      ((int count, int size) {
        _view.setUint32(count, 0, Endian.little);
        _view.setUint32(size, 0, Endian.little);
        return _success;
      }).toJS,
    );
    define('environ_get', ((int environ, int buffer) => _success).toJS);
    define(
      'fd_write',
      ((int fd, int iovs, int count, int written) {
        var total = 0;
        final text = StringBuffer();
        for (var i = 0; i < count; i++) {
          final ptr = _view.getUint32(iovs + 8 * i, Endian.little);
          final length = _view.getUint32(iovs + 8 * i + 4, Endian.little);
          text.write(
            utf8.decode(
              _bytes.sublist(ptr, ptr + length),
              allowMalformed: true,
            ),
          );
          total += length;
        }
        if (fd == 2) {
          _stderr.write(text);
          _consoleError(text.toString().toJS);
        } else if (fd != 1) {
          return _badf;
        }
        _view.setUint32(written, total, Endian.little);
        return _success;
      }).toJS,
    );
    define('fd_prestat_get', ((int fd, int out) => _badf).toJS);
    define('sched_yield', (() => _success).toJS);
    int procExit(int code) => throw _ProcExit(code);
    define('proc_exit', procExit.toJS);
    for (final name in const [
      'fd_close',
      'fd_fdstat_get',
      'fd_filestat_get',
      'fd_prestat_dir_name',
      'fd_read',
      'fd_seek',
      'fd_sync',
      'path_filestat_get',
      'path_open',
      'path_readlink',
      'path_rename',
      'path_unlink_file',
    ]) {
      define(name, unsupported.toJS);
    }
    final imports = JSObject();
    imports.setProperty('wasi_snapshot_preview1'.toJS, wasi);
    return imports;
  }
}

/// The instance trapped earlier; carried internally to fail the call.
class _Lost implements Exception {
  const _Lost(this.reason);
  final String reason;
}
