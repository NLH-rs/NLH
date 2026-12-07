// The signed-in account: its bearer token, kept in localStorage and sent as a
// header only (never in a URL, never logged).

import * as api from './api.js';
import { Emitter } from './emitter.js';

const KEY = 'nlh.session';

function load() {
  try {
    const stored = JSON.parse(localStorage.getItem(KEY));
    if (typeof stored?.token === 'string' && typeof stored?.id === 'string') return stored;
  } catch {
    // Unreadable storage: signed out.
  }
  return null;
}

function save(value) {
  try {
    if (value) localStorage.setItem(KEY, JSON.stringify(value));
    else localStorage.removeItem(KEY);
  } catch {
    // Storage unavailable (private mode): the session lasts until reload.
  }
}

let current = load();
api.setToken(current?.token ?? null);

/** Emits whenever the account changes (sign-up, sign-in, sign-out, rename). */
export const sessionChanged = new Emitter();

export const session = {
  get signedIn() {
    return current !== null;
  },
  get id() {
    return current?.id ?? null;
  },
  get name() {
    return current?.name ?? '';
  },
  get token() {
    return current?.token ?? null;
  },

  /**
   * Creates an account and stores its session at once (a reload keeps it),
   * but tells the app only on `announce()`, so the one-time key can be shown
   * before screens react to the new account. Returns the key.
   */
  async register(name) {
    const created = await api.post('/v1/accounts', { name }, { auth: false });
    current = { token: created.token, id: created.id, name: created.name };
    api.setToken(created.token);
    save(current);
    return created.token;
  },

  /** Announces a session stored by `register`. */
  announce() {
    sessionChanged.emit();
  },

  /** Verifies a token and signs in with it. */
  async signIn(token) {
    const me = await api.get('/v1/me', { bearer: token });
    this.adopt({ token, id: me.id, name: me.name });
  },

  /** Replaces the token after a rotation (same account, same identity). */
  replaceToken(token) {
    current = { ...current, token };
    api.setToken(token);
    save(current);
  },

  adopt({ token, id, name }) {
    current = { token, id, name };
    api.setToken(token);
    save(current);
    sessionChanged.emit();
  },

  signOut() {
    current = null;
    api.setToken(null);
    save(null);
    sessionChanged.emit();
  },
};

api.unauthorized.on(() => session.signOut());
