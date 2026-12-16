// One tournament: status, registration, structure, payouts, players and
// tables. Registration happens in place. A registered player is taken to
// their table the moment the tournament starts.

import * as api from '../core/api.js';
import { h, keyed, ltr, render } from '../core/dom.js';
import { assetLabel, fmtClock, fmtInt, fmtPercent, fmtSpan, money } from '../core/format.js';
import { hasMessage, t } from '../core/i18n.js';
import { go, href } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { account, assetById, refreshAccount, tournamentFeed } from '../core/store.js';
import { handList } from '../ui/hands.js';
import { setMeta } from '../core/meta.js';
import { button } from '../ui/button.js';
import { avatar, busy, confirmButton, emptyState, everySecond, phasePill, segmented, sk, skeleton, tokenMark, VirtualList } from '../ui/components.js';
import { icon, tableIcon } from '../ui/icons.js';
import { inviteButton } from '../ui/invite.js';
import { openDeposit } from './cashier.js';
import { joinPanel } from '../ui/join.js';
import { infoTip } from '../ui/tooltip.js';

/** Back to the tournament lobby: an icon button, the same on every tournament page. */
const backLink = () => button({ label: t('tournament.all'), icon: 'back', iconOnly: true, variant: 'ghost', href: '/tournaments', class: 'page-back' });

export function tournamentSkeleton() {
  const stats = Array.from({ length: 4 }, () => h('div', { class: 'stat' }, sk('line', 'w-60'), sk('line', 'lg w-40')));
  return {
    header: skeleton(t('tournament.loading'), [
      h('div', { class: 'th-top' }, sk('btn'), sk('circle'), h('div', { class: 'th-title' }, sk('line', 'xl w-60'), sk('line', 'w-40')), sk('btn')),
      h('div', { class: 'th-stats' }, stats),
    ], 'sk-tourney'),
    action: h('div', { class: 'cta-card' }, sk('circle'), h('div', { class: 'cta-text' }, sk('line', 'w-40'), sk('line', 'w-70')), h('div', { class: 'cta-actions' }, sk('btn'))),
    tabs: h('div', { class: 'sk-tabs' }, sk('line'), sk('line'), sk('line')),
    levels: h('div', { class: 'levels' },
      h('div', { class: 'level-row head' }, sk('line', 'w-50'), sk('line', 'w-30')),
      Array.from({ length: 5 }, () => h('div', { class: 'level-row' }, sk('line', 'w-20'), sk('line', 'w-30')))),
  };
}

// Only settled standings include prizes (including ties on inactivity).
// Until then mirror split_prizes: renormalize the available places and
// award any chips left over after integer division to first place.
function payoutPlan(data) {
  const tn = data.tournament;
  const c = tn.config;
  if (tn.phase === 'cancelled') return { pool: 0, rows: [], note: t('tournament.refunded') };
  if (tn.phase === 'finished') {
    return {
      pool: tn.prize_pool,
      rows: tn.standings.filter((s) => s.prize > 0),
      note: t(tn.finished_inactive ? 'tournament.inactiveEnded' : 'tournament.actualPayouts'),
    };
  }
  const registering = tn.phase === 'registering';
  const count = registering ? Math.max(tn.entrants.length, data.lobby ? c.max_entrants : c.min_entrants) : tn.entrants.length;
  const pool = registering ? BigInt(c.entry_fee) * BigInt(count) : BigInt(tn.prize_pool);
  const shares = c.payouts_bps.slice(0, count);
  const total = shares.reduce((sum, n) => sum + n, 0);
  const placed = new Map(tn.standings.map((s) => [s.place, s.player]));
  const rows = shares.map((bps, i) => ({
    place: i + 1,
    player: placed.get(i + 1),
    prize: pool * BigInt(bps) / BigInt(total),
    share: bps / total,
  }));
  if (rows.length) rows[0].prize += pool - rows.reduce((sum, row) => sum + row.prize, 0n);
  return {
    pool,
    rows: rows.filter((row) => row.prize > 0n),
    note: registering ? t('tournament.projectedPayouts', { entrants: fmtInt(count) }) : t('tournament.payoutRule'),
  };
}

export function mountTournament(root, route) {
  const club = document.documentElement.hasAttribute('data-club');
  const id = route.id;
  const feed = tournamentFeed(id);
  let data = null;
  let payouts = null;
  let tab = 'overview';
  let wasRunning = null;
  let hands = null;

  const hero = h('section', { class: 'tourney-hero' });
  const cta = h('div', { class: 'tourney-cta', tabindex: club ? '-1' : null });
  const tabsEl = h('div', { class: 'tourney-tabs' });
  const body = h('div', { class: 'tourney-body' });
  const page = h('div', { class: 'page tourney-page' }, hero, cta, tabsEl, body);
  render(root, page);

  const playersList = new VirtualList({
    rowHeight: 52,
    className: 'players-list',
    label: t('tournament.players'),
    page: true,
    renderRow: (row) =>
      h(
        'div',
        { class: `player-row${row.player === session.id ? ' me' : ''}${row.place ? ' out' : ''}` },
        h('span', { class: 'rank' }, row.place ? `#${row.place}` : `${row.rank}`),
        avatar(row.name, row.player),
        h('a', { class: 'pr-name', href: href('player', row.player) }, h('strong', null, row.name), h('small', null, row.place ? (row.prize ? t('tournament.won', { amount: money(row.prize, row.asset, { mode: 'coin' }) }) : t('tournament.eliminated')) : row.table !== null ? t('tournament.tableNumber', { table: row.table + 1 }) : t('tournament.registered'))),
        row.place ? null : h('span', { class: 'pr-stack' }, fmtInt(row.stack)),
      ),
    empty: () => h('div', { class: 'cb-empty' }, t('tournament.nobody')),
  });

  function me() {
    return data?.tournament.entrants.find((e) => e.player === session.id) ?? null;
  }

  function paintHero() {
    const tn = data.tournament;
    const asset = assetById(data.asset);
    const c = tn.config;
    const level = tn.blind_level;
    const fill = c.max_entrants ? tn.entrants.length / c.max_entrants : 0;
    const pool = tn.phase === 'registering' ? tn.prize_pool : payouts.pool;
    const running = tn.phase === 'running';
    render(
      hero,
      h(
        'div',
        { class: 'th-top' },
        backLink(),
        tokenMark(asset),
        h('div', { class: 'th-title' }, h('h1', null, data.name), h('div', { class: 'th-sub' }, phasePill(tn.phase), h('span', null, assetLabel(asset)))),
        inactivityTip(tn),
        inviteButton(href('tournament', data.id)),
      ),
      h(
        'div',
        { class: 'th-stats' },
        stat(t('tournament.prizePool'), money(pool, asset, { mode: 'coin' }), tn.phase === 'registering' ? t('tournament.prizeGrows') : tn.phase === 'cancelled' ? payouts.note : t('tournament.placesPaid', { count: payouts.rows.length })),
        stat(t('tournament.buyIn'), money(c.entry_fee + c.fee, asset, { mode: 'coin' }), c.fee ? t('tournament.feeBreakdown', { entry: money(c.entry_fee, asset, { mode: 'coin' }), fee: money(c.fee, asset, { mode: 'coin' }) }) : t('tournament.buyInAll')),
        running
          ? stat(t('tournament.blinds'), level ? `${fmtInt(level.small_blind)}/${fmtInt(level.big_blind)}` : '-', tn.next_level_at ? t('tournament.blindsRise', { span: fmtSpan(c.level_secs) }) : t('tournament.finalLevel'), tn.next_level_at ? h('span', { class: 'th-next', dataset: { at: String(tn.next_level_at) } }, icon('clock'), h('b')) : null)
          : stat(t('tournament.players'), `${fmtInt(tn.entrants.length)} / ${fmtInt(c.max_entrants)}`, tn.phase === 'registering' ? (c.min_entrants < c.max_entrants && !data.lobby ? t('tournament.startsAt', { count: c.min_entrants }) : t('tournament.startsFull')) : t('tournament.left', { count: tn.alive })),
        running ? stat(t('tournament.playersLeft'), `${fmtInt(tn.alive)} / ${fmtInt(tn.entrants.length)}`, t('tournament.tables', { count: tn.tables.length })) : stat(t('tournament.stack'), fmtInt(c.starting_stack), t('tournament.stackInfo', { span: fmtSpan(c.level_secs) })),
      ),
      tn.phase === 'registering' ? h('div', { class: 'bar', role: 'progressbar', 'aria-label': t('tournament.registeredBar'), 'aria-valuemin': '0', 'aria-valuemax': String(c.max_entrants), 'aria-valuenow': String(tn.entrants.length), vars: { fill: `${Math.round(fill * 100)}%` } }) : null,
    );
    tickClock();
  }

  /** What happens when nobody acts, as an info tooltip beside the title (it was a sentence). */
  function inactivityTip(tn) {
    const text = tn.finished_inactive
      ? t('tournament.inactiveEnded')
      : tn.inactivity_timeout_secs && (tn.phase === 'registering' || tn.phase === 'running')
        ? t('tournament.inactiveRule', { span: fmtSpan(tn.inactivity_timeout_secs) })
        : null;
    return text ? infoTip({ text, label: t('tournament.inactiveLabel'), className: 'th-info' }) : null;
  }

  /** A figure: its label (with an info tip in place of a sentence) and its value. */
  function stat(label, value, info, extra = null) {
    return h('div', { class: 'stat' }, h('small', null, label, extra, infoTip({ text: info, label: t('common.about', { topic: label }) })), h('span', { class: 'stat-value' }, h('strong', null, ltr(value))));
  }

  function tickClock() {
    const el = hero.querySelector('.th-next');
    if (el?.dataset.at) el.lastElementChild.textContent = fmtClock((Number(el.dataset.at) - api.serverNow()) / 1000);
  }

  /** The one-row card under the hero: what the visitor can do now. */
  function ctaCard({ iconName, title, text = null, tone = null, info = null }, ...actions) {
    return h(
      'div',
      { class: `cta-card${tone ? ` ${tone}` : ''}` },
      icon(iconName),
      h('div', { class: 'cta-text' }, h('strong', null, title, info ? infoTip({ text: info, label: title }) : null), text ? h('small', null, text) : null),
      actions.length ? h('div', { class: 'cta-actions' }, actions) : null,
    );
  }

  function openJoin() {
    const title = t('tournament.joinTitle');
    const dialog = h('dialog', { class: 'join-dialog', 'aria-label': title },
      h('header', null, h('h2', null, icon('trophy'), title),
        button({ iconOnly: true, icon: 'close', variant: 'ghost', label: t('common.cancel'), onclick: () => dialog.close() })),
      joinPanel({ intro: t('tournament.joinInfo'), onReady: () => {
        if (!dialog.open || !dialog.isConnected) return;
        dialog.close();
        // The session update replaces the opener with the registration controls.
        cta.focus({ preventScroll: true });
      } }));
    dialog.addEventListener('close', () => dialog.remove(), { once: true });
    // Outside the live CTA so a phase change cannot discard the key reveal.
    page.append(dialog);
    dialog.showModal();
  }

  function paintCta() {
    const tn = data.tournament;
    const entrant = me();
    const asset = assetById(data.asset);
    const owner = data.owner && data.owner === session.id;
    if (tn.phase === 'registering') {
      if (!session.signedIn) {
        keyed(cta, 'join', () => club
          ? ctaCard({ iconName: 'seat', title: t('tournament.seatsOpen') },
              button({ label: t('tournament.joinTitle'), icon: 'user_plus', variant: 'primary', 'aria-haspopup': 'dialog', onclick: openJoin }))
          : joinPanel({ title: t('tournament.joinTitle'), intro: t('tournament.joinInfo'), onReady: () => paintCta() }));
        return;
      }
      const cost = tn.config.entry_fee + tn.config.fee;
      const balance = account.balance(data.asset);
      const key = `reg:${Boolean(entrant)}:${balance}:${owner}:${tn.entrants.length}`;
      keyed(cta, key, () => {
        if (entrant) {
          const leave = confirmButton({
            label: t('tournament.unregister'),
            confirmLabel: t('tournament.unregisterConfirm'),
            icon: 'close',
            variant: 'ghost',
            onConfirm: (b) =>
              busy(b, async () => {
                feed.offer(await api.post(`/v1/tournaments/${id}/unregister`));
                refreshAccount();
              }),
          });
          const start = owner && tn.entrants.length >= tn.config.min_entrants ? button({ label: t('tournament.startNow'), icon: 'bolt', variant: 'primary', collapse: false, onclick: (e) => busy(e.currentTarget, async () => feed.offer(await api.post(`/v1/tournaments/${id}/start`))) }) : null;
          return ctaCard({ iconName: 'check', title: t('tournament.youRegistered'), tone: 'ok', info: t('tournament.registeredInfo') }, leave, start);
        }
        const register = button({ label: t('tournament.register'), icon: 'trophy', variant: 'primary', collapse: false, disabled: balance < cost, detail: money(cost, asset, { mode: 'coin', compact: true }) });
        register.addEventListener('click', () =>
          busy(register, async () => {
            feed.offer(await api.post(`/v1/tournaments/${id}/register`));
            refreshAccount();
          }),
        );
        const short = balance < cost;
        return ctaCard(
          { iconName: 'seat', title: t('tournament.seatsOpen'), text: t('tournament.balance', { amount: money(balance, asset, { mode: 'coin', compact: true }) }), tone: short ? 'warn' : null, info: short ? t('tournament.shortInfo', { cost: money(cost, asset, { mode: 'coin' }), balance: money(balance, asset, { mode: 'coin' }) }) : null },
          short && asset?.unit ? button({ label: t('tournament.deposit'), icon: 'deposit', variant: 'primary', collapse: false, 'aria-haspopup': 'dialog', onclick: () => openDeposit(data.asset, cost - balance) }) : register,
        );
      });
      return;
    }
    if (tn.phase === 'running' && entrant && entrant.place === null && tn.your_table !== null) {
      keyed(cta, `play:${tn.your_table}`, () => ctaCard({ iconName: 'seat', title: t('tournament.youAtTable', { table: tn.your_table + 1 }), text: t('tournament.stackIs', { amount: fmtInt(entrant.stack) }), tone: 'ok' }, button({ label: t('tournament.myTable'), icon: 'arrow_right', variant: 'primary', collapse: false, href: href('tournament', id, 'table', tn.your_table) })));
      return;
    }
    if (entrant?.place) {
      const standing = tn.standings.find((s) => s.player === session.id);
      const title = t(tn.finished_inactive && entrant.place === 1 ? 'tournament.sharedFirst' : 'tournament.finished', { place: entrant.place });
      keyed(cta, `out:${title}:${standing?.prize}`, () => ctaCard({ iconName: 'trophy', title, text: standing?.prize ? t('tournament.prize', { amount: money(standing.prize, asset, { mode: 'coin', compact: true }) }) : t('tournament.luck') }));
      return;
    }
    keyed(cta, 'none', () => null);
  }

  function paintTabs() {
    const tn = data.tournament;
    if (tab === 'tables' && tn.phase !== 'running') tab = 'overview';
    if (tab === 'hands' && tn.phase !== 'running' && tn.phase !== 'finished') tab = 'overview';
    render(
      tabsEl,
      segmented({
        label: t('tournament.sections'),
        className: 'fill seg-compact',
        value: tab,
        items: [
          { key: 'overview', label: t('tournament.structure'), icon: 'layers' },
          { key: 'payouts', label: t('tournament.payouts'), icon: 'trophy' },
          { key: 'players', label: t('tournament.players'), icon: 'users', badge: fmtInt(tn.entrants.length) },
          ...(tn.phase === 'running' ? [{ key: 'tables', label: t('tournament.tablesTab'), icon: 'felt', badge: fmtInt(tn.tables.length) }] : []),
          ...(tn.phase === 'running' || tn.phase === 'finished' ? [{ key: 'hands', label: t('tournament.handsTab'), icon: 'history' }] : []),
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
    const tn = data.tournament;
    const asset = assetById(data.asset);
    const c = tn.config;
    body.dataset.tab = tab;
    if (tab === 'overview') {
      const current = tn.blind_level?.level ?? 0;
      render(
        body,
        h(
          'div',
          { class: 'levels', role: 'table', 'aria-label': t('tournament.levels') },
          h(
            'div',
            { class: 'level-row head', role: 'row' },
            h('span', { role: 'columnheader' }, t('tournament.level')),
            h('span', { role: 'columnheader' }, t('tournament.blinds'), infoTip({ text: t('tournament.levelInfo', { span: fmtSpan(c.level_secs) }), label: t('tournament.levelInfoLabel') })),
          ),
          c.blinds.map(([sb, bb], i) => h('div', { class: `level-row${i + 1 === current ? ' current' : ''}${i + 1 < current ? ' past' : ''}`, role: 'row' }, h('span', { role: 'cell' }, String(i + 1)), h('span', { role: 'cell' }, ltr(`${fmtInt(sb)} / ${fmtInt(bb)}`)))),
        ),
      );
    } else if (tab === 'payouts') {
      if (!payouts.rows.length) {
        render(body, emptyState({ iconName: 'trophy', title: t('tournament.noPayouts'), text: tn.phase === 'cancelled' ? payouts.note : t('tournament.zeroPool') }));
        return;
      }
      render(
        body,
        h('div', { class: 'payout-summary' },
          club ? h('div', null, h('h3', null, icon('trophy'), t('tournament.prizePool')), h('p', null, payouts.note)) : h('span', null, payouts.note),
          h('strong', null, ltr(money(payouts.pool, asset, { mode: 'coin' })))),
        h(
          'ol',
          { class: 'payouts', 'aria-label': t('tournament.payouts') },
          payouts.rows.map(({ place, prize, player, share }) => h(
            'li',
            { class: `payout place-${place}` },
            h('span', { class: 'medal' }, fmtInt(place)),
            h('div', null,
              player ? h('a', { href: href('player', player) }, data.names[player] ?? t('common.player')) : null,
              share ? h('span', { class: 'po-share' }, fmtPercent(share)) : null,
            ),
            h('strong', null, ltr(money(prize, asset, { mode: 'coin' }))),
          )),
        ),
      );
    } else if (tab === 'players') {
      const alive = tn.entrants.filter((e) => e.place === null).sort((a, b) => b.stack - a.stack);
      const rows = [...alive.map((e, i) => ({ ...e, rank: i + 1 })), ...tn.standings].map((e) => ({ ...e, name: data.names[e.player] ?? t('common.player'), asset }));
      if (!body.contains(playersList.el)) render(body, playersList.el);
      playersList.setItems(rows);
    } else if (tab === 'hands') {
      // Kept across updates: a push must not reload the list the visitor is reading.
      hands ??= handList({ tournament: id, empty: t('tournament.noHands') });
      if (!body.contains(hands.el)) render(body, hands.el);
    } else {
      render(
        body,
        tn.tables.length
          ? h(
              'div',
              { class: 'ttables' },
              tn.tables.map((tb) =>
                h(
                  'a',
                  { class: `ttable${tb.id === tn.your_table ? ' mine' : ''}`, href: href('tournament', id, 'table', tb.id) },
                  tableIcon(Math.min(9, Math.max(2, tb.players)), 'felt'),
                  h('span', { class: 'tt-name' }, h('strong', null, t('tournament.tableNumber', { table: tb.id + 1 })), h('small', null, t('tournament.tableLine', { count: tb.players, hand: String(tb.hand_number) }))),
                  icon('eye'),
                ),
              ),
            )
          : emptyState({ iconName: 'felt', title: t('tournament.noTables') }),
      );
    }
  }

  const releases = [
    feed.use((value) => {
      if (!value) {
        render(page, emptyState({ iconName: 'trophy', title: t('tournament.closed'), action: button({ label: t('tournament.all'), icon: 'back', variant: 'primary', collapse: false, href: '/tournaments' }) }));
        return;
      }
      // Back from a "closed" message (a 404 that passed): put the page back together.
      if (!body.isConnected) render(page, hero, cta, tabsEl, body);
      data = value;
      payouts = payoutPlan(data);
      const tn = data.tournament;
      const entrant = me();
      // Take a registered player to the table the moment the game starts.
      if (wasRunning === false && tn.phase === 'running' && entrant && entrant.place === null && tn.your_table !== null) {
        go(href('tournament', id, 'table', tn.your_table));
        return;
      }
      wasRunning = tn.phase === 'running';
      paintHero();
      setMeta({ title: data.name, description: t(hasMessage(`tournament.description.${tn.phase}`) ? `tournament.description.${tn.phase}` : 'tournament.description.running', { name: data.name, entrants: tn.entrants.length, max: tn.config.max_entrants }), path: `/tournament/${encodeURIComponent(id)}` });
      paintCta();
      paintTabs();
      paintBody();
    }),
    account.changed.on(() => data && paintCta()),
    sessionChanged.on(() => data && paintCta()),
    everySecond(tickClock),
  ];
  if (!data && club) {
    const loading = tournamentSkeleton();
    render(hero, loading.header);
    render(cta, loading.action);
    render(tabsEl, loading.tabs);
    render(body, loading.levels);
  } else if (!data) {
    render(hero, skeleton(t('tournament.loading'), [h('div', { class: 'th-top' }, sk('circle'), sk('circle'), h('div', { class: 'sk-stack' }, sk('line', 'lg w-60'), sk('line', 'w-40'))), h('div', { class: 'th-stats' }, sk('box', 'stat-sk'), sk('box', 'stat-sk'), sk('box', 'stat-sk'), sk('box', 'stat-sk'))]));
    render(cta, h('div', { class: 'cta-card' }, sk('circle'), h('div', { class: 'sk-stack' }, sk('line', 'w-40'), sk('line', 'w-60')), sk('btn', 'w-30')));
    render(tabsEl, sk('btn', 'tabs-sk'));
    render(body, h('div', { class: 'levels' }, Array.from({ length: 5 }, () => h('div', { class: 'level-row' }, sk('line', 'w-30'), sk('line', 'w-50')))));
  }

  return {
    destroy() {
      hands?.destroy();
      playersList.destroy();
      for (const release of releases) release();
    },
  };
}
