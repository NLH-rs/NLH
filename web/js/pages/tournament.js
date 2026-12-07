import * as api from '../api.js';
import { h, link, render } from '../dom.js';
import { assetLabel, fmtDuration, fmtInt, fmtTime, tokenAmount } from '../format.js';
import { live } from '../live.js';
import { session } from '../session.js';
import { refreshAccount, store } from '../store.js';
import { fail } from '../toast.js';
import { avatar, confirmSheet, icon, segmented } from '../ui.js';
import { badge, busy, fact } from '../views.js';
import { assetAvatar } from './lobby.js';

const PHASE_KIND = { registering: 'good', running: 'accent' };
const TABS = [
  { key: 'players', label: 'Players' },
  { key: 'prizes', label: 'Prizes' },
  { key: 'blinds', label: 'Blinds' },
];

// Prize per place: floor(pool * share / total), remainder to first place. With
// fewer entrants than paid places only the first shares count.
function prizes(pool, bps, entrants) {
  const shares = bps.slice(0, Math.max(1, Math.min(bps.length, entrants)));
  const total = shares.reduce((sum, s) => sum + BigInt(s), 0n);
  const amounts = shares.map((s) => (BigInt(pool) * BigInt(s)) / total);
  amounts[0] += BigInt(pool) - amounts.reduce((sum, a) => sum + a, 0n);
  return amounts;
}

function ordinal(n) {
  const rest = n % 100;
  if (rest >= 11 && rest <= 13) return `${n}th`;
  return `${n}${['th', 'st', 'nd', 'rd'][n % 10 > 3 ? 0 : n % 10]}`;
}

export function mountTournament(root, id) {
  let detail = null;
  let tab = 'players';
  let wasSeated = null;
  const head = h('div', { class: 'page-head' }, h('div', { class: 'row nowrap' }, h('a', { class: 'button icon ghost', href: '#/tournaments', 'aria-label': 'Back' }, icon('back')), h('h1', { class: 'grow' }, 'Tournament')));
  const body = h('div', { class: 'page-body' }, h('p', { class: 'muted' }, 'Loading…'));
  root.append(h('div', { class: 'page' }, head, body));
  const nameOf = (player) => detail.names[player] ?? 'Player';

  async function command(button, path, confirmText) {
    if (confirmText && !(await confirmSheet(confirmText.title, confirmText.text, confirmText.ok, confirmText.kind ?? ''))) return;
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

  function commandButton(label, path, kind = '', confirmText = null) {
    const button = h('button', { type: 'button', class: kind }, label);
    button.addEventListener('click', () => command(button, path, confirmText));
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
    const token = tokenAmount(cost, asset);

    // Follow the player to the table as soon as the tournament seats them.
    const seated = t.phase === 'running' && t.your_table !== null;
    if (wasSeated === false && seated) {
      location.hash = `#/tournament/${id}/table/${t.your_table}`;
      return;
    }
    wasSeated = seated;

    const controls = [];
    if (session.signedIn && registering) {
      controls.push(
        entry
          ? commandButton('Unregister', 'unregister', 'ghost')
          : commandButton(`Register · ${fmtInt(cost)}`, 'register', '', {
              title: 'Register?',
              text: `${fmtInt(c.entry_fee)} chips go to the prize pool${c.fee ? ` and ${fmtInt(c.fee)} is the fee` : ''}${token ? ` (${token} ${asset.symbol} in total)` : ''}. You can unregister until it starts.`,
              ok: 'Register',
            }),
      );
      if (detail.owner === me) controls.push(commandButton('Start now', 'start', 'ghost'), commandButton('Cancel', 'cancel', 'danger', { title: 'Cancel the tournament?', text: 'Everyone is refunded.', ok: 'Cancel tournament', kind: 'danger' }));
    } else if (!session.signedIn && registering) {
      controls.push(link('#/account', 'Sign in to register', { class: 'button' }));
    }
    if (seated) controls.push(link(`#/tournament/${id}/table/${t.your_table}`, 'Go to your table', { class: 'button' }));

    render(
      head,
      h(
        'div',
        { class: 'row nowrap' },
        h('a', { class: 'button icon ghost', href: '#/tournaments', 'aria-label': 'Back' }, icon('back')),
        assetAvatar(asset, detail.asset),
        h('div', { class: 'grow' }, h('h1', null, detail.name), h('p', { class: 'muted' }, assetLabel(asset))),
        badge(t.phase, PHASE_KIND[t.phase] ?? ''),
      ),
    );

    const summary = h(
      'section',
      { class: 'panel' },
      h(
        'dl',
        { class: 'facts' },
        fact('Entry', `${fmtInt(c.entry_fee)}${c.fee > 0 ? ` + ${fmtInt(c.fee)}` : ''}`),
        fact('Players', `${t.entrants.length}/${c.max_entrants}`),
        fact('Prize pool', fmtInt(t.prize_pool)),
        fact('Starting stack', fmtInt(c.starting_stack)),
        fact('Level', t.blind_level ? `${t.blind_level.level}: ${fmtInt(t.blind_level.small_blind)}/${fmtInt(t.blind_level.big_blind)}` : `${fmtDuration(c.level_secs)} each`),
        t.next_level_at ? fact('Next level', h('span', { class: 'level-clock num' })) : null,
        t.phase === 'running' ? fact('Left', `${t.alive}`) : null,
        t.started_at ? fact('Started', fmtTime(t.started_at)) : null,
      ),
      registering ? h('p', { class: 'muted' }, `Starts when ${c.max_entrants} players have registered${detail.owner ? ` or when the owner starts it (at least ${c.min_entrants})` : ''}.`) : null,
      controls.length ? h('div', { class: 'row' }, controls) : null,
    );

    let content;
    if (tab === 'players') {
      const alive = [...t.entrants.filter((e) => e.place === null)].sort((a, b) => b.stack - a.stack);
      const rows = alive.map((e) =>
        h(
          'div',
          { class: 'list-row' },
          avatar(nameOf(e.player), e.player),
          h('span', { class: 'main' }, h('span', { class: 'title' }, nameOf(e.player), e.player === me ? ' (you)' : ''), h('span', { class: 'sub' }, e.table === null ? 'not seated' : `table ${e.table + 1}`)),
          h('span', { class: 'side num' }, registering ? '' : fmtInt(e.stack)),
          e.table !== null ? link(`#/tournament/${id}/table/${e.table}`, 'Watch', { class: 'button small ghost' }) : null,
        ),
      );
      const out = t.standings.map((s) => h('div', { class: 'list-row' }, h('span', { class: 'badge' }, ordinal(s.place)), h('span', { class: 'main' }, h('span', { class: 'title' }, nameOf(s.player))), h('span', { class: 'side num' }, s.prize > 0 ? `+${fmtInt(s.prize)}` : '')));
      content = h('section', { class: 'panel stack history' }, rows.length ? rows : out.length ? null : h('p', { class: 'muted' }, 'Nobody has registered yet.'), out.length ? [h('h3', null, 'Results'), out] : null);
    } else if (tab === 'prizes') {
      const places = prizes(t.prize_pool, c.payouts_bps, Math.max(1, t.entrants.length));
      content = h('section', { class: 'panel stack history' }, places.map((amount, i) => h('div', { class: 'list-row' }, h('span', { class: 'badge accent' }, ordinal(i + 1)), h('span', { class: 'main num' }, `${fmtInt(amount)} chips`), h('span', { class: 'side muted' }, `${c.payouts_bps[i] / 100}%`))));
    } else {
      content = h('section', { class: 'panel stack history' }, c.blinds.map(([s, b], i) => h('div', { class: `list-row${t.blind_level?.level === i + 1 ? ' current' : ''}` }, h('span', { class: 'badge' }, `L${i + 1}`), h('span', { class: 'main num' }, `${fmtInt(s)}/${fmtInt(b)}`), t.blind_level?.level === i + 1 ? badge('now', 'good') : null)));
    }
    render(body, h('div', { class: 'stack' }, summary, segmented(TABS, tab, (key) => ((tab = key), draw()), 'Details'), content));
    tick();
  }

  function tick() {
    const clock = body.querySelector('.level-clock');
    if (clock && detail?.tournament.next_level_at) clock.textContent = fmtDuration((detail.tournament.next_level_at - api.serverNow()) / 1000);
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
      location.hash = '#/tournaments';
    },
  });
  return {
    destroy() {
      off();
      clearInterval(timer);
    },
  };
}
