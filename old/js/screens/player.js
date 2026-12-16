// A player's page: name, member since, hands played, the viewer's private
// note and the player's recent hands.

import { h, render } from '../core/dom.js';
import { assetLabel, fmtDateTime, fmtInt, fmtNumber, fmtPercent, shorten, tokenAmount } from '../core/format.js';
import { t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { loadPlayer } from '../core/players.js';
import { combineStats } from '../core/player-stats.js';
import { assetById } from '../core/store.js';
import { href } from '../core/router.js';
import { session } from '../core/session.js';
import { button } from '../ui/button.js';
import { avatar, cardTitle, emptyState, errorText, sk, skeleton } from '../ui/components.js';
import { handList, handSkeletons } from '../ui/hands.js';
import { noteEditor } from '../ui/notes.js';
import { infoTip } from '../ui/tooltip.js';

function contextName(segment) {
  const { table_id, tournament_id, table_number, asset, small_blind, big_blind, ante, dealt } = segment;
  const token = assetById(asset);
  const amount = n => tournament_id ? fmtInt(n) : tokenAmount(n, token) ?? fmtInt(n);
  const table = tournament_id ? `${t('nav.tournaments')} ${shorten(tournament_id)} · ${t('tournament.tableNumber', { table: table_number })}`
    : `${t('nav.cash')} ${shorten(table_id)}`;
  const stakes = `${amount(small_blind)}/${amount(big_blind)}${ante ? ` + ${amount(ante)} ${t('table.tag.ante')}` : ''}`;
  return `${table} · ${assetLabel(token) || asset} · ${stakes} · ${t('tournament.players')}: ${fmtInt(dealt)}`;
}

function playerStats({ stats, segments }) {
  function metric(label, definition, { count, sample_size, rate }) {
    const win = count === undefined;
    const value = rate === null ? '—' : win ? fmtNumber(rate, { maximumFractionDigits: 2, signDisplay: 'exceptZero' }) : fmtPercent(rate);
    return h(
      'div',
      { class: 'player-metric' },
      h('h3', null, label, infoTip({ text: definition, label: t('common.about', { topic: label }) })),
      h('div', { class: 'player-rate' }, h('strong', null, value), h('bdi', { dir: 'ltr' },
        win ? t('player.page.handsPlayed', { count: sample_size }) : `${fmtInt(count)} / ${fmtInt(sample_size)}`)),
    );
  }
  const board = h('div', { class: 'player-board' });
  function show(s) {
    render(board, h('h3', null, t('replay.street.preflop')),
      h('div', { class: 'player-metrics' },
        metric(t('player.stats.vpip'), t('player.stats.vpipInfo'), s.vpip),
        metric(t('player.stats.pfr'), t('player.stats.pfrInfo'), s.pfr),
        metric('3-Bet', t('player.stats.threeBetInfo'), s.three_bet),
        metric('ATS', t('player.stats.atsInfo'), s.ats),
        metric(t('player.stats.foldThreeBet'), t('player.stats.foldThreeBetInfo'), s.fold_to_three_bet)),
      h('h3', null, t('player.stats.postflop')),
      h('div', { class: 'player-metrics' },
        metric(t('player.stats.aggression'), t('player.stats.aggressionInfo'), s.aggression),
        metric('C-Bet', t('player.stats.cbetInfo'), s.flop_cbet),
        metric('WTSD', t('player.stats.wtsdInfo'), s.wtsd),
        metric('W$SD', t('player.stats.wsdInfo'), s.wsd),
        metric('BB/100', t('player.stats.bbInfo'), s.bb_per_100)));
  }
  const tables = h('div', { class: 'chips stats-tables', role: 'group', 'aria-label': t('lobby.fact.table') });
  function choose(group, index) {
    Array.from(group.children).forEach((button, i) => button.setAttribute('aria-pressed', String(i === index)));
  }
  function filter(size) {
    const matches = size ? segments.filter(s => s.dealt === size) : segments;
    const summary = size ? combineStats(matches) : stats;
    show(summary);
    render(tables, matches.length ? [null, ...matches].map((s, i) =>
      h('button', { type: 'button', class: 'chip', 'aria-pressed': String(!s),
        onclick() { choose(tables, i); show(s?.stats ?? summary); } },
      s ? contextName(s) : t('player.stats.all'))) : []);
  }
  const sizes = [0, ...Array.from(new Set(segments.map(s => s.dealt))).sort((a, b) => a - b)];
  const options = h('div', { class: 'chips stats-sizes', role: 'group', 'aria-label': t('tournament.players') },
    sizes.map((size, i) => h('button', { type: 'button', class: 'chip', 'aria-pressed': String(!i),
      onclick() { choose(options, i); filter(size); tables.scrollLeft = 0; } },
    size ? `${t('tournament.players')}: ${fmtInt(size)}` : t('lobby.format.any'))));
  filter(0);
  return h('section', { class: 'card player-scorecard' },
    cardTitle('speed', t('player.stats.title'), t('player.stats.info')),
    sizes.length > 1 ? [options, tables] : null, board);
}

export function loadingPlayer(own) {
  const section = (content) => h('section', { class: 'card' }, h('div', { class: 'sk-row sk-heading' }, sk('box'), sk('line', 'lg w-40')), content);
  const metrics = () => Array.from({ length: 5 }, () =>
    h('div', { class: 'player-metric' },
      sk('line', 'w-60'),
      h('div', { class: 'player-rate' }, sk('line', 'xl w-50'), sk('line', 'w-30')),
    ),
  );
  return skeleton(t('player.page.loading'), [
    h('section', { class: 'card identity' }, sk('circle', 'xl'), h('div', { class: 'sk-stack' }, sk('line', 'xl w-40'), sk('line', 'w-70'), sk('line', 'w-30')), own ? sk('btn') : null),
    section(h('div', { class: 'player-board' }, sk('btn'), sk('btn'), sk('line', 'w-30'), h('div', { class: 'player-metrics' }, metrics()), sk('line', 'w-30'), h('div', { class: 'player-metrics' }, metrics()))),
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
          player.stats ? playerStats(player) : null,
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
