// Shared client state: configured assets and the signed-in account's data.

import * as api from './api.js';
import { Emitter } from './emitter.js';
import { live } from './live.js';
import { session } from './session.js';

export const events = new Emitter(); // emits 'assets' | 'account'

export const store = {
  assets: [],
  account: null, // { me, deposits, withdrawals } while signed in
  asset: (id) => store.assets.find((a) => a.id === id),
  balance: (id) => store.account?.me.balances[id] ?? 0,
};

export async function loadAssets() {
  store.assets = await api.get('/v1/assets');
  events.emit('assets');
}

let unsubscribe = null;

// Follows the `account` topic while signed in.
export function syncAccount() {
  unsubscribe?.();
  unsubscribe = null;
  store.account = null;
  events.emit('account');
  if (!session.signedIn) return;
  unsubscribe = live.subscribe('account', {
    onData(data) {
      store.account = data;
      events.emit('account');
    },
    poll: api.fetchAccount,
  });
}

export async function refreshAccount() {
  if (!session.signedIn) return;
  store.account = await api.fetchAccount();
  events.emit('account');
}
