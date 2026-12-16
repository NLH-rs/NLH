// Shared client state.
//
// A Feed is the latest state of one push topic, shared by every screen that
// shows it. Game views carry a `revision` that grows with every change. A
// feed never goes back to an older revision, so a late push or poll cannot
// overwrite the response of a join or an action (which would hide the
// buttons until a reload). Command responses are offered to the same feed.

import * as api from './api.js';
import { Emitter } from './emitter.js';
import { live } from './live.js';
import { session, sessionChanged } from './session.js';

export class Feed {
  value = null;
  revision = -1;
  gone = false;
  changed = new Emitter();
  #users = 0;
  #release = null;

  /**
   * `gated`: the data has a monotonically growing `revision` (games). Lobby
   * and account feeds take every delivery as the latest.
   */
  constructor(topic, poll, { gated }) {
    this.topic = topic;
    this.poll = poll;
    this.gated = gated;
  }

  /** Offers a newer state and returns whether it was accepted. */
  offer(data) {
    if (data == null) return false;
    if (!this.gated && !this.gone && this.value && JSON.stringify(data) === JSON.stringify(this.value)) return false;
    if (this.gated) {
      const revision = Number(data.revision);
      if (revision < this.revision) return false;
      if (!this.gone && revision === this.revision && this.value !== null && JSON.stringify(data) === JSON.stringify(this.value)) return false;
      this.revision = revision;
    }
    this.value = data;
    this.gone = false;
    this.changed.emit(data);
    return true;
  }

  /** Starts following the topic while at least one screen uses it. */
  use(handler) {
    const off = this.changed.on(handler);
    this.#users += 1;
    if (this.#users === 1) this.#start();
    if (this.value !== null) handler(this.value);
    return () => {
      off();
      this.#users -= 1;
      if (this.#users === 0) {
        this.#release?.();
        this.#release = null;
      }
    };
  }

  #start() {
    this.#release = live.follow(this.topic, {
      poll: this.poll,
      deliver: (data) => this.offer(data),
      gone: () => {
        this.gone = true;
        this.changed.emit(null);
      },
    });
  }

  /** Fetches now (after a command whose response is not this view). */
  refresh() {
    return live.refresh(this.topic);
  }

  /** Forgets the state: the next delivery is taken whatever its revision. */
  reset() {
    this.value = null;
    this.revision = -1;
  }
}

const feeds = new Map();

function feed(topic, poll, gated) {
  let f = feeds.get(topic);
  if (!f) {
    f = new Feed(topic, poll, { gated });
    feeds.set(topic, f);
  }
  return f;
}

export const lobbyFeed = () => feed('lobby', api.fetchLobby, false);
export const accountFeed = () => feed('account', api.fetchAccount, false);
export const tableFeed = (id) => feed(`table:${id}`, () => api.fetchTable(id), true);
export const tournamentFeed = (id) => feed(`tournament:${id}`, () => api.fetchTournament(id), true);
export const tournamentTableFeed = (id, n) =>
  feed(`tournament:${id}:table:${n}`, () => api.fetchTournamentTable(id, n), true);

// ----- assets ------------------------------------------------------------------

export const assetsChanged = new Emitter();
let assets = [];
let assetIndex = new Map();

export async function loadAssets() {
  const next = await api.get('/v1/assets');
  if (JSON.stringify(next) === JSON.stringify(assets)) return;
  assets = next;
  assetIndex = new Map(assets.map((a) => [a.id, a]));
  assetsChanged.emit(assets);
}

export const allAssets = () => assets;
export const assetById = (id) => assetIndex.get(id) ?? null;

// ----- account -----------------------------------------------------------------

/** The signed-in account's `{ me, deposits, withdrawals }`, or null. */
export const account = {
  value: null,
  changed: new Emitter(),
  balance(assetId) {
    return this.value?.me.balances[assetId] ?? 0;
  },
};

let releaseAccount = null;

function followAccount() {
  releaseAccount?.();
  releaseAccount = null;
  account.value = null;
  account.changed.emit(null);
  if (!session.signedIn) return;
  const f = accountFeed();
  f.reset();
  releaseAccount = f.use((data) => {
    if (!data) return;
    account.value = data;
    account.changed.emit(data);
  });
}

/** Re-reads the account at once (balances after a command). */
export const refreshAccount = () => (session.signedIn ? accountFeed().refresh() : Promise.resolve());

/** Wires the session to the socket and the feeds. Call once at start-up. */
export function startSync() {
  sessionChanged.on(() => {
    // Views are per viewer: forget what the previous identity saw.
    for (const f of feeds.values()) f.reset();
    live.restart();
    followAccount();
    for (const f of feeds.values()) f.refresh();
  });
  live.restart();
  followAccount();
}
