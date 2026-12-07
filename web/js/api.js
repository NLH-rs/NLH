import { API_ORIGIN } from '../config.js';
import { Emitter } from './emitter.js';

export class ApiError extends Error {
  constructor(status, code, message) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

let token = null;

// Server clock minus local clock (ms), from the `Date` header (1 s resolution).
let clockOffset = 0;

/** The current time on the server's clock (Unix ms). */
export function serverNow() {
  return Date.now() + clockOffset;
}

function trackClock(response) {
  const date = Date.parse(response.headers.get('date') ?? '');
  if (Number.isFinite(date)) clockOffset = date + 500 - Date.now();
}

// Emits when a request that carried the token was answered with 401.
export const unauthorized = new Emitter();

export function setToken(value) {
  token = value;
}

export function hasToken() {
  return token !== null;
}

async function request(method, path, { body, auth = true, bearer } = {}) {
  const headers = {};
  const credential = bearer ?? (auth ? token : null);
  if (credential) headers.authorization = `Bearer ${credential}`;
  if (body !== undefined) headers['content-type'] = 'application/json';

  let response;
  try {
    response = await fetch(API_ORIGIN + path, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new ApiError(0, 'network', 'The server cannot be reached.');
  }

  trackClock(response);
  if (response.status === 204) return null;
  let payload = null;
  try {
    payload = await response.json();
  } catch {
    // Non-JSON body: handled below.
  }
  if (!response.ok) {
    if (response.status === 401 && credential && bearer === undefined) unauthorized.emit();
    throw new ApiError(
      response.status,
      payload?.error ?? 'error',
      payload?.message ?? `Request failed (${response.status}).`,
    );
  }
  return payload;
}

export const get = (path, options) => request('GET', path, options);
export const post = (path, body, options) => request('POST', path, { ...options, body });
export const put = (path, body, options) => request('PUT', path, { ...options, body });
export const del = (path, options) => request('DELETE', path, options);

// Resource fetchers, shared by REST calls and polling fallbacks. They return
// exactly what the matching WebSocket topic pushes.
export const fetchLobby = async () => {
  const [games, tables, tournaments] = await Promise.all([get('/v1/games?limit=200'), get('/v1/tables?limit=50'), get('/v1/tournaments?limit=50')]);
  return { games, tables, tournaments };
};

export const fetchAccount = async () => {
  const [me, deposits, withdrawals] = await Promise.all([
    get('/v1/me'),
    get('/v1/deposits?limit=50'),
    get('/v1/withdrawals?limit=50'),
  ]);
  return { me, deposits, withdrawals };
};

export const fetchTable = (id) => get(`/v1/tables/${id}`);
export const fetchTournament = (id) => get(`/v1/tournaments/${id}`);
export const fetchTournamentTable = (id, n) => get(`/v1/tournaments/${id}/tables/${n}`);
