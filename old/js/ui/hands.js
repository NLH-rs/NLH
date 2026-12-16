// A page-by-page list of finished hands (GET /v1/hands), newest first, each a
// link to its replay. Filter by `table`, `tournament` or `player`. The
// server's `next` cursor pages it, so a long history costs one request per
// screenful.

import * as api from '../core/api.js';
import { h, render } from '../core/dom.js';
import { fmtCompact, fmtList, fmtWhen } from '../core/format.js';
import { t } from '../core/i18n.js';
import { href } from '../core/router.js';
import { assetById } from '../core/store.js';
import { card } from '../poker/cards.js';
import { button } from './button.js';
import { emptyState, errorText, sk } from './components.js';
import { icon } from './icons.js';

const PAGE = 20;

export function handSkeletons() {
  return Array.from({ length: 4 }, (_, i) =>
    h(
      'div',
      { class: 'hand-row sk-history', 'aria-hidden': 'true' },
      h('span', { class: 'hr-main' }, sk('line', i % 2 ? 'w-40' : 'w-50'), sk('line', 'w-80')),
      h('span', { class: 'hr-board' }, Array.from({ length: 5 }, () => sk('box'))),
      sk('line', 'hr-result'),
      sk('box', 'sk-chevron'),
    ),
  );
}

export function handRow(hand, focus, role) {
  const asset = assetById(hand.asset);
  const winners = hand.winners ?? [];
  const mine = focus ? winners.find((w) => w.player === focus) : null;
  const played = focus ? hand.players.some((p) => p.player === focus) : false;
  const blinds = `${fmtCompact(hand.small_blind)}/${fmtCompact(hand.big_blind)}${asset ? ` ${asset.symbol}` : ''}`;
  const result = focus
    ? mine
      ? h('span', { class: 'hr-result won' }, `+${fmtCompact(mine.amount)}`)
      : played
        ? h('span', { class: 'hr-result' }, t('hands.noWin'))
        : null
    : winners.length
      ? h('span', { class: 'hr-result won' }, fmtList(winners.map((w) => `${w.name} +${fmtCompact(w.amount)}`)))
      : null;
  return h(
    'a',
    { class: 'hand-row', href: href('hand', hand.id), role },
    h(
      'span',
      { class: 'hr-main' },
      h('strong', null, hand.tournament ? t('hands.numberAtTable', { table: hand.table_number + 1, number: String(hand.hand_number) }) : t('hands.number', { number: String(hand.hand_number) })),
      h('small', null, t('hands.detail', { when: fmtWhen(hand.ended_at), blinds, pot: fmtCompact(hand.pot) })),
    ),
    h('span', { class: 'hr-board', 'aria-label': t('hands.board') }, hand.board?.length ? hand.board.map((c) => card(c)) : null),
    result,
    icon('chevron'),
  );
}

/**
 * `{ table | tournament | player, focus?, empty? }` -> `{ el, reload, destroy }`.
 * `focus` is a player id whose result each row shows instead of the winners.
 */
export function handList({ table, tournament, player, focus = player, empty = t('hands.empty') }) {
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
      render(list, document.documentElement.hasAttribute('data-club') ? handSkeletons() : skeleton());
      render(more);
    } else {
      render(more, button({ label: t('hands.showMore'), icon: 'down', variant: 'secondary', block: true, class: 'is-busy', disabled: true }));
    }
    try {
      const page = await api.fetchHands({ table, tournament, player, before: cursor, limit: PAGE });
      if (destroyed || mine !== generation) return;
      cursor = page.next;
      const rows = page.hands.map((x) => handRow(x, focus, 'listitem'));
      if (first) render(list, rows.length ? rows : emptyState({ iconName: 'history', title: empty }));
      else list.append(...rows);
      render(more, cursor ? button({ label: t('hands.showMore'), icon: 'down', variant: 'secondary', block: true, onclick: () => load(false) }) : null);
    } catch (error) {
      if (destroyed || mine !== generation) return;
      const retry = button({ label: t('common.tryAgain'), icon: 'refresh', variant: 'primary', block: true, onclick: () => load(first) });
      if (first) render(list, emptyState({ iconName: 'warning', title: t('hands.loadFailed'), text: errorText(error) }));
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
