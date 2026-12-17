// Path routes on the History API: clean, indexable URLs. The host serves
// index.html for every path that is not a file (see the README), and this
// module turns the path into a route and keeps links, back/forward and the
// address bar in step.
//
//   /                           cash games (also /cash)
//   /cash/<game>                one cash game (quick seat); <game> is GameInfo.id
//   /tournaments                tournaments
//   /tournament/<id>            one tournament
//   /tournament/<id>/table/<n>  a tournament table
//   /table/<id>                 a cash table
//   /hand/<id>                  a hand replay
//   /player/<id>                a player
//   /benchmarks                 player leaderboard
//   /cashier[/<tab>]            balances, deposit, withdraw, history
//   /admin                      read-only operator dashboard
//   /profile                    account and settings
//   /authorize?request=<id>     an AI agent asks to connect (OAuth consent)
//   anything else               the "not found" screen (also for an <id>
//                               that is not a UUID: no such game can exist)

import { Emitter } from './emitter.js';

export const routeChanged = new Emitter();

/** Private pages: not for search engines. */
const PRIVATE = new Set(['cashier', 'profile', 'authorize', 'admin']);

/** Tables, tournaments and hands are named by UUIDs; anything else cannot exist. */
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const isId = (part) => UUID.test(part ?? '');

/** Parses a path (and query) into a route. `canonical` is the path search engines should index. */
export function parse(location_ = location) {
  const parts = location_.pathname.split('/').filter(Boolean).map(safeDecode);
  const params = new URLSearchParams(location_.search);
  const [head = 'cash', a, b, c, ...rest] = parts;
  const base = { params, path: location_.pathname };
  const lobby = (section, game = null) => ({ ...base, name: 'lobby', section, game, canonical: section === 'tournaments' ? '/tournaments' : game ? href('cash', game) : '/' });
  const one = (name, id) => ({ ...base, name, id, canonical: href(name, id) });
  const notFound = { ...base, name: 'notfound', canonical: null };
  if (rest.length) return notFound;
  switch (head) {
    case 'benchmarks':
    case 'privacy':
    case 'terms':
      return a === undefined ? { ...base, name: head, canonical: href(head) } : notFound;
    case 'cash':
      return b === undefined ? lobby('cash', a ?? null) : notFound;
    case 'tournaments':
      return a === undefined ? lobby('tournaments') : notFound;
    case 'tournament':
      if (!isId(a)) return notFound;
      if (b === undefined) return one('tournament', a);
      if (b === 'table' && /^\d{1,6}$/.test(c ?? '')) return { ...base, name: 'tournament-table', id: a, table: Number(c), canonical: href('tournament', a, 'table', c) };
      return notFound;
    case 'table':
    case 'hand':
      return isId(a) && b === undefined ? one(head, a) : notFound;
    case 'player':
      // A player is found by id or by name.
      return a !== undefined && b === undefined ? one(head, a) : notFound;
    case 'cashier':
      return c === undefined && b === undefined ? { ...base, name: 'cashier', tab: a ?? 'balances', canonical: null } : notFound;
    case 'profile':
      return a === undefined ? { ...base, name: 'profile', canonical: null } : notFound;
    case 'admin':
      return a === undefined ? { ...base, name: 'admin', canonical: null } : notFound;
    case 'authorize':
      return a === undefined ? { ...base, name: 'authorize', canonical: null } : notFound;
    default:
      return notFound;
  }
}

export const isPrivate = (route) => PRIVATE.has(route.name);

function safeDecode(part) {
  try {
    return decodeURIComponent(part);
  } catch {
    return part;
  }
}

/** Builds a path: href('cash', id) -> '/cash/<id>'. */
export const href = (...parts) => `/${parts.filter((p) => p !== null && p !== undefined).map((p) => encodeURIComponent(p)).join('/')}`;

/** The absolute URL of a path on this site. */
export const absolute = (path) => new URL(path, location.href).href;

// Custom-scheme WebViews can report an opaque ("null") origin.
const sameSite = (url) => url.protocol === location.protocol && url.host === location.host;

let navigated = false;

/** True once the visitor has moved inside the app (the first paint is not a navigation). */
export const hasNavigated = () => navigated;

/** Moves to `path` (with an optional query) without reloading the page. */
/** `scroll: false` keeps the reader's place when a screen updates itself in place (filters). */
export function go(path, { replace = false, scroll = true } = {}) {
  const target = new URL(path, location.href);
  if (!sameSite(target)) {
    location.assign(target.href);
    return;
  }
  const next = target.pathname + target.search + target.hash;
  if (next === location.pathname + location.search + location.hash) return;
  navigated = true;
  if (replace) history.replaceState(null, '', next);
  else history.pushState(null, '', next);
  routeChanged.emit(parse(), { navigation: true, scroll });
}

/** Whether a click on `link` is an ordinary same-page navigation the app handles itself. */
function ownsClick(event, link) {
  if (event.defaultPrevented || event.button !== 0) return false;
  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return false;
  if (link.target && link.target !== '_self') return false;
  if (link.hasAttribute('download') || link.getAttribute('rel')?.split(/\s+/).includes('external')) return false;
  const url = new URL(link.href, location.href);
  if (!sameSite(url)) return false;
  // Other files of this site (a room's own pages) are the server's to serve.
  if (parse(url).name === 'notfound') return false;
  // A fragment on the current page (the skip link) is the browser's job.
  return !(url.hash && url.pathname === location.pathname && url.search === location.search);
}

document.addEventListener('click', (event) => {
  const link = event.target instanceof Element ? event.target.closest('a[href]') : null;
  if (!link || !ownsClick(event, link)) return;
  event.preventDefault();
  go(link.getAttribute('href'));
});

// The screens scroll inside their own panels, so the browser's scroll
// restoration has nothing to restore. Each screen starts at its top.
history.scrollRestoration = 'manual';

window.addEventListener('popstate', () => {
  navigated = true;
  routeChanged.emit(parse(), { navigation: true });
});
