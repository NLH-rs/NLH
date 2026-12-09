// The inline player pane: opened by tapping a seat's name at a table or in a
// replay. Name, member-since and hands played, a link to the player's page and
// the viewer's private note. Not a modal: the table stays live beside it.

import { h, render } from '../core/dom.js';
import { fmtDateTime, fmtInt } from '../core/format.js';
import { loadPlayer } from '../core/players.js';
import { href } from '../core/router.js';
import { session } from '../core/session.js';
import { avatar, errorText, sk } from './components.js';
import { icon } from './icons.js';
import { noteEditor } from './notes.js';

/** `{ id, name }` -> `{ el, destroy }`. */
export function playerPanel({ id, name }) {
  const facts = h('p', { class: 'pp-facts' }, sk('line', 'w-60'));
  const note = id === session.id ? null : noteEditor({ player: id, name });
  const root = h(
    'div',
    { class: 'player-panel' },
    h('div', { class: 'pp-head' }, avatar(name, id, 'xl'), h('div', null, h('h3', null, name), facts)),
    h('a', { class: 'btn btn-ghost btn-sm pp-open', href: href('player', id), target: '_blank', rel: 'noopener' }, icon('profile'), 'Open player page'),
    note ? note.el : h('p', { class: 'note-hint' }, icon('info'), h('span', null, 'This is you. ', h('a', { href: '/profile' }, 'Your profile'))),
  );
  let alive = true;
  loadPlayer(id).then(
    (player) => alive && render(facts, `Member since ${fmtDateTime(player.created_at)} | ${fmtInt(player.hands_played)} hands played`),
    (error) => alive && render(facts, errorText(error)),
  );
  return {
    el: root,
    destroy() {
      alive = false;
      note?.destroy();
    },
  };
}
