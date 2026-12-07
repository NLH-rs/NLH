import * as api from '../api.js';
import { h, link, render } from '../dom.js';
import { assetLabel, fmtDuration, fmtInt, fmtTime, tokenAmount } from '../format.js';
import { live } from '../live.js';
import { session } from '../session.js';
import { refreshAccount, store } from '../store.js';
import { fail } from '../toast.js';
import { badge, busy, emptyState } from '../views.js';

const PHASE_KIND = { registering: 'good', running: '', finished: 'muted', cancelled: 'muted' };

// Prize per place: floor(pool * share / total), remainder to first place. With
// fewer entrants than paid places only the first shares count.
function prizes(pool, bps, entrants) {
  const shares = bps.slice(0, Math.max(1, Math.min(bps.length, entrants)));
  const total = shares.reduce((sum, s) => sum + BigInt(s), 0n);
  const amounts = shares.map((s) => (BigInt(pool) * BigInt(s)) / total);
  amounts[0] += BigInt(pool) - amounts.reduce((sum, a) => sum + a, 0n);
  return amounts;
}

export function mountTournament(root, id) {
  let detail = null;
  const body = h('div', { class: 'stack' }, h('p', { class: 'muted' }, 'Loading…'));
  root.append(h('div', { class: 'table-head' }, link('#/lobby', '← Lobby', { class: 'back' })), body);

  const nameOf = (player) => detail.names[player] ?? 'Player';

  async function command(button, path) {
    await busy(button, async () => {
      try {
        detail = await api.post(`/v1/tournaments/${id}/${path}`);
        draw();
        refreshAccount().catch(() => {});
      } catch (error) {
        fail(error);
      }
    });
  }

  function commandButton(label, path, kind = '') {
    const button = h('button', { type: 'button', class: kind }, label);
    button.addEventListener('click', () => command(button, path));
    return button;
  }

  function draw() {
    const t = detail.tournament;
    const asset = store.asset(detail.asset);
    const c = t.config;
    const me = session.id;
    const entry = t.entrants.find((e) => e.player === me);
    const registering = t.phase === 'registering';
    const cost = c.entry_fee + c.fee;

    const controls = [];
    if (session.signedIn && registering) {
      controls.push(entry ? commandButton('Unregister', 'unregister', 'secondary') : commandButton(`Register for ${fmtInt(cost)} chips`, 'register'));
      if (detail.owner === me) {
        controls.push(commandButton('Start now', 'start', 'secondary'), commandButton('Cancel tournament', 'cancel', 'danger'));
      }
    } else if (!session.signedIn && registering) {
      controls.push(h('p', null, link('#/account', 'Sign in'), ' to register.'));
    }
    if (t.your_table !== null && t.phase === 'running') {
      controls.push(link(`#/tournament/${id}/table/${t.your_table}`, `Go to your table (${t.your_table})`, { class: 'button' }));
    }

    const token = tokenAmount(cost, asset);
    const summary = h(
      'section',
      { class: 'card-panel' },
      h('h1', null, detail.name, ' ', badge(t.phase, PHASE_KIND[t.phase])),
      h(
        'dl',
        { class: 'facts' },
        fact('Asset', asset ? assetLabel(asset) : detail.asset),
        fact('Entry', `${fmtInt(c.entry_fee)}${c.fee > 0 ? ` + ${fmtInt(c.fee)} fee` : ''} chips${token === null ? '' : ` (${token} ${asset.symbol})`}`),
        fact('Entrants', `${t.entrants.length} / ${c.max_entrants}${registering ? `, starts at ${c.max_entrants}${detail.owner ? ` or when the owner starts (min ${c.min_entrants})` : ''}` : ''}`),
        fact('Prize pool', `${fmtInt(t.prize_pool)} chips`),
        fact('Starting stack', fmtInt(c.starting_stack)),
        fact('Blind level', t.blind_level ? `${t.blind_level.level} (${fmtInt(t.blind_level.small_blind)}/${fmtInt(t.blind_level.big_blind)})` : `Level duration ${fmtDuration(c.level_secs)}`),
        t.next_level_at ? fact('Next level', h('span', { class: 'level-clock' })) : null,
        t.started_at ? fact('Started', fmtTime(t.started_at)) : null,
        t.phase === 'running' ? fact('Players left', `${t.alive}`) : null,
      ),
      h('div', { class: 'row' }, controls),
    );

    const places = prizes(t.prize_pool, c.payouts_bps, Math.max(1, t.entrants.length));
    const prizeList = h(
      'section',
      { class: 'card-panel' },
      h('h2', null, 'Prizes'),
      h('ol', { class: 'plain-list' }, places.map((amount, i) => h('li', null, `${ordinal(i + 1)}: ${fmtInt(amount)} chips`, h('small', { class: 'muted' }, ` ${c.payouts_bps[i] / 100}%`)))),
    );

    const blinds = h(
      'section',
      { class: 'card-panel' },
      h('h2', null, 'Blind schedule'),
      h('ol', { class: 'plain-list' }, c.blinds.map(([s, b], i) => h('li', { class: t.blind_level?.level === i + 1 ? 'current' : '' }, `Level ${i + 1}: ${fmtInt(s)}/${fmtInt(b)}`))),
    );

    const standings = t.standings.length > 0 ? h('section', { class: 'card-panel' }, h('h2', null, 'Results'), h('ol', { class: 'plain-list' }, t.standings.map((s) => h('li', null, `${ordinal(s.place)} ${nameOf(s.player)}`, s.prize > 0 ? ` – ${fmtInt(s.prize)} chips` : '')))) : null;

    const alive = t.entrants.filter((e) => e.place === null);
    const entrants = h(
      'section',
      { class: 'card-panel' },
      h('h2', null, registering ? 'Registered' : 'Players'),
      alive.length === 0
        ? emptyState('Nobody has registered yet.')
        : h(
            'div',
            { class: 'table-wrap' },
            h(
              'table',
              null,
              h('thead', null, h('tr', null, h('th', { scope: 'col' }, 'Player'), registering ? null : [h('th', { scope: 'col' }, 'Table'), h('th', { scope: 'col' }, 'Stack')])),
              h('tbody', null, [...alive].sort((a, b) => b.stack - a.stack).map((e) => h('tr', null, h('th', { scope: 'row' }, nameOf(e.player), e.player === me ? ' (you)' : ''), registering ? null : [h('td', null, e.table === null ? '—' : link(`#/tournament/${id}/table/${e.table}`, `${e.table}`)), h('td', null, fmtInt(e.stack))]))),
            ),
          ),
    );

    const tables = t.tables.length > 0 ? h('section', { class: 'card-panel' }, h('h2', null, 'Tables'), h('ul', { class: 'plain-list' }, t.tables.map((tb) => h('li', null, link(`#/tournament/${id}/table/${tb.id}`, `Table ${tb.id}`), ` · ${tb.players} players${tb.hand_live ? ' · hand in progress' : ''}`)))) : null;

    render(body, summary, h('div', { class: 'grid-2' }, h('div', { class: 'stack' }, entrants, tables, standings), h('div', { class: 'stack' }, prizeList, blinds)));
    tick();
  }

  function tick() {
    const clock = body.querySelector('.level-clock');
    if (clock && detail?.tournament.next_level_at) clock.textContent = fmtDuration((detail.tournament.next_level_at - Date.now()) / 1000);
  }
  const timer = setInterval(tick, 1000);

  const off = live.subscribe(`tournament:${id}`, {
    onData(next) {
      detail = next;
      draw();
    },
    poll: () => api.fetchTournament(id),
    onGone() {
      fail(new Error('This tournament is no longer available.'));
      location.hash = '#/lobby';
    },
  });
  return {
    destroy() {
      off();
      clearInterval(timer);
    },
  };
}

function fact(label, value) {
  return h('div', null, h('dt', null, label), h('dd', null, value));
}

function ordinal(n) {
  const rest = n % 100;
  if (rest >= 11 && rest <= 13) return `${n}th`;
  return `${n}${['th', 'st', 'nd', 'rd'][n % 10 > 3 ? 0 : n % 10]}`;
}
