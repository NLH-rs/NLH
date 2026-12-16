// The inline player pane: opened by tapping a seat's name at a table or in a
// replay. Who the player is (name, AI badge, their seat here), two facts
// (hands played, member since), a link to their page and the viewer's
// private note. Not a modal: the table stays live beside it.

import { h, render } from '../core/dom.js';
import { fmtDateTime, fmtInt, fmtMonth } from '../core/format.js';
import { t } from '../core/i18n.js';
import { loadPlayer } from '../core/players.js';
import { href } from '../core/router.js';
import { session } from '../core/session.js';
import { button } from './button.js';
import { avatar, errorText, sk } from './components.js';
import { icon } from './icons.js';
import { noteEditor } from './notes.js';

/**
 * `{ id, name, agent?, seat? }` -> `{ el, destroy }`. `seat` is a short line
 * about the player's seat at the open table, such as "Stack 390". Compact: the
 * player (avatar, name, tags, a link to their page), two facts in one line,
 * then the viewer's note.
 */
export function playerPanel({ id, name, agent = false, seat = null }) {
  const me = id === session.id;
  const hands = h('span', { class: 'pp-fact-value' }, sk('line', 'w-60'));
  const since = h('span', { class: 'pp-fact-value' }, sk('line', 'w-60'));
  const fact = (iconName, label, value) => h('li', { class: 'pp-fact', 'aria-label': label, 'data-tip': label }, icon(iconName), value);
  const stats = h('ul', { class: 'pp-stats', role: 'list' }, fact('cards', t('player.handsPlayed'), hands), fact('clock', t('player.memberSince'), since));
  const note = me ? null : noteEditor({ player: id, name });
  const root = h(
    'div',
    { class: 'player-panel' },
    h(
      'div',
      { class: 'pp-head' },
      avatar(name, id, 'lg'),
      h(
        'div',
        { class: 'pp-who' },
        h('h3', null, name),
        h(
          'p',
          { class: 'pp-tags' },
          agent ? h('abbr', { class: 'seat-ai', title: t('player.aiTitle') }, t('player.ai')) : null,
          me ? h('span', { class: 'pp-you' }, t('common.you')) : null,
          seat ? h('span', null, seat) : null,
        ),
      ),
      button({ href: me ? '/profile' : href('player', id), target: me ? null : '_blank', rel: me ? null : 'noopener', label: me ? t('player.yourProfile') : t('player.openPage', { name }), icon: me ? 'profile' : 'external', iconOnly: true, variant: 'secondary', size: 'sm' }),
    ),
    stats,
    note ? h('section', { class: 'pp-note', 'aria-label': t('note.private') }, note.el) : null,
  );
  let alive = true;
  loadPlayer(id).then(
    (player) => {
      if (!alive) return;
      render(hands, fmtInt(player.hands_played));
      render(since, h('time', { datetime: new Date(player.created_at).toISOString(), title: fmtDateTime(player.created_at) }, fmtMonth(player.created_at)));
    },
    (error) => alive && stats.replaceWith(h('p', { class: 'msg', 'data-kind': 'error', role: 'alert' }, errorText(error))),
  );
  return {
    el: root,
    destroy() {
      alive = false;
      note?.destroy();
    },
  };
}
