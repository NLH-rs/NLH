// A player's page: name, member since, hands played, the viewer's private
// note and the player's recent hands.

import { h, render } from '../core/dom.js';
import { assetLabel, fmtDateTime, fmtInt, fmtNumber, fmtPercent, shorten, tokenAmount } from '../core/format.js';
import { t } from '../core/i18n.js';
import { setMeta } from '../core/meta.js';
import { loadPlayer } from '../core/players.js';
import { combineStats, segmentHands, tableSizes } from '../core/player-stats.js';
import { assetById } from '../core/store.js';
import { href } from '../core/router.js';
import { session } from '../core/session.js';
import { button } from '../ui/button.js';
import { avatar, cardTitle, emptyState, errorText, sk, skeleton } from '../ui/components.js';
import { handList, handSkeletons } from '../ui/hands.js';
import { icon } from '../ui/icons.js';
import { notePopup } from '../ui/notes.js';
import { infoTip } from '../ui/tooltip.js';

// A table in the breakdown: what it is, then its token and stakes.
function tableParts(segment) {
  const { table_id, tournament_id, table_number, asset, small_blind, big_blind, ante } = segment;
  const token = assetById(asset);
  const amount = n => tournament_id ? fmtInt(n) : tokenAmount(n, token) ?? fmtInt(n);
  const title = tournament_id ? `${t('nav.tournaments')} ${shorten(tournament_id)} · ${t('tournament.tableNumber', { table: table_number })}`
    : `${t('nav.cash')} ${shorten(table_id)}`;
  const stakes = `${amount(small_blind)}/${amount(big_blind)}${ante ? ` + ${amount(ante)} ${t('table.tag.ante')}` : ''}`;
  return { title, detail: `${assetLabel(token) || asset} · ${stakes}` };
}

function playerStats({ stats, segments }) {
  function metric(label, definition, { count, sample_size, rate }) {
    const win = count === undefined;
    const value = rate === null ? '—' : win ? fmtNumber(rate, { maximumFractionDigits: 2, signDisplay: 'exceptZero' }) : fmtPercent(rate);
    return h(
      'div',
      { class: 'player-metric', vars: win || rate === null ? null : { rate: `${rate * 100}%` } },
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
  const sizes = tableSizes(segments);
  const hands = x => t('player.page.handsPlayed', { count: x.bb_per_100.sample_size });
  let size = 0;
  let chosen = null; // the table picked from the breakdown, if any
  const scope = h('p', { class: 'stats-scope' });
  const current = () => chosen ? chosen.stats : size ? combineStats(segments.filter(s => s.dealt === size)) : stats;
  const sizeLabel = n => t('player.stats.players', { count: n });
  const tableCount = n => t('player.stats.tables', { count: n });

  const sizeItems = [{ key: 0, label: t('lobby.format.any'), tables: segments.length }, ...sizes.map(x => ({ key: x.size, label: sizeLabel(x.size), tables: x.tables }))];
  const sizeChips = h('div', { class: 'chips stats-sizes', role: 'radiogroup', 'aria-label': t('tournament.players') },
    sizeItems.map(item => h('button', { type: 'button', class: 'chip', role: 'radio', 'data-size': item.key, 'aria-label': `${item.label}: ${tableCount(item.tables)}`,
      onclick() { size = item.key; chosen = null; update(); } },
    h('span', { class: 'chip-label' }, item.label), h('span', { class: 'chip-count' }, fmtInt(item.tables)))));

  const list = h('ul', { class: 'stats-table-list' });
  const summaryText = h('span', { class: 'stats-picked' });
  const breakdown = h('details', { class: 'stats-tables' },
    h('summary', null, icon('layers'), h('span', { class: 'stats-summary-label' }, t('player.stats.byTable')), summaryText, icon('down')), list);

  function row(segment, label, detail, count) {
    return h('li', null, h('button', { type: 'button', class: 'stats-table', 'aria-pressed': 'false',
      onclick() { chosen = segment; update(); } },
    h('span', { class: 'stats-table-name' }, h('strong', null, label), h('small', null, detail)),
    h('span', { class: 'stats-table-hands' }, fmtInt(count))));
  }
  function update() {
    const matches = size ? segments.filter(s => s.dealt === size) : segments;
    for (const b of sizeChips.children) b.setAttribute('aria-checked', String(Number(b.dataset.size) === size));
    render(list, [row(null, size ? sizeLabel(size) : t('player.stats.all'), tableCount(matches.length), matches.reduce((n, s) => n + segmentHands(s), 0)),
      ...matches.map(s => { const { title, detail } = tableParts(s); return row(s, title, `${detail} · ${sizeLabel(s.dealt)}`, segmentHands(s)); })]);
    Array.from(list.querySelectorAll('.stats-table')).forEach((b, i) => b.setAttribute('aria-pressed', String(chosen ? matches[i - 1] === chosen : i === 0)));
    const name = chosen ? tableParts(chosen).title : size ? sizeLabel(size) : t('player.stats.all');
    summaryText.textContent = name;
    const summary = current();
    render(scope, h('b', null, name), ' · ', h('span', null, hands(summary)));
    show(summary);
  }
  update();
  return h('section', { class: 'card player-scorecard' },
    cardTitle('speed', t('player.stats.title'), t('player.stats.info')),
    segments.length > 1 ? h('div', { class: 'stats-controls' }, sizes.length > 1 ? sizeChips : null, breakdown) : null,
    scope, board);
}

// Same blocks, classes and sizes as the loaded page, so nothing moves when it arrives.
export function loadingPlayer(own) {
  const section = (content, className = '') => h('section', { class: `card ${className}`.trim() }, h('div', { class: 'sk-row sk-heading' }, sk('box'), sk('line', 'lg w-40')), content);
  const metrics = () => Array.from({ length: 5 }, () =>
    h('div', { class: 'player-metric' },
      sk('line', 'w-60'),
      h('div', { class: 'player-rate' }, sk('line', 'xl w-50'), sk('line', 'w-30')),
    ),
  );
  return skeleton(t('player.page.loading'), [
    h('section', { class: 'card identity' }, sk('circle', 'xl'),
      h('div', { class: 'sk-stack' }, sk('line', 'xl w-40'), sk('line', 'w-70'), sk('line', 'w-30'), own ? null : sk('btn', 'note-pill-bone')),
      own ? sk('btn') : null),
    section([
      h('div', { class: 'stats-controls' }, h('div', { class: 'chips stats-sizes' }, Array.from({ length: 4 }, () => sk('pill', 'stats-chip-sk'))), sk('btn', 'stats-summary-sk')),
      h('p', { class: 'stats-scope' }, sk('line', 'w-50')),
      h('div', { class: 'player-board' }, sk('line', 'w-30'), h('div', { class: 'player-metrics' }, metrics()), sk('line', 'w-30'), h('div', { class: 'player-metrics' }, metrics())),
    ], 'player-scorecard'),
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
    render(page, loadingPlayer(route.id === session.id));

    loadPlayer(route.id).then(
      (player) => {
        if (!alive) return;
        const own = player.id === session.id;
        note = own ? null : notePopup({ player: player.id, name: player.name });
        list = handList({ player: player.id, empty: t('player.page.empty', { name: player.name }) });
        render(
          page,
          h(
            'section',
            { class: 'card identity' },
            avatar(player.name, player.id, 'xl'),
            h('div', null, h('h1', { dir: 'auto' }, player.name), h('p', { class: 'muted' }, t('player.page.memberSince', { date: fmtDateTime(player.created_at) })), h('p', { class: 'sample-size' }, t('player.page.handsPlayed', { count: player.hands_played })), note?.el),
            own ? button({ label: t('player.page.openProfile'), icon: 'profile', variant: 'secondary', href: href('profile'), class: 'identity-action' }) : null,
          ),
          player.stats ? playerStats(player) : null,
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
