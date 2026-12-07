// A compact QR code encoder (ISO/IEC 18004): byte mode, error correction
// level M, versions 1 to 10 (up to 213 bytes), automatic mask selection.
// Enough for addresses and EIP-681 payment links; rendered as one SVG path.

import { s } from '../core/dom.js';

// [EC codewords per block, blocks in group 1, data per block, blocks in group 2, data per block]
const BLOCKS_M = [
  null,
  [10, 1, 16, 0, 0],
  [16, 1, 28, 0, 0],
  [26, 1, 44, 0, 0],
  [18, 2, 32, 0, 0],
  [24, 2, 43, 0, 0],
  [16, 4, 27, 0, 0],
  [18, 4, 31, 0, 0],
  [22, 2, 38, 2, 39],
  [22, 3, 36, 2, 37],
  [26, 4, 43, 1, 44],
];
const ALIGN = [null, [], [6, 18], [6, 22], [6, 26], [6, 30], [6, 34], [6, 22, 38], [6, 24, 42], [6, 26, 46], [6, 28, 50]];

// GF(256) with the QR polynomial x^8 + x^4 + x^3 + x^2 + 1.
const EXP = new Uint8Array(512);
const LOG = new Uint8Array(256);
for (let i = 0, x = 1; i < 255; i += 1) {
  EXP[i] = x;
  LOG[x] = i;
  x <<= 1;
  if (x & 0x100) x ^= 0x11d;
}
for (let i = 255; i < 512; i += 1) EXP[i] = EXP[i - 255];
const mul = (a, b) => (a && b ? EXP[LOG[a] + LOG[b]] : 0);

function rsGenerator(degree) {
  let poly = [1];
  for (let i = 0; i < degree; i += 1) {
    const next = new Array(poly.length + 1).fill(0);
    for (let j = 0; j < poly.length; j += 1) {
      next[j] ^= poly[j];
      next[j + 1] ^= mul(poly[j], EXP[i]);
    }
    poly = next;
  }
  return poly;
}

function rsRemainder(data, degree) {
  const gen = rsGenerator(degree);
  const rem = new Array(degree).fill(0);
  for (const byte of data) {
    const factor = byte ^ rem.shift();
    rem.push(0);
    for (let i = 0; i < degree; i += 1) rem[i] ^= mul(gen[i + 1], factor);
  }
  return rem;
}

function bch(value, poly, bits) {
  let v = value << bits;
  const top = Math.floor(Math.log2(poly));
  while (v && Math.floor(Math.log2(v)) >= top) v ^= poly << (Math.floor(Math.log2(v)) - top);
  return (value << bits) | v;
}

function encodeData(bytes, version) {
  const [ec, g1, d1, g2, d2] = BLOCKS_M[version];
  const capacity = g1 * d1 + g2 * d2;
  const bits = [];
  const put = (value, length) => {
    for (let i = length - 1; i >= 0; i -= 1) bits.push((value >>> i) & 1);
  };
  put(0b0100, 4);
  put(bytes.length, version < 10 ? 8 : 16);
  for (const b of bytes) put(b, 8);
  put(0, Math.min(4, capacity * 8 - bits.length));
  while (bits.length % 8) bits.push(0);
  const data = [];
  for (let i = 0; i < bits.length; i += 8) data.push(bits.slice(i, i + 8).reduce((a, b) => (a << 1) | b, 0));
  for (let pad = 0xec; data.length < capacity; pad ^= 0xec ^ 0x11) data.push(pad);
  const blocks = [];
  let offset = 0;
  for (let i = 0; i < g1 + g2; i += 1) {
    const size = i < g1 ? d1 : d2;
    const block = data.slice(offset, offset + size);
    offset += size;
    blocks.push({ data: block, ec: rsRemainder(block, ec) });
  }
  const out = [];
  for (let i = 0; i < Math.max(d1, d2); i += 1) for (const b of blocks) if (i < b.data.length) out.push(b.data[i]);
  for (let i = 0; i < ec; i += 1) for (const b of blocks) out.push(b.ec[i]);
  return out;
}

const MASKS = [
  (r, c) => (r + c) % 2 === 0,
  (r) => r % 2 === 0,
  (r, c) => c % 3 === 0,
  (r, c) => (r + c) % 3 === 0,
  (r, c) => (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0,
  (r, c) => ((r * c) % 2) + ((r * c) % 3) === 0,
  (r, c) => (((r * c) % 2) + ((r * c) % 3)) % 2 === 0,
  (r, c) => (((r + c) % 2) + ((r * c) % 3)) % 2 === 0,
];

function buildMatrix(version, codewords, mask) {
  const size = version * 4 + 17;
  const m = Array.from({ length: size }, () => new Array(size).fill(false));
  const fixed = Array.from({ length: size }, () => new Array(size).fill(false));
  const set = (r, c, v) => {
    m[r][c] = v;
    fixed[r][c] = true;
  };
  const finder = (r0, c0) => {
    for (let r = -1; r <= 7; r += 1)
      for (let c = -1; c <= 7; c += 1) {
        const rr = r0 + r;
        const cc = c0 + c;
        if (rr < 0 || cc < 0 || rr >= size || cc >= size) continue;
        const ring = Math.max(Math.abs(r - 3), Math.abs(c - 3));
        set(rr, cc, ring !== 2 && ring !== 4);
      }
  };
  finder(0, 0);
  finder(0, size - 7);
  finder(size - 7, 0);
  for (let i = 8; i < size - 8; i += 1) {
    set(6, i, i % 2 === 0);
    set(i, 6, i % 2 === 0);
  }
  const al = ALIGN[version];
  for (const r of al)
    for (const c of al) {
      if ((r === 6 && c === 6) || (r === 6 && c === al[al.length - 1]) || (r === al[al.length - 1] && c === 6)) continue;
      for (let dr = -2; dr <= 2; dr += 1) for (let dc = -2; dc <= 2; dc += 1) set(r + dr, c + dc, Math.max(Math.abs(dr), Math.abs(dc)) !== 1);
    }
  // Format information (level M = 00) and the dark module.
  const format = bch(mask, 0x537, 10) ^ 0x5412;
  const fbit = (i) => ((format >>> i) & 1) === 1;
  for (let i = 0; i <= 5; i += 1) set(i, 8, fbit(i));
  set(7, 8, fbit(6));
  set(8, 8, fbit(7));
  set(8, 7, fbit(8));
  for (let i = 9; i < 15; i += 1) set(8, 14 - i, fbit(i));
  for (let i = 0; i < 8; i += 1) set(8, size - 1 - i, fbit(i));
  for (let i = 8; i < 15; i += 1) set(size - 15 + i, 8, fbit(i));
  set(size - 8, 8, true);
  if (version >= 7) {
    const info = bch(version, 0x1f25, 12);
    for (let i = 0; i < 18; i += 1) {
      const bit = ((info >>> i) & 1) === 1;
      const a = Math.floor(i / 3);
      const b = size - 11 + (i % 3);
      set(a, b, bit);
      set(b, a, bit);
    }
  }
  // Data, in two-column zigzags from the bottom right, skipping the timing column.
  let bit = 0;
  const total = codewords.length * 8;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let vert = 0; vert < size; vert += 1) {
      for (let j = 0; j < 2; j += 1) {
        const c = right - j;
        const upward = ((right + 1) & 2) === 0;
        const r = upward ? size - 1 - vert : vert;
        if (fixed[r][c]) continue;
        let v = false;
        if (bit < total) v = ((codewords[bit >>> 3] >>> (7 - (bit & 7))) & 1) === 1;
        bit += 1;
        m[r][c] = v !== MASKS[mask](r, c);
      }
    }
  }
  return m;
}

function penalty(m) {
  const size = m.length;
  let score = 0;
  const lineRuns = (get) => {
    for (let a = 0; a < size; a += 1) {
      let run = 1;
      for (let b = 1; b <= size; b += 1) {
        if (b < size && get(a, b) === get(a, b - 1)) run += 1;
        else {
          if (run >= 5) score += run - 2;
          run = 1;
        }
      }
    }
  };
  lineRuns((r, c) => m[r][c]);
  lineRuns((c, r) => m[r][c]);
  for (let r = 0; r < size - 1; r += 1)
    for (let c = 0; c < size - 1; c += 1) {
      const v = m[r][c];
      if (v === m[r][c + 1] && v === m[r + 1][c] && v === m[r + 1][c + 1]) score += 3;
    }
  const pattern = [true, false, true, true, true, false, true];
  const finderLike = (get) => {
    for (let a = 0; a < size; a += 1)
      for (let b = 0; b + 7 <= size; b += 1) {
        if (!pattern.every((p, k) => get(a, b + k) === p)) continue;
        const before = b >= 4 && [1, 2, 3, 4].every((k) => !get(a, b - k));
        const after = b + 11 <= size && [7, 8, 9, 10].every((k) => !get(a, b + k));
        if (before || after) score += 40;
      }
  };
  finderLike((r, c) => m[r][c]);
  finderLike((c, r) => m[r][c]);
  let dark = 0;
  for (const row of m) for (const v of row) if (v) dark += 1;
  score += Math.floor(Math.abs((dark * 20) / (size * size) - 10)) * 10;
  return score;
}

/** The module matrix for `text` (UTF-8), or null when it is too long. */
export function qrMatrix(text) {
  const bytes = [...new TextEncoder().encode(text)];
  let version = 1;
  for (; version <= 10; version += 1) {
    const [, g1, d1, g2, d2] = BLOCKS_M[version];
    const header = 4 + (version < 10 ? 8 : 16);
    if (header + bytes.length * 8 <= (g1 * d1 + g2 * d2) * 8) break;
  }
  if (version > 10) return null;
  const codewords = encodeData(bytes, version);
  let best = null;
  let bestScore = Infinity;
  for (let mask = 0; mask < 8; mask += 1) {
    const m = buildMatrix(version, codewords, mask);
    const score = penalty(m);
    if (score < bestScore) {
      best = m;
      bestScore = score;
    }
  }
  return best;
}

/** An SVG QR code with a quiet zone, dark modules as one path. */
export function qrSvg(text, label) {
  const m = qrMatrix(text);
  if (!m) return null;
  const size = m.length + 8;
  let d = '';
  m.forEach((row, r) =>
    row.forEach((v, c) => {
      if (v) d += `M${c + 4} ${r + 4}h1v1h-1z`;
    }),
  );
  return s('svg', { class: 'qr', viewBox: `0 0 ${size} ${size}`, role: 'img', 'aria-label': label, 'shape-rendering': 'crispEdges' }, s('rect', { class: 'qr-bg', width: String(size), height: String(size) }), s('path', { class: 'qr-fg', d }));
}
