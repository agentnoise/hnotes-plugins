// Node tests for views/src/parse.js. Run: node --test tests/
'use strict';
const test = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');
const P = require('../views/src/parse.js');

const samples = path.join(__dirname, 'samples');
const read = (f) => new Uint8Array(fs.readFileSync(path.join(samples, f)));
const near = (a, b) => a.forEach((v, i) => assert.ok(Math.abs(v - b[i]) < 1e-4, `${a} vs ${b}`));

test('block: path and options', () => {
  const b = P.parseBlock('\n  Projects/Lamp/base.stl \ncolor: #4a90d9\nheight: 5000\nup: Y\nfoo: 1\nnonsense\n');
  assert.equal(b.path, 'Projects/Lamp/base.stl');
  near(b.color, [0x4a / 255, 0x90 / 255, 0xd9 / 255]);
  assert.equal(b.height, 1200);
  assert.equal(b.up, 'y');
  assert.equal(b.warnings.length, 2);
  assert.deepEqual(P.parseBlock('').path, '');
  assert.deepEqual(P.parseColor('f00'), [1, 0, 0]);
  assert.equal(P.parseColor('red'), null);
  assert.equal(P.parseBlock('a.stl\ncolor: nope').warnings.length, 1);
});

test('binary STL sample', () => {
  const m = P.parseStl(read('cube.stl'));
  assert.equal(m.triangles, 12);
  const b = P.bounds(m.positions);
  near(b.min, [0, 0, 0]);
  near(b.size, [20, 20, 20]);
});

test('binary STL whose header starts with "solid"', () => {
  const bytes = read('cube.stl');
  bytes.set(Buffer.from('solid not really'), 0);
  assert.equal(P.parseStl(bytes).triangles, 12);
});

test('ASCII STL', () => {
  const txt = `solid t
 facet normal 0 0 1
  outer loop
   vertex 0 0 0
   vertex 1.5e1 0 0
   vertex 0 -2.5 3
  endloop
 endfacet
 facet normal 0 0 1
  outer loop
   vertex 0 0 0
   vertex 1 1 1
   vertex +2 2 2
  endloop
 endfacet
endsolid t
`;
  const m = P.parseStl(new TextEncoder().encode(txt));
  assert.equal(m.triangles, 2);
  const b = P.bounds(m.positions);
  near(b.min, [0, -2.5, 0]);
  near(b.max, [15, 2, 3]);
});

test('bad STL input', () => {
  assert.throws(() => P.parseStl(new TextEncoder().encode('hello there')), P.ModelError);
  assert.throws(() => P.parseStl(new TextEncoder().encode('solid x\nendsolid x\n')), /no triangles/);
});

test('3MF sample: build transforms, components, p:path', async () => {
  const m = await P.parse3mf(read('parts.3mf'));
  assert.equal(m.triangles, 16);
  const b = P.bounds(m.positions);
  near(b.min, [0, 0, 0]);
  near(b.max, [35, 10, 10]);
});

test('3MF units and missing parts', async () => {
  const xml = (unit) =>
    `<?xml version="1.0"?><model unit="${unit}" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>` +
    `<object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="2" z="0"/></vertices>` +
    `<triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>`;
  const m = await P.parse3mf(zip({ '3D/3dmodel.model': xml('inch') }));
  near(P.bounds(m.positions).size, [25.4, 50.8, 0]);
  await assert.rejects(P.parse3mf(zip({ 'readme.txt': 'x' })), /no 3D model part/);
  await assert.rejects(P.parse3mf(new Uint8Array([0x50, 0x4b, 3, 4, 0, 0])), /not a valid zip/);
  const bad = xml('millimeter').replace('v3="2"', 'v3="9"');
  await assert.rejects(P.parse3mf(zip({ '3D/3dmodel.model': bad })), /past the end/);
});

test('compose: a then b', () => {
  const t = (x, y, z) => [1, 0, 0, 0, 1, 0, 0, 0, 1, x, y, z];
  const rotZ = [0, 1, 0, -1, 0, 0, 0, 0, 1, 0, 0, 0]; // (1,0,0) -> (0,1,0)
  // translate by x=1, then rotate 90 deg about z: origin goes to (0,1,0)
  assert.deepEqual(P.compose(t(1, 0, 0), rotZ).slice(9), [0, 1, 0]);
  assert.deepEqual(P.compose(rotZ, t(1, 0, 0)).slice(9), [1, 0, 0]);
});

test('JS inflate matches zlib', () => {
  const inputs = [
    Buffer.alloc(0),
    Buffer.from('a'),
    Buffer.from('hello hello hello hello hello world '.repeat(500)),
    require('node:crypto').randomBytes(70000), // stored blocks
    Buffer.from(Array.from({ length: 300000 }, (_, i) => `<vertex x="${i % 97}" y="${(i * 7) % 13}" z="${i}"/>`).join('').slice(0, 300000)),
  ];
  for (const input of inputs) {
    for (const level of [0, 1, 6, 9]) {
      const c = zlib.deflateRawSync(input, { level });
      const out = P.inflateRaw(new Uint8Array(c), input.length);
      assert.ok(Buffer.from(out).equals(input), `level ${level}, ${input.length} bytes`);
      const out2 = P.inflateRaw(new Uint8Array(c)); // no size hint
      assert.ok(Buffer.from(out2).equals(input));
    }
  }
  // fixed-Huffman block (zlib picks it for tiny inputs)
  assert.equal(Buffer.from(P.inflateRaw(new Uint8Array(zlib.deflateRawSync(Buffer.from('abcabcabc'))))).toString(), 'abcabcabc');
  assert.throws(() => P.inflateRaw(new Uint8Array([0xff, 0xff, 0xff])), P.ModelError);
});

test('3MF through the JS inflate (no DecompressionStream)', async () => {
  const saved = global.DecompressionStream;
  global.DecompressionStream = undefined;
  try {
    const m = await P.parse3mf(read('parts.3mf'));
    assert.equal(m.triangles, 16);
  } finally {
    global.DecompressionStream = saved;
  }
});

// A tiny zip writer (deflate) for test inputs.
function zip(files) {
  const locals = [];
  const central = [];
  let off = 0;
  for (const [name, text] of Object.entries(files)) {
    const data = Buffer.from(text);
    const comp = zlib.deflateRawSync(data);
    const n = Buffer.from(name);
    const crc = zlib.crc32 ? zlib.crc32(data) : 0;
    const lh = Buffer.alloc(30);
    lh.writeUInt32LE(0x04034b50, 0);
    lh.writeUInt16LE(20, 4);
    lh.writeUInt16LE(8, 8);
    lh.writeUInt32LE(crc, 14);
    lh.writeUInt32LE(comp.length, 18);
    lh.writeUInt32LE(data.length, 22);
    lh.writeUInt16LE(n.length, 26);
    locals.push(lh, n, comp);
    const ch = Buffer.alloc(46);
    ch.writeUInt32LE(0x02014b50, 0);
    ch.writeUInt16LE(20, 4);
    ch.writeUInt16LE(20, 6);
    ch.writeUInt16LE(8, 10);
    ch.writeUInt32LE(crc, 16);
    ch.writeUInt32LE(comp.length, 20);
    ch.writeUInt32LE(data.length, 24);
    ch.writeUInt16LE(n.length, 28);
    ch.writeUInt32LE(off, 42);
    central.push(ch, n);
    off += 30 + n.length + comp.length;
  }
  const cd = Buffer.concat(central);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(Object.keys(files).length, 8);
  end.writeUInt16LE(Object.keys(files).length, 10);
  end.writeUInt32LE(cd.length, 12);
  end.writeUInt32LE(off, 16);
  return new Uint8Array(Buffer.concat([...locals, cd, end]));
}
