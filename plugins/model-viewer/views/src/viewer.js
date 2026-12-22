// The `model` code block's view, and the page for an .stl/.3mf file opened
// from the file tree (a file view): asks the plugin's server part for the
// file in chunks, parses it (parse.js), draws it with WebGL.
'use strict';

const $ = (id) => document.getElementById(id);
const DEFAULT_COLOR = [0.56, 0.64, 0.74];
const PARALLEL = 4; // hnotes allows at most 4 view calls at once

// ---------- talking to hnotes ----------

let nextId = 1;
const pending = new Map();
function ask(msg) {
  return new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });
    parent.postMessage({ hnotes: 1, id, ...msg }, '*');
  });
}
const call = (data) => ask({ type: 'call', endpoint: 'file', data });

window.addEventListener('message', (e) => {
  const m = e.data;
  if (!m || m.hnotes !== 1) return;
  if (m.type === 'init') start(m.context || {});
  else if (m.type === 'update') setSource(m.source);
  else if (m.type === 'theme') applyTheme(m.theme); // not documented; harmless if never sent
  else if (m.type === 'reply' && pending.has(m.id)) {
    const p = pending.get(m.id);
    pending.delete(m.id);
    m.ok ? p.resolve(m.result) : p.reject(new Error(m.error || 'the call failed'));
  }
});

let lastHeight = 0;
let fileView = false; // opened as a file's page: fills the frame, no resize
function sendHeight() {
  if (fileView) return;
  const h = Math.ceil(document.documentElement.getBoundingClientRect().height);
  if (h !== lastHeight) {
    lastHeight = h;
    parent.postMessage({ hnotes: 1, type: 'resize', height: h }, '*');
  }
}

// ---------- theme ----------

function applyTheme(theme) {
  const root = document.documentElement;
  if (typeof theme === 'string') {
    root.style.cssText += ';' + theme;
  } else if (theme && typeof theme === 'object') {
    for (const [k, v] of Object.entries(theme)) {
      if (typeof v === 'string' || typeof v === 'number') root.style.setProperty(k.startsWith('--') ? k : `--${k}`, String(v));
    }
  }
  // hnotes sends `--color-surface-primary` (the note background) and
  // `color-scheme`. Matching the scheme matters: a frame whose scheme differs
  // from the page's gets an opaque white backdrop in Chromium.
  const names = theme && typeof theme === 'object' ? Object.keys(theme) : [];
  if (names.includes('--color-surface-primary')) root.style.setProperty('--mv-bg', 'var(--color-surface-primary)');
  const scheme = theme && typeof theme === 'object' ? theme['color-scheme'] : null;
  if (scheme === 'dark' || scheme === 'light') root.style.colorScheme = scheme;
  draw();
}

// ---------- state ----------

let block = null; // parseBlock() of the current source
let notePath = null;
let model = null; // { positions, triangles, bounds } as parsed (before `up`)
let loadedPath = null;
let loadToken = 0;

function start(ctx) {
  applyTheme(ctx.theme);
  if (ctx.kind === 'file') {
    // The file's page: the frame is the page's height. A leading `/` makes
    // the path count from the workspace folder.
    fileView = true;
    document.documentElement.classList.add('file-view');
    setSource(`/${String(ctx.path || '').replace(/^\/+/, '')}`);
    return;
  }
  notePath = ctx.note_path || null;
  setSource(ctx.source || '');
}

function setSource(source) {
  const prev = block;
  block = parseBlock(source);
  $('view').style.height = fileView ? '' : `${block.height}px`;
  $('warn').textContent = block.warnings.join(' · ');
  $('warn').hidden = block.warnings.length === 0;
  $('path').textContent = block.path || '(no file)';
  if (!block.path) {
    showError('Put the path of an .stl or .3mf file on the first line of the block.');
  } else if (block.path !== loadedPath) {
    load(block.path);
  } else if (model && (!prev || prev.up !== block.up)) {
    upload();
  } else {
    draw();
  }
  sendHeight();
}

function showError(msg) {
  $('error').textContent = msg;
  $('error').hidden = false;
  $('view').classList.add('failed');
  $('reset').hidden = true;
  $('canvas').hidden = true;
  $('status').hidden = true;
  $('stats').textContent = '';
  sendHeight();
}

function showStatus(msg) {
  $('status').textContent = msg;
  $('status').hidden = !msg;
}

const mb = (n) => `${(n / 1048576).toFixed(1)} MB`;

// ---------- loading ----------

function b64ToBytes(s, out, at) {
  const bin = atob(s);
  for (let i = 0; i < bin.length; i++) out[at + i] = bin.charCodeAt(i);
  return bin.length;
}

async function fetchFile(path, token) {
  const first = await call({ path, offset: 0 });
  if (token !== loadToken) return null;
  const { size, kind, fingerprint } = first;
  const bytes = new Uint8Array(size);
  let got = b64ToBytes(first.data, bytes, 0);
  const step = first.length || got;
  if (!step && size > 0) throw new Error('The plugin returned an empty chunk.');
  const offsets = [];
  for (let o = step; o < size; o += step) offsets.push(o);
  let changed = false;
  const worker = async () => {
    while (offsets.length && token === loadToken && !changed) {
      const offset = offsets.shift();
      const r = await call({ path, offset });
      if (r.fingerprint !== fingerprint || r.size !== size) {
        changed = true;
        return;
      }
      got += b64ToBytes(r.data, bytes, offset);
      showStatus(`Loading ${mb(got)} of ${mb(size)}…`);
    }
  };
  await Promise.all(Array.from({ length: PARALLEL }, worker));
  if (changed) return { changed: true };
  return { bytes, kind, size };
}

async function load(path) {
  const token = ++loadToken;
  loadedPath = path;
  model = null;
  $('error').hidden = true;
  $('view').classList.remove('failed');
  $('stats').textContent = '';
  showStatus('Loading…');
  try {
    let file = await fetchFile(path, token);
    if (file && file.changed) file = await fetchFile(path, token); // edited mid-load: once more
    if (!file || token !== loadToken) return;
    if (file.changed) throw new Error('The file kept changing while loading; try again.');
    showStatus(`Reading ${mb(file.size)} model…`);
    await new Promise((r) => setTimeout(r, 0)); // let the status paint
    const parsed = await parseModel(file.bytes, file.kind);
    if (token !== loadToken) return;
    model = parsed;
    showStatus('');
    if (!upload()) return;
    $('canvas').hidden = false;
    resetView();
  } catch (e) {
    if (token !== loadToken) return;
    loadedPath = null; // let an edit retry
    showError(e && e.message ? e.message : String(e));
  }
  sendHeight();
}

// ---------- WebGL ----------

let gl = null;
let prog = null;
let buf = { pos: null, nrm: null, count: 0 };
let fit = { center: [0, 0, 0], radius: 1 };
const FOV = (35 * Math.PI) / 180;
const cam = { yaw: 0, pitch: 0, dist: 1, target: [0, 0, 0] };

const VS = `
attribute vec3 aPos;
attribute vec3 aNrm;
uniform mat4 uView;
uniform mat4 uProj;
varying vec3 vNrm;
void main() {
  vNrm = mat3(uView) * aNrm;
  gl_Position = uProj * uView * vec4(aPos, 1.0);
}`;
const FS = `
precision mediump float;
varying vec3 vNrm;
uniform vec3 uColor;
void main() {
  vec3 n = normalize(vNrm);
  if (!gl_FrontFacing) n = -n; // STL windings are often wrong: light both sides
  vec3 key = normalize(vec3(0.35, 0.55, 0.75));
  vec3 fill = normalize(vec3(-0.6, -0.2, 0.4));
  float d = max(dot(n, key), 0.0) * 0.75 + max(dot(n, fill), 0.0) * 0.25;
  float hemi = 0.5 + 0.5 * n.y;
  float spec = pow(max(dot(n, normalize(key + vec3(0.0, 0.0, 1.0))), 0.0), 40.0) * 0.18;
  gl_FragColor = vec4(uColor * (0.22 + 0.13 * hemi + d) + vec3(spec), 1.0);
}`;

function initGl() {
  if (gl) return true;
  const c = $('canvas');
  gl = c.getContext('webgl', { antialias: true, alpha: true, premultipliedAlpha: true }) || c.getContext('experimental-webgl');
  if (!gl) {
    showError('This browser can’t show 3D here (WebGL is off or unavailable).');
    return false;
  }
  const sh = (type, src) => {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
    return s;
  };
  prog = gl.createProgram();
  gl.attachShader(prog, sh(gl.VERTEX_SHADER, VS));
  gl.attachShader(prog, sh(gl.FRAGMENT_SHADER, FS));
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog));
  c.addEventListener('webglcontextlost', (e) => {
    e.preventDefault();
    gl = null;
    showError('The 3D view was reset by the browser (graphics memory); edit the block or reload to show it again.');
    loadedPath = null;
  });
  return true;
}

// Build GPU buffers: positions centred on the model (float precision),
// with one flat normal per triangle.
function upload() {
  if (!initGl()) return false;
  const src = model.positions;
  const n = model.triangles;
  const yUp = block.up === 'y';
  const pos = new Float32Array(n * 9);
  for (let i = 0; i < src.length; i += 3) {
    if (yUp) {
      pos[i] = src[i];
      pos[i + 1] = -src[i + 2];
      pos[i + 2] = src[i + 1];
    } else {
      pos[i] = src[i];
      pos[i + 1] = src[i + 1];
      pos[i + 2] = src[i + 2];
    }
  }
  const b = bounds(pos);
  const center = [0, 1, 2].map((k) => (b.min[k] + b.max[k]) / 2);
  const nrm = new Int8Array(n * 12); // 4 bytes per vertex (aligned)
  for (let t = 0; t < n; t++) {
    const o = t * 9;
    for (let k = 0; k < 9; k++) pos[o + k] -= center[k % 3];
    const ux = pos[o + 3] - pos[o];
    const uy = pos[o + 4] - pos[o + 1];
    const uz = pos[o + 5] - pos[o + 2];
    const vx = pos[o + 6] - pos[o];
    const vy = pos[o + 7] - pos[o + 1];
    const vz = pos[o + 8] - pos[o + 2];
    let nx = uy * vz - uz * vy;
    let ny = uz * vx - ux * vz;
    let nz = ux * vy - uy * vx;
    const len = Math.hypot(nx, ny, nz) || 1;
    nx = Math.round((nx / len) * 127);
    ny = Math.round((ny / len) * 127);
    nz = Math.round((nz / len) * 127);
    for (let v = 0; v < 3; v++) {
      const q = t * 12 + v * 4;
      nrm[q] = nx;
      nrm[q + 1] = ny;
      nrm[q + 2] = nz;
    }
  }
  if (buf.pos) gl.deleteBuffer(buf.pos);
  if (buf.nrm) gl.deleteBuffer(buf.nrm);
  buf.pos = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf.pos);
  gl.bufferData(gl.ARRAY_BUFFER, pos, gl.STATIC_DRAW);
  buf.nrm = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf.nrm);
  gl.bufferData(gl.ARRAY_BUFFER, nrm, gl.STATIC_DRAW);
  buf.count = n * 3;
  if (gl.getError() === gl.OUT_OF_MEMORY) {
    showError('The model is too big for this device’s graphics memory.');
    return false;
  }
  const s = b.size;
  fit = { center: [0, 0, 0], radius: Math.max(Math.hypot(s[0], s[1], s[2]) / 2, 1e-6) };
  const f = (v) => (v >= 100 ? v.toFixed(0) : v >= 10 ? v.toFixed(1) : v.toFixed(2));
  $('stats').textContent = `${n.toLocaleString()} triangles · ${f(s[0])} × ${f(s[1])} × ${f(s[2])} mm`;
  $('error').hidden = true;
  $('view').classList.remove('failed');
  $('reset').hidden = false;
  $('canvas').hidden = false;
  draw();
  return true;
}

function resetView() {
  cam.yaw = (-55 * Math.PI) / 180;
  cam.pitch = (25 * Math.PI) / 180;
  cam.target = fit.center.slice();
  cam.dist = fit.radius / Math.sin(FOV / 2) * 1.08;
  draw();
}

// Column-major 4x4 helpers.
function perspective(fovy, aspect, near, far) {
  const f = 1 / Math.tan(fovy / 2);
  const nf = 1 / (near - far);
  return [f / aspect, 0, 0, 0, 0, f, 0, 0, 0, 0, (far + near) * nf, -1, 0, 0, 2 * far * near * nf, 0];
}
function sub(a, b) {
  return [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
}
function cross(a, b) {
  return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
}
function norm(a) {
  const l = Math.hypot(a[0], a[1], a[2]) || 1;
  return [a[0] / l, a[1] / l, a[2] / l];
}
function dot(a, b) {
  return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}
// Z is up in the model: the camera orbits around the Z axis.
function cameraBasis() {
  const cp = Math.cos(cam.pitch);
  const dir = [cp * Math.cos(cam.yaw), cp * Math.sin(cam.yaw), Math.sin(cam.pitch)];
  const eye = [0, 1, 2].map((k) => cam.target[k] + dir[k] * cam.dist);
  const f = norm(sub(cam.target, eye));
  const r = norm(cross(f, [0, 0, 1]));
  const u = cross(r, f);
  return { eye, f, r, u };
}
function viewMatrix() {
  const { eye, f, r, u } = cameraBasis();
  return [r[0], u[0], -f[0], 0, r[1], u[1], -f[1], 0, r[2], u[2], -f[2], 0, -dot(r, eye), -dot(u, eye), dot(f, eye), 1];
}

let frame = 0;
function draw() {
  if (frame) return;
  frame = requestAnimationFrame(render);
}
function render() {
  frame = 0;
  if (!gl || !buf.count || $('canvas').hidden) return;
  const c = $('canvas');
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const w = Math.max(1, Math.round(c.clientWidth * dpr));
  const h = Math.max(1, Math.round(c.clientHeight * dpr));
  if (c.width !== w || c.height !== h) {
    c.width = w;
    c.height = h;
  }
  gl.viewport(0, 0, w, h);
  gl.clearColor(0, 0, 0, 0); // the page background shows through
  gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
  gl.enable(gl.DEPTH_TEST);
  gl.useProgram(prog);
  const near = Math.max(cam.dist - fit.radius * 4, cam.dist * 0.01, fit.radius * 0.001);
  const far = cam.dist + fit.radius * 4;
  gl.uniformMatrix4fv(gl.getUniformLocation(prog, 'uProj'), false, perspective(FOV, w / h, near, far));
  gl.uniformMatrix4fv(gl.getUniformLocation(prog, 'uView'), false, viewMatrix());
  gl.uniform3fv(gl.getUniformLocation(prog, 'uColor'), block.color || DEFAULT_COLOR);
  const aPos = gl.getAttribLocation(prog, 'aPos');
  const aNrm = gl.getAttribLocation(prog, 'aNrm');
  gl.bindBuffer(gl.ARRAY_BUFFER, buf.pos);
  gl.enableVertexAttribArray(aPos);
  gl.vertexAttribPointer(aPos, 3, gl.FLOAT, false, 0, 0);
  gl.bindBuffer(gl.ARRAY_BUFFER, buf.nrm);
  gl.enableVertexAttribArray(aNrm);
  gl.vertexAttribPointer(aNrm, 3, gl.BYTE, true, 4, 0);
  gl.drawArrays(gl.TRIANGLES, 0, buf.count);
}

// ---------- interaction ----------

const pointers = new Map();
let pinch = null;
let wheelArmed = false;

function setupInput() {
  const c = $('canvas');
  c.addEventListener('contextmenu', (e) => e.preventDefault());
  c.addEventListener('pointerdown', (e) => {
    c.setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY, button: e.button, shift: e.shiftKey });
    wheelArmed = true;
    $('hint').hidden = true;
    if (pointers.size === 2) {
      const [a, b] = [...pointers.values()];
      pinch = { d: Math.hypot(a.x - b.x, a.y - b.y), mx: (a.x + b.x) / 2, my: (a.y + b.y) / 2 };
    }
  });
  const end = (e) => {
    pointers.delete(e.pointerId);
    if (pointers.size < 2) pinch = null;
  };
  c.addEventListener('pointerup', end);
  c.addEventListener('pointercancel', end);
  c.addEventListener('pointermove', (e) => {
    const p = pointers.get(e.pointerId);
    if (!p) return;
    const dx = e.clientX - p.x;
    const dy = e.clientY - p.y;
    p.x = e.clientX;
    p.y = e.clientY;
    if (pointers.size === 2 && pinch) {
      const [a, b] = [...pointers.values()];
      const d = Math.hypot(a.x - b.x, a.y - b.y);
      const mx = (a.x + b.x) / 2;
      const my = (a.y + b.y) / 2;
      if (d > 0 && pinch.d > 0) zoom(pinch.d / d);
      pan(mx - pinch.mx, my - pinch.my);
      pinch = { d, mx, my };
    } else if (pointers.size === 1) {
      if (p.button === 2 || p.button === 1 || p.shift || e.shiftKey) pan(dx, dy);
      else orbit(dx, dy);
    }
    draw();
  });
  c.addEventListener(
    'wheel',
    (e) => {
      // Only after the person has touched the model, so scrolling the note
      // past the block isn't caught. A file's page has nothing to scroll.
      if (!wheelArmed && !fileView) {
        $('hint').hidden = false;
        return;
      }
      e.preventDefault();
      const k = e.deltaMode === 1 ? 33 : e.deltaMode === 2 ? 400 : 1;
      zoom(Math.exp(e.deltaY * k * 0.0015));
      draw();
    },
    { passive: false },
  );
  c.addEventListener('pointerleave', () => {
    if (!pointers.size) wheelArmed = false;
  });
  c.addEventListener('dblclick', resetView);
  $('reset').addEventListener('click', resetView);
  new ResizeObserver(() => {
    draw();
    sendHeight();
  }).observe(document.body);
}

function orbit(dx, dy) {
  cam.yaw -= dx * 0.008;
  cam.pitch = Math.max(-1.55, Math.min(1.55, cam.pitch + dy * 0.008));
}

function pan(dx, dy) {
  const { r, u } = cameraBasis();
  const h = $('canvas').clientHeight || 1;
  const s = (2 * cam.dist * Math.tan(FOV / 2)) / h;
  for (let k = 0; k < 3; k++) cam.target[k] += (-dx * r[k] + dy * u[k]) * s;
}

function zoom(f) {
  cam.dist = Math.max(fit.radius * 0.05, Math.min(fit.radius * 50, cam.dist * f));
}

setupInput();
parent.postMessage({ hnotes: 1, type: 'ready' }, '*');
