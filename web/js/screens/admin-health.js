// The first screen of the dashboard: one verdict, the problems behind it as
// alerts that jump to the place to act, and the figures an operator checks
// first. All of it comes from the treasury, series and open-withdrawal reports.
import { h, ltr, render } from '../core/dom.js';
import { fmtInt, fmtList, fmtRelative } from '../core/format.js';
import { t } from '../core/i18n.js';
import { sk } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { trendChip } from './admin-ui.js';

/** A withdrawal that has been open this long is worth a look (the send delay is normally far shorter). */
export const STALE_WITHDRAWAL_MS = 3_600_000;

const STATS = ['ledger', 'coverage', 'withdrawals', 'rejected', 'games', 'players', 'net'];
const TONE_RANK = { ok: 0, neutral: 0, warn: 1, bad: 2 };

/**
 * The alerts and the stat cells for a health report. `symbols(ids)` names
 * assets, `now` is the clock. Pure of the DOM so the wording stays testable.
 */
export function describeHealth(health, { symbols, now = Date.now(), net, period }) {
  const alerts = [];
  const alert = (id, tone, text, target) => alerts.push({ id, tone, text, target });
  const { ledger, coverage, gas, withdrawals, rejected } = health;

  if (!ledger.ok) alert('ledger', 'bad', t('admin.alert.ledger', { assets: symbols(ledger.failing) || t('admin.allAssets') }), { kind: 'ledger', asset: ledger.failing[0] });
  if (coverage.noWallet) alert('noWallet', 'bad', t('admin.alert.noWallet'), { kind: 'wallet' });
  if (coverage.short.length) {
    alert('short', 'bad', t('admin.alert.short', { assets: symbols(coverage.short.map((item) => item.asset)) }), { kind: 'wallet', asset: coverage.short[0].asset });
  }
  if (coverage.unreadable.length) {
    alert('unreadable', 'warn', t('admin.alert.unreadable', { assets: symbols(coverage.unreadable) }), { kind: 'wallet', asset: coverage.unreadable[0] });
  }
  if (gas.length) alert('gas', 'warn', t('admin.alert.gas', { chains: fmtList(gas.map((item) => item.chain ?? String(item.chainId))) }), { kind: 'wallet', asset: gas[0].asset });
  const stale = withdrawals.oldest !== null && now - withdrawals.oldest >= STALE_WITHDRAWAL_MS;
  if (stale) alert('stale', 'warn', t('admin.alert.stale', { age: fmtRelative(withdrawals.oldest, now) }), { kind: 'withdrawals', status: withdrawals.oldestStatus, asset: withdrawals.assets[0] });
  if (rejected.count) alert('rejected', 'warn', t('admin.alert.rejected', { count: fmtInt(rejected.count) }), { kind: 'deposits', asset: rejected.assets[0] });

  const walletTone = coverage.noWallet || coverage.short.length ? 'bad' : coverage.unreadable.length || gas.length ? 'warn' : coverage.hasWallet ? 'ok' : 'neutral';
  const oldest = withdrawals.oldest === null ? null
    : t(withdrawals.truncated ? 'admin.health.oldestAtLeast' : 'admin.health.oldest', { age: fmtRelative(withdrawals.oldest, now) });
  const stats = {
    ledger: { value: t(ledger.ok ? 'admin.invariantOk' : 'admin.invariantFailed'), tone: ledger.ok ? 'ok' : 'bad', hint: ledger.ok ? t('admin.allAssets') : symbols(ledger.failing) },
    coverage: {
      value: coverage.hasWallet || coverage.noWallet ? t(walletTone === 'ok' ? 'admin.health.covered' : walletTone === 'neutral' ? 'admin.health.unknown' : 'admin.health.attention') : '—',
      tone: walletTone,
      hint: coverage.hasWallet || coverage.noWallet ? t('admin.health.coverageHint') : t('admin.noWallet'),
    },
    withdrawals: { value: ltr(fmtInt(withdrawals.open)), tone: stale ? 'warn' : 'neutral', hint: oldest ?? t('admin.health.none') },
    rejected: { value: ltr(fmtInt(rejected.count)), tone: rejected.count ? 'warn' : 'ok', hint: rejected.count ? symbols(rejected.assets) : t('admin.health.none') },
    games: { value: ltr(fmtInt(health.games.tables + health.games.tournaments)), tone: 'neutral',
      hint: t('admin.health.gamesSplit', { tables: fmtInt(health.games.tables), tournaments: fmtInt(health.games.tournaments) }) },
    players: health.players && { value: ltr(fmtInt(health.players.active)), tone: 'neutral', hint: t('admin.health.registered', { count: fmtInt(health.players.registered) }) },
    net: net && { value: net.value, tone: net.negative ? 'warn' : 'neutral', hint: `${t('admin.health.netHint')} · ${period}`, change: net.change },
  };
  const tone = alerts.reduce((worst, item) => (TONE_RANK[item.tone] > TONE_RANK[worst] ? item.tone : worst), 'ok');
  return { alerts, stats, tone };
}

const LABELS = {
  ledger: 'admin.health.ledger', coverage: 'admin.health.coverage', withdrawals: 'admin.openWithdrawals', rejected: 'admin.rejectedDeposits',
  games: 'admin.liveGames', players: 'admin.activePlayers', net: 'admin.health.net',
};

/**
 * The headline strip. `show('pending')`, `show('error', { message })` or
 * `show('ready', { health, net, period, symbols })`; `onreview(target)` is
 * called when an alert's button is used.
 */
export function healthStrip({ onreview }) {
  const verdict = h('p', { class: 'admin-verdict', role: 'status' });
  const alerts = h('ul', { class: 'admin-alerts', role: 'alert' });
  const cells = Object.fromEntries(STATS.map((id) => {
    const value = h('strong', { class: 'admin-stat-value' });
    const hint = h('small', { class: 'admin-stat-hint muted' });
    const delta = h('span', { class: 'admin-stat-delta' });
    return [id, { el: h('li', { class: 'admin-stat', dataset: { stat: id } },
      h('span', { class: 'admin-stat-top' }, h('span', { class: 'admin-stat-label' }, t(LABELS[id])), delta), value, hint), value, hint, delta }];
  }));
  const el = h('section', { class: 'card admin-health', 'aria-labelledby': 'admin-health-title' },
    h('header', null, h('h2', { id: 'admin-health-title' }, t('admin.health.title')), verdict), alerts,
    h('ul', { class: 'admin-stats' }, STATS.map((id) => cells[id].el)));
  let shown = '';
  return {
    el,
    show(state, data = {}) {
      el.setAttribute('aria-busy', String(state === 'pending'));
      el.dataset.tone = state === 'ready' ? 'ok' : 'neutral';
      if (state !== 'ready') {
        render(verdict, state === 'pending' ? sk('line', 'w-40') : h('span', null, data.message));
        verdict.dataset.tone = state === 'error' ? 'warn' : 'neutral';
        render(alerts);
        shown = '';
        for (const id of STATS) {
          const cell = cells[id];
          cell.el.dataset.tone = 'neutral';
          render(cell.value, state === 'pending' ? sk('line', 'lg w-60') : '—');
          render(cell.hint, state === 'pending' ? sk('line', 'w-80') : null);
          render(cell.delta);
        }
        return;
      }
      const { alerts: list, stats, tone } = describeHealth(data.health, data);
      el.dataset.tone = tone;
      verdict.dataset.tone = tone;
      render(verdict, icon(tone === 'ok' ? 'check' : 'warning'),
        h('span', null, tone === 'ok' ? t('admin.health.ok') : t('admin.health.issues', { count: fmtInt(list.length) })));
      const signature = JSON.stringify(list.map((item) => [item.id, item.text]));
      if (signature !== shown) {
        shown = signature;
        render(alerts, list.map((item) => h('li', { class: 'admin-alert', dataset: { tone: item.tone } },
          icon('warning'), h('span', { class: 'admin-alert-text' }, item.text),
          h('button', { type: 'button', class: 'admin-alert-go', 'aria-label': t('admin.alert.reviewLabel', { issue: item.text }),
            onclick: () => onreview(item.target) }, t('admin.alert.review'), icon('arrow_right')))));
      }
      for (const id of STATS) {
        const stat = stats[id];
        const cell = cells[id];
        cell.el.hidden = !stat;
        if (!stat) continue;
        cell.el.dataset.tone = stat.tone;
        render(cell.value, stat.value);
        render(cell.hint, stat.hint);
        render(cell.delta, stat.change === undefined ? null : stat.change === null ? null : trendChip(stat.change, 'up'));
      }
    },
  };
}
