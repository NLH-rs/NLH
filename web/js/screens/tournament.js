// One tournament: status, registration, structure, payouts, players and
// tables. Registration happens in place. A registered player is taken to
// their table the moment the tournament starts.

import * as api from '../core/api.js';
import { h, keyed, render } from '../core/dom.js';
import { assetLabel, fmtClock, fmtInt, fmtSpan, money, plural } from '../core/format.js';
import { go, href } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { account, assetById, refreshAccount, tournamentFeed } from '../core/store.js';
import { handList } from '../ui/hands.js';
import { setMeta } from '../core/meta.js';
import { avatar, busy, confirmButton, emptyState, everySecond, segmented, sk, skeleton, skRow, tokenMark, VirtualList } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';

/** Back to the tournament lobby: a small labelled button, the same on every tournament page. */
const backLink = () => h('a', { class: 'btn btn-ghost btn-sm page-back', href: '/tournaments' }, icon('back'), 'All tournaments');

const PHASES = { registering: 'Registering', running: 'Running', finished: 'Finished', cancelled: 'Cancelled' };

export function mountTournament(root, route) {
  const id = route.id;
  const feed = tournamentFeed(id);
  let data = null;
  let tab = 'overview';
  let wasRunning = null;
  let hands = null;

  const hero = h('section', { class: 'tourney-hero' });
  const cta = h('div', { class: 'tourney-cta' });
  const tabsEl = h('div', { class: 'tourney-tabs' });
  const body = h('div', { class: 'tourney-body' });
  const page = h('div', { class: 'page tourney-page' }, backLink(), hero, cta, tabsEl, body);
  render(root, page);

  const playersList = new VirtualList({
    rowHeight: 56,
    className: 'players-list',
    label: 'Players',
    renderRow: (row) =>
      h(
        'div',
        { class: `player-row${row.player === session.id ? ' me' : ''}${row.place ? ' out' : ''}` },
        h('span', { class: 'rank' }, row.place ? `#${row.place}` : `${row.rank}`),
        avatar(row.name, row.player),
        h('span', { class: 'pr-name' }, h('strong', null, row.name), h('small', null, row.place ? (row.prize ? `Won ${money(row.prize, row.asset, { mode: 'coin' })}` : 'Eliminated') : row.table !== null ? `Table ${row.table + 1}` : 'Registered')),
        h('span', { class: 'pr-stack' }, row.place ? '' : fmtInt(row.stack)),
      ),
    empty: () => h('div', { class: 'cb-empty' }, 'Nobody has registered yet.'),
  });

  function me() {
    return data?.tournament.entrants.find((e) => e.player === session.id) ?? null;
  }

  function paintHero() {
    const t = data.tournament;
    const asset = assetById(data.asset);
    const c = t.config;
    const level = t.blind_level;
    const fill = c.max_entrants ? t.entrants.length / c.max_entrants : 0;
    const pool = t.prize_pool || c.entry_fee * t.entrants.length;
    render(
      hero,
      h('div', { class: 'th-top' }, tokenMark(asset, 'lg'), h('div', null, h('span', { class: `pill pill-${t.phase}` }, PHASES[t.phase]), h('h1', null, data.name), h('p', null, `${assetLabel(asset)} | No-Limit Hold'em freezeout`))),
      h(
        'div',
        { class: 'th-stats' },
        stat('Prize pool', money(pool, asset, { mode: 'coin' }), t.phase === 'registering' ? 'grows with every entry' : `${plural(c.payouts_bps.length, 'place')} paid`),
        stat('Buy-in', c.fee ? `${fmtInt(c.entry_fee)} + ${fmtInt(c.fee)}` : fmtInt(c.entry_fee), c.fee ? 'entry + house fee' : 'all to the prize pool'),
        t.phase === 'running'
          ? stat('Blinds', level ? `${fmtInt(level.small_blind)}/${fmtInt(level.big_blind)}` : 'Not available', h('span', { class: 'th-next', dataset: { at: String(t.next_level_at ?? '') } }, t.next_level_at ? '' : 'final level'))
          : stat('Players', `${fmtInt(t.entrants.length)} / ${fmtInt(c.max_entrants)}`, t.phase === 'registering' ? (c.min_entrants < c.max_entrants && !data.lobby ? `starts at ${c.min_entrants}+ when the host starts it` : 'starts when full') : `${fmtInt(t.alive)} left`),
        t.phase === 'running' ? stat('Players left', `${fmtInt(t.alive)} / ${fmtInt(t.entrants.length)}`, `${plural(t.tables.length, 'table')}`) : stat('Starting stack', fmtInt(c.starting_stack), `levels every ${fmtSpan(c.level_secs)}`),
      ),
      t.phase === 'registering' ? h('div', { class: 'th-progress' }, h('div', { class: 'bar', vars: { fill: `${Math.round(fill * 100)}%` } })) : null,
      t.finished_inactive
        ? h('p', { class: 'th-notice' }, 'Play ended because no player acted. Players still in contention split the remaining prizes.')
        : t.inactivity_timeout_secs && (t.phase === 'registering' || t.phase === 'running')
          ? h('p', { class: 'th-notice' }, `If nobody acts for ${fmtSpan(t.inactivity_timeout_secs)}, the tournament finishes after the current hands and the remaining prizes are split.`)
          : null,
    );
  }

  function stat(label, value, sub) {
    return h('div', { class: 'stat' }, h('small', null, label), h('strong', null, value), h('span', null, sub));
  }

  function paintCta() {
    const t = data.tournament;
    const entrant = me();
    const asset = assetById(data.asset);
    const owner = data.owner && data.owner === session.id;
    if (t.phase === 'registering') {
      if (!session.signedIn) {
        keyed(cta, 'join', () => joinPanel({ title: 'Join the room to register', intro: 'Pick a table name to enter this tournament. No e-mail, no password: your device keeps a private key.', onReady: () => paintCta() }));
        return;
      }
      const cost = t.config.entry_fee + t.config.fee;
      const balance = account.balance(data.asset);
      const key = `reg:${Boolean(entrant)}:${balance >= cost}:${owner}:${t.entrants.length}`;
      keyed(cta, key, () => {
        if (entrant) {
          const leave = confirmButton({
            label: 'Unregister',
            confirmLabel: 'Tap again to unregister',
            className: 'btn-ghost',
            onConfirm: (b) =>
              busy(b, async () => {
                feed.offer(await api.post(`/v1/tournaments/${id}/unregister`));
                refreshAccount();
              }),
          });
          const start = owner && t.entrants.length >= t.config.min_entrants ? h('button', { type: 'button', class: 'btn btn-primary', onclick: (e) => busy(e.currentTarget, async () => feed.offer(await api.post(`/v1/tournaments/${id}/start`))) }, icon('bolt'), 'Start now') : null;
          return h('div', { class: 'cta-card ok' }, icon('check'), h('div', null, h('strong', null, 'You are registered'), h('p', null, 'Keep this page open to go straight to your table at the start. If you are away, your turn can time out and you still pay the blinds.')), h('div', { class: 'cta-actions' }, leave, start));
        }
        const register = h('button', { type: 'button', class: 'btn btn-primary btn-lg', disabled: balance < cost }, icon('trophy'), `Register for ${money(cost, asset, { mode: 'coin' })}`);
        register.addEventListener('click', () =>
          busy(register, async () => {
            feed.offer(await api.post(`/v1/tournaments/${id}/register`));
            refreshAccount();
          }),
        );
        return h(
          'div',
          { class: 'cta-card' },
          h('div', { class: 'cta-text' }, h('strong', null, 'Seats are open'), h('p', null, balance < cost ? `You need ${money(cost, asset, { mode: 'coin' })}. Your balance is ${money(balance, asset, { mode: 'coin' })}.` : `Balance ${money(balance, asset, { mode: 'coin' })}`)),
          balance < cost && asset?.unit ? h('a', { class: 'btn btn-ghost', href: `${href('cashier', 'deposit')}?asset=${encodeURIComponent(data.asset)}` }, 'Deposit') : register,
        );
      });
      return;
    }
    if (t.phase === 'running' && entrant && entrant.place === null && t.your_table !== null) {
      keyed(cta, `play:${t.your_table}`, () => h('div', { class: 'cta-card ok' }, icon('seat'), h('div', null, h('strong', null, `You are at table ${t.your_table + 1}`), h('p', null, `Stack ${fmtInt(entrant.stack)}`)), h('a', { class: 'btn btn-primary btn-lg', href: href('tournament', id, 'table', t.your_table) }, 'Go to my table')));
      return;
    }
    if (entrant?.place) {
      const standing = t.standings.find((s) => s.player === session.id);
      const title = t.finished_inactive && entrant.place === 1 ? 'You shared first place' : `You finished #${entrant.place}`;
      keyed(cta, `out:${title}:${standing?.prize}`, () => h('div', { class: 'cta-card' }, icon('trophy'), h('div', null, h('strong', null, title), h('p', null, standing?.prize ? `Prize ${money(standing.prize, asset, { mode: 'coin' })} was added to your balance.` : 'Better luck next time.'))));
      return;
    }
    keyed(cta, 'none', () => null);
  }

  function paintTabs() {
    const t = data.tournament;
    render(
      tabsEl,
      segmented({
        label: 'Tournament sections',
        value: tab,
        items: [
          { key: 'overview', label: 'Structure', icon: 'layers' },
          { key: 'payouts', label: 'Payouts', icon: 'trophy' },
          { key: 'players', label: 'Players', icon: 'users', badge: fmtInt(t.entrants.length) },
          ...(t.phase === 'running' ? [{ key: 'tables', label: 'Tables', icon: 'felt', badge: fmtInt(t.tables.length) }] : []),
          ...(t.phase === 'running' || t.phase === 'finished' ? [{ key: 'hands', label: 'Hands', icon: 'history' }] : []),
        ],
        onChange: (key) => {
          tab = key;
          paintTabs();
          paintBody();
        },
      }),
    );
  }

  function paintBody() {
    const t = data.tournament;
    const asset = assetById(data.asset);
    const c = t.config;
    if (tab === 'tables' && t.phase !== 'running') tab = 'overview';
    if (tab === 'hands' && t.phase !== 'running' && t.phase !== 'finished') tab = 'overview';
    if (tab === 'overview') {
      const current = t.blind_level?.level ?? 0;
      render(
        body,
        h(
          'div',
          { class: 'levels', role: 'table', 'aria-label': 'Blind levels' },
          h('div', { class: 'level-row head', role: 'row' }, h('span', { role: 'columnheader' }, 'Level'), h('span', { role: 'columnheader' }, 'Blinds'), h('span', { role: 'columnheader' }, 'Length')),
          c.blinds.map(([sb, bb], i) =>
            h('div', { class: `level-row${i + 1 === current ? ' current' : ''}${i + 1 < current ? ' past' : ''}`, role: 'row' }, h('span', { role: 'cell' }, String(i + 1)), h('span', { role: 'cell' }, `${fmtInt(sb)} / ${fmtInt(bb)}`), h('span', { role: 'cell' }, i === c.blinds.length - 1 ? 'until the end' : fmtSpan(c.level_secs))),
          ),
        ),
      );
    } else if (tab === 'payouts') {
      if (t.finished_inactive) {
        render(body, h('ul', { class: 'payouts', 'aria-label': 'Actual payouts' }, t.standings.filter((s) => s.prize > 0).map((s) =>
          h('li', { class: `payout payout-actual place-${s.place}` }, h('span', { class: 'medal' }, String(s.place)), h('strong', null, data.names[s.player] ?? 'Player'), h('span', null, money(s.prize, asset, { mode: 'coin' }))),
        )));
        return;
      }
      const pool = t.prize_pool || c.entry_fee * Math.max(t.entrants.length, c.min_entrants);
      render(
        body,
        h(
          'ol',
          { class: 'payouts' },
          c.payouts_bps.map((bps, i) => {
            const winner = t.standings.find((s) => s.place === i + 1);
            return h('li', { class: `payout place-${i + 1}` }, h('span', { class: 'medal' }, String(i + 1)), h('span', { class: 'po-share' }, `${bps / 100}%`), h('strong', null, money(Math.floor((pool * bps) / 10000), asset, { mode: 'coin' })), winner ? h('small', null, data.names[winner.player] ?? 'Player') : null);
          }),
        ),
      );
    } else if (tab === 'players') {
      const alive = t.entrants.filter((e) => e.place === null).sort((a, b) => b.stack - a.stack);
      const out = t.standings.map((s) => ({ ...t.entrants.find((e) => e.player === s.player), place: s.place, prize: s.prize }));
      const rows = [...alive.map((e, i) => ({ ...e, rank: i + 1 })), ...out].map((e) => ({ ...e, name: data.names[e.player] ?? 'Player', asset }));
      if (!body.contains(playersList.el)) render(body, playersList.el);
      playersList.setItems(rows);
    } else if (tab === 'hands') {
      // Kept across updates: a push must not reload the list the visitor is reading.
      hands ??= handList({ tournament: id, empty: 'No hands finished yet.' });
      if (!body.contains(hands.el)) render(body, hands.el);
    } else {
      render(
        body,
        t.tables.length
          ? h(
              'div',
              { class: 'ttables' },
              t.tables.map((tb) => h('a', { class: `ttable${tb.id === t.your_table ? ' mine' : ''}`, href: href('tournament', id, 'table', tb.id) }, h('strong', null, `Table ${tb.id + 1}`), h('span', null, `${plural(tb.players, 'player')} | Hand #${fmtInt(tb.hand_number)}`), icon('eye'))),
            )
          : emptyState({ iconName: 'felt', title: 'No tables yet' }),
      );
    }
  }

  const releases = [
    feed.use((value) => {
      if (!value) {
        render(page, backLink(), emptyState({ iconName: 'trophy', title: 'This tournament is closed', text: 'Finished tournaments stay visible for a while, then close.', action: h('a', { class: 'btn btn-primary', href: '/tournaments' }, 'All tournaments') }));
        return;
      }
      // Back from a "closed" message (a 404 that passed): put the page back together.
      if (!body.isConnected) render(page, backLink(), hero, cta, tabsEl, body);
      data = value;
      const t = data.tournament;
      const entrant = me();
      // Take a registered player to the table the moment the game starts.
      if (wasRunning === false && t.phase === 'running' && entrant && entrant.place === null && t.your_table !== null) {
        go(href('tournament', id, 'table', t.your_table));
        return;
      }
      wasRunning = t.phase === 'running';
      paintHero();
      setMeta({ title: data.name, description: `${data.name}: ${t.phase} No-Limit Hold'em freezeout, ${t.entrants.length} of ${t.config.max_entrants} players.`, path: `/tournament/${encodeURIComponent(id)}` });
      paintCta();
      paintTabs();
      paintBody();
    }),
    account.changed.on(() => data && paintCta()),
    sessionChanged.on(() => data && paintCta()),
    everySecond(() => {
      const el = hero.querySelector('.th-next');
      if (el?.dataset.at) el.textContent = `next level in ${fmtClock((Number(el.dataset.at) - api.serverNow()) / 1000)}`;
    }),
  ];
  if (!data) {
    render(hero, skeleton('Loading the tournament', [h('div', { class: 'th-top' }, sk('circle', 'lg'), h('div', { class: 'sk-stack' }, sk('pill'), sk('line', 'xl w-70'), sk('line', 'w-50'))), h('div', { class: 'th-stats' }, sk('box'), sk('box'), sk('box'), sk('box'))]));
    render(cta, h('div', { class: 'cta-card' }, h('div', { class: 'sk-stack' }, sk('line', 'w-40'), sk('line', 'w-70')), sk('btn', 'lg w-40')));
    render(tabsEl, sk('btn'));
    render(body, h('div', { class: 'levels' }, Array.from({ length: 5 }, () => h('div', { class: 'level-row' }, sk('line', 'w-30'), sk('line', 'w-50'), sk('line', 'w-40')))));
  }

  return {
    destroy() {
      hands?.destroy();
      for (const release of releases) release();
    },
  };
}
