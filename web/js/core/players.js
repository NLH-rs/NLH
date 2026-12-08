// Players and the viewer's private notes about them.
//
// Notes are read once per sign-in (`GET /v1/me/notes`) and kept in memory, so
// every seat at every table can carry its note's colour without a request,
// and a save or delete shows everywhere at once.

import * as api from './api.js';
import { Emitter } from './emitter.js';
import { session, sessionChanged } from './session.js';

export const LABELS = ['red', 'orange', 'yellow', 'green', 'blue', 'purple'];

export const notesChanged = new Emitter();

/** player id -> { player, name, text, label, updated_at } */
let notes = new Map();
let loaded = false;
let loading = null;

/** The viewer's note about `player`, or null. */
export const noteOf = (player) => notes.get(player) ?? null;

/** All notes, most recently changed first. */
export const allNotes = () => [...notes.values()].sort((a, b) => b.updated_at - a.updated_at);

export const notesLoaded = () => loaded;

function reset(next, isLoaded) {
  notes = new Map(next.map((n) => [n.player, n]));
  loaded = isLoaded;
  notesChanged.emit();
}

/** Reads the notes of the signed-in account (once; later calls share the result). */
export function loadNotes() {
  if (!session.signedIn) return Promise.resolve();
  if (loaded) return Promise.resolve();
  loading ??= api
    .get('/v1/me/notes')
    .then(({ notes: list }) => reset(list, true))
    .catch(() => {}) // Seats simply show no dots; the editor reports its own errors.
    .finally(() => {
      loading = null;
    });
  return loading;
}

/** Saves a note; an empty text with no label removes it (the server answers 204). */
export async function saveNote(player, name, { text, label }) {
  const saved = await api.put(`/v1/me/notes/${encodeURIComponent(player)}`, { text, label });
  if (saved) notes.set(player, { ...saved, name: saved.name ?? name });
  else notes.delete(player);
  notesChanged.emit();
}

export async function deleteNote(player) {
  await api.del(`/v1/me/notes/${encodeURIComponent(player)}`);
  notes.delete(player);
  notesChanged.emit();
}

// A note belongs to an account: forget them on sign-out or when another signs in.
sessionChanged.on(() => {
  loading = null;
  reset([], false);
  if (session.signedIn) loadNotes();
});
if (session.signedIn) loadNotes();

// ----- public profiles ------------------------------------------------------------------

const profiles = new Map();

/** A player's public profile (by id or name); cached for the page's lifetime. */
export function loadPlayer(id) {
  let entry = profiles.get(id);
  if (!entry) {
    entry = api.fetchPlayer(id);
    profiles.set(id, entry);
    entry.catch(() => profiles.delete(id));
    // Cached under the id as well, whichever way it was asked for.
    entry.then((p) => profiles.set(p.id, Promise.resolve(p)));
  }
  return entry;
}
