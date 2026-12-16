// Solves an Altcha v1 proof-of-work challenge off the main thread: finds the
// number n in 0..=maxnumber with sha256(salt + n) == challenge (hex).
//
// A compact SHA-256 in plain JavaScript, not crypto.subtle: the digest call is
// asynchronous and needs a secure context, which costs far more per hash than
// the arithmetic of one short message (see README, "Altcha").
//
// In:  { challenge, salt, maxnumber }
// Out: { number, took } when found, { error } otherwise.

const K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

const W = new Int32Array(64);

/** Hashes the first `end` bytes of `blocks` (already padded, `end` a multiple of 64) into `out` (8 words). */
function compress(blocks, end, out) {
  let h0 = 0x6a09e667 | 0;
  let h1 = 0xbb67ae85 | 0;
  let h2 = 0x3c6ef372 | 0;
  let h3 = 0xa54ff53a | 0;
  let h4 = 0x510e527f | 0;
  let h5 = 0x9b05688c | 0;
  let h6 = 0x1f83d9ab | 0;
  let h7 = 0x5be0cd19 | 0;
  for (let offset = 0; offset < end; offset += 64) {
    for (let i = 0; i < 16; i += 1) {
      const j = offset + i * 4;
      W[i] = (blocks[j] << 24) | (blocks[j + 1] << 16) | (blocks[j + 2] << 8) | blocks[j + 3];
    }
    for (let i = 16; i < 64; i += 1) {
      const a = W[i - 15];
      const b = W[i - 2];
      const s0 = ((a >>> 7) | (a << 25)) ^ ((a >>> 18) | (a << 14)) ^ (a >>> 3);
      const s1 = ((b >>> 17) | (b << 15)) ^ ((b >>> 19) | (b << 13)) ^ (b >>> 10);
      W[i] = (W[i - 16] + s0 + W[i - 7] + s1) | 0;
    }
    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    let f = h5;
    let g = h6;
    let h = h7;
    for (let i = 0; i < 64; i += 1) {
      const t1 = (h + (((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7))) + ((e & f) ^ (~e & g)) + K[i] + W[i]) | 0;
      const t2 = ((((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10))) + ((a & b) ^ (a & c) ^ (b & c))) | 0;
      h = g;
      g = f;
      f = e;
      e = (d + t1) | 0;
      d = c;
      c = b;
      b = a;
      a = (t1 + t2) | 0;
    }
    h0 = (h0 + a) | 0;
    h1 = (h1 + b) | 0;
    h2 = (h2 + c) | 0;
    h3 = (h3 + d) | 0;
    h4 = (h4 + e) | 0;
    h5 = (h5 + f) | 0;
    h6 = (h6 + g) | 0;
    h7 = (h7 + h) | 0;
  }
  out[0] = h0;
  out[1] = h1;
  out[2] = h2;
  out[3] = h3;
  out[4] = h4;
  out[5] = h5;
  out[6] = h6;
  out[7] = h7;
}

/** The first `n` words of a hex digest, as signed 32-bit integers. */
function words(hex) {
  const out = new Int32Array(8);
  for (let i = 0; i < 8; i += 1) out[i] = Number.parseInt(hex.slice(i * 8, i * 8 + 8), 16) | 0;
  return out;
}

/** Returns the matching number, or -1 if none in the range matches. */
export function solve({ challenge, salt, maxnumber }) {
  if (!/^[0-9a-f]{64}$/i.test(challenge)) throw new Error('Malformed challenge.');
  const target = words(challenge);
  const prefix = new TextEncoder().encode(salt);
  const digest = new Int32Array(8);
  const widest = String(maxnumber).length;
  const buffer = new Uint8Array(Math.ceil((prefix.length + widest + 9) / 64) * 64);
  buffer.set(prefix);
  for (let number = 0; number <= maxnumber; number += 1) {
    // Decimal digits straight into the buffer after the salt.
    let length = prefix.length;
    const digits = number === 0 ? 1 : Math.floor(Math.log10(number)) + 1;
    for (let rest = number, at = length + digits - 1; at >= length; at -= 1, rest = Math.floor(rest / 10)) buffer[at] = 0x30 + (rest % 10);
    length += digits;
    const end = Math.ceil((length + 9) / 64) * 64;
    buffer[length] = 0x80;
    buffer.fill(0, length + 1, end);
    const bits = length * 8;
    buffer[end - 4] = (bits >>> 24) & 0xff;
    buffer[end - 3] = (bits >>> 16) & 0xff;
    buffer[end - 2] = (bits >>> 8) & 0xff;
    buffer[end - 1] = bits & 0xff;
    compress(buffer, end, digest);
    if (
      digest[0] === target[0] && digest[1] === target[1] && digest[2] === target[2] && digest[3] === target[3] &&
      digest[4] === target[4] && digest[5] === target[5] && digest[6] === target[6] && digest[7] === target[7]
    ) return number;
  }
  return -1;
}

if (typeof self !== 'undefined' && 'WorkerGlobalScope' in self) {
  self.addEventListener('message', ({ data }) => {
    const started = performance.now();
    try {
      const number = solve(data);
      if (number < 0) self.postMessage({ error: 'No solution in range.' });
      else self.postMessage({ number, took: Math.round(performance.now() - started) });
    } catch (error) {
      self.postMessage({ error: String(error?.message ?? error) });
    }
  });
}
