// The room's identity and look, from the server's `[room]` section
// (`GET /v1/room`): name, tagline, description, logo, links, theme colours,
// fonts, default theme and felt, and an optional same-origin stylesheet.
//
// The last answer is kept in localStorage so the next visit paints with the
// room's look at once (theme-init.js reads the default theme and felt from
// it). Colours are applied as CSS custom properties through the CSSOM, which
// the strict Content Security Policy allows; nothing here writes markup.

import * as api from './api.js';
import { Emitter } from './emitter.js';

const KEY = 'nlh.room';

export const DEFAULT_ROOM = Object.freeze({
  name: 'NLH',
  tagline: 'No-Limit Hold’em',
  description: 'No-Limit Hold’em cash games and tournaments with play chips and crypto on many networks.',
  logo: null,
  website: null,
  links: [],
  theme: { default: null, felt: null, font: null, font_display: null, dark: {}, light: {} },
  stylesheet: null,
});

/** Theme keys from the server mapped to the CSS custom properties they set. */
const TOKENS = {
  accent: ['--gold'],
  accent_hi: ['--gold-hi'],
  accent_lo: ['--gold-lo'],
  accent_text: ['--gold-text'],
  on_accent: ['--on-gold'],
  bg: ['--bg'],
  floor: ['--floor-a'],
  floor_edge: ['--floor-b'],
  surface: ['--surface-solid'],
  text: ['--text'],
  text_2: ['--text-2'],
  muted: ['--muted'],
  line: ['--line'],
  ok: ['--ok'],
  warn: ['--warn'],
  danger: ['--danger'],
  info: ['--info'],
  rail: ['--rail-a'],
  rail_edge: ['--rail-b'],
};
const FELT_TOKENS = { felt_hi: '--felt-hi', felt_mid: '--felt-mid', felt_lo: '--felt-lo' };

/** Emits after the room changed (a fresh answer from the server). */
export const roomChanged = new Emitter();

function read() {
  try {
    const stored = JSON.parse(localStorage.getItem(KEY));
    if (stored && typeof stored.name === 'string') return normalize(stored);
  } catch {
    // Unreadable cache: defaults.
  }
  return normalize(DEFAULT_ROOM);
}

function normalize(value) {
  const theme = { ...DEFAULT_ROOM.theme, ...(value.theme ?? {}) };
  return { ...DEFAULT_ROOM, ...value, theme: { ...theme, dark: { ...(theme.dark ?? {}) }, light: { ...(theme.light ?? {}) } }, links: Array.isArray(value.links) ? value.links : [] };
}

/** The current room (cached, then the server's). */
export const room = read();

/** The site name for the felt: the configured one or the host serving the client. */
export const roomSite = () => room.website || location.host || '';

/** Whether the room defines its own felt colours (the `room` felt). */
export const hasRoomFelt = () => ['felt_hi', 'felt_mid', 'felt_lo'].every((k) => room.theme.dark[k] || room.theme.light[k]);

/** A same-origin path (never `//host`) or a data: image, as the server checks. */
function safeAsset(url, images) {
  if (typeof url !== 'string') return null;
  if (url.startsWith('/') && !url.startsWith('//')) return url;
  return images && url.startsWith('data:image/') ? url : null;
}

/** Sets the theme's colours and fonts (`theme`: dark or light; `felt`: the chosen felt). */
export function applyRoomTheme(theme, felt) {
  const style = document.documentElement.style;
  const colors = room.theme[theme] ?? {};
  for (const [key, props] of Object.entries(TOKENS)) {
    for (const prop of props) {
      if (colors[key]) style.setProperty(prop, colors[key]);
      else style.removeProperty(prop);
    }
  }
  // A configured surface also tints the translucent panels built from it.
  if (colors.surface) {
    style.setProperty('--surface', `color-mix(in srgb, ${colors.surface} 86%, transparent)`);
    style.setProperty('--surface-2', `color-mix(in srgb, ${colors.surface} 82%, var(--text) 8%)`);
  } else {
    style.removeProperty('--surface');
    style.removeProperty('--surface-2');
  }
  // The room's felt colours apply only while the room felt is chosen.
  const feltColors = { ...room.theme.dark, ...room.theme.light, ...colors };
  for (const [key, prop] of Object.entries(FELT_TOKENS)) {
    if (felt === 'room' && feltColors[key]) style.setProperty(prop, feltColors[key]);
    else style.removeProperty(prop);
  }
  if (room.theme.font) style.setProperty('--font', room.theme.font);
  else style.removeProperty('--font');
  if (room.theme.font_display) style.setProperty('--font-display', room.theme.font_display);
  else style.removeProperty('--font-display');
}

/** Title, description, favicon and the room's stylesheet. */
export function applyRoomDocument() {
  document.title = room.tagline ? `${room.name} · ${room.tagline}` : room.name;
  document.querySelector('meta[name="description"]')?.setAttribute('content', room.description || room.tagline || room.name);
  const logo = safeAsset(room.logo, true);
  const icon = document.querySelector('link[rel="icon"]');
  if (icon) {
    icon.setAttribute('href', logo ?? 'favicon.svg');
    if (logo) icon.removeAttribute('type');
  }
  const sheet = safeAsset(room.stylesheet, false);
  let link = document.getElementById('room-css');
  if (sheet && !link) {
    link = document.createElement('link');
    link.id = 'room-css';
    link.rel = 'stylesheet';
    document.head.append(link);
  }
  if (link) {
    if (sheet) link.href = sheet;
    else link.remove();
  }
}

/** The logo to show instead of the built-in mark, or null. */
export const roomLogo = () => safeAsset(room.logo, true);

/** Fetches the room; older servers without `/v1/room` keep the defaults. */
export async function loadRoom() {
  let next;
  try {
    next = normalize(await api.get('/v1/room', { auth: false }));
  } catch (error) {
    if (error?.status === 404) next = normalize(DEFAULT_ROOM);
    else return; // Offline or failing: keep the cached look.
  }
  const changed = JSON.stringify(next) !== JSON.stringify(room);
  Object.assign(room, next);
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // Storage unavailable: the room is fetched again next time.
  }
  applyRoomDocument();
  if (changed) roomChanged.emit(room);
}
