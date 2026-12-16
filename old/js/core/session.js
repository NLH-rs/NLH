// The signed-in account: its bearer token, kept in localStorage and sent as a
// header only (never in a URL, never logged).

import * as api from './api.js';
import { withProof } from './altcha.js';
import { Emitter } from './emitter.js';
import { captureInvitation, clearInvitation, invitedBy } from './invitations.js';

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
if (current) clearInvitation();
else captureInvitation(location.search);
// An account created in this tab whose key was not acknowledged yet. It is
// stored (a reload keeps it) but is not the session: nothing in the app acts
// as that account, so no screen can show it signed in while no feed follows it.
let pending = null;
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

  /** The key of a new account that was not acknowledged yet, or null. */
  get pendingKey() {
    return pending?.token ?? null;
  },

  /**
   * Creates an account and keeps it aside, stored (a reload keeps it) but not
   * yet the session: the app switches to it only on `announce()`, so the
   * one-time key can be shown first, however often screens repaint meanwhile.
   * Needs a `proof` (see altcha.js). Returns the key.
   */
  async register(name, proof) {
    const body = invitedBy ? { name, invited_by: invitedBy } : { name };
    const created = await withProof(proof, (headers) => api.post('/v1/accounts', body, { auth: false, headers }));
    clearInvitation();
    pending = { token: created.token, id: created.id, name: created.name };
    save(pending);
    return created.token;
  },

  /** Makes the account created by `register` the session. */
  announce() {
    if (pending) this.adopt(pending);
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
    clearInvitation();
    const registered = pending?.id === id;
    pending = null;
    current = { token, id, name };
    api.setToken(token);
    save(current);
    sessionChanged.emit({ registered });
  },

  signOut() {
    pending = null;
    current = null;
    api.setToken(null);
    save(null);
    sessionChanged.emit();
  },
};

api.unauthorized.on(() => session.signOut());
