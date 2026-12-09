// The inline player pane: opened by tapping a seat's name at a table or in a
// replay. Who the player is (name, AI badge, their seat here), two facts
// (hands played, member since), a link to their page and the viewer's
// private note. Not a modal: the table stays live beside it.

import { h, render } from '../core/dom.js';
import { fmtDateTime, fmtInt, fmtMonth } from '../core/format.js';
import { loadPlayer } from '../core/players.js';
import { href } from '../core/router.js';
import { session } from '../core/session.js';
import { avatar, errorText, sk } from './components.js';
import { icon } from './icons.js';
import { noteEditor } from './notes.js';

/**
 * `{ id, name, agent?, seat? }` -> `{ el, destroy }`. `seat` is a short line
 * about the player's seat at the open table, such as "390 chips".
 */
export function playerPanel({ id, name, agent = false, seat = null }) {
  const me = id === session.id;
  const hands = h('dd', null, sk('line', 'w-40'));
  const since = h('dd', null, sk('line', 'w-60'));
  const stats = h('dl', { class: 'pp-stats' }, h('div', { class: 'pp-stat' }, h('dt', null, 'Hands played'), hands), h('div', { class: 'pp-stat' }, h('dt', null, 'Member since'), since));
  const note = me ? null : noteEditor({ player: id, name });
  const root = h(
    'div',
    { class: 'player-panel' },
    h(
      'div',
      { class: 'pp-head' },
      avatar(name, id, 'xl'),
      h(
        'div',
        { class: 'pp-who' },
        h('h3', null, name),
        h(
          'p',
          { class: 'pp-tags' },
          agent ? h('abbr', { class: 'seat-ai', title: 'Played by an AI agent' }, 'AI') : null,
          me ? h('span', { class: 'pp-you' }, 'You') : null,
          seat ? h('span', null, seat) : null,
        ),
      ),
      h('a', { class: 'icon-btn pp-open', href: href('player', id), target: '_blank', rel: 'noopener', 'aria-label': `Open ${name}'s page`, title: 'Open player page' }, icon('external')),
    ),
    stats,
    note ? h('section', { class: 'pp-note', 'aria-label': 'Private note' }, note.el) : h('p', { class: 'note-hint' }, icon('info'), h('span', null, 'This is you. ', h('a', { href: '/profile' }, 'Your profile'))),
  );
  let alive = true;
  loadPlayer(id).then(
    (player) => {
      if (!alive) return;
      render(hands, fmtInt(player.hands_played));
      render(since, h('time', { datetime: new Date(player.created_at).toISOString(), title: fmtDateTime(player.created_at) }, fmtMonth(player.created_at)));
    },
    (error) => alive && stats.replaceWith(h('p', { class: 'muted small', role: 'alert' }, errorText(error))),
  );
  return {
    el: root,
    destroy() {
      alive = false;
      note?.destroy();
    },
  };
}
