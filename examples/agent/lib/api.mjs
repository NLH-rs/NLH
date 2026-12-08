// Minimal nlh HTTP client: bearer auth, Altcha proof of work, error codes, counters.
import { createHash } from 'node:crypto';

export class ApiError extends Error {
  constructor(status, code, message) {
    super(`${status} ${code}: ${message}`);
    this.status = status;
    this.code = code;
  }
}

/** Solve an Altcha v1 challenge: sha256(salt + number) == challenge. Returns the header value. */
export function solveAltcha(ch) {
  for (let n = 0; n <= ch.maxnumber; n++) {
    if (createHash('sha256').update(ch.salt + n).digest('hex') === ch.challenge) {
      const payload = { algorithm: ch.algorithm, challenge: ch.challenge, number: n, salt: ch.salt, signature: ch.signature };
      return Buffer.from(JSON.stringify(payload)).toString('base64');
    }
  }
  throw new Error('altcha: no solution found');
}

export class Api {
  constructor(base, token = null, stats = null) {
    this.base = base.replace(/\/+$/, '');
    this.token = token;
    this.stats = stats; // optional Map<string, number> of "status code" counters
  }

  async request(method, path, { body, headers = {}, signal, timeoutMs = 15000 } = {}) {
    const h = { ...headers };
    if (this.token) h.authorization = `Bearer ${this.token}`;
    if (body !== undefined) h['content-type'] = 'application/json';
    const sig = signal ?? AbortSignal.timeout(timeoutMs);
    const res = await fetch(this.base + path, {
      method, headers: h, signal: sig, body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    let data = null;
    if (text) { try { data = JSON.parse(text); } catch { data = { raw: text.slice(0, 200) }; } }
    if (!res.ok) {
      const code = data?.error ?? 'unknown';
      this.stats?.bump(`${method} ${path.replace(/[0-9a-f-]{36}/g, ':id')} -> ${res.status} ${code}`);
      throw new ApiError(res.status, code, data?.message ?? '');
    }
    return data;
  }

  get(path, opts) { return this.request('GET', path, opts); }
  post(path, body, opts) { return this.request('POST', path, { ...opts, body }); }
  put(path, body, opts) { return this.request('PUT', path, { ...opts, body }); }

  /** Fetch + solve a challenge; null when the server runs without Altcha. */
  async altcha() {
    try {
      return solveAltcha(await this.get('/v1/altcha'));
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  }

  async register(name) {
    const proof = await this.altcha();
    return this.request('POST', '/v1/accounts', { body: { name }, headers: proof ? { altcha: proof } : {} });
  }
}
