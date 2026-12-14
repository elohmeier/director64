// The stage on the display: presenting frames at either scaling, fullscreen,
// and keeping the screen awake while a game runs.
export const WIDTH = 640, HEIGHT = 480;
const MAX_FACTOR = 8;

// The integer upscale "sharp" scaling draws at: the display scale rounded up,
// so the browser only ever shrinks the nearest-neighbour image a little.
export function sharpFactor(cssWidth, cssHeight, pixelRatio = 1, width = WIDTH, height = HEIGHT) {
  const scale = Math.min(cssWidth / width, cssHeight / height) * pixelRatio;
  return Math.max(1, Math.min(MAX_FACTOR, Math.ceil(scale - 1e-6)));
}

const GL_VS = `#version 300 es
out vec2 vUv;
void main() {
  vec2 pos = vec2((gl_VertexID & 1) * 4 - 1, (gl_VertexID & 2) * 2 - 1);
  vUv = vec2(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
  gl_Position = vec4(pos, 0.0, 1.0);
}`;

const GL_FS = `#version 300 es
precision highp float;
uniform sampler2D uTex;
uniform vec2 uSize;
uniform int uSharp;
in vec2 vUv;
out vec4 fragColor;
void main() {
  if (uSharp == 0) {
    fragColor = texture(uTex, vUv);
    return;
  }
  vec2 p = vUv * uSize;
  vec2 fw = max(fwidth(p), vec2(1e-4));
  vec2 t = p - 0.5;
  vec2 f = clamp((fract(t) - 0.5) / fw + 0.5, 0.0, 1.0);
  fragColor = texture(uTex, (floor(t) + 0.5 + f) / uSize);
}`;

// Presents the runtime's RGBA frames: 640x480, or an 800x600 game's
// unscaled stage (setSize). Uses WebGL2 dirty-rect texture uploads directly
// from WASM memory with GPU sharp/smooth scaling, falling back to a 2D canvas.
export class Presenter {
  constructor(canvas, scaling = "sharp") {
    this.canvas = canvas;
    this.scaling = scaling;
    this.width = this.height = 0;
    this.factor = 1;
    this.textureReady = false;
    this.gl = this.#initGl(canvas);
    if (!this.gl) {
      this.context = canvas.getContext("2d", {alpha: false});
      this.frame = null;
    }
    this.setSize(WIDTH, HEIGHT);
    new ResizeObserver(() => this.resize()).observe(canvas);
    this.resize();
  }
  #initGl(canvas) {
    const gl = canvas.getContext?.("webgl2", {
      alpha: false, antialias: false, depth: false, stencil: false,
      preserveDrawingBuffer: false, powerPreference: "high-performance",
    });
    if (!gl) return null;
    const compile = (type, src) => {
      const sh = gl.createShader(type);
      gl.shaderSource(sh, src);
      gl.compileShader(sh);
      if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) { gl.deleteShader(sh); return null; }
      return sh;
    };
    const vs = compile(gl.VERTEX_SHADER, GL_VS);
    const fs = compile(gl.FRAGMENT_SHADER, GL_FS);
    if (!vs || !fs) { if (vs) gl.deleteShader(vs); if (fs) gl.deleteShader(fs); return null; }
    const prog = gl.createProgram();
    gl.attachShader(prog, vs); gl.attachShader(prog, fs);
    gl.linkProgram(prog);
    gl.deleteShader(vs); gl.deleteShader(fs);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) { gl.deleteProgram(prog); return null; }
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.useProgram(prog);
    gl.uniform1i(gl.getUniformLocation(prog, "uTex"), 0);
    this.glProg = prog;
    this.glTex = tex;
    this.uSize = gl.getUniformLocation(prog, "uSize");
    this.uSharp = gl.getUniformLocation(prog, "uSharp");
    return gl;
  }
  setSize(width, height) {
    if (width === this.width && height === this.height) return;
    this.width = width;
    this.height = height;
    this.textureReady = false;
    if (this.gl) {
      const gl = this.gl;
      gl.bindTexture(gl.TEXTURE_2D, this.glTex);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      gl.uniform2f(this.uSize, width, height);
    } else {
      this.canvas.width = width;
      this.canvas.height = height;
      this.frame = this.context.createImageData(width, height);
    }
    this.resize(true);
  }
  setScaling(scaling) {
    this.scaling = scaling;
    this.resize(true);
  }
  resize(force = false) {
    if (this.gl) {
      const rect = this.canvas.getBoundingClientRect();
      const dpr = devicePixelRatio || 1;
      const w = Math.max(1, Math.round((rect.width || this.width) * dpr));
      const h = Math.max(1, Math.round((rect.height || this.height) * dpr));
      if (!force && this.canvas.width === w && this.canvas.height === h) return;
      this.canvas.width = w;
      this.canvas.height = h;
      this.gl.viewport(0, 0, w, h);
      this.gl.uniform1i(this.uSharp, this.scaling === "sharp" ? 1 : 0);
      if (this.textureReady) this.draw();
    } else {
      this.canvas.style.imageRendering = this.scaling === "sharp" ? "pixelated" : "auto";
    }
  }
  // `pixels` is the runtime's framebuffer, width*height*4 bytes.
  // Optional `dirty` is [x, y, w, h] in stage coordinates.
  present(pixels, dirty = null) {
    if (this.gl) {
      const gl = this.gl;
      gl.bindTexture(gl.TEXTURE_2D, this.glTex);
      if (!this.textureReady || !dirty || dirty[2] >= this.width && dirty[3] >= this.height) {
        gl.pixelStorei(gl.UNPACK_ROW_LENGTH, 0);
        gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, 0);
        gl.pixelStorei(gl.UNPACK_SKIP_ROWS, 0);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, this.width, this.height, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
        this.textureReady = true;
      } else if (dirty[2] > 0 && dirty[3] > 0) {
        const [x, y, w, h] = dirty;
        gl.pixelStorei(gl.UNPACK_ROW_LENGTH, this.width);
        gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, x);
        gl.pixelStorei(gl.UNPACK_SKIP_ROWS, y);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, x, y, w, h, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
        gl.pixelStorei(gl.UNPACK_ROW_LENGTH, 0);
        gl.pixelStorei(gl.UNPACK_SKIP_PIXELS, 0);
        gl.pixelStorei(gl.UNPACK_SKIP_ROWS, 0);
      }
      this.draw();
      return;
    }
    if (!this.textureReady || !dirty) {
      this.frame.data.set(pixels);
      this.context.putImageData(this.frame, 0, 0);
      this.textureReady = true;
    } else if (dirty[2] > 0 && dirty[3] > 0) {
      const [x, y, w, h] = dirty;
      const stride = this.width * 4;
      const dst = this.frame.data;
      const rowBytes = w * 4;
      for (let row = y; row < y + h; row++) {
        const off = row * stride + x * 4;
        dst.set(pixels.subarray(off, off + rowBytes), off);
      }
      this.context.putImageData(this.frame, 0, 0, x, y, w, h);
    }
  }
  draw() {
    if (this.gl) this.gl.drawArrays(this.gl.TRIANGLES, 0, 3);
  }
}

// Fullscreen of the stage. With a keyboard lock, Escape reaches the game
// (several read it) and holding it leaves fullscreen.
export async function toggleFullscreen(stage) {
  if (document.fullscreenElement) {
    await document.exitFullscreen();
    return false;
  }
  await stage.requestFullscreen({navigationUI: "hide"});
  await navigator.keyboard?.lock?.(["Escape"]).catch(() => {});
  return true;
}
globalThis.document?.addEventListener("fullscreenchange", () => {
  if (!document.fullscreenElement) navigator.keyboard?.unlock?.();
});

// Holds a screen wake lock while wanted. A desktop does not count controller
// input as activity and would otherwise dim mid-game; the lock lapses while
// the page is hidden and is taken again when it shows.
export class WakeLock {
  constructor() {
    this.wanted = false;
    this.sentinel = null;
    this.requesting = false;
    document.addEventListener("visibilitychange", () => this.update());
  }
  want(on) {
    this.wanted = on;
    this.update();
  }
  async update() {
    if (this.requesting) return;
    if (this.wanted && !document.hidden && !this.sentinel && navigator.wakeLock) {
      this.requesting = true;
      try {
        const sentinel = await navigator.wakeLock.request("screen");
        sentinel.addEventListener("release", () => {
          if (this.sentinel === sentinel) this.sentinel = null;
        });
        this.sentinel = sentinel;
      } catch {
        this.sentinel = null;
      } finally {
        this.requesting = false;
      }
      if (!this.wanted) this.update();
    } else if (!this.wanted && this.sentinel) {
      const sentinel = this.sentinel;
      this.sentinel = null;
      await sentinel.release().catch(() => {});
    }
  }
}
