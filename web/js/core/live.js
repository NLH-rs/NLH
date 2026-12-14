// Push updates over the WebSocket API with automatic reconnection.
//
// A socket belongs to one identity: views are rendered per viewer (hole
// cards, `you`, buy-in limits), so after sign-in or sign-out the socket is
// replaced and every topic resubscribed. While the socket is down, subscribed
// topics are polled over HTTP with the same fetchers, so the screen never
// waits for a reload.

import { API_ORIGIN } from '../../config.js';
import * as api from './api.js';
import { Emitter } from './emitter.js';

const WS_ORIGIN = API_ORIGIN.replace(/^http/, 'ws');
const BACKOFF_MS = [500, 1000, 2000, 5000, 10000, 20000, 30000];
const POLL_MS = 2500;

class Live {
  /** 'connecting' | 'live' | 'polling' */
  status = 'connecting';
  statusChanged = new Emitter();

  #topics = new Map(); // topic -> { poll, deliver, gone }
  #socket = null;
  #generation = 0;
  #attempt = 0;
  #retryTimer = null;
  #pollTimer = null;

  /**
   * Follows `topic`. `deliver(data, revision)` receives every snapshot,
   * update and poll result. `gone()` is called when the game no longer
   * exists. One subscriber per topic (feeds multiplex).
   */
  follow(topic, { poll, deliver, gone }) {
    this.#topics.set(topic, { poll, deliver, gone });
    if (this.status === 'live') this.#send({ op: 'subscribe', topic });
    else this.#poll(topic);
    return () => {
      if (this.#topics.get(topic)?.deliver !== deliver) return;
      this.#topics.delete(topic);
      if (this.status === 'live') this.#send({ op: 'unsubscribe', topic });
    };
  }

  /** Fetches `topic` over HTTP now (after a command, or on demand). */
  refresh(topic) {
    return this.#poll(topic);
  }

  /** Replaces the socket, e.g. after the account changed. */
  restart() {
    this.#generation += 1;
    clearTimeout(this.#retryTimer);
    this.#attempt = 0;
    this.#drop();
    this.#connect();
  }

  #drop() {
    const socket = this.#socket;
    this.#socket = null;
    if (!socket) return;
    // Wait for a connecting socket to open before closing it normally.
    if (socket.readyState === WebSocket.CONNECTING) socket.addEventListener('open', () => socket.close(1000), { once: true });
    else socket.close(1000);
  }

  #set(status) {
    if (status === 'live') this.#stopPolling();
    else this.#startPolling();
    if (this.status === status) return;
    this.status = status;
    this.statusChanged.emit(status);
  }

  async #connect() {
    const generation = this.#generation;
    this.#set(this.#attempt === 0 ? 'connecting' : 'polling');
    let url = `${WS_ORIGIN}/v1/ws`;
    if (api.hasToken()) {
      try {
        const { ticket } = await api.post('/v1/ws/ticket');
        url += `?ticket=${encodeURIComponent(ticket)}`;
      } catch {
        if (generation === this.#generation) this.#retry();
        return;
      }
    }
    if (generation !== this.#generation) return;
    const socket = new WebSocket(url);
    this.#socket = socket;
    socket.addEventListener('open', () => {
      if (this.#socket !== socket) return;
      this.#attempt = 0;
      this.#set('live');
      for (const topic of this.#topics.keys()) this.#send({ op: 'subscribe', topic });
    });
    socket.addEventListener('message', (event) => {
      if (this.#socket === socket) this.#receive(event.data);
    });
    socket.addEventListener('close', () => {
      if (this.#socket !== socket) return;
      this.#socket = null;
      this.#retry();
    });
  }

  #retry() {
    this.#set('polling');
    const base = BACKOFF_MS[Math.min(this.#attempt, BACKOFF_MS.length - 1)];
    this.#attempt += 1;
    clearTimeout(this.#retryTimer);
    this.#retryTimer = setTimeout(() => this.#connect(), base * (0.75 + Math.random() * 0.5));
  }

  #send(message) {
    if (this.#socket?.readyState === WebSocket.OPEN) this.#socket.send(JSON.stringify(message));
  }

  #receive(raw) {
    let frame;
    try {
      frame = JSON.parse(raw);
    } catch {
      return;
    }
    const entry = this.#topics.get(frame.topic);
    if (!entry) return;
    if (frame.type === 'snapshot' || frame.type === 'update') entry.deliver(frame.data, frame.revision);
    else if (frame.type === 'error' && frame.code === 'not_found') entry.gone?.();
    else if (frame.type === 'error') console.warn('push error', frame.code, frame.topic);
  }

  #startPolling() {
    if (this.#pollTimer) return;
    this.#pollTimer = setInterval(() => {
      if (document.visibilityState === 'hidden') return;
      for (const [topic, entry] of this.#topics) {
        if (!entry.pending) this.#poll(topic);
      }
    }, POLL_MS * (1 + Math.random() * 0.2));
  }

  #stopPolling() {
    clearInterval(this.#pollTimer);
    this.#pollTimer = null;
  }

  async #poll(topic) {
    const entry = this.#topics.get(topic);
    if (!entry) return;
    const generation = this.#generation;
    const request = Symbol();
    entry.pending = request;
    try {
      const data = await entry.poll();
      if (generation === this.#generation && this.#topics.get(topic) === entry && entry.pending === request) entry.deliver(data, null);
    } catch (error) {
      // A path the server rejects (no such game, or an id it cannot parse) never
      // starts to exist: say so. Anything else (offline, 5xx) is retried by polling.
      if ((error.status === 404 || error.status === 400) && generation === this.#generation && entry.pending === request && this.#topics.get(topic) === entry) entry.gone?.();
    } finally {
      if (entry.pending === request) entry.pending = null;
    }
  }
}

export const live = new Live();

// Coming back to the tab: catch up at once instead of waiting for the next
// push or poll (mobile browsers suspend sockets in the background).
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'visible' && live.status !== 'live') live.restart();
});
