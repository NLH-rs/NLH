// HTTP client for the nlh API: bearer auth, uniform errors and the server
// clock (from the `Date` header, which the server exposes to CORS).

import { API_ORIGIN } from '../../config.js';
import { Emitter } from './emitter.js';
import { t } from './i18n.js';

export class ApiError extends Error {
  constructor(status, code, message) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

let token = null;
let clockOffset = 0;

/** Now on the server's clock (Unix ms). */
export const serverNow = () => Date.now() + clockOffset;

/** Emits when a request made with the session token is answered 401. */
export const unauthorized = new Emitter();

export function setToken(value) {
  token = value;
}

export const hasToken = () => token !== null;

async function request(method, path, { body, auth = true, bearer, headers: extra } = {}) {
  const headers = { ...extra };
  const credential = bearer ?? (auth ? token : null);
  if (credential) headers.authorization = `Bearer ${credential}`;
  if (body !== undefined) headers['content-type'] = 'application/json';
  let response;
  try {
    response = await fetch(API_ORIGIN + path, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: 'no-store',
    });
  } catch {
    throw new ApiError(0, 'network', t('error.network'));
  }
  const date = Date.parse(response.headers.get('date') ?? '');
  // The header has one-second resolution: assume the middle of that second.
  if (Number.isFinite(date)) clockOffset = date + 500 - Date.now();
  if (response.status === 204) return null;
  let payload = null;
  try {
    payload = await response.json();
  } catch {
    // Not JSON: reported below.
  }
  if (!response.ok) {
    // A late response from before a key rotation must not end the new session.
    if (response.status === 401 && credential && credential === token && bearer === undefined) unauthorized.emit();
    throw new ApiError(response.status, payload?.error ?? 'error', payload?.message ?? t('error.request', { status: response.status }));
  }
  return payload;
}

export const get = (path, options) => request('GET', path, options);
export const post = (path, body, options) => request('POST', path, { ...options, body });
export const put = (path, body, options) => request('PUT', path, { ...options, body });
export const del = (path, options) => request('DELETE', path, options);

// Fetchers that return exactly what the matching WebSocket topic pushes, so
// polling and push share one code path.
export const LOBBY_LIMIT = 200;

export async function fetchLobby() {
  const [games, tournaments] = await Promise.all([
    get(`/v1/games?limit=${LOBBY_LIMIT}`),
    get('/v1/tournaments?limit=50'),
  ]);
  return { games, tournaments };
}

export async function fetchAccount() {
  const [me, deposits, withdrawals] = await Promise.all([
    get('/v1/me'),
    get('/v1/deposits?limit=50'),
    get('/v1/withdrawals?limit=50'),
  ]);
  return { me, deposits, withdrawals };
}

/** Filters hand history by table, tournament or player. `before` is a page cursor. */
export function fetchHands({ table, tournament, player, before, limit = 20 } = {}) {
  const query = new URLSearchParams({ limit: String(limit) });
  for (const [key, value] of Object.entries({ table, tournament, player, before })) if (value) query.set(key, value);
  return get(`/v1/hands?${query}`);
}

export const fetchHand = (id) => get(`/v1/hands/${encodeURIComponent(id)}`);
export const fetchPlayer = (id) => get(`/v1/players/${encodeURIComponent(id)}`, { auth: false });
export const fetchBenchmarks = (query) => get(`/v1/benchmarks?${query}`, { auth: false });
export const fetchGame = (id) => get(`/v1/games/${encodeURIComponent(id)}`);

export const fetchTable = (id) => get(`/v1/tables/${encodeURIComponent(id)}`);
export const fetchTournament = (id) => get(`/v1/tournaments/${encodeURIComponent(id)}`);
export const fetchTournamentTable = (id, n) => get(`/v1/tournaments/${encodeURIComponent(id)}/tables/${Number(n)}`);
