// Model parsing for the 3D model viewer: the block's text, STL (binary and
// ASCII) and 3MF (a zip of XML). Plain JS with no dependencies, so the same
// file runs in the view and in Node (tests/parse.test.js).
//
// Every parser returns { positions: Float32Array, triangles } where
// positions holds 9 floats (three corners) per triangle, in millimetres.
'use strict';

const MAX_TRIANGLES = 5000000;

class ModelError extends Error {}

// ---------- the block ----------

// First non-empty line: the path. Then optional `key: value` lines.
function parseBlock(source) {
  const lines = String(source || '').split(/\r?\n/);
  const out = { path: '', color: null, height: 360, up: 'z', warnings: [] };
  let seenPath = false;
  for (const raw of lines) {
    const line = raw.trim();
    if (!line) continue;
    if (!seenPath) {
      out.path = line;
      seenPath = true;
      continue;
    }
    const m = /^([A-Za-z_-]+)\s*[:=]\s*(.*)$/.exec(line);
    if (!m) {
      out.warnings.push(`ignored line "${line}" (options look like "color: #4a90d9")`);
      continue;
    }
    const key = m[1].toLowerCase();
    const val = m[2].trim();
    if (key === 'color' || key === 'colour') {
      const c = parseColor(val);
      if (c) out.color = c;
      else out.warnings.push(`color "${val}" isn't a hex colour like #4a90d9`);
    } else if (key === 'height') {
      const n = parseInt(val, 10);
      if (Number.isFinite(n)) out.height = Math.max(150, Math.min(1200, n));
      else out.warnings.push(`height "${val}" isn't a number of pixels`);
    } else if (key === 'up') {
      const v = val.toLowerCase();
      if (v === 'y' || v === 'z') out.up = v;
      else out.warnings.push(`up must be z or y, not "${val}"`);
    } else {
      out.warnings.push(`unknown option "${key}" (known: color, height, up)`);
    }
  }
  return out;
}

// "#rgb" or "#rrggbb" (the # is optional) -> [r, g, b] in 0..1.
function parseColor(s) {
  let h = String(s).trim().replace(/^#/, '');
  if (/^[0-9a-f]{3}$/i.test(h)) h = h.replace(/./g, (c) => c + c);
  if (!/^[0-9a-f]{6}$/i.test(h)) return null;
  return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16) / 255);
}

// ---------- a growable Float32Array ----------

class Floats {
  constructor(n) {
    this.a = new Float32Array(Math.max(16, n | 0));
    this.n = 0;
  }
  reserve(k) {
    if (this.n + k <= this.a.length) return;
    let cap = this.a.length * 2;
    while (cap < this.n + k) cap *= 2;
    const b = new Float32Array(cap);
    b.set(this.a.subarray(0, this.n));
    this.a = b;
  }
  push3(x, y, z) {
    this.reserve(3);
    this.a[this.n++] = x;
    this.a[this.n++] = y;
    this.a[this.n++] = z;
  }
  done() {
    return this.a.slice(0, this.n);
  }
}

class Uints {
  constructor() {
    this.a = new Uint32Array(64);
    this.n = 0;
  }
  push3(x, y, z) {
    if (this.n + 3 > this.a.length) {
      const b = new Uint32Array(this.a.length * 2);
      b.set(this.a);
      this.a = b;
    }
    this.a[this.n++] = x;
    this.a[this.n++] = y;
    this.a[this.n++] = z;
  }
}

function checkCount(n) {
  if (n > MAX_TRIANGLES) {
    throw new ModelError(`The model has ${n.toLocaleString('en')} triangles; the viewer shows at most ${MAX_TRIANGLES.toLocaleString('en')}.`);
  }
}

// ---------- STL ----------

function isBinaryStl(bytes) {
  if (bytes.length < 84) return false;
  const n = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(80, true);
  if (84 + 50 * n === bytes.length) return true;
  const head = String.fromCharCode(...bytes.subarray(0, Math.min(bytes.length, 512)));
  if (/^\s*solid/i.test(head) && /facet|endsolid/i.test(head)) return false;
  return bytes.length > 84 && (bytes.length - 84) % 50 === 0;
}

function parseStl(bytes) {
  return isBinaryStl(bytes) ? parseBinaryStl(bytes) : parseAsciiStl(bytes);
}

function parseBinaryStl(bytes) {
  const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  // Trust the records that are there over a wrong header count.
  const n = Math.floor((bytes.length - 84) / 50);
  if (n <= 0) throw new ModelError('The STL file has no triangles.');
  checkCount(n);
  const pos = new Float32Array(n * 9);
  for (let t = 0; t < n; t++) {
    const base = 84 + t * 50 + 12; // skip the stored normal
    for (let k = 0; k < 9; k++) pos[t * 9 + k] = dv.getFloat32(base + k * 4, true);
  }
  return { positions: pos, triangles: n };
}

function parseAsciiStl(bytes) {
  const text = new TextDecoder('latin1').decode(bytes);
  if (!/^\s*solid/i.test(text)) throw new ModelError('This is not an STL file.');
  const re = /vertex\s+([-+0-9.eE]+)\s+([-+0-9.eE]+)\s+([-+0-9.eE]+)/g;
  const f = new Floats(Math.min(text.length / 10, 1 << 20));
  let m;
  while ((m = re.exec(text))) f.push3(+m[1], +m[2], +m[3]);
  const n = Math.floor(f.n / 9);
  if (n === 0) throw new ModelError('The STL file has no triangles.');
  checkCount(n);
  return { positions: f.a.slice(0, n * 9), triangles: n };
}

// ---------- ZIP ----------

function readZip(bytes) {
  const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let eocd = -1;
  for (let i = bytes.length - 22; i >= Math.max(0, bytes.length - 65557); i--) {
    if (dv.getUint32(i, true) === 0x06054b50) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) throw new ModelError('The 3MF file is not a valid zip (damaged or cut short).');
  const count = dv.getUint16(eocd + 10, true);
  let p = dv.getUint32(eocd + 16, true);
  const entries = new Map();
  const dec = new TextDecoder();
  for (let i = 0; i < count; i++) {
    if (p + 46 > bytes.length || dv.getUint32(p, true) !== 0x02014b50) {
      throw new ModelError('The 3MF file has a damaged zip directory.');
    }
    const method = dv.getUint16(p + 10, true);
    const csize = dv.getUint32(p + 20, true);
    const size = dv.getUint32(p + 24, true);
    const nlen = dv.getUint16(p + 28, true);
    const elen = dv.getUint16(p + 30, true);
    const clen = dv.getUint16(p + 32, true);
    const local = dv.getUint32(p + 42, true);
    const name = dec.decode(bytes.subarray(p + 46, p + 46 + nlen));
    entries.set(name.replace(/^\//, '').toLowerCase(), { name, method, csize, size, local });
    p += 46 + nlen + elen + clen;
  }
  return {
    has(name) {
      return entries.has(name.replace(/^\//, '').toLowerCase());
    },
    names() {
      return [...entries.values()].map((e) => e.name);
    },
    async read(name) {
      const e = entries.get(name.replace(/^\//, '').toLowerCase());
      if (!e) throw new ModelError(`The 3MF file has no part "${name}".`);
      if (e.csize === 0xffffffff || e.size === 0xffffffff) throw new ModelError('ZIP64 3MF files are not supported.');
      if (dv.getUint32(e.local, true) !== 0x04034b50) throw new ModelError('The 3MF file has a damaged zip entry.');
      const start = e.local + 30 + dv.getUint16(e.local + 26, true) + dv.getUint16(e.local + 28, true);
      const data = bytes.subarray(start, start + e.csize);
      if (e.method === 0) return data;
      if (e.method !== 8) throw new ModelError(`The 3MF file uses an unsupported compression (method ${e.method}).`);
      return inflate(data, e.size);
    },
  };
}

// Native DecompressionStream when the browser has it, else the JS inflate.
async function inflate(data, size) {
  if (typeof DecompressionStream === 'function') {
    try {
      const ds = new DecompressionStream('deflate-raw');
      const stream = new Blob([data]).stream().pipeThrough(ds);
      return new Uint8Array(await new Response(stream).arrayBuffer());
    } catch (e) {
      // fall through to the JS version
    }
  }
  return inflateRaw(data, size);
}

// ---------- inflate (RFC 1951), table-driven ----------

const LEN_BASE = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CL_ORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

// A lookup table indexed by the next `bits` input bits (LSB first):
// entry = symbol << 4 | code length.
function buildTable(lengths) {
  let max = 0;
  for (const l of lengths) if (l > max) max = l;
  if (max === 0) return { bits: 1, table: new Uint32Array(2) };
  const count = new Uint16Array(16);
  for (const l of lengths) count[l]++;
  count[0] = 0;
  const next = new Uint16Array(16);
  let code = 0;
  for (let b = 1; b <= 15; b++) {
    code = (code + count[b - 1]) << 1;
    next[b] = code;
  }
  const table = new Uint32Array(1 << max);
  for (let sym = 0; sym < lengths.length; sym++) {
    const len = lengths[sym];
    if (!len) continue;
    let c = next[len]++;
    let r = 0;
    for (let i = 0; i < len; i++) {
      r = (r << 1) | (c & 1);
      c >>= 1;
    }
    for (let k = r; k < table.length; k += 1 << len) table[k] = (sym << 4) | len;
  }
  return { bits: max, table };
}

let FIXED = null;
function fixedTables() {
  if (!FIXED) {
    const l = new Uint8Array(288);
    l.fill(8, 0, 144);
    l.fill(9, 144, 256);
    l.fill(7, 256, 280);
    l.fill(8, 280, 288);
    FIXED = { lit: buildTable(l), dist: buildTable(new Uint8Array(30).fill(5)) };
  }
  return FIXED;
}

function inflateRaw(src, sizeHint) {
  let out = new Uint8Array(Math.max(1024, sizeHint || src.length * 4));
  let op = 0;
  let pos = 0;
  let bitbuf = 0;
  let bitcnt = 0;
  const need = (n) => {
    while (bitcnt < n) {
      // Past the end, feed zeros; a real overrun is caught below.
      bitbuf |= (pos < src.length ? src[pos] : 0) << bitcnt;
      pos++;
      bitcnt += 8;
    }
  };
  const bits = (n) => {
    need(n);
    const v = bitbuf & ((1 << n) - 1);
    bitbuf >>>= n;
    bitcnt -= n;
    return v;
  };
  const decode = (t) => {
    need(t.bits);
    const e = t.table[bitbuf & ((1 << t.bits) - 1)];
    const len = e & 15;
    if (!len) throw new ModelError('The 3MF file has damaged compressed data.');
    bitbuf >>>= len;
    bitcnt -= len;
    return e >> 4;
  };
  const grow = (k) => {
    if (op + k <= out.length) return;
    let cap = out.length * 2;
    while (cap < op + k) cap *= 2;
    const b = new Uint8Array(cap);
    b.set(out.subarray(0, op));
    out = b;
  };
  let last = 0;
  while (!last) {
    last = bits(1);
    const type = bits(2);
    if (type === 0) {
      // To a byte boundary: drop the partial byte, give back whole bytes
      // already pulled into the bit buffer.
      pos -= bitcnt >> 3;
      bitbuf = 0;
      bitcnt = 0;
      if (pos + 4 > src.length) throw new ModelError('The 3MF file has damaged compressed data.');
      const len = src[pos] | (src[pos + 1] << 8);
      pos += 4;
      if (pos + len > src.length) throw new ModelError('The 3MF file has damaged compressed data.');
      grow(len);
      out.set(src.subarray(pos, pos + len), op);
      op += len;
      pos += len;
      continue;
    }
    let lit;
    let dist;
    if (type === 1) {
      ({ lit, dist } = fixedTables());
    } else if (type === 2) {
      const hlit = bits(5) + 257;
      const hdist = bits(5) + 1;
      const hclen = bits(4) + 4;
      const cl = new Uint8Array(19);
      for (let i = 0; i < hclen; i++) cl[CL_ORDER[i]] = bits(3);
      const clt = buildTable(cl);
      const lens = new Uint8Array(hlit + hdist);
      for (let i = 0; i < hlit + hdist; ) {
        const s = decode(clt);
        if (s < 16) lens[i++] = s;
        else {
          let rep;
          let val = 0;
          if (s === 16) {
            if (i === 0) throw new ModelError('The 3MF file has damaged compressed data.');
            val = lens[i - 1];
            rep = 3 + bits(2);
          } else if (s === 17) rep = 3 + bits(3);
          else rep = 11 + bits(7);
          if (i + rep > lens.length) throw new ModelError('The 3MF file has damaged compressed data.');
          lens.fill(val, i, i + rep);
          i += rep;
        }
      }
      lit = buildTable(lens.subarray(0, hlit));
      dist = buildTable(lens.subarray(hlit));
    } else {
      throw new ModelError('The 3MF file has damaged compressed data.');
    }
    for (;;) {
      const s = decode(lit);
      if (s < 256) {
        if (op >= out.length) grow(1);
        out[op++] = s;
      } else if (s === 256) {
        break;
      } else {
        const li = s - 257;
        if (li >= 29) throw new ModelError('The 3MF file has damaged compressed data.');
        const len = LEN_BASE[li] + bits(LEN_EXTRA[li]);
        const di = decode(dist);
        if (di >= 30) throw new ModelError('The 3MF file has damaged compressed data.');
        const d = DIST_BASE[di] + bits(DIST_EXTRA[di]);
        if (d > op) throw new ModelError('The 3MF file has damaged compressed data.');
        grow(len);
        for (let k = 0; k < len; k++, op++) out[op] = out[op - d];
      }
    }
  }
  if (pos - (bitcnt >> 3) > src.length) throw new ModelError('The 3MF file has damaged compressed data (cut short).');
  return out.subarray(0, op);
}

// ---------- 3MF ----------

const UNIT_MM = { micron: 0.001, millimeter: 1, centimeter: 10, inch: 25.4, foot: 304.8, meter: 1000 };
const IDENTITY = [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];

function attr(attrs, name) {
  // `name` may carry any namespace prefix: path matches p:path.
  const re = new RegExp(`(?:^|\\s)(?:[\\w.-]+:)?${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`);
  const m = re.exec(attrs);
  return m ? (m[1] !== undefined ? m[1] : m[2]) : null;
}

// 3MF transforms: 12 numbers, row-vector convention (p' = p * M).
function parseTransform(s) {
  if (!s) return IDENTITY;
  const v = s.trim().split(/\s+/).map(Number);
  if (v.length !== 12 || v.some((x) => !Number.isFinite(x))) return IDENTITY;
  return v;
}

// a then b.
function compose(a, b) {
  const r = new Array(12);
  for (let i = 0; i < 4; i++) {
    const x = a[i * 3];
    const y = a[i * 3 + 1];
    const z = a[i * 3 + 2];
    const w = i === 3 ? 1 : 0;
    for (let j = 0; j < 3; j++) r[i * 3 + j] = x * b[j] + y * b[3 + j] + z * b[6 + j] + w * b[9 + j];
  }
  return r;
}

const TAG_RE = /<(\/?)(?:[A-Za-z_][\w.-]*:)?([A-Za-z_][\w.-]*)((?:[^>"']|"[^"]*"|'[^']*')*)>/g;
const VX = /(?:^|\s)x\s*=\s*["']([^"']*)/;
const VY = /(?:^|\s)y\s*=\s*["']([^"']*)/;
const VZ = /(?:^|\s)z\s*=\s*["']([^"']*)/;
const T1 = /(?:^|\s)v1\s*=\s*["']([^"']*)/;
const T2 = /(?:^|\s)v2\s*=\s*["']([^"']*)/;
const T3 = /(?:^|\s)v3\s*=\s*["']([^"']*)/;

// One .model part -> { unit, objects: Map(id -> object), build: [items] }.
function parseModelXml(text) {
  const objects = new Map();
  const build = [];
  let unit = 'millimeter';
  let obj = null;
  let inBuild = false;
  TAG_RE.lastIndex = 0;
  let m;
  while ((m = TAG_RE.exec(text))) {
    const close = m[1] === '/';
    const name = m[2];
    const a = m[3];
    if (name === 'vertex' && obj) {
      const vx = VX.exec(a);
      const vy = VY.exec(a);
      const vz = VZ.exec(a);
      obj.verts.push3(vx ? +vx[1] : 0, vy ? +vy[1] : 0, vz ? +vz[1] : 0);
    } else if (name === 'triangle' && obj) {
      const a1 = T1.exec(a);
      const a2 = T2.exec(a);
      const a3 = T3.exec(a);
      if (a1 && a2 && a3) obj.tris.push3(+a1[1], +a2[1], +a3[1]);
    } else if (name === 'component' && obj && !close) {
      obj.components.push({ id: attr(a, 'objectid'), path: attr(a, 'path'), transform: parseTransform(attr(a, 'transform')) });
    } else if (name === 'object') {
      if (close) obj = null;
      else {
        obj = { id: attr(a, 'id'), type: (attr(a, 'type') || 'model').toLowerCase(), verts: new Floats(1024), tris: new Uints(), components: [] };
        objects.set(obj.id, obj);
        if (/\/\s*$/.test(a)) obj = null; // <object … />
      }
    } else if (name === 'build') {
      inBuild = !close && !/\/\s*$/.test(a);
    } else if (name === 'item' && inBuild && !close) {
      build.push({ id: attr(a, 'objectid'), path: attr(a, 'path'), transform: parseTransform(attr(a, 'transform')), printable: attr(a, 'printable') });
    } else if (name === 'model' && !close) {
      unit = (attr(a, 'unit') || 'millimeter').toLowerCase();
    }
  }
  return { unit, objects, build };
}

async function parse3mf(bytes) {
  const zip = readZip(bytes);
  const dec = new TextDecoder();
  let root = null;
  if (zip.has('_rels/.rels')) {
    const rels = dec.decode(await zip.read('_rels/.rels'));
    const re = /<(?:\w+:)?Relationship\s((?:[^>"']|"[^"]*"|'[^']*')*)>/g;
    let m;
    while ((m = re.exec(rels))) {
      const type = attr(m[1], 'Type') || '';
      if (/\/3dmodel$/i.test(type)) root = (attr(m[1], 'Target') || '').replace(/^\//, '');
    }
  }
  if (!root || !zip.has(root)) root = zip.has('3D/3dmodel.model') ? '3D/3dmodel.model' : zip.names().find((n) => /\.model$/i.test(n));
  if (!root) throw new ModelError('The 3MF file has no 3D model part (3D/3dmodel.model).');

  const parts = new Map();
  const part = async (path) => {
    const key = path.replace(/^\//, '').toLowerCase();
    if (!parts.has(key)) parts.set(key, parseModelXml(dec.decode(await zip.read(path))));
    return parts.get(key);
  };
  const main = await part(root);
  const scale = UNIT_MM[main.unit] || 1;

  // Collect (mesh object, transform) pairs, following components into other
  // parts (the production extension's p:path, as Bambu/Orca write them).
  const out = [];
  let total = 0;
  const walk = async (partPath, id, transform, depth) => {
    if (depth > 16) throw new ModelError('The 3MF file nests its components too deeply (or in a loop).');
    const p = await part(partPath);
    const o = p.objects.get(id);
    if (!o) throw new ModelError(`The 3MF file names object ${id}, which isn't there.`);
    if (o.type === 'other') return;
    if (o.tris.n > 0) {
      total += o.tris.n / 3;
      checkCount(total);
      out.push({ o, transform });
    }
    for (const c of o.components) {
      await walk(c.path ? c.path.replace(/^\//, '') : partPath, c.id, compose(c.transform, transform), depth + 1);
    }
  };
  if (main.build.length) {
    for (const item of main.build) {
      if (item.printable === '0') continue;
      await walk(item.path ? item.path.replace(/^\//, '') : root, item.id, item.transform, 0);
    }
  } else {
    for (const id of main.objects.keys()) await walk(root, id, IDENTITY, 0);
  }
  if (total === 0) throw new ModelError('The 3MF file has no triangles to show.');

  const pos = new Float32Array(total * 9);
  let w = 0;
  for (const { o, transform: t } of out) {
    const v = o.verts.a;
    const nv = o.verts.n / 3;
    const tr = o.tris.a;
    for (let i = 0; i < o.tris.n; i++) {
      const vi = tr[i];
      if (vi >= nv) throw new ModelError(`The 3MF file has a triangle with a vertex number (${vi}) past the end of its vertex list.`);
      const x = v[vi * 3];
      const y = v[vi * 3 + 1];
      const z = v[vi * 3 + 2];
      pos[w++] = (x * t[0] + y * t[3] + z * t[6] + t[9]) * scale;
      pos[w++] = (x * t[1] + y * t[4] + z * t[7] + t[10]) * scale;
      pos[w++] = (x * t[2] + y * t[5] + z * t[8] + t[11]) * scale;
    }
  }
  return { positions: pos, triangles: total };
}

// kind: what the server sniffed (stl-binary, stl-ascii, 3mf).
async function parseModel(bytes, kind) {
  if (kind === '3mf') return parse3mf(bytes);
  return parseStl(bytes);
}

function bounds(pos) {
  const min = [Infinity, Infinity, Infinity];
  const max = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i < pos.length; i += 3) {
    for (let k = 0; k < 3; k++) {
      const v = pos[i + k];
      if (v < min[k]) min[k] = v;
      if (v > max[k]) max[k] = v;
    }
  }
  if (!Number.isFinite(min[0] + min[1] + min[2] + max[0] + max[1] + max[2])) {
    throw new ModelError('The model has invalid coordinates (not numbers).');
  }
  return { min, max, size: [max[0] - min[0], max[1] - min[1], max[2] - min[2]] };
}

if (typeof module !== 'undefined') {
  module.exports = { parseBlock, parseColor, parseStl, parse3mf, parseModel, readZip, inflateRaw, bounds, compose, parseModelXml, ModelError, MAX_TRIANGLES };
}
