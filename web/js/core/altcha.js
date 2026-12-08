// Proof of work for sign-up and for opening tables and tournaments.
//
// `GET /v1/altcha` hands out a challenge (404: the server asks for none) that
// a Web Worker solves while the visitor fills in the form, so the proof is
// usually ready by the time they submit. A challenge works once, so a proof
// is renewed after every use; one rejected as invalid is renewed and the
// request retried once.

import * as api from './api.js';
import { Emitter } from './emitter.js';

const WORKER_URL = new URL('../workers/altcha.js', import.meta.url);
/** A proof this close to its expiry is not worth sending. */
const MARGIN_MS = 5000;

/** Solves `challenge` in a worker; resolves with the `Altcha` header value. */
function solve(challenge) {
  return new Promise((resolve, reject) => {
    let worker;
    try {
      worker = new Worker(WORKER_URL, { type: 'module' });
    } catch {
      reject(new api.ApiError(0, 'altcha_failed', 'This browser could not verify you are human.'));
      return;
    }
    const done = (settle, value) => {
      worker.terminate();
      settle(value);
    };
    worker.addEventListener('message', ({ data }) => {
      if (typeof data.number !== 'number') {
        done(reject, new api.ApiError(0, 'altcha_failed', 'Could not verify you are human. Try again.'));
        return;
      }
      const { algorithm, challenge: digest, salt, signature } = challenge;
      done(resolve, btoa(JSON.stringify({ algorithm, challenge: digest, number: data.number, salt, signature })));
    });
    worker.addEventListener('error', () => done(reject, new api.ApiError(0, 'altcha_failed', 'This browser could not verify you are human.')));
    worker.postMessage({ challenge: challenge.challenge, salt: challenge.salt, maxnumber: challenge.maxnumber });
  });
}

/** Unix ms at which the challenge stops being accepted, from the salt's `expires` (seconds). */
function expiry(challenge) {
  const seconds = Number(new URLSearchParams(challenge.salt.split('?')[1] ?? '').get('expires'));
  return Number.isFinite(seconds) && seconds > 0 ? seconds * 1000 : Infinity;
}

async function fetchChallenge() {
  try {
    return await api.get('/v1/altcha', { auth: false });
  } catch (error) {
    if (error.status === 404) return null; // The feature is off.
    throw error;
  }
}

/**
 * One proof at a time. `state`: 'idle' | 'solving' | 'ready' | 'off' (the
 * server needs none) | 'failed'. `changed` emits on every change.
 */
export class Proof {
  state = 'idle';
  changed = new Emitter();
  #attempt = null;
  #expires = Infinity;

  /** Starts solving if nothing is under way (idempotent), e.g. when a form appears. */
  start() {
    if (this.#attempt) return;
    this.#set('solving');
    const attempt = fetchChallenge()
      .then(async (challenge) => {
        if (!challenge) return null;
        this.#expires = expiry(challenge);
        return solve(challenge);
      })
      .then(
        (header) => {
          if (this.#attempt === attempt) this.#set(header === null ? 'off' : 'ready');
          return header;
        },
        (error) => {
          if (this.#attempt === attempt) this.#set('failed');
          throw error;
        },
      );
    attempt.catch(() => {}); // A failure surfaces where the proof is used.
    this.#attempt = attempt;
  }

  /** Drops the current proof (used, rejected or expired); the next `header()` solves a new one. */
  renew() {
    this.#attempt = null;
    this.#set('idle');
  }

  /** The header value, or null when the server asks for none. */
  async header() {
    if (this.state === 'failed' || (this.state === 'ready' && api.serverNow() > this.#expires - MARGIN_MS)) this.renew();
    this.start();
    return this.#attempt;
  }

  #set(state) {
    this.state = state;
    this.changed.emit(state);
  }
}

/**
 * Runs `send(headers)` with a proof. The proof is spent whatever happens, so
 * it is renewed afterwards; an invalid or missing proof is retried once with a fresh one.
 */
export async function withProof(proof, send) {
  const attempt = async () => {
    const value = await proof.header();
    try {
      return await send(value ? { altcha: value } : {});
    } finally {
      proof.renew();
    }
  };
  try {
    return await attempt();
  } catch (error) {
    if (error.code !== 'altcha_invalid' && error.code !== 'altcha_required') throw error;
    return attempt();
  }
}

/** One proof for the pages that open tables or tournaments. */
export const sharedProof = new Proof();

/** `POST` with a proof: `provedPost('/v1/tables', body)`. */
export const provedPost = (path, body, proof = sharedProof) => withProof(proof, (headers) => api.post(path, body, { headers }));
