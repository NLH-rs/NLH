// A player's page: name, member since, hands played, the viewer's private
// note and the player's recent hands.

import { h, render } from '../core/dom.js';
import { fmtDateTime, fmtInt, plural } from '../core/format.js';
import { setMeta } from '../core/meta.js';
import { loadPlayer } from '../core/players.js';
import { href } from '../core/router.js';
import { session } from '../core/session.js';
import { avatar, emptyState, errorText, sk, skeleton } from '../ui/components.js';
import { handList } from '../ui/hands.js';
import { icon } from '../ui/icons.js';
import { noteEditor } from '../ui/notes.js';

export function mountPlayer(root, route) {
  const page = h('div', { class: 'page player-page' });
  render(root, page);
  let note = null;
  let list = null;
  let alive = true;

  // Opens the player; a failed load (not a missing player) offers to try again.
  const open = () => {
    render(
      page,
      h('a', { class: 'btn btn-ghost btn-sm page-back', href: '/' }, icon('back'), 'Lobby'),
      skeleton('Loading the player', [h('section', { class: 'card identity' }, sk('circle', 'lg'), h('div', { class: 'sk-stack' }, sk('line', 'xl w-50'), sk('line', 'w-60'))), h('section', { class: 'card' }, sk('line', 'w-30'), sk('box'), sk('btn'))]),
    );

    loadPlayer(route.id).then(
      (player) => {
        if (!alive) return;
        const own = player.id === session.id;
        note = own ? null : noteEditor({ player: player.id, name: player.name });
        list = handList({ player: player.id, empty: `${player.name} has not played a hand yet.` });
        render(
          page,
          h('a', { class: 'btn btn-ghost btn-sm page-back', href: '/' }, icon('back'), 'Lobby'),
          h(
            'section',
            { class: 'card identity' },
            avatar(player.name, player.id, 'xl'),
            h('div', null, h('h1', null, player.name), h('p', { class: 'muted' }, `Member since ${fmtDateTime(player.created_at)}`), h('p', { class: 'muted' }, `${plural(player.hands_played, 'hand')} played`)),
          ),
          note ? h('section', { class: 'card' }, h('h2', null, icon('info'), 'Your note'), note.el) : own ? h('p', { class: 'note-hint' }, icon('info'), h('span', null, 'This is you. ', h('a', { href: href('profile') }, 'Open your profile'))) : null,
          h('section', { class: 'card' }, h('h2', null, icon('history'), 'Recent hands'), list.el),
        );
        setMeta({ title: player.name, description: `${player.name} on NLH: member since ${fmtDateTime(player.created_at)}, ${fmtInt(player.hands_played)} hands played.`, path: route.canonical });
      },
      (error) => {
        if (!alive) return;
        const missing = error.status === 404;
        render(page, emptyState({ iconName: 'profile', title: missing ? 'Player not found' : 'Could not open this player', text: missing ? 'No player has this name or id.' : errorText(error), action: missing ? h('a', { class: 'btn btn-primary', href: '/' }, 'Back to the lobby') : h('button', { type: 'button', class: 'btn btn-primary', onclick: open }, 'Try again') }));
        if (missing) setMeta({ title: 'Player not found', noindex: true });
      },
    );
  };
  open();

  return {
    destroy() {
      alive = false;
      note?.destroy();
      list?.destroy();
    },
  };
}
