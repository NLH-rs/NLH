// A player's page: name, member since, hands played, the viewer's private
// note and the player's recent hands.

import { h, render } from '../core/dom.js';
import { fmtDateTime, fmtInt, fmtPercent } from '../core/format.js';
import { t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { loadPlayer } from '../core/players.js';
import { href } from '../core/router.js';
import { session } from '../core/session.js';
import { button } from '../ui/button.js';
import { avatar, cardTitle, emptyState, errorText, sk, skeleton } from '../ui/components.js';
import { handList, handSkeletons } from '../ui/hands.js';
import { noteEditor } from '../ui/notes.js';

function playerStats(stats) {
  function metric(label, definition, { count, sample_size, rate }) {
    return h(
      'div',
      { class: 'player-metric' },
      h('h3', null, label),
      h('div', { class: 'player-rate' }, h('strong', null, rate === null ? '—' : fmtPercent(rate)), h('bdi', { dir: 'ltr' }, `${fmtInt(count)} / ${fmtInt(sample_size)}`)),
      h('p', { class: 'muted' }, definition),
    );
  }
  return h(
    'section',
    { class: 'card' },
    cardTitle('speed', t('player.stats.title'), t('player.stats.info')),
    h(
      'div',
      { class: 'player-metrics' },
      metric(t('player.stats.vpip'), t('player.stats.vpipInfo'), stats.vpip),
      metric(t('player.stats.pfr'), t('player.stats.pfrInfo'), stats.pfr),
      metric(t('player.stats.aggression'), t('player.stats.aggressionInfo'), stats.aggression),
    ),
  );
}

export function loadingPlayer(own) {
  const section = (content) => h('section', { class: 'card' }, h('div', { class: 'sk-row sk-heading' }, sk('box'), sk('line', 'lg w-40')), content);
  const metrics = Array.from({ length: 3 }, () =>
    h('div', { class: 'player-metric' },
      sk('line', 'w-60'),
      h('div', { class: 'player-rate' }, sk('line', 'xl w-50'), sk('line', 'w-30')),
      h('div', { class: 'sk-stack' }, sk('line'), sk('line', 'w-70')),
    ),
  );
  return skeleton(t('player.page.loading'), [
    h('section', { class: 'card identity' }, sk('circle', 'xl'), h('div', { class: 'sk-stack' }, sk('line', 'xl w-40'), sk('line', 'w-70'), sk('line', 'w-30')), own ? sk('btn') : null),
    section(h('div', { class: 'player-metrics' }, metrics)),
    own ? null : section(h('div', { class: 'note-sk' }, sk('box', 'note-sk-text'), sk('btn', 'note-sk-row'))),
    section(h('div', { class: 'hand-list' }, handSkeletons())),
  ], 'sk-player');
}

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
      document.documentElement.hasAttribute('data-club') ? loadingPlayer(route.id === session.id) :
        skeleton(t('player.page.loading'), [h('section', { class: 'card identity' }, sk('circle', 'xl'), h('div', { class: 'sk-stack' }, sk('line', 'xl w-50'), sk('line', 'w-60'))), h('section', { class: 'card' }, sk('line', 'lg w-30'), sk('box'), sk('btn'))]),
    );

    loadPlayer(route.id).then(
      (player) => {
        if (!alive) return;
        const own = player.id === session.id;
        note = own ? null : noteEditor({ player: player.id, name: player.name });
        list = handList({ player: player.id, empty: t('player.page.empty', { name: player.name }) });
        render(
          page,
          h(
            'section',
            { class: 'card identity' },
            avatar(player.name, player.id, 'xl'),
            h('div', null, h('h1', null, player.name), h('p', { class: 'muted' }, t('player.page.memberSince', { date: fmtDateTime(player.created_at) })), h('p', { class: 'muted' }, t('player.page.handsPlayed', { count: player.hands_played }))),
            own ? button({ label: t('player.page.openProfile'), icon: 'profile', variant: 'secondary', href: href('profile'), class: 'identity-action' }) : null,
          ),
          player.stats ? playerStats(player.stats) : null,
          note ? h('section', { class: 'card' }, cardTitle('note', t('player.page.noteTitle'), t('player.page.noteInfo')), note.el) : null,
          h('section', { class: 'card' }, cardTitle('history', t('player.page.recent')), list.el),
        );
        setMeta({ title: player.name, description: t('player.page.description', { name: player.name, date: fmtDateTime(player.created_at), count: player.hands_played }), path: route.canonical });
      },
      (error) => {
        if (!alive) return;
        const missing = error.status === 404;
        render(page, emptyState({ iconName: 'profile', title: t(missing ? 'player.page.notFound' : 'player.page.failed'), text: missing ? null : errorText(error), action: missing ? button({ label: t('common.backToLobby'), icon: 'cash', variant: 'primary', collapse: false, href: '/' }) : button({ label: t('common.tryAgain'), icon: 'refresh', variant: 'primary', collapse: false, onclick: open }) }));
        if (missing) setMeta({ title: t('player.page.notFound'), noindex: true });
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
