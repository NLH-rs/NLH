// Push updates over WebSocket with automatic reconnection. While the socket
// is down, subscribed topics are polled over HTTP instead.

import { API_ORIGIN } from '../config.js';
import * as api from './api.js';
import { Emitter } from './emitter.js';

const WS_ORIGIN = API_ORIGIN.replace(/^http/, 'ws');
const BACKOFF_MS = [1000, 2000, 5000, 10000, 30000];
const POLL_MS = 3000;

class Live {
  // 'connecting' | 'live' | 'polling'
  status = 'connecting';
  statusChanged = new Emitter();

  #topics = new Map(); // topic -> Set<{ onData, poll, onGone }>
  #socket = null;
  #generation = 0;
  #attempt = 0;
  #retryTimer = null;
  #pollTimer = null;

  // `entry`: { onData(data), poll(): Promise<data>, onGone?() }. Returns an unsubscribe function.
  subscribe(topic, entry) {
    let entries = this.#topics.get(topic);
    if (!entries) {
      entries = new Set();
      this.#topics.set(topic, entries);
      if (this.status === 'live') this.#send({ op: 'subscribe', topic });
    }
    entries.add(entry);
    if (this.status !== 'live') this.#pollTopic(topic, [entry]);

    return () => {
      const current = this.#topics.get(topic);
      if (!current?.delete(entry) || current.size > 0) return;
      this.#topics.delete(topic);
      if (this.status === 'live') this.#send({ op: 'unsubscribe', topic });
    };
  }

  // (Re)connects, for example after the account changed.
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
    // Closing a socket that is still connecting makes browsers log an error;
    // let it finish and close it then.
    if (socket.readyState === WebSocket.CONNECTING) {
      socket.addEventListener('open', () => socket.close(1000), { once: true });
    } else {
      socket.close(1000);
    }
  }

  #set(status) {
    if (this.status === status) return;
    this.status = status;
    if (status === 'live') this.#stopPolling();
    else this.#startPolling();
    this.statusChanged.emit(status);
  }

  async #connect() {
    const generation = this.#generation;
    this.#set('connecting');
    let url = `${WS_ORIGIN}/v1/ws`;
    try {
      if (api.hasToken()) {
        const { ticket } = await api.post('/v1/ws/ticket');
        url += `?ticket=${encodeURIComponent(ticket)}`;
      }
    } catch {
      if (generation === this.#generation) this.#scheduleRetry();
      return;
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
    socket.addEventListener('message', (event) => this.#receive(event.data));
    socket.addEventListener('close', () => {
      if (this.#socket !== socket) return;
      this.#socket = null;
      this.#scheduleRetry();
    });
  }

  #scheduleRetry() {
    this.#set('polling');
    const base = BACKOFF_MS[Math.min(this.#attempt, BACKOFF_MS.length - 1)];
    this.#attempt += 1;
    clearTimeout(this.#retryTimer);
    this.#retryTimer = setTimeout(() => this.#connect(), base * (0.75 + Math.random() * 0.5));
  }

  #send(message) {
    if (message.topic === 'account' && !api.hasToken()) return;
    if (this.#socket?.readyState === WebSocket.OPEN) this.#socket.send(JSON.stringify(message));
  }

  #receive(raw) {
    let frame;
    try {
      frame = JSON.parse(raw);
    } catch {
      return;
    }
    const entries = this.#topics.get(frame.topic);
    if (frame.type === 'snapshot' || frame.type === 'update') {
      for (const entry of entries ?? []) entry.onData(frame.data);
    } else if (frame.type === 'error') {
      if (frame.code === 'not_found') for (const entry of entries ?? []) entry.onGone?.();
      else console.warn('websocket error', frame.code, frame.topic ?? '');
    }
  }

  #startPolling() {
    clearInterval(this.#pollTimer);
    this.#pollTimer = setInterval(() => {
      for (const [topic, entries] of this.#topics) this.#pollTopic(topic, [...entries]);
    }, POLL_MS);
  }

  #stopPolling() {
    clearInterval(this.#pollTimer);
    this.#pollTimer = null;
  }

  async #pollTopic(topic, entries) {
    if (topic === 'account' && !api.hasToken()) return;
    const [first] = entries;
    try {
      const data = await first.poll();
      for (const entry of entries) entry.onData(data);
    } catch (error) {
      if (error.status === 404) for (const entry of entries) entry.onGone?.();
    }
  }
}

export const live = new Live();
