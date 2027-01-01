// Real-browser Chromium continuous replay for original-projector comparison.
// Replays a reference capture's command stream through the actual web player
// (real Canvas 2D browser fonts, real WebAudio PCM tap) at a fixed sample rate.
import {createServer} from "node:http";
import {readFileSync, writeFileSync, appendFileSync, mkdirSync, statSync, rmSync} from "node:fs";
import {resolve, join, extname, sep} from "node:path";
import {pathToFileURL} from "node:url";

const STEP_CMD = /^(step|pad) (\d+) (-?\d+) (-?\d+) (\d+)$/;
const KEY_CMD = /^key (\d+) (\d+) ([01])$/;

function serverFor(site) {
  const root = resolve(site);
  const types = {
    ".html": "text/html",
    ".js": "text/javascript",
    ".mjs": "text/javascript",
    ".json": "application/json",
    ".wasm": "application/wasm",
    ".css": "text/css",
    ".ttf": "font/ttf",
  };
  return createServer((req, res) => {
    try {
      const name = decodeURIComponent(new URL(req.url, "http://localhost").pathname);
      const path = resolve(root, `.${name === "/" ? "/index.html" : name}`);
      if (!path.startsWith(root + sep) || !statSync(path).isFile()) throw new Error("outside site");
      res.setHeader("Content-Type", types[extname(path)] ?? "application/octet-stream");
      res.end(readFileSync(path));
    } catch {
      res.statusCode = 404;
      res.end("not found");
    }
  });
}

function parseRpcJson(reply) {
  const line = reply?.split("\n").findLast(l => l.startsWith("{"));
  return line ? JSON.parse(line) : {};
}

export async function replayInBrowser(site, job) {
  const {chromium} = await import("playwright");
  const {
    commands = [],
    duration_ms: durationMs = 0,
    fps = 2,
    frames_dir: framesDir,
    output_json: outputJson,
    record_audio: recordAudio = false,
    audio_out: audioOut = null,
    seed = 42,
    browser: browserExe = null,
  } = job;
  mkdirSync(framesDir, {recursive: true});
  if (recordAudio && audioOut) rmSync(audioOut, {force: true});

  let server, browser, context;
  let failure = null;
  const log = [];
  try {
    server = serverFor(site);
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    browser = await chromium.launch({
      headless: true,
      executablePath: browserExe ?? undefined,
      args: ["--autoplay-policy=no-user-gesture-required"],
    });
    context = await browser.newContext({
      viewport: {width: 1024, height: 768},
      deviceScaleFactor: 1,
      locale: "de-DE",
      timezoneId: "Europe/Berlin",
      colorScheme: "light",
    });
    const page = await context.newPage();
    page.on("pageerror", error => { failure ??= String(error); log.push(`ERROR ${error}`); });
    page.on("console", msg => { log.push(`${msg.type()} ${msg.text()}`); });
    page.on("dialog", async dialog => {
      failure ??= `unexpected dialog: ${dialog.message()}`;
      await dialog.dismiss();
    });

    await page.goto(
      `http://127.0.0.1:${server.address().port}/?validation=1&seed=${seed}`,
      {waitUntil: "load"},
    );
    await page.locator("#start").click({timeout: 120000});
    await page.waitForFunction(() => !!window.director64?.validation, null, {timeout: 120000});

    const stage = await page.evaluate(() => [
      window.director64.validation.width,
      window.director64.validation.height,
    ]);
    let state = await page.evaluate(() => window.director64.validation.state());
    let audioRate = 44100;
    let audioChannels = 2;
    let audioFlushedAtMs = 0;

    if (recordAudio && audioOut) {
      await page.evaluate(async () => { await window.director64.validation.startAudio(); });
      audioFlushedAtMs = Date.now();
    }

    async function flushAudio(restart) {
      if (!recordAudio || !audioOut) return;
      const chunk = await page.evaluate(async restart => {
        const data = window.director64.validation.takeAudio();
        if (restart) await window.director64.validation.startAudio();
        return data;
      }, restart);
      audioRate = chunk.rate || audioRate;
      audioChannels = chunk.channels || audioChannels;
      if (chunk.pcm) appendFileSync(audioOut, Buffer.from(chunk.pcm, "base64"));
      audioFlushedAtMs = Date.now();
    }

    async function sendCmd(cmd) {
      if (failure) throw new Error(failure);
      const reply = await page.evaluate(async ([c, realtime]) => {
        return await window.director64.validation.advance(c, realtime);
      }, [cmd, Boolean(recordAudio)]);
      if (failure) throw new Error(failure);
      return reply;
    }

    const pending = [...commands];
    let tick = 0;
    let prevSounds = 0;
    const count = job.targets?.length ?? Math.floor((durationMs / 1000) * fps);
    const samples = [];

    for (let index = 0; index <= count; index++) {
      const target = index === count ? (job.end_tick ?? Math.round(durationMs * 60 / 1000))
        : (job.targets?.[index] ?? Math.round(index * 60 / fps));
      while (pending.length) {
        const step = pending[0].match(STEP_CMD);
        if (!step) {
          const cmd = pending.shift();
          const keyM = cmd.match(KEY_CMD);
          state = await sendCmd(cmd);
          if (keyM && job.translate_keys !== false) {
            const ch = Number(keyM[2]);
            const pressed = Number(keyM[3]);
            if (pressed) {
              const editable = (state.sprites ?? []).filter(
                sp => sp.editable && (sp.visible ?? true),
              );
              if (editable.length) {
                const sp = editable[0];
                const curText = String(sp.text ?? "");
                let newText = curText;
                if (ch === 8) newText = curText.slice(0, -1);
                else if (ch >= 32 && ch < 127) newText = curText + String.fromCharCode(ch);
                if (newText !== curText) state = await sendCmd(`text ${sp.id} ${newText}`);
              }
            }
          }
          continue;
        }
        const verb = step[1];
        let ticks = Number(step[2]);
        const x = Number(step[3]);
        const y = Number(step[4]);
        const down = Number(step[5]);
        if (tick + ticks <= target) {
          pending.shift();
        } else if (tick < target) {
          pending[0] = `${verb} ${tick + ticks - target} ${x} ${y} ${down}`;
          ticks = target - tick;
        } else {
          break;
        }
        state = await sendCmd(`${verb} ${ticks} ${x} ${y} ${down}`);
        tick += ticks;
        if (recordAudio && Date.now() - audioFlushedAtMs > 25000) {
          await flushAudio(true);
        }
      }
      if (tick < target || (index === count && pending.length))
        throw new Error("command stream and capture duration disagree");
      if (state.error || state.quit || state.script_errors)
        throw new Error(state.error || state.last_script_error || "unexpected port exit");
      if (index === count) break;

      const snap = await page.evaluate(() => {
        const mod = window.director64.module;
        const val = window.director64.validation;
        mod._d64_render(0, 0, 0);
        const at = mod._d64_pixels();
        const bytes = mod.HEAPU8.slice(at, at + val.width * val.height * 4);
        let binary = "";
        for (let i = 0; i < bytes.length; i += 8192) {
          binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
        }
        const spritesReply = mod.ccall("d64_rpc", "string", ["string"], ["sprites"]);
        return {state: val.state(), rgba: btoa(binary), spritesReply};
      });
      state = snap.state;
      if (state.error || state.quit || state.script_errors)
        throw new Error(state.error || state.last_script_error || "unexpected browser exit");
      const sprites = parseRpcJson(snap.spritesReply).sprites ?? [];
      const frameFile = `${String(index).padStart(5, "0")}.rgba`;
      writeFileSync(join(framesDir, frameFile), Buffer.from(snap.rgba, "base64"));

      const channelBusy = state.channel_busy;
      const channelVolumes = state.channel_volumes;
      const hasAudioObs = Array.isArray(channelBusy) && Array.isArray(channelVolumes);
      const soundsStarted = Number(state.sounds ?? prevSounds);
      const activeChannels = hasAudioObs
        ? channelBusy
            .map((busy, ch) => (busy && Number(channelVolumes[ch] ?? 0) > 0 ? ch : -1))
            .filter(ch => ch >= 0)
        : [];
      const videoPlaying = (state.sprites ?? []).some(
        sp => Number(sp.video_rate ?? 0) !== 0,
      );
      const soundTriggered = soundsStarted > prevSounds;
      prevSounds = soundsStarted;

      const entry = {
        index,
        tick,
        video_playing: videoPlaying,
        movie: state.movie,
        frame: state.frame,
        sprites,
      };
      if (hasAudioObs || "sounds" in state) {
        entry.audio_active = Boolean(activeChannels.length || soundTriggered || videoPlaying);
        entry.active_channels = activeChannels;
        entry.sounds_started = soundsStarted;
      }
      samples.push(entry);
    }

    if (recordAudio && audioOut) await flushAudio(false);

    const out = {
      schema_version: 1,
      stage,
      fonts: "actual-browser-fonts",
      browser: browser.version(),
      samples,
      final_saves: state.saves ?? null,
      audio_path: recordAudio && audioOut ? audioOut : null,
      audio_rate: audioRate,
      audio_channels: audioChannels,
    };
    writeFileSync(outputJson, JSON.stringify(out));
    return out;
  } finally {
    await context?.close().catch(() => {});
    await browser?.close().catch(() => {});
    if (server) await new Promise(resolve => server.close(resolve));
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [site, jobPath] = process.argv.slice(2);
  if (!site || !jobPath) throw new Error("browser_replay.mjs SITE JOB.json");
  const result = await replayInBrowser(site, JSON.parse(readFileSync(jobPath, "utf8")));
  process.stdout.write(
    JSON.stringify({status: "ok", samples: result.samples.length, stage: result.stage}) + "\n",
  );
}
