// Dedicated browser Asset Worker for Domowik (PERF-04).
//
// Runs heavy read-only GLB/asset decoding, thumbnail/preview rasterization,
// and scene Float32Array packing off the Flutter UI thread using its own
// WebAssembly instance of `domowik_bridge.wasm` and transferable ArrayBuffers.
// Requires no SharedArrayBuffer and no COOP/COEP headers.
'use strict';

const OK = 0;
const PANIC_CONTAINED = 6;
const CANCELED = 7;

// WASI errno values (wasi_snapshot_preview1).
const WASI_SUCCESS = 0;
const WASI_BADF = 8;
const WASI_NOSYS = 52;

// Upper bound on queued background jobs to prevent unbounded memory growth.
const MAX_QUEUE_DEPTH = 64;

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder('utf-8', { fatal: false });

class ProcExit {
  constructor(code) {
    this.code = code;
  }
}

class CoreLostError extends Error {
  constructor(reason) {
    super(reason);
    this.name = 'CoreLostError';
  }
}

class WorkerWasmBridge {
  constructor() {
    this.exports = null;
    this.memory = null;
    this.stderr = '';
    this.failure = null;
    this.scratchHandle = 0;
    this.syncedDigests = new Set();
    this.planHandles = new Map(); // mainHandle -> { workerHandle, revision }
  }

  async init(wasmBytes) {
    const bytes = wasmBytes
      ? new Uint8Array(wasmBytes)
      : new Uint8Array(await (await fetch('domowik_bridge.wasm')).arrayBuffer());
    const result = await WebAssembly.instantiate(bytes, this._imports());
    this.exports = result.instance.exports;
    this.memory = this.exports.memory;
    const created = this._register('domowik_plan_create_default', []);
    if (created.code !== OK || created.handle === 0) {
      throw new Error(`domowik_plan_create_default failed (${created.code})`);
    }
    this.scratchHandle = created.handle;
  }

  _view() {
    return new DataView(this.memory.buffer);
  }

  _bytes() {
    return new Uint8Array(this.memory.buffer);
  }

  _u64(addr) {
    const view = this._view();
    return view.getUint32(addr, true) + view.getUint32(addr + 4, true) * 0x100000000;
  }

  _setU64(addr, value) {
    const view = this._view();
    view.setUint32(addr, value % 0x100000000, true);
    view.setUint32(addr + 4, Math.floor(value / 0x100000000), true);
  }

  _alloc(length) {
    const ptr = this._call('domowik_web_alloc', [length]);
    if (ptr === 0) {
      throw new Error('worker wasm core out of memory');
    }
    return ptr;
  }

  _free(ptr, length) {
    if (this.failure !== null) return;
    this.exports.domowik_web_free(ptr, length);
  }

  _copyIn(data) {
    const ptr = this._alloc(data.length);
    this._bytes().set(data, ptr);
    return ptr;
  }

  _call(name, args) {
    if (this.failure !== null) {
      throw new CoreLostError(this.failure);
    }
    try {
      return this.exports[name](...args);
    } catch (error) {
      if (error instanceof CoreLostError) throw error;
      const panic = this.stderr.trim();
      this.failure = panic.length > 0 ? panic : `worker core stopped: ${error}`;
      throw new CoreLostError(this.failure);
    }
  }

  _status(name, args) {
    try {
      return this._call(name, args);
    } catch (error) {
      if (error instanceof CoreLostError) return PANIC_CONTAINED;
      throw error;
    }
  }

  _register(name, args) {
    if (this.failure !== null) return { code: PANIC_CONTAINED, handle: 0 };
    const out = this._alloc(8);
    try {
      this._setU64(out, 0);
      const code = this._status(name, [...args, out]);
      return { code, handle: code === OK ? this._u64(out) : 0 };
    } finally {
      this._free(out, 8);
    }
  }

  _withBuf(name, args) {
    if (this.failure !== null) return { code: PANIC_CONTAINED, bytes: null };
    const size = 24; // data (u32, padded), len (u64), token (u64)
    const buf = this._alloc(size);
    try {
      this._bytes().fill(0, buf, buf + size);
      const code = this._status(name, [...args, buf]);
      if (code !== OK) return { code, bytes: null };
      const view = this._view();
      const data = view.getUint32(buf, true);
      const length = this._u64(buf + 8);
      const token = this._u64(buf + 16);
      let body;
      try {
        body = this._bytes().slice(data, data + length);
      } finally {
        this._status('domowik_buffer_free', [BigInt(token)]);
      }
      return { code, bytes: body };
    } finally {
      this._free(buf, size);
    }
  }

  lastError(workerHandle) {
    if (this.failure !== null) return this.failure;
    const reply = this._withBuf('domowik_last_error', [BigInt(workerHandle)]);
    return reply.code === OK && reply.bytes ? textDecoder.decode(reply.bytes) : null;
  }

  importModel(workerHandle, name, bytes) {
    if (this.failure !== null) return { code: PANIC_CONTAINED, bytes: null };
    const nameBytes = textEncoder.encode(name);
    const namePtr = this._copyIn(nameBytes);
    try {
      const dataPtr = this._copyIn(bytes);
      try {
        return this._withBuf('domowik_plan_import_model', [
          BigInt(workerHandle),
          namePtr,
          BigInt(nameBytes.length),
          dataPtr,
          BigInt(bytes.length),
        ]);
      } finally {
        this._free(dataPtr, bytes.length);
      }
    } finally {
      this._free(namePtr, nameBytes.length);
    }
  }

  assets(workerHandle, requestBytes) {
    if (this.failure !== null) return { code: PANIC_CONTAINED, bytes: null };
    const ptr = this._copyIn(requestBytes);
    try {
      return this._withBuf('domowik_plan_assets', [
        BigInt(workerHandle),
        ptr,
        BigInt(requestBytes.length),
      ]);
    } finally {
      this._free(ptr, requestBytes.length);
    }
  }

  syncModel(name, digest, bytes) {
    if (digest && this.syncedDigests.has(digest)) {
      return { ok: true, digest };
    }
    const reply = this.importModel(this.scratchHandle, name, bytes);
    if (reply.code !== OK || !reply.bytes) {
      return {
        ok: false,
        code: reply.code,
        error: this.lastError(this.scratchHandle) || 'model import failed',
      };
    }
    const parsed = JSON.parse(textDecoder.decode(reply.bytes));
    if (parsed && typeof parsed.digest === 'string') {
      this.syncedDigests.add(parsed.digest);
    }
    return { ok: true, digest: parsed ? parsed.digest : digest, info: parsed };
  }

  syncPlan(mainHandle, revision, bytes) {
    const existing = this.planHandles.get(mainHandle);
    if (existing && existing.revision === revision) {
      return { ok: true };
    }
    const ptr = this._copyIn(bytes);
    let opened;
    try {
      opened = this._register('domowik_plan_open_bytes', [ptr, BigInt(bytes.length)]);
    } finally {
      this._free(ptr, bytes.length);
    }
    if (opened.code !== OK || opened.handle === 0) {
      return { ok: false, code: opened.code, error: 'worker could not open plan snapshot' };
    }
    if (existing && existing.workerHandle !== 0) {
      this._status('domowik_plan_close', [BigInt(existing.workerHandle)]);
    }
    this.planHandles.set(mainHandle, { workerHandle: opened.handle, revision });
    return { ok: true };
  }

  closePlan(mainHandle) {
    const existing = this.planHandles.get(mainHandle);
    if (!existing) return;
    this.planHandles.delete(mainHandle);
    if (existing.workerHandle !== 0 && this.failure === null) {
      this._status('domowik_plan_close', [BigInt(existing.workerHandle)]);
    }
  }

  resolveHandle(mainHandle, usePlanHandle) {
    if (!usePlanHandle) return this.scratchHandle;
    const entry = this.planHandles.get(mainHandle);
    return entry ? entry.workerHandle : 0;
  }

  _imports() {
    const unsupported = () => WASI_NOSYS;
    const wasi = {
      random_get: (ptr, length) => {
        for (let at = 0; at < length; at += 65536) {
          const n = Math.min(65536, length - at);
          crypto.getRandomValues(new Uint8Array(this.memory.buffer, ptr + at, n));
        }
        return WASI_SUCCESS;
      },
      clock_time_get: (id, _precision, out) => {
        const ms = id === 0 ? Date.now() : performance.now();
        const ns = Math.floor(ms * 1e6);
        const high = Math.floor(ns / 4294967296);
        const view = this._view();
        view.setUint32(out, (ns - high * 4294967296) >>> 0, true);
        view.setUint32(out + 4, high >>> 0, true);
        return WASI_SUCCESS;
      },
      environ_sizes_get: (count, size) => {
        const view = this._view();
        view.setUint32(count, 0, true);
        view.setUint32(size, 0, true);
        return WASI_SUCCESS;
      },
      environ_get: () => WASI_SUCCESS,
      fd_write: (fd, iovs, count, written) => {
        let total = 0;
        let text = '';
        const view = this._view();
        const mem = this._bytes();
        for (let i = 0; i < count; i++) {
          const ptr = view.getUint32(iovs + 8 * i, true);
          const length = view.getUint32(iovs + 8 * i + 4, true);
          text += textDecoder.decode(mem.subarray(ptr, ptr + length));
          total += length;
        }
        if (fd === 2) {
          this.stderr += text;
        } else if (fd !== 1) {
          return WASI_BADF;
        }
        view.setUint32(written, total, true);
        return WASI_SUCCESS;
      },
      fd_prestat_get: () => WASI_BADF,
      sched_yield: () => WASI_SUCCESS,
      proc_exit: (code) => {
        throw new ProcExit(code);
      },
      fd_close: unsupported,
      fd_fdstat_get: unsupported,
      fd_filestat_get: unsupported,
      fd_prestat_dir_name: unsupported,
      fd_read: unsupported,
      fd_seek: unsupported,
      fd_sync: unsupported,
      path_filestat_get: unsupported,
      path_open: unsupported,
      path_readlink: unsupported,
      path_rename: unsupported,
      path_unlink_file: unsupported,
    };
    return { wasi_snapshot_preview1: wasi };
  }
}

function toFloat32Array(values, transferSet) {
  if (values instanceof Float32Array) {
    transferSet.add(values.buffer);
    return values;
  }
  const arr = new Float32Array(values.length);
  for (let i = 0; i < values.length; i++) {
    arr[i] = values[i];
  }
  transferSet.add(arr.buffer);
  return arr;
}

function packSceneArrays(sceneJsonBytes) {
  const scene = JSON.parse(textDecoder.decode(new Uint8Array(sceneJsonBytes)));
  const transferSet = new Set();
  const meshKeys = [];
  const meshArrays = [];
  if (scene.instanceOnly !== true && scene.meshes && typeof scene.meshes === 'object') {
    for (const [key, value] of Object.entries(scene.meshes)) {
      meshKeys.push(key);
      meshArrays.push(toFloat32Array(value, transferSet));
    }
  }
  const rawNodes = Array.isArray(scene.nodes) ? scene.nodes : [];
  const nodeMeshes = [];
  const nodeTransparents = [];
  const nodeMatrices = [];
  const nodeNormalMatrices = [];
  const nodeColors = [];
  for (let i = 0; i < rawNodes.length; i++) {
    const item = rawNodes[i];
    nodeMeshes.push(item.mesh);
    nodeTransparents.push(Boolean(item.transparent));
    nodeMatrices.push(toFloat32Array(item.matrix, transferSet));
    nodeNormalMatrices.push(toFloat32Array(item.normalMatrix, transferSet));
    nodeColors.push(toFloat32Array(item.color, transferSet));
  }
  delete scene.meshes;
  delete scene.nodes;
  const metaJson = JSON.stringify(scene);
  return {
    envelope: {
      metaJson,
      meshKeys,
      meshArrays,
      nodeMeshes,
      nodeTransparents,
      nodeMatrices,
      nodeNormalMatrices,
      nodeColors,
    },
    transfer: Array.from(transferSet),
  };
}

const bridge = new WorkerWasmBridge();
let ready = false;
let initError = null;
const queue = [];
const cancelledIds = new Set();
const handleEpochs = new Map();
let pumping = false;

function currentEpoch(handle) {
  return handleEpochs.get(handle) || 0;
}

function postCanceled(id) {
  self.postMessage({
    type: 'result',
    id,
    ok: false,
    code: CANCELED,
    error: 'canceled',
  });
}

function cancelQueuedForHandle(handle) {
  const nextEpoch = currentEpoch(handle) + 1;
  handleEpochs.set(handle, nextEpoch);
  for (let i = queue.length - 1; i >= 0; i--) {
    const job = queue[i];
    if (job.handle === handle && typeof job.id === 'number') {
      queue.splice(i, 1);
      postCanceled(job.id);
    }
  }
}

function executeJob(job) {
  if (typeof job.id === 'number') {
    if (cancelledIds.delete(job.id)) {
      postCanceled(job.id);
      return;
    }
    if (typeof job.handle === 'number' && job.epoch !== currentEpoch(job.handle)) {
      postCanceled(job.id);
      return;
    }
  }

  if (job.type === 'syncModel') {
    bridge.syncModel(job.name, job.digest, new Uint8Array(job.bytes));
    return;
  }

  if (job.type === 'syncPlan') {
    bridge.syncPlan(job.handle, job.revision, new Uint8Array(job.bytes));
    return;
  }

  if (job.type === 'closeHandle') {
    bridge.closePlan(job.handle);
    return;
  }

  if (job.type === 'prepareSceneArrays') {
    try {
      const packed = packSceneArrays(job.sceneJsonBytes);
      self.postMessage(
        { type: 'sceneResult', id: job.id, ok: true, envelope: packed.envelope },
        packed.transfer,
      );
    } catch (error) {
      self.postMessage({
        type: 'sceneResult',
        id: job.id,
        ok: false,
        error: String(error),
      });
    }
    return;
  }

  if (job.type === 'prepareModel') {
    try {
      const synced = bridge.syncModel(job.name, job.digest, new Uint8Array(job.bytes));
      if (!synced.ok) {
        self.postMessage({
          type: 'result',
          id: job.id,
          ok: false,
          code: synced.code,
          error: synced.error,
        });
        return;
      }
      const sizeReq = textEncoder.encode(
        JSON.stringify({ kind: 'size', digest: synced.digest }),
      );
      const sizeReply = bridge.assets(bridge.scratchHandle, sizeReq);
      const sizeInfo =
        sizeReply.code === OK && sizeReply.bytes
          ? JSON.parse(textDecoder.decode(sizeReply.bytes))
          : null;
      const payload = textEncoder.encode(
        JSON.stringify({
          digest: synced.digest,
          name: synced.info ? synced.info.name : job.name,
          size: sizeInfo,
        }),
      );
      self.postMessage(
        { type: 'result', id: job.id, ok: true, responseBytes: payload.buffer },
        [payload.buffer],
      );
    } catch (error) {
      self.postMessage({
        type: 'result',
        id: job.id,
        ok: false,
        code: PANIC_CONTAINED,
        error: String(error),
      });
    }
    return;
  }

  if (job.type === 'assets') {
    try {
      const targetHandle = bridge.resolveHandle(job.handle, Boolean(job.usePlanHandle));
      if (targetHandle === 0) {
        self.postMessage({
          type: 'result',
          id: job.id,
          ok: false,
          code: 2,
          error: 'worker shadow handle unavailable',
        });
        return;
      }
      const reply = bridge.assets(targetHandle, new Uint8Array(job.requestBytes));
      if (reply.code !== OK || !reply.bytes) {
        self.postMessage({
          type: 'result',
          id: job.id,
          ok: false,
          code: reply.code,
          error: bridge.lastError(targetHandle),
        });
        return;
      }
      const outBuffer = reply.bytes.buffer;
      self.postMessage(
        { type: 'result', id: job.id, ok: true, responseBytes: outBuffer },
        [outBuffer],
      );
    } catch (error) {
      self.postMessage({
        type: 'result',
        id: job.id,
        ok: false,
        code: PANIC_CONTAINED,
        error: String(error),
      });
    }
  }
}

function drainQueue() {
  if (pumping || !ready) return;
  pumping = true;
  try {
    while (queue.length > 0) {
      const job = queue.shift();
      executeJob(job);
    }
  } finally {
    pumping = false;
  }
}

if (typeof self !== 'undefined' && typeof self.postMessage === 'function') {
  self.onmessage = async (event) => {
    const msg = event.data;
    if (!msg || typeof msg !== 'object') return;

    if (msg.type === 'init') {
      try {
        await bridge.init(msg.wasmBytes);
        ready = true;
        self.postMessage({ type: 'ready' });
        drainQueue();
      } catch (error) {
        initError = String(error);
        self.postMessage({ type: 'initError', error: initError });
        while (queue.length > 0) {
          const job = queue.shift();
          if (typeof job.id === 'number') {
            self.postMessage({
              type: job.type === 'prepareSceneArrays' ? 'sceneResult' : 'result',
              id: job.id,
              ok: false,
              code: PANIC_CONTAINED,
              error: initError,
            });
          }
        }
      }
      return;
    }

    if (msg.type === 'cancel') {
      const id = msg.id;
      const idx = queue.findIndex((j) => j.id === id);
      if (idx >= 0) {
        queue.splice(idx, 1);
        postCanceled(id);
      } else {
        cancelledIds.add(id);
      }
      return;
    }

    if (msg.type === 'cancelPlan') {
      cancelQueuedForHandle(msg.handle);
      return;
    }

    if (msg.type === 'closeHandle') {
      cancelQueuedForHandle(msg.handle);
      if (ready) {
        bridge.closePlan(msg.handle);
      } else {
        queue.push(msg);
      }
      return;
    }

    if (initError !== null) {
      if (typeof msg.id === 'number') {
        self.postMessage({
          type: msg.type === 'prepareSceneArrays' ? 'sceneResult' : 'result',
          id: msg.id,
          ok: false,
          code: PANIC_CONTAINED,
          error: initError,
        });
      }
      return;
    }

    if (queue.length >= MAX_QUEUE_DEPTH && typeof msg.id === 'number') {
      self.postMessage({
        type: msg.type === 'prepareSceneArrays' ? 'sceneResult' : 'result',
        id: msg.id,
        ok: false,
        code: CANCELED,
        error: 'worker queue full',
      });
      return;
    }

    if (typeof msg.handle === 'number') {
      msg.epoch = currentEpoch(msg.handle);
    }
    queue.push(msg);
    drainQueue();
  };
}
