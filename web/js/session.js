import * as api from './api.js';
import { Emitter } from './emitter.js';

const KEY = 'nlh.session';

function load() {
  try {
    const stored = JSON.parse(localStorage.getItem(KEY));
    if (stored?.token && stored?.id) return stored;
  } catch {
    // Unreadable storage: start signed out.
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

export const changed = new Emitter();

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

  // Creates the account without activating it, so the caller can show the
  // token before the app reacts to the new session.
  async create(name) {
    return api.post('/v1/accounts', { name }, { auth: false });
  },

  // Verifies a token and makes it the active session.
  async signIn(token) {
    const me = await api.get('/v1/me', { bearer: token });
    this.start({ token, id: me.id, name: me.name });
  },

  start({ token, id, name }) {
    current = { token, id, name };
    api.setToken(token);
    save(current);
    changed.emit();
  },

  end() {
    current = null;
    api.setToken(null);
    save(null);
    changed.emit();
  },
};
