// A page-by-page list of finished hands (GET /v1/hands), newest first, each a
// link to its replay. Filter by `table`, `tournament` or `player`. The
// server's `next` cursor pages it, so a long history costs one request per
// screenful.

import * as api from '../core/api.js';
import { h, render } from '../core/dom.js';
import { fmtCompact, fmtWhen } from '../core/format.js';
import { href } from '../core/router.js';
import { assetById } from '../core/store.js';
import { card } from '../poker/cards.js';
import { errorText, sk } from './components.js';
import { icon } from './icons.js';

const PAGE = 20;

export function handRow(hand, focus, role) {
  const asset = assetById(hand.asset);
  const winners = hand.winners ?? [];
  const mine = focus ? winners.find((w) => w.player === focus) : null;
  const played = focus ? hand.players.some((p) => p.player === focus) : false;
  const place = hand.tournament ? `Table ${hand.table_number + 1} | ` : '';
  const result = focus
    ? mine
      ? h('span', { class: 'hr-result won' }, `+${fmtCompact(mine.amount)}`)
      : played
        ? h('span', { class: 'hr-result' }, 'Lost or folded')
        : null
    : winners.length
      ? h('span', { class: 'hr-result won' }, winners.map((w) => `${w.name} +${fmtCompact(w.amount)}`).join(', '))
      : null;
  return h(
    'a',
    { class: 'hand-row', href: href('hand', hand.id), role },
    h(
      'span',
      { class: 'hr-main' },
      h('strong', null, `${place}Hand #${hand.hand_number}`),
      h('small', null, `${fmtWhen(hand.ended_at)} | ${fmtCompact(hand.small_blind)}/${fmtCompact(hand.big_blind)}${asset ? ` ${asset.symbol}` : ''} | Pot ${fmtCompact(hand.pot)}`),
    ),
    hand.board?.length ? h('span', { class: 'hr-board', 'aria-label': 'Board' }, hand.board.map((c) => card(c))) : h('span', { class: 'hr-board muted small' }, 'No board'),
    result,
    icon('chevron'),
  );
}

/**
 * `{ table | tournament | player, focus?, empty? }` -> `{ el, reload, destroy }`.
 * `focus` is a player id whose result each row shows instead of the winners.
 */
export function handList({ table, tournament, player, focus = player, empty = 'No hands yet.' }) {
  const list = h('div', { class: 'hand-list', role: 'list', 'aria-live': 'polite' });
  const more = h('div', { class: 'hand-more' });
  const el = h('div', { class: 'hands' }, list, more);
  let cursor = null;
  let generation = 0;
  let destroyed = false;

  const skeleton = () => Array.from({ length: 4 }, () => h('div', { class: 'hand-row sk-hand', 'aria-hidden': 'true' }, h('span', { class: 'hr-main' }, sk('line', 'w-50'), sk('line', 'w-70')), sk('box')));

  /** `silent`: refresh in place, without the placeholder (the list is already showing). */
  async function load(first, { silent = false } = {}) {
    const mine = ++generation;
    if (first && silent) {
      cursor = null;
    } else if (first) {
      cursor = null;
      render(list, skeleton());
      render(more);
    } else {
      render(more, h('button', { type: 'button', class: 'btn btn-ghost btn-block is-busy', disabled: true }, 'Show more'));
    }
    try {
      const page = await api.fetchHands({ table, tournament, player, before: cursor, limit: PAGE });
      if (destroyed || mine !== generation) return;
      cursor = page.next;
      const rows = page.hands.map((x) => handRow(x, focus, 'listitem'));
      if (first) render(list, rows.length ? rows : h('p', { class: 'hand-empty' }, empty));
      else list.append(...rows);
      render(more, cursor ? h('button', { type: 'button', class: 'btn btn-ghost btn-block', onclick: () => load(false) }, 'Show more') : null);
    } catch (error) {
      if (destroyed || mine !== generation) return;
      const retry = h('button', { type: 'button', class: 'btn btn-ghost btn-block', onclick: () => load(first) }, 'Try again');
      if (first) render(list, h('p', { class: 'hand-empty' }, errorText(error)));
      render(more, retry);
    }
  }

  load(true);
  return {
    el,
    reload: () => load(true, { silent: true }),
    destroy() {
      destroyed = true;
    },
  };
}
