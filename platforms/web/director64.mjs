// Pure ES-module WebAssembly loader for the Rust Director64 web runtime.
// Replaces Emscripten's generated director64.mjs and platforms/web/library.js
// in both browsers and Node.js.

const utf8Decoder = new TextDecoder("utf-8");
const utf8Encoder = new TextEncoder();

function isNodeRuntime() {
  return typeof process === "object" && process !== null && Boolean(process.versions?.node);
}

async function instantiateWasm(config, imports) {
  const scriptDir = new URL("./", import.meta.url);
  const located = typeof config.locateFile === "function"
    ? config.locateFile("director64.wasm", scriptDir.href)
    : null;

  if (isNodeRuntime()) {
    const [{readFileSync}, {fileURLToPath}] = await Promise.all([
      import("node:fs"),
      import("node:url"),
    ]);
    let filePath = null;
    if (located instanceof URL) {
      if (located.protocol === "file:") filePath = fileURLToPath(located);
    } else if (typeof located === "string") {
      if (/^file:/i.test(located)) {
        filePath = fileURLToPath(new URL(located));
      } else if (!/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(located)) {
        filePath = located;
      }
    } else {
      const defaultUrl = new URL("./director64.wasm", import.meta.url);
      if (defaultUrl.protocol === "file:") filePath = fileURLToPath(defaultUrl);
    }
    if (filePath !== null) {
      const bytes = readFileSync(filePath);
      return (await WebAssembly.instantiate(bytes, imports)).instance;
    }
  }

  const wasmUrl = located != null
    ? (located instanceof URL ? located : new URL(located, scriptDir))
    : new URL("./director64.wasm", import.meta.url);
  const response = await fetch(wasmUrl);
  if (!response.ok) {
    throw new Error(`failed to load ${wasmUrl}: HTTP ${response.status}`);
  }
  if (typeof WebAssembly.instantiateStreaming === "function") {
    try {
      return (await WebAssembly.instantiateStreaming(response.clone(), imports)).instance;
    } catch {
      const bytes = await response.arrayBuffer();
      return (await WebAssembly.instantiate(bytes, imports)).instance;
    }
  }
  const bytes = await response.arrayBuffer();
  return (await WebAssembly.instantiate(bytes, imports)).instance;
}

export function readTextFormatsFromBuffer(buffer, pointer, count) {
  const formats = [];
  const u8 = new Uint8Array(buffer);
  const i16 = new Int16Array(buffer);
  const u16 = new Uint16Array(buffer);
  const u32 = new Uint32Array(buffer);
  let at = pointer >>> 0;
  const total = count >>> 0;
  for (let i = 0; i < total; i++, at += 20) {
    formats.push({
      offset: u32[at >>> 2],
      color: u32[(at + 4) >>> 2],
      font: u8[at + 8],
      size: u8[at + 9],
      face: u8[at + 10],
      align: u8[at + 11],
      ascent: i16[(at + 12) >>> 1],
      lineHeight: i16[(at + 14) >>> 1],
      charSpacing: i16[(at + 16) >>> 1],
      layoutFlags: u16[(at + 18) >>> 1],
    });
  }
  return formats;
}

export default async function createDirector64(config = {}) {
  let memory = null;
  let cachedBuffer = null;
  let viewU8 = null;
  let view16 = null;
  let viewU16 = null;
  let view32 = null;
  let viewU32 = null;

  function refreshViews() {
    const buffer = memory.buffer;
    if (buffer !== cachedBuffer) {
      cachedBuffer = buffer;
      viewU8 = new Uint8Array(buffer);
      view16 = new Int16Array(buffer);
      viewU16 = new Uint16Array(buffer);
      view32 = new Int32Array(buffer);
      viewU32 = new Uint32Array(buffer);
    }
  }

  function heapU8() { refreshViews(); return viewU8; }
  function heap16() { refreshViews(); return view16; }
  function heapU16() { refreshViews(); return viewU16; }
  function heap32() { refreshViews(); return view32; }
  function heapU32() { refreshViews(); return viewU32; }

  function UTF8ToString(ptr) {
    const start = ptr >>> 0;
    if (!start) return "";
    const bytes = heapU8();
    let end = start;
    while (end < bytes.length && bytes[end] !== 0) end++;
    return utf8Decoder.decode(bytes.subarray(start, end));
  }

  function readTextFormats(pointer, count) {
    refreshViews();
    return readTextFormatsFromBuffer(cachedBuffer, pointer, count);
  }

  let exports = null;

  function ccall(name, returnType, argTypes = [], args = []) {
    const fn = module[`_${name}`] ?? exports?.[name];
    if (typeof fn !== "function") {
      throw new Error(`unknown Wasm export: ${name}`);
    }
    const allocations = [];
    try {
      const converted = [];
      for (let i = 0; i < argTypes.length; i++) {
        const type = argTypes[i];
        const value = args[i];
        if (type === "string") {
          if (value === null || value === undefined) {
            converted.push(0);
          } else {
            const encoded = utf8Encoder.encode(String(value));
            const ptr = exports.malloc(encoded.length + 1) >>> 0;
            if (!ptr) throw new Error("ccall string allocation failed");
            allocations.push(ptr);
            const u8 = heapU8();
            u8.set(encoded, ptr);
            u8[ptr + encoded.length] = 0;
            converted.push(ptr);
          }
        } else if (type === "boolean") {
          converted.push(value ? 1 : 0);
        } else {
          converted.push(Number(value ?? 0));
        }
      }
      const result = fn(...converted);
      if (returnType === "string") return UTF8ToString(result);
      if (returnType === "boolean") return Boolean(result);
      if (!returnType || returnType === "void") return undefined;
      return result;
    } finally {
      for (let i = allocations.length - 1; i >= 0; i--) {
        exports.free(allocations[i]);
      }
    }
  }

  const module = {
    director64Host: config.director64Host ?? {},
    get HEAPU8() { return heapU8(); },
    get HEAP16() { return heap16(); },
    get HEAPU16() { return heapU16(); },
    get HEAP32() { return heap32(); },
    get HEAPU32() { return heapU32(); },
    UTF8ToString,
    ccall,
  };

  const host = () => module.director64Host;
  let cachedAssetName = null, cachedAssetBytes = null;
  let cachedDataName = null, cachedDataBytes = null;

  const imports = {
    env: {
      d64_host_local_time(out) {
        const now = new Date();
        heap32().set([now.getFullYear(), now.getMonth() + 1, now.getDate(), now.getDay(),
          now.getHours(), now.getMinutes(), now.getSeconds()], (out >>> 0) >>> 2);
      },
      d64_host_asset(name, out, cap) {
        const key = UTF8ToString(name);
        const outPtr = out >>> 0;
        let bytes;
        if (cachedAssetName === key && cachedAssetBytes) {
          bytes = cachedAssetBytes;
          if (outPtr) { cachedAssetName = null; cachedAssetBytes = null; }
        } else {
          bytes = host().asset(key);
          if (!outPtr && bytes) { cachedAssetName = key; cachedAssetBytes = bytes; }
        }
        if (!bytes) return 0;
        if (outPtr && (cap >>> 0) >= bytes.length) heapU8().set(bytes, outPtr);
        return bytes.length;
      },
      d64_host_text(text, width, height, font, size, align, ascent, lineHeight, face, coverage) {
        const style = size ? {font, size, align, ascent, lineHeight, face} : null;
        const plane = host().text?.(UTF8ToString(text), width, height, style);
        if (!plane || plane.length !== width * height) return 0;
        heapU8().set(plane, coverage >>> 0);
        return 1;
      },
      d64_host_layout(text, width, height, font, size, align, ascent, lineHeight, face, boxes, max) {
        const style = size ? {font, size, align, ascent, lineHeight, face} : null;
        const placed = host().layout?.(UTF8ToString(text), width, height, style);
        if (!placed) return 0;
        const count = Math.min(max, placed.length >> 2);
        heap16().set(placed.subarray(0, count * 4), (boxes >>> 0) >>> 1);
        return count;
      },
      d64_host_rich_text(text, width, height, formats, count, output) {
        const pixels = host().richText?.(
          UTF8ToString(text),
          width,
          height,
          readTextFormats(formats, count),
        );
        if (!pixels || pixels.length !== width * height * 4) return 0;
        heapU8().set(pixels, output >>> 0);
        return 1;
      },
      d64_host_rich_layout(text, width, height, formats, count, boxes, max) {
        const placed = host().richLayout?.(
          UTF8ToString(text),
          width,
          height,
          readTextFormats(formats, count),
        );
        if (!placed) return 0;
        const n = Math.min(max, placed.length >> 2);
        heap16().set(placed.subarray(0, n * 4), (boxes >>> 0) >>> 1);
        return n;
      },
      d64_host_sound(channel, asset, looping, loopStart, loopEnd) {
        host().sound?.(
          channel >>> 0,
          asset ? UTF8ToString(asset) : null,
          !!looping,
          loopStart >>> 0,
          loopEnd >>> 0,
        );
      },
      d64_host_sound_pause(channel, paused) {
        host().soundPause?.(channel >>> 0, !!paused);
      },
      d64_host_sound_break_loop(channel) {
        host().soundBreakLoop(channel >>> 0);
      },
      d64_host_gain(channel, gain) {
        host().gain?.(channel >>> 0, gain);
      },
      d64_host_save_commit(ok) {
        host().saveCommit?.(!!ok);
      },
      d64_host_trace(text) {
        host().trace?.(UTF8ToString(text));
      },
      d64_host_stream(channel, name) {
        return (host().stream?.(channel >>> 0, name ? UTF8ToString(name) : null) ?? 0) >>> 0;
      },
      d64_host_data(name, out, cap) {
        const key = UTF8ToString(name);
        const outPtr = out >>> 0;
        let bytes;
        if (cachedDataName === key && cachedDataBytes) {
          bytes = cachedDataBytes;
          if (outPtr) { cachedDataName = null; cachedDataBytes = null; }
        } else {
          bytes = host().data?.(key);
          if (!outPtr && bytes) { cachedDataName = key; cachedDataBytes = bytes; }
        }
        if (!bytes) return -1;
        if (outPtr && (cap >>> 0) >= bytes.length) heapU8().set(bytes, outPtr);
        return bytes.length;
      },
      d64_host_video(sprite, video, audio, time, rate, serial, gain) {
        host().video?.(
          sprite >>> 0,
          video ? UTF8ToString(video) : null,
          audio ? UTF8ToString(audio) : "",
          time,
          rate,
          serial >>> 0,
          gain,
        );
      },
      d64_host_video_frame(sprite, out, cap, width, height) {
        const frame = host().videoFrame?.(sprite >>> 0);
        if (!frame || frame.width * frame.height > (cap >>> 0)) return 0;
        heapU8().set(frame.pixels, out >>> 0);
        const u32 = heapU32();
        u32[(width >>> 0) >>> 2] = frame.width;
        u32[(height >>> 0) >>> 2] = frame.height;
        return 1;
      },
      d64_host_video_revision() {
        return (host().videoRevision?.() ?? 0) >>> 0;
      },
      d64_host_flash_sound(
        id,
        asset,
        rate,
        frames,
        start,
        end,
        loops,
        position,
        gain,
        paused,
        envelopes,
        count,
      ) {
        const points = [];
        const u32 = heapU32();
        const u16 = heapU16();
        const base = envelopes >>> 0;
        const total = count >>> 0;
        for (let n = 0; n < total; n++) {
          const at = base + n * 8;
          points.push([u32[at >>> 2], u16[(at + 4) >>> 1], u16[(at + 6) >>> 1]]);
        }
        if (!host().flashSound) {
          throw new Error("host Flash event audio service unavailable");
        }
        host().flashSound(
          id >>> 0,
          asset
            ? {
                name: UTF8ToString(asset),
                rate: rate >>> 0,
                frames: frames >>> 0,
                start: start >>> 0,
                end: end >>> 0,
                loops: loops >>> 0,
                position,
                gain,
                paused: !!paused,
                envelopes: points,
              }
            : null,
        );
      },
    },
  };

  const instance = await instantiateWasm(config, imports);
  exports = instance.exports;
  memory = exports.memory;
  if (!(memory instanceof WebAssembly.Memory)) {
    throw new Error("director64.wasm does not export linear memory");
  }
  module.wasmMemory = memory;
  module.wasmExports = exports;

  for (const [name, value] of Object.entries(exports)) {
    if (typeof value === "function") {
      module[`_${name}`] = value;
    }
  }

  if (typeof exports.main === "function") {
    exports.main();
  }

  return module;
}
