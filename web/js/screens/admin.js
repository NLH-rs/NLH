import {
  ADMIN_LIST_LIMIT, DEPOSIT_STATUSES, SERIES_PERIODS, WITHDRAWAL_STATUSES,
  adminMode, aggregateSeries, assetSeries, bucketRanges, walletComparison, healthReport, netFlow, playerSeries, readAdmin,
  readOpenWithdrawals, relativeChange, signedChange, splitAssets, sumRows, topParts, usdMicro,
} from '../core/admin.js';
import { h, ltr, render } from '../core/dom.js';
import { assetLabel, fmtDateTime, fmtInt, fmtList, fmtPercent } from '../core/format.js';
import { dateFormat, t } from '../core/i18n.js';
import { go } from '../core/router.js';
import { allAssets, assetById, assetsChanged } from '../core/store.js';
import { button, iconButton } from '../ui/button.js';
import { sk } from '../ui/components.js';
import { detailDialog } from './admin-detail.js';
import { healthStrip } from './admin-health.js';
import { accountRef, addressRef, txRef } from './admin-links.js';
import { assetFilter, chartTile, kpiCard, segmented } from './admin-ui.js';
import { chipsUnit, countUnit, usdUnit } from './admin-units.js';

const MODES = { real: 'admin.real', play: 'network.play', unknown: 'admin.unknown' };
const PERIODS = { 7: 'admin.sevenDays', 30: 'admin.thirtyDays', 0: 'admin.allTime' };
const REPORTS = ['treasury', 'series', 'open', 'withdrawals', 'deposits'];
const FUNDS = { balances: 'cashier.tab.balances', escrow: 'admin.escrow', holds: 'admin.holds' };
const REVENUE = { rake: 'admin.rake', tournament_fee: 'admin.tournamentFee', withdrawal_fee: 'admin.withdrawalFee' };
const FLOWS = { deposited: 'admin.flowDeposited', granted: 'admin.flowGranted', withdrawn: 'admin.flowWithdrawn' };
const ONCHAIN = ['real', 'unknown'];
const ALL = ['real', 'play', 'unknown'];
const EVERY_ASSET = 'all';
const FEED_ROWS = 5;

const date = (ms) => h('time', { datetime: new Date(ms).toISOString() }, fmtDateTime(ms));
const count = (value) => ltr(fmtInt(value));
const code = (text) => h('code', null, text);
const caption = (text) => h('p', { class: 'muted' }, text);
const assetMode = (id) => adminMode(assetById(id));
const symbolOf = (id) => assetById(id)?.symbol ?? id;
/** The symbol, with the network when another asset shares it ("ETH (Base)"). */
const nameOf = (id) => {
  const asset = assetById(id);
  return asset && allAssets().filter((other) => other.symbol === asset.symbol).length > 1 ? assetLabel(asset) : symbolOf(id);
};
const symbols = (ids) => fmtList([...new Set(ids.map(nameOf))]);
const big = (value) => BigInt(value ?? 0);
const sum = (row, fields) => fields.reduce((total, field) => total + big(row[field]), 0n);
const percent = (share) => fmtPercent(share / 100);
const assetName = (id) => {
  const asset = assetById(id);
  return h('span', { class: 'admin-asset' }, asset && h('strong', null, asset.symbol),
    code(id), asset?.chain && h('small', null, asset.chain));
};
const statusLabel = (status) => {
  if (status === 'rejected') return t('cashier.rejected');
  if (status === 'credited') return t('admin.credited');
  return WITHDRAWAL_STATUSES.includes(status) ? t(`cashier.status.${status}`) : status;
};

function invariant(ok) {
  return h('span', { class: 'admin-invariant', dataset: { ok } },
    t(ok ? 'admin.invariantOk' : 'admin.invariantFailed'));
}

function facts(entries) {
  return h('dl', { class: 'admin-facts' }, entries.map(([label, value]) =>
    h('div', null, h('dt', null, t(label)), h('dd', null, value))));
}

function table(label, headings, rows, numeric = []) {
  const alignment = (i) => numeric.includes(headings[i]) ? 'num' : null;
  return h('div', { class: 'admin-table', tabindex: 0, role: 'region', 'aria-label': t(label) },
    h('table', null,
      h('thead', null, h('tr', null, headings.map((title, i) => h('th', { scope: 'col', class: alignment(i) }, t(title))))),
      h('tbody', null, rows.map((cells) => h('tr', null, cells.map((cell, i) => h('td', { class: alignment(i) }, cell)))))));
}

const statusBadge = (status) => h('span', { class: 'admin-status', dataset: { status } }, statusLabel(status));

function activityDialog() {
  const title = h('h2', { id: 'admin-record-title' });
  const body = h('div', { class: 'admin-record-body' });
  const el = h('dialog', { class: 'admin-record', 'aria-labelledby': title.id, closedby: 'any',
    onclose: () => { if (!el.open) render(body); },
  }, h('header', null, title, iconButton({ icon: 'close', label: t('admin.closeDetail'), onclick: () => el.close() })), body);
  return {
    el,
    close() { if (el.open) el.close(); render(body); },
    open(row, isDeposit, chain) {
      title.textContent = t(isDeposit ? 'admin.deposits' : 'admin.withdrawals');
      const reason = isDeposit ? row.reason : row.error;
      render(body,
        h('div', { class: 'admin-asset-head' }, assetName(row.asset), statusBadge(row.status)),
        facts([
          ['admin.recorded', date(row.created_at)], ['pref.amounts.chips', count(row.chips)],
          ['admin.baseUnits', count(row.amount)], isDeposit ? ['admin.dust', count(row.dust)] : ['admin.withdrawalFee', count(row.fee)],
        ]),
        reason && h('p', { class: 'msg', dataset: { kind: 'error' } }, reason),
        facts([
          ['admin.account', accountRef(row.account, { full: true })],
          ['admin.recordId', code(isDeposit ? row.transfer : row.id)],
          ...(!isDeposit ? [['common.network', ltr(chain)], ['admin.destination', addressRef(chain, row.address, { full: true })]] : []),
          ['admin.transaction', txRef(chain, isDeposit ? row.tx : row.tx_hash, { full: true })],
        ]));
      el.showModal();
      body.scrollTop = 0;
    },
  };
}

function activity(isDeposit, rows, record) {
  if (!rows.length) return caption(t('admin.noActivity', { limit: fmtInt(ADMIN_LIST_LIMIT) }));
  const chainOf = (row) => (isDeposit ? assetById(row.asset)?.chain_id : row.chain_id);
  return table(isDeposit ? 'admin.deposits' : 'admin.withdrawals',
    ['admin.details', 'lobby.status', 'pref.amounts.chips', 'combo.label', 'admin.recorded', 'admin.account', 'admin.transaction'],
    rows.map((row) => [
      button({ label: t('admin.details'), size: 'sm', onclick: () => record.open(row, isDeposit, chainOf(row)) }),
      statusBadge(row.status), count(row.chips), assetName(row.asset), date(row.created_at), accountRef(row.account),
      txRef(chainOf(row), isDeposit ? row.tx : row.tx_hash),
    ]), ['pref.amounts.chips']);
}

// Placeholders are built from the same containers and row counts as content.
const skFacts = (n) => h('dl', { class: 'admin-facts' }, Array.from({ length: n }, () =>
  h('div', null, h('dt', null, sk('line', 'w-60')), h('dd', null, sk('line', 'w-40')))));
const skTable = (rows) => h('div', { class: 'admin-table', 'aria-hidden': 'true' },
  Array.from({ length: rows }, () => h('div', { class: 'admin-sk-row' }, sk('line', 'w-80'))));

function panel(id, label, control) {
  const body = h('div', { class: 'admin-panel-body' });
  return {
    body,
    el: h('section', { class: 'card admin-panel', 'aria-labelledby': id },
      h('header', null, h('h2', { id, tabindex: -1 }, t(label)), control), body),
  };
}

function reportError(error) {
  // Never echo authentication responses or the credential itself.
  return error.code === 'admin_disabled' ? t('admin.disabled')
    : error.status === 401 || error.status === 403 ? t('admin.refused')
    : error.status === 0 ? t('error.network')
    : error.status ? t('error.request', { status: error.status }) : t('error.fallback');
}

const isAuthError = (error) => [401, 403].includes(error.status) || error.code === 'admin_disabled';

// ---- Chart data ------------------------------------------------------------

/** One column per server bucket; hourly buckets are labelled with the hour. */
const timePoints = (values, report) => {
  const hourly = report.bucket_ms < 86_400_000;
  const format = dateFormat(hourly ? { month: 'short', day: 'numeric', hour: 'numeric' } : { month: 'short', day: 'numeric' });
  const day = dateFormat({ month: 'short', day: 'numeric' });
  return bucketRanges(report).map(({ start, end }, i) => ({
    label: format.format(start), tick: day.format(start), range: `${format.format(start)} – ${format.format(end)}`, value: BigInt(values[i]),
  }));
};
const sumPoints = (points) => points.reduce((all, point) => all + point.value, 0n);
const categories = (labels, valueOf) => Object.entries(labels).map(([field, key]) => ({ label: t(key), value: valueOf(field) }));

export function mountAdmin(root) {
  let token = null;
  let verifying = false;
  let destroyed = false;
  let mode = 'real';
  let assetId = null;
  let days = 7;
  let hasUnknown = false;
  // Each request owns its slot. Replacing slots on lock (or a filter change)
  // makes every late response from the older request inert.
  let reports = {};
  const filters = { withdrawals: '', deposits: '' };
  const specs = {};
  const detail = detailDialog();
  const record = activityDialog();

  const refresh = button({ label: t('admin.refresh'), onclick: () => load(allKeys()) });
  const lockButton = button({ label: t('admin.lock'), variant: 'ghost', onclick: () => lock() });
  const modeSeg = segmented(t('admin.mode'), (value) => { mode = value; paint(); });
  const assetSeg = assetFilter(t('admin.asset'), (value) => { assetId = value; paint(); });
  const periodSeg = segmented(t('admin.period'), (value) => { days = Number(value); load(['series']); });
  const feedSeg = (resource, statuses) => {
    const seg = segmented(t('lobby.status'), (value) => change(resource, value));
    seg.options = [['', t('admin.allStatuses')], ...statuses.map((status) => [status, statusLabel(status)])];
    return seg;
  };
  const withdrawalSeg = feedSeg('withdrawals', WITHDRAWAL_STATUSES);
  const depositSeg = feedSeg('deposits', DEPOSIT_STATUSES);

  const open = (id) => (opener) => detail.open(() => specs[id], opener);

  // ---- How a scope reads: one asset, or every asset of the mode in a common value.
  const field = (ctx, names) => (ctx.agg ? sumRows(ctx.rows, names, assetById).total : sum(ctx.row, names));
  const partsText = (parts) => {
    const { top, rest } = topParts(parts);
    return [...top.map((part) => `${nameOf(part.asset)} ${percent(part.share)}`),
      rest.count ? t('admin.otherAssets', { share: percent(rest.share) }) : null].filter(Boolean).join(' · ');
  };
  const excludedNote = (ctx) => (ctx.excluded.length ? t('admin.usdExcluded', { assets: symbols(ctx.excluded) }) : '');
  const approx = (ctx, chips) => {
    const micro = ctx.agg || !ctx.asset ? null : usdMicro(chips, ctx.asset);
    return micro === null ? null : t('admin.approx', { amount: usdUnit().compact(micro) });
  };
  /** The secondary line of a card: the largest assets, or the dollar value of a single one. */
  const secondary = (ctx, parts, total) => (ctx.agg
    ? { sub: partsText(parts), subTip: [partsText(parts), excludedNote(ctx)].filter(Boolean).join('. ') }
    : { sub: approx(ctx, total) });
  const scopeText = (ctx, timed) => [ctx.agg ? t('admin.allAssets') : nameOf(ctx.row.asset), t(MODES[mode]), timed ? t(PERIODS[days]) : null].filter(Boolean).join(' · ');
  const detailNote = (ctx, parts) => [parts && partsText(parts) && t('admin.detail.topParts', { parts: partsText(parts) }), excludedNote(ctx)].filter(Boolean).join('. ') || null;
  const periodControls = () => ({
    periods: Object.entries(PERIODS).map(([value, key]) => [value, t(key)]), period: days,
    onperiod: (value) => { days = Number(value); load(['series']); },
  });

  /** KPI of a money series: total, buckets, the change from the previous period (none for all time) and the largest assets. */
  const flow = (ctx, key, good) => {
    const series = ctx.ser[key];
    return {
      value: ltr(ctx.unit.compact(series.total)), suffix: ctx.unit.suffix, series: series.buckets, good,
      ...(series.previous == null ? { note: t('admin.allTime') } : { change: relativeChange(series.total, series.previous) }),
      ...secondary(ctx, ctx.ser.parts?.[key] ?? [], series.total),
    };
  };
  /** A chart of one money series over time. */
  const overTime = (key) => (ctx) => {
    const series = ctx.ser[key];
    return {
      spec: {
        kind: 'columns', unit: ctx.unit, subtitle: scopeText(ctx, true), points: timePoints(series.buckets, ctx.report), ...periodControls(),
        summary: { label: t('admin.detail.totalIn', { period: t(PERIODS[days]) }), value: ctx.unit.exact(series.total),
          ...(series.previous == null ? {} : { change: relativeChange(series.total, series.previous), good: key === 'withdrawals' ? 'neutral' : 'up' }) },
        note: detailNote(ctx, ctx.ser.parts?.[key]),
      },
      summary: t('admin.total', { amount: ctx.unit.compact(series.total) }),
    };
  };
  const unitFoot = (ctx) => (ctx.agg && mode === 'real' ? t('admin.usdFoot') : t('admin.chipUnits'));

  // KPI cards. `needs` are the reports a card reads; `modes` where it applies.
  const kpiDefs = [
    { id: 'revenue', icon: 'cash', label: t('admin.revenue'), modes: ALL, needs: ['treasury', 'series'], chart: 'revenueTime',
      build: (ctx) => flow(ctx, 'revenue', 'up') },
    { id: 'deposits', icon: 'deposit', label: t('admin.deposits'), modes: ONCHAIN, needs: ['treasury', 'series'], chart: 'depositsTime',
      build: (ctx) => flow(ctx, 'deposits', 'up') },
    { id: 'granted', icon: 'chip', label: t('admin.grants'), modes: ['play'], needs: ['treasury'], chart: 'flows',
      build(ctx) {
        const total = field(ctx, ['granted']);
        return { value: ltr(ctx.unit.compact(total)), suffix: ctx.unit.suffix, note: t('admin.snapshot'),
          ...secondary(ctx, ctx.agg ? sumRows(ctx.rows, ['granted'], assetById).parts : [], total) };
      } },
    { id: 'withdrawals', icon: 'withdraw', label: t('admin.withdrawals'), modes: ONCHAIN, needs: ['treasury', 'series'], chart: 'withdrawalsTime',
      build: (ctx) => flow(ctx, 'withdrawals', 'neutral') },
    { id: 'players', icon: 'users', label: t('admin.players'), modes: ALL, needs: ['series'], chart: 'newPlayers', perAsset: false,
      build: ({ ply }) => ({ value: count(ply.registered), series: ply.new.buckets.map(BigInt),
        change: relativeChange(ply.new.total, ply.new.previous), good: 'up',
        sub: `${t('admin.newPlayers')}: ${fmtInt(ply.new.total)}`,
        foot: null }) },
    { id: 'funds', icon: 'layers', label: t('admin.liabilities'), modes: ALL, needs: ['treasury'], chart: 'funds',
      build(ctx) {
        const fields = Object.keys(FUNDS);
        const parts = fields.map((name) => field(ctx, [name]));
        const all = parts.reduce((a, b) => a + b, 0n);
        const share = (part) => (all === 0n ? 0 : Number(part * 10_000n / all) / 100);
        return { value: ltr(ctx.unit.compact(all)), suffix: ctx.unit.suffix, note: t('admin.snapshot'),
          ...secondary(ctx, ctx.agg ? sumRows(ctx.rows, fields, assetById).parts : [], all),
          foot: h('div', { class: 'admin-stack', 'aria-hidden': 'true' }, parts.map((part, i) =>
            h('span', { dataset: { part: i }, vars: { width: `${share(part)}%` } }))) };
      } },
  ];

  // Compact charts, grouped by topic.
  const tileDefs = [
    { id: 'funds', group: 'treasury', title: t('admin.chart.funds'), modes: ALL, needs: ['treasury'],
      build(ctx) {
        const points = categories(FUNDS, (name) => field(ctx, [name]));
        const all = sumPoints(points);
        return { spec: { kind: 'bars', showShares: true, unit: ctx.unit, subtitle: scopeText(ctx), points,
          summary: { label: t('admin.snapshot'), value: ctx.unit.exact(all) },
          note: detailNote(ctx, ctx.agg ? sumRows(ctx.rows, Object.keys(FUNDS), assetById).parts : null) },
        summary: t('admin.total', { amount: ctx.unit.compact(all) }) };
      } },
    { id: 'flows', group: 'treasury', title: t('admin.chart.flows'), modes: ALL, needs: ['treasury'],
      build(ctx) {
        return { spec: { kind: 'bars', unit: ctx.unit, subtitle: scopeText(ctx), points: categories(FLOWS, (name) => field(ctx, [name])),
          note: detailNote(ctx, null) },
        summary: unitFoot(ctx) };
      } },
    { id: 'coverage', group: 'treasury', title: t('admin.chart.coverage'), modes: ONCHAIN, needs: ['treasury'],
      build(ctx) {
        if (!ctx.tr.hot_wallet) return { empty: t('admin.noWallet') };
        const { wallet, owed, unreadable, available } = walletComparison(ctx, Object.keys(FUNDS), assetById);
        const warning = unreadable.length ? t('admin.alert.unreadable', { assets: symbols(unreadable) }) : null;
        if (!available) return { error: warning };
        const points = [{ label: t('admin.wallet'), value: wallet }, { label: t('admin.liabilities'), value: owed }];
        return { spec: { kind: 'bars', unit: ctx.unit, subtitle: scopeText(ctx), points,
          summary: { label: t('admin.wallet'), value: ctx.unit.exact(wallet) }, note: [warning, detailNote(ctx, null)].filter(Boolean).join('. ') },
        summary: warning || unitFoot(ctx) };
      } },
    { id: 'revenueTime', group: 'revenue', timed: true, title: t('admin.chart.revenueTime'), modes: ALL, needs: ['treasury', 'series'], build: overTime('revenue') },
    { id: 'revenueSource', group: 'revenue', timed: true, title: t('admin.chart.revenueSource'), modes: ALL, needs: ['treasury', 'series'],
      build(ctx) {
        const points = categories(REVENUE, (name) => ctx.ser.kinds[name]);
        const all = sumPoints(points);
        return { spec: { kind: 'bars', showShares: true, unit: ctx.unit, subtitle: scopeText(ctx, true), points, ...periodControls(),
          summary: { label: t('admin.detail.totalIn', { period: t(PERIODS[days]) }), value: ctx.unit.exact(all) }, note: detailNote(ctx, null) },
        summary: t('admin.total', { amount: ctx.unit.compact(all) }) };
      } },
    { id: 'depositsTime', group: 'payments', timed: true, title: t('admin.chart.depositsTime'), modes: ONCHAIN, needs: ['treasury', 'series'], build: overTime('deposits') },
    { id: 'withdrawalsTime', group: 'payments', timed: true, title: t('admin.chart.withdrawalsTime'), modes: ONCHAIN, needs: ['treasury', 'series'], build: overTime('withdrawals') },
    ...[['newPlayers', 'new', 'admin.chart.newPlayers'], ['activePlayers', 'active', 'admin.chart.activePlayers']]
      .map(([id, key, title]) => ({
        id, group: 'games', title: t(title), modes: ALL, needs: ['series'], perAsset: false, timed: true,
        build: ({ ply, report }) => ({
          spec: { kind: 'columns', unit: countUnit(), subtitle: [t(MODES[mode]), t(PERIODS[days])].join(' · '), points: timePoints(ply[key].buckets, report), ...periodControls(),
            summary: { label: t('admin.detail.totalIn', { period: t(PERIODS[days]) }), value: fmtInt(ply[key].total),
              ...(ply[key].previous == null ? {} : { change: relativeChange(ply[key].total, ply[key].previous), good: 'up' }) } },
          summary: t('admin.total', { amount: fmtInt(ply[key].total) }),
        }),
      })),
    { id: 'withdrawalStatus', group: 'payments', title: t('admin.chart.withdrawalStatus'), modes: ONCHAIN, needs: ['treasury'], perAsset: false,
      build({ tr }) {
        const points = WITHDRAWAL_STATUSES.map((status) => ({ label: statusLabel(status), value: big(tr.withdrawals[status]) }));
        return { spec: { kind: 'bars', showShares: true, unit: countUnit(), subtitle: t('admin.allAssets'), points,
          summary: { label: t('admin.snapshot'), value: fmtInt(sumPoints(points)) } }, summary: t('admin.allAssets') };
      } },
    { id: 'games', group: 'games', title: t('admin.chart.games'), modes: ALL, needs: ['treasury'], perAsset: false,
      build({ tr }) {
        const points = [{ label: t('admin.liveTables'), value: big(tr.games.tables) }, { label: t('admin.liveTournaments'), value: big(tr.games.tournaments) }];
        return { spec: { kind: 'bars', unit: countUnit(), subtitle: t('admin.snapshot'), points,
          summary: { label: t('admin.snapshot'), value: fmtInt(sumPoints(points)) } }, summary: t('admin.snapshot') };
      } },
  ];
  const GROUPS = [['treasury', 'admin.treasury'], ['revenue', 'admin.revenue'], ['payments', 'admin.group.payments'], ['games', 'admin.group.games']];

  for (const def of kpiDefs) def.card = kpiCard({ label: def.label, icon: def.icon, onexpand: open(def.chart) });
  for (const def of tileDefs) def.card = chartTile({ title: def.title, onexpand: open(def.id) });
  const groupEls = GROUPS.map(([id, label]) => ({
    id,
    el: h('section', { class: 'admin-group', 'aria-labelledby': `admin-group-${id}` },
      h('h2', { id: `admin-group-${id}` }, t(label)),
      h('div', { class: 'admin-tiles' }, tileDefs.filter((def) => def.group === id).map((def) => def.card.el))),
  }));

  const health = healthStrip({ onreview: (target) => review(target) });
  const scope = h('p', { class: 'admin-scope muted', hidden: true });
  const details = panel('admin-details', 'admin.assetDetails');
  const wallet = panel('admin-wallet', 'admin.wallet');
  const withdrawals = panel('admin-withdrawals', 'admin.withdrawals', withdrawalSeg.el);
  const deposits = panel('admin-deposits', 'admin.deposits', depositSeg.el);

  const content = h('div', { class: 'admin-content', inert: true },
    h('div', { class: 'admin-toolbar' },
      h('div', { class: 'admin-filters' }, modeSeg.el, assetSeg.el), periodSeg.el),
    scope,
    health.el,
    h('section', { class: 'admin-kpis', 'aria-label': t('admin.keyFigures') }, kpiDefs.map((def) => def.card.el)),
    groupEls.map((group) => group.el),
    details.el, wallet.el, withdrawals.el, deposits.el);
  const actions = h('div', { class: 'admin-actions', hidden: true }, refresh, lockButton);
  const heading = h('h1', { tabindex: -1 }, t('admin.title'));
  const page = h('div', { class: 'page admin-page' },
    h('header', { class: 'admin-head' }, h('div', null, heading, caption(t('admin.readOnly'))), actions), content);

  const input = h('input', { id: 'admin-token', class: 'input', type: 'password',
    required: true, autocomplete: 'off', spellcheck: 'false', autocapitalize: 'off', autofocus: true, dir: 'ltr' });
  const message = h('p', { class: 'msg', role: 'alert' });
  const progress = h('p', { class: 'msg', role: 'status' });
  const submit = button({ label: t('admin.unlock'), type: 'submit', variant: 'primary' });
  const dialog = h('dialog', {
    class: 'admin-dialog', 'aria-labelledby': 'admin-dialog-title', 'aria-describedby': 'admin-token-hint',
    oncancel: (event) => { event.preventDefault(); go('/'); },
  }, h('header', null, h('h2', { id: 'admin-dialog-title' }, t('admin.unlockTitle'))),
  h('form', { autocomplete: 'off', onsubmit: (event) => {
    event.preventDefault();
    if (verifying) return;
    const value = input.value.trim();
    input.value = '';
    if (!value) { input.focus(); return; }
    token = value;
    verifying = true;
    input.disabled = submit.disabled = true;
    message.textContent = '';
    progress.textContent = t('admin.verifying');
    load(allKeys());
  } },
  h('p', { id: 'admin-token-hint' }, t('admin.tokenHint')),
  h('div', { class: 'field' }, h('label', { for: input.id }, t('admin.token')), input),
  message, progress, h('div', { class: 'admin-actions' },
    button({ label: t('common.backToLobby'), variant: 'ghost', href: '/' }), submit)));

  function forget(error) {
    token = null;
    verifying = false;
    reports = {};
    mode = 'real';
    assetId = null;
    hasUnknown = false;
    filters.withdrawals = filters.deposits = '';
    detail.close();
    record.close();
    actions.hidden = true;
    content.inert = true;
    input.value = '';
    progress.textContent = '';
    message.textContent = error ? reportError(error) : '';
    input.disabled = submit.disabled = false;
    paint();
  }

  function lock(error) {
    forget(error);
    if (!dialog.open) dialog.showModal();
    input.focus();
  }

  function allKeys() {
    return REPORTS;
  }

  function change(resource, value) {
    filters[resource] = value;
    load([resource]);
  }

  function request(key) {
    if (key === 'treasury') return readAdmin('treasury', token);
    if (key === 'series') return readAdmin('series', token, { period: SERIES_PERIODS[days] });
    if (key === 'open') return readOpenWithdrawals(token);
    return readAdmin(key, token, { status: filters[key] });
  }

  function load(keys) {
    if (!token || destroyed) return;
    for (const key of keys) {
      const slot = reports[key] = { pending: true };
      request(key).then(
        (data) => settle(key, slot, data),
        (error) => settle(key, slot, null, error),
      );
    }
    paint();
  }

  function settle(key, slot, data, error) {
    if (destroyed || reports[key] !== slot) return;
    if (error && isAuthError(error)) return lock(error);
    Object.assign(slot, { data, error, pending: false });
    if (verifying && !REPORTS.some((name) => reports[name].pending)) {
      const firstError = REPORTS.map((name) => reports[name].error).find(Boolean);
      if (REPORTS.every((name) => !reports[name].data)) return lock(firstError);
      verifying = false;
      progress.textContent = '';
      actions.hidden = false;
      content.inert = false;
      dialog.close();
      heading.focus();
    }
    paint();
  }

  /** Brings the operator to the place that fixes an alert: its filter set, its panel scrolled to and focused. */
  function review(target) {
    const own = target.asset ? assetMode(target.asset) : null;
    if (own) mode = own;
    if (target.kind === 'ledger' && target.asset) assetId = target.asset;
    let place = details;
    if (target.kind === 'wallet') place = wallet;
    if (target.kind === 'deposits') { place = deposits; filters.deposits = 'rejected'; load(['deposits']); }
    if (target.kind === 'withdrawals') { place = withdrawals; filters.withdrawals = target.status ?? ''; load(['withdrawals']); }
    paint();
    place.el.querySelector('h2').focus({ preventScroll: true });
    place.el.scrollIntoView({ block: 'start', behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
  }

  /** The state and, once every needed report is in, the data context of a card. */
  function resolve(def, ctx) {
    const slots = def.needs.map((key) => reports[key]);
    if (slots.some((slot) => !slot || slot.pending)) return ['pending'];
    const failed = slots.find((slot) => slot.error || !slot.data);
    if (failed) return ['error', { message: failed.error ? reportError(failed.error) : t('error.fallback') }];
    if (def.perAsset !== false && !ctx.row && !ctx.agg) return ['empty', { message: t('admin.noAssets') }];
    if (def.perAsset !== false && ctx.agg && !ctx.included.length) return ['empty', { message: t('admin.usdNone') }];
    const result = def.build(ctx);
    if (result.empty) return ['empty', { message: result.empty }];
    if (result.error) return ['error', { message: result.error }];
    return ['ready', result];
  }

  /** The reports of the selected assets: one asset, or all of the mode added up in a common value. */
  function context(tr, rows) {
    const agg = assetId === EVERY_ASSET;
    const row = agg ? null : rows.find((entry) => entry.asset === assetId);
    const ids = rows.map((entry) => entry.asset);
    const report = reports.series?.data;
    const split = agg ? splitAssets(ids, assetById) : { included: row ? [assetId] : [], excluded: [] };
    const ser = !report ? null : agg ? aggregateSeries(report, ids, assetById) : row ? assetSeries(report, assetId) : null;
    return { tr, rows, row, agg, ...split, report, ser, ply: playerSeries(report), asset: agg ? null : assetById(assetId),
      unit: agg && mode === 'real' ? usdUnit() : chipsUnit() };
  }

  /** Net flow of the scope for the health strip: deposits minus withdrawals, real money only. */
  function netOf(ctx) {
    if (mode !== 'real' || !ctx.ser || (ctx.agg && !ctx.included.length)) return undefined;
    const net = netFlow(ctx.ser);
    const sign = net.total > 0n ? '+' : '';
    return { value: ltr(`${sign}${ctx.unit.compact(net.total)}${ctx.unit.suffix ? ` ${ctx.unit.suffix}` : ''}`),
      negative: net.total < 0n, change: signedChange(net.total, net.previous) };
  }

  function paint() {
    const tr = reports.treasury?.data;
    hasUnknown ||= [
      ...(tr?.assets ?? []), ...(reports.withdrawals?.data ?? []), ...(reports.deposits?.data ?? []),
    ].some((row) => assetMode(row.asset) === 'unknown') ||
      Object.keys(tr?.hot_wallet?.balances ?? {}).some((id) => assetMode(id) === 'unknown');
    const scoped = (rows) => rows.filter((row) => assetMode(row.asset) === mode);
    const assets = scoped(tr?.assets ?? []);
    const choices = assets.length > 1 && mode !== 'unknown' ? [EVERY_ASSET, ...assets.map((row) => row.asset)] : assets.map((row) => row.asset);
    if (tr && !choices.includes(assetId)) assetId = choices[0] ?? null;

    // The same symbol on two networks needs the network to tell them apart.
    const twins = (id) => assets.filter((row) => symbolOf(row.asset) === symbolOf(id)).length > 1;
    const label = (id) => (twins(id) && assetById(id)?.chain ? `${symbolOf(id)} · ${assetById(id).chain}` : symbolOf(id));
    modeSeg.set(Object.entries(MODES).filter(([value]) => value !== 'unknown' || hasUnknown).map(([value, key]) => [value, t(key)]), mode);
    assetSeg.set(choices.map((id) => (id === EVERY_ASSET
      ? { id, label: t('admin.assetAll'), all: mode === 'real' } : { id, label: label(id), asset: assetById(id) })), assetId);
    periodSeg.set(Object.entries(PERIODS).map(([value, key]) => [value, t(key)]), days);
    withdrawalSeg.set(withdrawalSeg.options, filters.withdrawals);
    depositSeg.set(depositSeg.options, filters.deposits);
    refresh.disabled = Boolean(token) && REPORTS.some((key) => reports[key]?.pending);

    const ctx = context(tr, assets);
    scope.hidden = !(ctx.agg && mode === 'real');
    scope.textContent = scope.hidden ? '' : [t('admin.usdNote'), excludedNote(ctx)].filter(Boolean).join(' ');

    for (const def of kpiDefs) {
      def.card.el.hidden = !def.modes.includes(mode);
      if (!def.card.el.hidden) def.card.show(...resolve(def, ctx));
    }
    for (const def of tileDefs) {
      def.card.el.hidden = !def.modes.includes(mode);
      if (def.card.el.hidden) { delete specs[def.id]; continue; }
      const [state, data] = resolve(def, ctx);
      // The detail view follows the tile through loading and failure too.
      specs[def.id] = state === 'ready' ? { state, ...data.spec, title: def.title }
        : { state, message: data?.message, title: def.title, ...(def.timed ? periodControls() : {}) };
      def.card.show(state, data);
    }
    for (const group of groupEls) group.el.hidden = tileDefs.every((def) => def.group !== group.id || def.card.el.hidden);
    detail.refresh();

    const stateOf = (keys) => {
      const slots = keys.map((key) => reports[key]);
      if (slots.some((slot) => !slot || slot.pending)) return ['pending'];
      const failed = slots.find((slot) => slot.error || !slot.data);
      return failed ? ['error', failed.error ? reportError(failed.error) : t('error.fallback')] : ['ready'];
    };
    const [healthState, healthProblem] = stateOf(['treasury']);
    const settled = healthState === 'ready' && ['series', 'open'].every((key) => reports[key] && !reports[key].pending);
    if (healthState === 'ready' && !settled) health.show('pending');
    else if (healthState === 'error') health.show('error', { message: healthProblem });
    else if (healthState === 'pending') health.show('pending');
    else {
      health.show('ready', {
        health: healthReport({ treasury: tr, open: reports.open?.data, report: reports.series?.data, assetOf: assetById }),
        net: netOf(ctx), period: t(PERIODS[days]), symbols,
      });
    }

    const fill = (p, keys, skeleton, draw) => {
      const [state, problem] = stateOf(keys);
      if (state === 'pending') render(p.body, skeleton);
      else if (state === 'error') render(p.body, h('p', { class: 'msg', role: 'alert', dataset: { kind: 'error' } }, problem));
      else render(p.body, draw());
      p.body.setAttribute('aria-busy', String(state === 'pending'));
    };

    const row = ctx.row;
    fill(details, ['treasury'], skFacts(8), () => {
      if (ctx.agg) {
        return table('admin.assetDetails', ['combo.label', 'admin.books', 'admin.openWithdrawals', 'admin.rejectedDeposits', 'admin.liabilities'],
          assets.map((entry) => [assetName(entry.asset), invariant(entry.invariant_ok), count(entry.open_withdrawals), count(entry.rejected_deposits),
            count(sum(entry, Object.keys(FUNDS)))]), ['admin.openWithdrawals', 'admin.rejectedDeposits', 'admin.liabilities']);
      }
      return !row ? caption(t('admin.noAssets')) : [
        h('div', { class: 'admin-asset-head' }, assetName(row.asset), invariant(row.invariant_ok)),
        facts([
          ['admin.deposited', count(row.deposited)],
          ['admin.granted', count(row.granted)],
          ['admin.withdrawn', count(row.withdrawn)],
          ['admin.openWithdrawals', count(row.open_withdrawals)],
          ['admin.rejectedDeposits', count(row.rejected_deposits)],
          ['admin.dust', count(row.dust)],
          ['admin.rejectedAmount', count(row.rejected_base_units)],
        ]),
      ];
    });
    wallet.el.hidden = mode === 'play';
    if (wallet.el.hidden) render(wallet.body);
    else fill(wallet, ['treasury'], skTable(2), () => {
      const hotWallet = tr.hot_wallet;
      if (!hotWallet) return caption(t('admin.noWallet'));
      const balances = Object.entries(hotWallet.balances).filter(([id]) => assetMode(id) === mode);
      if (!balances.length) return caption(t('admin.noAssets'));
      return [addressRef(null, hotWallet.address, { full: true }),
        table('admin.wallet', ['combo.label', 'pref.amounts.chips', 'admin.baseUnits', 'admin.explorer'],
          balances.map(([id, balance]) => [assetName(id),
            balance.chips == null ? caption(balance.error || t('error.fallback')) : count(balance.chips),
            balance.base_units == null ? '—' : count(balance.base_units),
            addressRef(assetById(id)?.chain_id, hotWallet.address, { onlyLinked: true, copy: false })]), ['pref.amounts.chips', 'admin.baseUnits'])];
    });
    // Play assets do not normally have on-chain receipts or withdrawals.
    // Still render any rows the API actually classifies to such an asset.
    for (const [resource, p] of [['withdrawals', withdrawals], ['deposits', deposits]]) {
      const rows = reports[resource]?.data;
      p.el.hidden = mode === 'play' && !scoped(rows ?? []).length;
      if (p.el.hidden) render(p.body);
      else fill(p, [resource], skTable(FEED_ROWS), () => activity(resource === 'deposits', scoped(rows), record));
    }
  }

  render(root, page, dialog, detail.el, record.el);
  lock();
  // Leaving the document can put the entire DOM in the browser's back/forward
  // cache without destroying the SPA. Scrub it before that snapshot.
  const onPageHide = () => forget();
  const onPageShow = (event) => { if (event.persisted) lock(); };
  window.addEventListener('pagehide', onPageHide);
  window.addEventListener('pageshow', onPageShow);
  const off = assetsChanged.on(paint);
  return {
    destroy() {
      destroyed = true;
      forget();
      if (dialog.open) dialog.close();
      detail.close();
      window.removeEventListener('pagehide', onPageHide);
      window.removeEventListener('pageshow', onPageShow);
      off();
    },
  };
}
