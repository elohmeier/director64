import {formatText} from "./rich-text.js";
// The player: runs a game package on the shared engine's Wasm runtime at the
// runtime's 60 Hz service clock, presents its composited stage, plays its
// sounds, reads the mouse, keyboard and controllers, and keeps its saves
// durable in the origin-private file system.
import {AudioEngine} from "./audio.js";
import {cursorPresentation} from "./cursor.js";
import {KeyEvents, MAC_KEYS, OnScreenKeyboard} from "./keyboard.js";
import {FLASH_BYTES, SaveStore, plausibleFlash} from "./saves.js";
import {Presenter, WakeLock} from "./screen.js";
import {t} from "./strings.js";
import {$, ask, hideOverlay, notify, overlay, toast} from "./ui.js";
import {VideoPlayers} from "./video.js";
import {unpackAsset} from "./packed.js";
import {UserFiles} from "./user-files.js";

// The stage the runtime draws; an 800x600 game reports its own (d64_stage_width).
let WIDTH = 640, HEIGHT = 480;
// The catch-up rule (as jni/main.c): at most four ticks per pass and twelve
// ticks of backlog; time beyond that is dropped rather than rushed through.
const MAX_STEPS = 4, BACKLOG_TICKS = 12;

function packLookup({blob, index}, unpack = (bytes) => bytes) {
  return (name) => {
    const entry = index[name];
    return entry ? unpack(blob.subarray(entry[0], entry[0] + entry[1])) : null;
  };
}
// Text without an authored style prints in the builtin monospace font,
// monogram (CC0), at 11 px ascent and 13 px lines, on or off per pixel. A styled member (D7+ and extended D6) sets in the
// game's own font, recovered from the disc or the port's substitute, at its
// authored point size, alignment, ascent and line height.
export async function textRasterizer(fonts) {
  const face = new FontFace("monogram", "url(monogram.ttf)");
  await face.load();
  document.fonts.add(face);
  const families = new Map();
  for (const name of Object.keys(fonts.index)) {
    const [at, length] = fonts.index[name];
    const family = `d64-font-${name}`;
    try {
      const loaded = await new FontFace(family, fonts.blob.slice(at, at + length)).load();
      document.fonts.add(loaded);
      families.set(Number(name), family);
    } catch (error) {
      throw new Error(`font ${name} could not be loaded: ${error?.message ?? error}`, {cause: error});
    }
  }
  const scratch = document.createElement("canvas").getContext("2d", {willReadFrequently: true});
  scratch.font = "16px monogram";
  const ascent16 = scratch.measureText("H").fontBoundingBoxAscent || 16;
  const monogram = `${Math.max(1, Math.round((16 * 11) / ascent16))}px monogram`;

  // Director prefers word boundaries, then splits a word that cannot fit
  // the box. Original8.5.1r104 measured an eleven-letter word as two lines.
  function lines(text, width) {
    return placedLines(text, width).map(({line}) => line);
  }
  // The same lines with where each starts in the text, for layout().
  function placedLines(text, width) {
    const out = [];
    const paragraphs = /\r\n|\r|\n/g;
    let start = 0;
    for (;;) {
      const separator = paragraphs.exec(text);
      const end = separator ? separator.index : text.length;
      let line = "", lineStart = start, at = start;
      for (const word of text.slice(start, end).split(/(?<= )/)) {
        if (line && scratch.measureText(line + word.trimEnd()).width > width) {
          out.push({line, start: lineStart});
          line = word;
          lineStart = at;
        } else line += word;
        while (line.length > 1 && scratch.measureText(line.trimEnd()).width > Math.max(1, width)) {
          let prefix = "";
          for (const glyph of line) {
            if (prefix && scratch.measureText(prefix + glyph).width > Math.max(1, width)) break;
            prefix += glyph;
          }
          if (prefix.length === line.length) break;
          out.push({line: prefix, start: lineStart});
          line = line.slice(prefix.length);
          lineStart += prefix.length;
        }
        at += word.length;
      }
      out.push({line, start: lineStart});
      if (!separator) return out;
      start = separator.index + separator[0].length;
    }
  }
  const rasterize = (text, width, height, style) => {
    const family = style && families.get(style.font);
    if (style && !family) throw new Error(`missing authored font ${style.font} at size ${style.size}`);
    const surface = scratch.canvas;
    if (surface.width !== width || surface.height !== height) {
      surface.width = width;
      surface.height = height;
    } else {
      scratch.clearRect(0, 0, width, height);
    }
    scratch.fillStyle = "#fff";
    scratch.textBaseline = "alphabetic";
    if (!style) {
      scratch.font = monogram;
      text.split(/\r\n|\r|\n/).forEach((line, i) => scratch.fillText(line, 0, 12 + i * 13));
    } else {
      scratch.font = `${style.face & 2 ? "italic " : ""}${style.face & 1 ? "bold " : ""}${style.size || 12}px "${family}"`;
      const ascent = style.ascent > 0 ? style.ascent : Math.round(style.size * 0.8);
      const lineHeight = style.lineHeight > 0 ? style.lineHeight : Math.round(style.size * 1.2);
      scratch.textAlign = ["left", "center", "right"][style.align] ?? "left";
      const x = style.align === 1 ? width / 2 : style.align === 2 ? width : 0;
      lines(text, width).forEach((line, i) => {
        const shown = line.trimEnd(), baseline = ascent + i * lineHeight;
        scratch.fillText(shown, x, baseline);
        if (style.face & 12) {
          const length = scratch.measureText(shown).width;
          const left = style.align === 1 ? x - length / 2 : style.align === 2 ? x - length : x;
          const thickness = Math.max(1, Math.round(style.size / 16));
          if (style.face & 4) scratch.fillRect(left, baseline + Math.max(1, style.size / 12), length, thickness);
          if (style.face & 8) scratch.fillRect(left, baseline - style.size * .3, length, thickness);
        }
      });
      scratch.textAlign = "left";
    }
    const pixels = scratch.getImageData(0, 0, width, height).data;
    const coverage = new Uint8Array(width * height);
    if (!style) {
      // A pixel font: coverage is on or off.
      for (let i = 0; i < coverage.length; i++) coverage[i] = pixels[i * 4 + 3] >= 128 ? 255 : 0;
    } else {
      for (let i = 0; i < coverage.length; i++) coverage[i] = pixels[i * 4 + 3];
    }
    return coverage;
  };
  // Each character's box as rasterize set it: x, y, width, height.
  rasterize.layout = (text, width, height, style) => {
    const boxes = new Int16Array(text.length * 4);
    const family = style && families.get(style.font);
    if (style && !family) throw new Error(`missing authored font ${style.font} at size ${style.size}`);
    const place = (rows, x0, ascentTop, step) => rows.forEach(({line, start}, row) => {
      const shown = line.trimEnd();
      const offset = x0(scratch.measureText(shown).width);
      for (let k = 0; k < line.length; k++) {
        const left = offset + scratch.measureText(line.slice(0, k)).width;
        const right = offset + scratch.measureText(line.slice(0, k + 1)).width;
        boxes.set([Math.round(left), Math.round(ascentTop + row * step), Math.max(1, Math.round(right - left)),
                   Math.round(step)], (start + k) * 4);
      }
    });
    if (!style) {
      scratch.font = monogram;
      const rows = [];
      let at = 0;
      for (const line of text.split(/(\r\n|\r|\n)/)) {
        if (!/^(\r\n|\r|\n)$/.test(line)) rows.push({line, start: at});
        at += line.length;
      }
      place(rows, () => 0, 0, 13);
    } else {
      scratch.font = `${style.face & 2 ? "italic " : ""}${style.face & 1 ? "bold " : ""}${style.size || 12}px "${family}"`;
      const lineHeight = style.lineHeight > 0 ? style.lineHeight : Math.round(style.size * 1.2);
      place(placedLines(text, width),
            (w) => (style.align === 1 ? (width - w) / 2 : style.align === 2 ? width - w : 0), 0, lineHeight);
    }
    return boxes;
  };
  const richFont = (style) => {
    const family = families.get(style.font);
    if (!family) throw new Error(`missing authored font ${style.font} at size ${style.size}`);
    scratch.font = `${style.face & 2 ? "italic " : ""}${style.face & 1 ? "bold " : ""}${style.size || 12}px "${family}"`;
  };
  const formatted = (text, width, formats, includeBoxes = true) => {
    const measured = formats.map(style => {
      if (style.ascent > 0 && style.lineHeight > 0) return style;
      richFont(style); const metrics = scratch.measureText("Hg"), size = style.size || 12;
      const ascent = Math.round(metrics.fontBoundingBoxAscent ?? size * .8);
      const descent = Math.round(metrics.fontBoundingBoxDescent ?? size * .2);
      return {...style, ascent: style.ascent > 0 ? style.ascent : ascent,
        lineHeight: style.lineHeight > 0 ? style.lineHeight : Math.max(1, ascent + descent)};
    });
    return formatText(text, width, measured, (value, style) => {richFont(style); return scratch.measureText(value).width;}, includeBoxes);
  };
  rasterize.richLayout = (text, width, height, formats) => formatted(text, width, formats, true).boxes;
  rasterize.richText = (text, width, height, formats) => {
    const layout = formatted(text, width, formats, false);
    if (scratch.canvas.width !== width || scratch.canvas.height !== height) {
      scratch.canvas.width = width; scratch.canvas.height = height;
    } else {
      scratch.clearRect(0, 0, width, height);
    }
    scratch.textBaseline = "alphabetic"; scratch.textAlign = "left";
    for (const row of layout.rows) for (const part of row.parts) {
      if (part.y >= height) continue;
      richFont(part.style); scratch.fillStyle = `#${part.style.color.toString(16).padStart(6, "0")}`;
      if (part.style.charSpacing) {
        let offset = 0, ordinal = 0;
        for (const c of part.text) {
          scratch.fillText(c, part.x + scratch.measureText(part.text.slice(0, offset)).width + ordinal * part.style.charSpacing, part.baseline);
          offset += c.length; ordinal++;
        }
      } else scratch.fillText(part.text, part.x, part.baseline);
      const thickness = Math.max(1, Math.round((part.style.size || 12) / 16));
      if (part.style.face & 4) scratch.fillRect(part.x, part.baseline + Math.max(1, (part.style.size || 12) / 12), part.width, thickness);
      if (part.style.face & 8) scratch.fillRect(part.x, part.baseline - (part.style.size || 12) * .3, part.width, thickness);
    }
    return new Uint8Array(scratch.getImageData(0, 0, width, height).data);
  };
  return rasterize;
}

function saveStatus(state) {
  const element = $("save-state");
  element.className = `save-state ${state.kind}`;
  element.textContent = {
    idle: "",
    saving: t("save.saving"),
    saved: state.at ? t("save.saved", {time: state.at.toLocaleTimeString()}) : t("save.saved", {time: ""}).trim(),
    failed: t("save.failed", {message: state.message}),
    unavailable: t("save.unavailable"),
  }[state.kind] ?? "";
  element.title = state.message ?? "";
  // The header is out of sight in fullscreen; a failure must not be.
  if (state.kind === "failed") toast(element.textContent, {error: true, ms: 8000});
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * profile: the game's profile (profiles.json); runtime: its module URL;
 * game: {package, images: {index, blob}, audio: {index, blob}, fonts: {index, blob}, ...};
 * pads: the page's Gamepads; settings: its Settings; capturesPads(): whether a
 * menu, dialog or the on-screen keyboard reads the pads instead of the game.
 * Returns the running session (see the end of this function).
 */
export async function play({profile, build, runtime, game, pads, settings, capturesPads}) {
  // Opt-in diagnostics use the real browser hosts with an explicitly owned
  // service clock. A fresh browser context and a separate namespace keep the
  // player's saves out of regression runs.
  const controlled = new URLSearchParams(location.search).get("validation") === "1";
  const recording = new URLSearchParams(location.search).get("record") === "1";
  const recent = [];
  let lastCapture = -Infinity;
  const canvas = $("screen");
  const presenter = new Presenter(canvas, settings.get("scaling"));
  const wake = new WakeLock();
  const saveBytes = profile.save_bytes ?? FLASH_BYTES;
  const saves = new SaveStore(`${controlled ? "director64-validation" : "director64"}/${profile.slug}`, saveBytes);
  saves.addEventListener("state", (event) => saveStatus(event.detail));
  const durable = await saves.open();
  const stored = durable ? await saves.read() : null;
  const backup = durable ? await saves.read("flash.bak") : null;
  const audio = new AudioEngine(packLookup(game.audio), 8);
  audio.setVolume(settings.get("volume"), settings.get("muted"));
  // The click or button press that chose to play unlocks audio; without one
  // (a reload straight into play) the context waits for the next.
  const audioLocked = !(await Promise.race([audio.resume().then(() => true), sleep(300).then(() => false)]));
  settings.addEventListener("change", ({detail}) => {
    if (detail.name === "scaling") presenter.setScaling(detail.value);
    if (detail.name === "volume" || detail.name === "muted")
      audio.setVolume(settings.get("volume"), settings.get("muted"));
  });
  const images = packLookup(game.images, (bytes) => unpackAsset(module, bytes));
  const streams = game.streams ?? {index: {}, blob: new Uint8Array()};
  const videos = new VideoPlayers(packLookup(game.video ?? {index: {}, blob: new Uint8Array()}), audio);
  const printing = packLookup(game.print ?? {index: {}, blob: new Uint8Array()});
  const data = packLookup(game.data ?? {index: {}, blob: new Uint8Array()});
  const text = await textRasterizer(game.fonts ?? {index: {}, blob: new Uint8Array()});

  const {default: createDirector64} = await import(runtime);
  let module;
  const flash = () => module.HEAPU8.subarray(module._d64_flash(), module._d64_flash() + saveBytes);
  module = await createDirector64({
    director64Host: {
      asset: images,
      text,
      layout: text.layout,
      richText: text.richText,
      richLayout: text.richLayout,
      sound: (channel, name, looping, start, end) => audio.play(channel, name, looping, start, end),
      soundPause: (channel, paused) => audio.pauseChannel(channel, paused),
      soundBreakLoop: (channel) => audio.breakLoop(channel),
      flashSound: (id, sound) => audio.flashSound(id, sound),
      gain: (channel, gain) => audio.gain(channel, gain),
      // playFile: plays the stream and answers its length in milliseconds.
      stream: (channel, name) => {
        const entry = name && streams.index[name];
        audio.playStream(channel, entry ? streams.blob.subarray(entry[0], entry[0] + entry[1]) : null);
        if (name && !entry) console.warn(`missing stream ${name}`);
        return entry ? entry[2] : 0;
      },
      data,
      video: (sprite, asset, sound, time, rate, serial, gain) =>
        videos.update(sprite, asset, sound, time, rate, serial, gain),
      videoFrame: (sprite) => videos.frame(sprite),
      videoRevision: () => videos.revision,
      saveCommit: (ok) => {
        if (ok) saves.commit(flash().slice());
        else saves.report({kind: "failed", message: t("save.wrote")});
      },
      trace: (line) => console.debug(line),
    },
  });
  if (module._d64_flash_bytes() !== saveBytes) throw new Error("runtime save device size");
  if (module._d64_stage_width) {
    WIDTH = module._d64_stage_width();
    HEIGHT = module._d64_stage_height();
    presenter.setSize(WIDTH, HEIGHT);
  }
  const pointer = module._malloc(game.package.length);
  module.HEAPU8.set(game.package, pointer);
  const loaded = module._d64_load_package(pointer, game.package.length);
  module._free(pointer);
  if (!loaded) throw new Error(t("game.rejected", {error: module.UTF8ToString(module._d64_package_error())}));
  if (stored) {
    const input = module._malloc(stored.length);
    if (!input) throw new Error("save import allocation failed");
    module.HEAPU8.set(stored, input);
    const accepted = module._d64_flash_import(input, stored.length);
    module._free(input);
    if (!accepted) throw new Error("Save data unreadable; existing saves were not changed");
  }
  else flash().fill(255);

  function exportSave() {
    const bytes = flash().slice();
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([bytes], {type: "application/octet-stream"}));
    link.download = `${profile.slug}.d64save`;
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 10000);
  }
  async function importSave(file) {
    const bytes = new Uint8Array(await file.arrayBuffer());
    if (!plausibleFlash(bytes, saveBytes)) return notify(t("save.invalid"));
    if (!durable) return notify(t("save.noStorage"));
    if (!await ask({title: t("save.replaceTitle"), text: t("save.replaceText"),
      confirm: t("button.replace"), cancel: t("button.cancel")})) return;
    await saves.replace(bytes);
    location.reload();
  }
  $("restore").onclick = async () => {
    await saves.restoreBackup();
    location.reload();
  };
  window.addEventListener("beforeunload", (event) => {
    if (saves.busy) event.preventDefault();
  });

  // ---- Holds: game time and audio stop together while anything holds them
  // (the page hidden, the menu, a print dialog) and resume without replaying
  // the time they were away ----
  const holds = new Set();
  function hold(reason, on) {
    const before = holds.size > 0;
    if (on) holds.add(reason);
    else holds.delete(reason);
    const after = holds.size > 0;
    if (before === after) return;
    mouse.buttons = mouse.pressed = 0;
    releaseKeys();
    if (after) audio.suspend();
    else {
      last = performance.now();
      phase = 0;
      audio.resume();
      pads.swallow(); // the press that closed the menu is not the game's
    }
    wake.want(running && !after);
  }

  // ---- Input: the mouse maps through the letterboxed canvas to the stage ----
  // Buttons as input.h bits: the left button is A, the right one B.
  const mouse = {x: WIDTH / 2, y: HEIGHT / 2, buttons: 0, pressed: 0, inside: false, type: "mouse"};
  const BUTTON = {0: 1, 2: 2};
  // The controller and physical pointer share one cursor.
  let usingPad = false;
  function locate(event) {
    const rect = canvas.getBoundingClientRect();
    const scale = Math.min(rect.width / WIDTH, rect.height / HEIGHT);
    const left = rect.left + (rect.width - WIDTH * scale) / 2;
    const top = rect.top + (rect.height - HEIGHT * scale) / 2;
    const x = Math.floor((event.clientX - left) / scale);
    const y = Math.floor((event.clientY - top) / scale);
    mouse.inside = x >= 0 && y >= 0 && x < WIDTH && y < HEIGHT;
    mouse.x = Math.min(WIDTH - 1, Math.max(0, x));
    mouse.y = Math.min(HEIGHT - 1, Math.max(0, y));
  }
  function useMouse(event) {
    // A press that a controller started finishes before the mouse takes over.
    if (usingPad && pads.active) return false;
    usingPad = false;
    mouse.type = event.pointerType;
    locate(event);
    return true;
  }
  canvas.addEventListener("pointermove", (event) => {
    if (event.movementX || event.movementY) useMouse(event);
  });
  canvas.addEventListener("pointerdown", (event) => {
    const bit = BUTTON[event.button];
    if (!bit || !useMouse(event)) return;
    // A click while typing commits the entry and is not read by the game.
    if (entry.sprite) return commitEntry();
    if (bit === 1 && openEntry(false)) {
      event.preventDefault();
      return;
    }
    canvas.setPointerCapture(event.pointerId);
    mouse.buttons |= bit;
    mouse.pressed |= bit; // a click shorter than a tick still reaches the score
  });
  canvas.addEventListener("pointerup", (event) => {
    const bit = BUTTON[event.button];
    if (!bit) return;
    if (!usingPad) locate(event);
    mouse.buttons &= ~bit;
  });
  canvas.addEventListener("lostpointercapture", () => { mouse.buttons = 0; });
  canvas.addEventListener("pointerleave", () => { if (!mouse.buttons && !usingPad) mouse.inside = false; });
  canvas.addEventListener("contextmenu", (event) => event.preventDefault());
  window.addEventListener("blur", () => { mouse.buttons = 0; });
  function feedPad(state) {
    const sample = state.sample;
    module._d64_pad(state.connected ? 1 : 0, sample?.buttons ?? 0,
      sample?.stickX ?? 0, sample?.stickY ?? 0);
  }

  // ---- Text entry: a box over the editable field the player pressed ----
  // The page opens a text box there and holds the game until the text is
  // committed or cancelled: typed on the real keyboard, or on the page's own
  // on-screen keyboard from a controller. Entry is encoded as UTF-8.
  const box = $("text-entry");
  const german = profile.port.director_version >= 1000;
  const allowed = german ? /^[\x20-\x21\x23-\x7eÄÖÜßäöü]*$/ : /^[\x20-\x21\x23-\x7e]*$/;
  const entry = {sprite: 0};
  const osk = new OnScreenKeyboard($("osk"), {german, box, onDone: () => commitEntry(), onCancel: () => closeEntry()});
  function cString(pointer) {
    const bytes = module.HEAPU8;
    let end = pointer;
    while (bytes[end]) end++;
    return new TextDecoder("windows-1252").decode(bytes.subarray(pointer, end));
  }
  function openEntry(fromPad) {
    const sprite = module._d64_text_field(mouse.x, mouse.y);
    if (!sprite) return false;
    const rect = module.HEAP32.subarray(module._d64_text_field_rect() / 4, module._d64_text_field_rect() / 4 + 4);
    const bounds = canvas.getBoundingClientRect(), stage = canvas.parentElement.getBoundingClientRect();
    const scale = Math.min(bounds.width / WIDTH, bounds.height / HEIGHT);
    const left = bounds.left - stage.left + (bounds.width - WIDTH * scale) / 2;
    const top = bounds.top - stage.top + (bounds.height - HEIGHT * scale) / 2;
    const height = Math.max(18, (rect[3] - rect[1]) * scale);
    Object.assign(box.style, {
      left: `${left + rect[0] * scale}px`, top: `${top + rect[1] * scale}px`,
      width: `${Math.max(80, (rect[2] - rect[0]) * scale)}px`, height: `${height}px`,
      fontSize: `${Math.min(height * 0.7, 28)}px`,
    });
    entry.sprite = sprite;
    entry.below = (rect[1] + rect[3]) / 2 < HEIGHT / 2;
    box.value = cString(module._d64_text_value(sprite));
    box.setCustomValidity("");
    box.hidden = false;
    box.focus();
    box.select();
    mouse.buttons = mouse.pressed = 0;
    if (fromPad) showKeyboard();
    return true;
  }
  function showKeyboard() {
    // The keyboard appends; a selection would make the first key replace it.
    box.setSelectionRange(box.value.length, box.value.length);
    osk.show(entry.below);
    pads.swallow();
  }
  function closeEntry() {
    entry.sprite = 0;
    box.hidden = true;
    osk.hide();
    pads.swallow();
    canvas.focus?.();
    // The game resumes where it paused, without the time spent typing.
    last = performance.now();
    phase = 0;
  }
  function refuse(message) {
    box.setCustomValidity(message);
    box.reportValidity();
    if (osk.open) toast(message, {error: true});
  }
  function commitEntry() {
    const text = box.value;
    if (!allowed.test(text) || text.length > 20) return refuse(t("text.badCharacter"));
    const bytes = new TextEncoder().encode(text);
    const pointer = module._malloc(bytes.length + 1);
    module.HEAPU8.set(bytes, pointer);
    module.HEAPU8[pointer + bytes.length] = 0;
    const accepted = module._d64_edit_text(entry.sprite, pointer);
    module._free(pointer);
    if (accepted) closeEntry();
    else refuse(t("text.refused"));
  }
  box.addEventListener("input", () => box.setCustomValidity(""));
  box.addEventListener("keydown", (event) => {
    event.stopPropagation();
    if (event.key === "Enter") {
      event.preventDefault();
      commitEntry();
    } else if (event.key === "Escape") {
      event.preventDefault();
      closeEntry();
    }
  });

  // ---- The keyboard, for families whose scripts handle keys (D7 and later) ----
  // A desktop projector receives every key: the Macintosh virtual key code of
  // its position and the character the layout types (dg_key). Key codes
  // follow the physical key, as on a Mac; the runtime ignores them in
  // families without keyboard events.
  const keys = new KeyEvents(module);
  function character(event) {
    const special = {Enter: 13, Backspace: 8, Tab: 9, Escape: 27, ArrowLeft: 28, ArrowRight: 29,
      ArrowUp: 30, ArrowDown: 31, Delete: 127};
    if (event.key in special) return special[event.key];
    return event.key.length === 1 && event.key.charCodeAt(0) <= 255 ? event.key.charCodeAt(0) : 0;
  }
  function forward(event, down) {
    const code = MAC_KEYS[event.code];
    if (code === undefined) return;
    const allowed = running && !holds.size && !entry.sprite &&
      !(event.target instanceof HTMLInputElement) && !event.target.closest?.("dialog, .menu-panel");
    if (keys.forward(code, character(event), down, allowed))
      event.preventDefault(); // arrows and space would scroll the page
  }
  function releaseKeys() {
    keys.releaseAll();
  }
  window.addEventListener("keydown", (event) => forward(event, true));
  window.addEventListener("keyup", (event) => forward(event, false));
  window.addEventListener("blur", releaseKeys);
  // A browser that held audio back until a gesture gets one here; Chrome
  // counts a controller's button press as one too.
  function unlockAudio() {
    if (!holds.size && audio.context.state === "suspended") audio.resume();
  }
  window.addEventListener("pointerdown", unlockAudio);
  window.addEventListener("keydown", unlockAudio);

  // ---- Printing: the browser's print dialog for the game's print pages ----
  // The game holds while its print page is up and resumes on B
  // (games/loewenzahn-1/runtime/printing.c); the page prints the document
  // itself and then gives that dismissal: a neutral sample, B, neutral.
  let printed = 0;
  const injected = [];
  const artwork = new Map();
  function imageUrl(name) {
    if (!artwork.has(name)) {
      const bytes = printing(name);
      artwork.set(name, bytes ? URL.createObjectURL(new Blob([bytes], {type: "image/png"})) : "");
    }
    return artwork.get(name);
  }
  function printDocument(index) {
    const documents = JSON.parse(new TextDecoder().decode(printing("documents.json") ?? new Uint8Array()) || "[]");
    const doc = documents[index];
    if (!doc) return Promise.resolve();
    return new Promise((resolve) => {
      const frame = document.createElement("iframe");
      frame.className = "print-frame";
      frame.src = "print.html";
      frame.onload = () => {
        const page = frame.contentDocument;
        const logo = page.getElementById("logo");
        logo.src = imageUrl(doc.logo);
        logo.style.width = `${doc.logo_width}pt`;
        page.getElementById("title").textContent = doc.title;
        page.title = doc.title;
        const body = page.getElementById("body");
        for (const paragraph of doc.body.split("\r\r")) {
          const p = page.createElement("p");
          paragraph.split("\r").forEach((line, i) => {
            if (i) p.append(page.createElement("br"));
            p.append(line);
          });
          body.append(p);
        }
        const illustration = page.getElementById("illustration");
        illustration.hidden = !doc.illustration;
        if (doc.illustration) {
          illustration.src = imageUrl(doc.illustration);
          illustration.style.marginLeft = `${doc.illustration_x}pt`;
        }
        // Print once the artwork has loaded; the dialog blocks until closed.
        Promise.all([...page.images].filter((i) => i.src).map((i) => i.decode().catch(() => {})))
          .then(() => {
            frame.contentWindow.print();
            frame.remove();
            resolve();
          });
      };
      document.body.append(frame);
    });
  }


  // ---- The service loop ----
  let running = false, last = 0, phase = 0, dropped = 0;
  let renders = 0, steps = 0, windowStart = performance.now();
  const userFiles = new UserFiles({module,hold,swallow:()=>pads.swallow(),root:$("stage")});
  window.addEventListener("pagehide",()=>userFiles.dispose(),{once:true});
  const dirtyBuf = module._d64_dirty_rect ? module._malloc(16) : 0;
  const dirtyRect = [0, 0, 0, 0];
  function present(pointer) {
    if (!pointer) return;
    let dirty = null;
    if (dirtyBuf && module._d64_dirty_rect(dirtyBuf)) {
      const i32 = module.HEAP32;
      const base = dirtyBuf >> 2;
      const l = i32[base], t = i32[base + 1], r = i32[base + 2], b = i32[base + 3];
      dirtyRect[0] = l; dirtyRect[1] = t; dirtyRect[2] = r - l; dirtyRect[3] = b - t;
      dirty = dirtyRect;
    }
    presenter.present(module.HEAPU8.subarray(pointer, pointer + WIDTH * HEIGHT * 4), dirty);
    renders++;
    // Read the displayed canvas immediately, before WebGL discards its buffer.
    if (recording && performance.now() - lastCapture >= 200) {
      lastCapture = performance.now();
      recent.push({ms: lastCapture, tick: module._d64_ticks(), image: canvas.toDataURL("image/jpeg", 0.8)});
      if (recent.length > 25) recent.shift();
    }
  }
  function stop(status, error = module.UTF8ToString(module._d64_error())) {
    running = false;
    userFiles.dispose();
    wake.want(false);
    videos.closeAll();
    audio.stopAll();
    if (status === 2) {
      overlay({heading: t("game.ended"), buttons: ["reload"]});
    } else {
      overlay({heading: t("game.stopped"), text: error,
        detail: profile.saves ? t("game.savesKept") : "", buttons: ["reload"], error: true});
    }
  }
  function tick(now) {
    try {
      serviceFrame(now);
    } catch (error) {
      console.error(error);
      stop(1, String(error?.message ?? error));
    }
  }
  function serviceFrame(now) {
    if (!running) return;
    if (audio.errors.length) return stop(1, audio.errors[0]);
    if (videos.errors.length) return stop(1, videos.errors[0]);
    if (keys.error) return stop(1, keys.error);
    userFiles.poll();
    const state = pads.poll(now);
    if (state.actions.length) unlockAudio();
    if (!capturesPads() && !holds.size && !entry.sprite) {
      feedPad(state);
      if (state.active && !usingPad) {
        module._d64_pointer_warp(mouse.x, mouse.y);
        usingPad = true;
      }
    }
    if (usingPad && !state.connected) usingPad = false;
    // A controller reaching a box the mouse opened brings up its keyboard.
    if (entry.sprite && !osk.open && state.actions.length) showKeyboard();
    if (!holds.size && !entry.sprite) {
      // Service time accrues in millionths of a tick, as dg_clock_advance's.
      phase += Math.max(0, now - last) * 1000 * 60;
      last = now;
      if (phase > BACKLOG_TICKS * 1e6) {
        dropped += (phase - BACKLOG_TICKS * 1e6) / 60;
        phase = BACKLOG_TICKS * 1e6;
      }
      const owed = Math.min(MAX_STEPS, Math.floor(phase / 1e6));
      phase -= owed * 1e6;
      for (let i = 0; i < owed; i++) {
        keys.drain();
        let status;
        if (injected.length) {
          status = module._d64_step(mouse.x, mouse.y, injected.shift());
        } else if (usingPad) {
          status = module._d64_step_pad();
          mouse.x = module._d64_pointer_x();
          mouse.y = module._d64_pointer_y();
          mouse.inside = true;
          if (status === 3) {
            openEntry(true);
            break;
          }
        } else {
          status = module._d64_step(mouse.x, mouse.y, mouse.buttons | mouse.pressed);
        }
        mouse.pressed = 0;
        if(userFiles.poll())break;
        const request = module._d64_print_request();
        if (request && request !== printed && !injected.length) {
          printed = request;
          hold("print", true);
          printDocument(request - 1).then(() => {
            injected.push(0, 2, 0);
            hold("print", false);
          });
          break;
        } else if (!request) printed = 0;
        steps++;
        if (status) return stop(status);
      }
      const cursor = cursorPresentation(module._d64_native_cursor(), !usingPad && mouse.type === "mouse");
      canvas.style.cursor = cursor.css;
      present(module._d64_render(mouse.x, mouse.y, mouse.inside && cursor.software ? 1 : 0));
      if (module.UTF8ToString(module._d64_error())) return stop(1);
    }
    if (now - windowStart >= 1000) {
      const seconds = (now - windowStart) / 1000;
      $("diagnostics").textContent =
        `${module.UTF8ToString(module._d64_movie())} frame ${module._d64_frame()} · ` +
        `${(steps / seconds).toFixed(0)} ticks/s · ${(renders / seconds).toFixed(0)} redraws/s · ` +
        `images ${(module._d64_image_bytes() / 1048576).toFixed(0)} MB · ` +
        `dropped ${(dropped / 1e6).toFixed(1)} s · alerts ${module._d64_script_errors()}` +
        (usingPad ? " · controller" : "");
      steps = renders = 0;
      windowStart = now;
    }
    requestAnimationFrame(tick);
  }
  document.addEventListener("visibilitychange", () => {
    if (running) hold("hidden", document.hidden);
  });

  const seed = controlled ? Number(new URLSearchParams(location.search).get("seed") ?? 42) >>> 0
    : crypto.getRandomValues(new Uint32Array(1))[0];
  if (recording) {
    const rpc = cmd => module.ccall("d64_rpc", "string", ["string"], [cmd]);
    if (rpc("diagnostics record") !== "{}") throw new Error("recorder unavailable");
    const start = new Date();
    const date = new Date(+start - start.getTimezoneOffset() * 60000).toISOString().slice(0, 10);
    window.addEventListener("keydown", event => {
      if (event.code !== "F8") return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (event.repeat) return;
      const report = {schema_version: 1, platform: "web", game: profile.slug, source: profile.source,
        package: build.package.sha256, runtime: build.runtime, date, started: start.toISOString(),
        ms: performance.now(), recording: JSON.parse(rpc("diagnostics")), recent,
        state: JSON.parse(rpc("state"))};
      const expected = window.prompt("Expected result? Save locally with inputs, entered text, saves and recent frames.");
      if (expected === null) return;
      const link = document.createElement("a");
      link.download = profile.slug + "-" + Date.now() + ".playtest.json";
      link.href = URL.createObjectURL(new Blob([JSON.stringify({...report, expected})], {type: "application/json"}));
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 5000);
    }, true);
  }
  const status = module._d64_boot(seed);
  const error = module.UTF8ToString(module._d64_error());
  if (error) {
    overlay({heading: t("game.stopped"), text: error, error: true,
      buttons: backup ? ["restore", "reload"] : ["reload"]});
    return null;
  }
  if (backup) await saves.discardBackup(); // the imported save loaded
  if (stored && stored.length !== saveBytes) saves.commit(flash().slice());
  console.info(`save status ${status}, generation ${module._d64_save_generation()}`);
  hideOverlay();
  // The Play button keeps focus otherwise, and its Space and Enter with it.
  if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
  pads.swallow(); // the button that chose Play
  running = true;
  wake.want(!document.hidden);
  if (document.hidden) hold("hidden", true);
  last = performance.now();
  phase = 0;
  present(module._d64_render(mouse.x, mouse.y, 0));
  userFiles.poll();
  if (!controlled) requestAnimationFrame(tick);
  if (audioLocked) toast(t("audio.locked"), {ms: 6000});
  window.director64 = {...window.director64, module, audio, saves,
    rpc: (command) => module.ccall("d64_rpc", "string", ["string"], [command])};
  if (controlled) {
    const {attachValidation} = await import("./validation.js");
    window.director64.validation = attachValidation({module, audio, videos, present,
      width: WIDTH, height: HEIGHT, seed,serviceRequests:()=>userFiles.poll()});
  }

  // What the page's menu works with.
  return {
    hasSaves: profile.saves,
    durable,
    hold,
    userFiles,
    exportSave,
    importSave,
    get running() { return running; },
    get typing() { return osk.open; },
    keyboard: osk,
    // Waits for a save still being written.
    async settle() {
      while (saves.busy) await sleep(50);
    },
  };
}
