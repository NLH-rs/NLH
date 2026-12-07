// Hash routes, so any static file server works without rewrite rules.
//   #/                          cash games
//   #/cash/<game>               one cash game (quick seat)
//   #/tournaments               tournaments
//   #/tournament/<id>           one tournament
//   #/tournament/<id>/table/<n> a tournament table
//   #/table/<id>                a cash table
//   #/cashier[/<tab>]           balances, deposit, withdraw, history
//   #/profile                   account and settings

import { Emitter } from './emitter.js';

export const routeChanged = new Emitter();

export function parse(hash = location.hash) {
  const [path, query = ''] = hash.replace(/^#\/?/, '').split('?');
  const parts = path.split('/').filter(Boolean).map(decodeURIComponent);
  const params = new URLSearchParams(query);
  const [head = 'cash', a, b, c] = parts;
  switch (head) {
    case 'cash':
      return { name: 'lobby', section: 'cash', game: a ?? null, params };
    case 'tournaments':
      return { name: 'lobby', section: 'tournaments', game: null, params };
    case 'tournament':
      if (a && b === 'table' && c !== undefined) return { name: 'tournament-table', id: a, table: Number(c), params };
      return a ? { name: 'tournament', id: a, params } : { name: 'lobby', section: 'tournaments', params };
    case 'table':
      return a ? { name: 'table', id: a, params } : { name: 'lobby', section: 'cash', params };
    case 'cashier':
      return { name: 'cashier', tab: a ?? 'balances', params };
    case 'profile':
      return { name: 'profile', params };
    default:
      return { name: 'lobby', section: 'cash', game: null, params };
  }
}

/** Builds a hash: href('cash', key) -> '#/cash/<key>'. */
export const href = (...parts) => `#/${parts.filter((p) => p !== null && p !== undefined).map((p) => encodeURIComponent(p)).join('/')}`;

export function go(hash, { replace = false } = {}) {
  if (location.hash === hash) return;
  if (replace) history.replaceState(null, '', hash);
  else location.hash = hash;
  if (replace) routeChanged.emit(parse());
}

window.addEventListener('hashchange', () => routeChanged.emit(parse()));
