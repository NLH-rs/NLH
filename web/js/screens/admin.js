import {
  ADMIN_LIST_LIMIT, DEPOSIT_STATUSES, SERIES_PERIODS, WITHDRAWAL_STATUSES,
  adminMode, assetSeries, bucketRanges, playerSeries, readAdmin, relativeChange,
} from '../core/admin.js';
import { h, ltr, render } from '../core/dom.js';
import { fmtDateTime, fmtInt } from '../core/format.js';
import { dateFormat, t } from '../core/i18n.js';
import { go } from '../core/router.js';
import { assetById, assetsChanged } from '../core/store.js';
import { button } from '../ui/button.js';
import { sk } from '../ui/components.js';
import { detailDialog } from './admin-detail.js';
import { chartTile, kpiCard, segmented, short } from './admin-ui.js';

const MODES = { real: 'admin.real', play: 'network.play', unknown: 'admin.unknown' };
const PERIODS = { 7: 'admin.sevenDays', 30: 'admin.thirtyDays', 0: 'admin.allTime' };
const REPORTS = ['treasury', 'series', 'withdrawals', 'deposits'];
const FUNDS = { balances: 'cashier.tab.balances', escrow: 'admin.escrow', holds: 'admin.holds' };
const REVENUE = { rake: 'admin.rake', tournament_fee: 'admin.tournamentFee', withdrawal_fee: 'admin.withdrawalFee' };
const FLOWS = { deposited: 'admin.flowDeposited', granted: 'admin.flowGranted', withdrawn: 'admin.flowWithdrawn' };
const ONCHAIN = ['real', 'unknown'];
const ALL = ['real', 'play', 'unknown'];
const FEED_ROWS = 5;

const date = (ms) => h('time', { datetime: new Date(ms).toISOString() }, fmtDateTime(ms));
const count = (value) => ltr(fmtInt(value));
const code = (text) => h('code', null, text);
const caption = (text) => h('p', { class: 'muted' }, text);
const assetMode = (id) => adminMode(assetById(id));
const symbolOf = (id) => assetById(id)?.symbol ?? id;
const big = (value) => BigInt(value ?? 0);
const sum = (row, fields) => fields.reduce((total, field) => total + big(row[field]), 0n);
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

function table(label, headings, rows) {
  return h('div', { class: 'admin-table', tabindex: 0, role: 'region', 'aria-label': t(label) },
    h('table', null,
      h('thead', null, h('tr', null, headings.map((title) => h('th', { scope: 'col' }, t(title))))),
      h('tbody', null, rows.map((cells) => h('tr', null, cells.map((cell) => h('td', null, cell)))))));
}

function activity(isDeposit, rows) {
  if (!rows.length) return caption(t('admin.noActivity', { limit: fmtInt(ADMIN_LIST_LIMIT) }));
  return table(isDeposit ? 'admin.deposits' : 'admin.withdrawals',
    ['admin.recorded', 'admin.account', 'combo.label', 'lobby.status', 'pref.amounts.chips', 'admin.baseUnits', 'admin.details'],
    rows.map((row) => [
      date(row.created_at), code(row.account), assetName(row.asset), statusLabel(row.status), count(row.chips), count(row.amount),
      h('details', null, h('summary', null, t('admin.details')),
        facts([
          ['admin.recordId', code(isDeposit ? row.transfer : row.id)],
          ['admin.transaction', code((isDeposit ? row.tx : row.tx_hash) ?? '—')],
          ...(isDeposit ? [['admin.dust', count(row.dust)]] : [
            ['common.network', ltr(row.chain_id)],
            ['admin.destination', code(row.address)],
            ['admin.withdrawalFee', count(row.fee)],
          ]),
        ]),
        (isDeposit ? row.reason : row.error) && caption(isDeposit ? row.reason : row.error)),
    ]));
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
      h('header', null, h('h2', { id }, t(label)), control), body),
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

const unit = () => t('pref.amounts.chips');
const countUnit = () => t('admin.count');

/** One column per server bucket; hourly buckets are labelled with the hour. */
const timePoints = (values, report) => {
  const format = dateFormat(report.bucket_ms < 86_400_000
    ? { month: 'short', day: 'numeric', hour: 'numeric' } : { month: 'short', day: 'numeric' });
  return bucketRanges(report).map(({ start, end }, i) => ({
    label: format.format(start), range: `${format.format(start)} – ${format.format(end)}`, value: BigInt(values[i]),
  }));
};
/** KPI of a money series: total, buckets and the change from the previous period (none for all time). */
const flow = (series, good) => ({
  value: short(series.total), series: series.buckets, good,
  ...(series.previous == null ? { note: t('admin.allTime') } : { change: relativeChange(series.total, series.previous) }),
});
const categories = (labels, row) => Object.entries(labels).map(([field, key]) => ({ label: t(key), value: big(row[field]) }));
const total = (points) => t('admin.total', { amount: fmtInt(points.reduce((all, point) => all + point.value, 0n)) });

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

  const refresh = button({ label: t('admin.refresh'), onclick: () => load(allKeys()) });
  const lockButton = button({ label: t('admin.lock'), variant: 'ghost', onclick: () => lock() });
  const modeSeg = segmented(t('admin.mode'), (value) => { mode = value; paint(); });
  const assetSeg = segmented(t('admin.asset'), (value) => { assetId = value; paint(); });
  const periodSeg = segmented(t('admin.period'), (value) => { days = Number(value); load(['series']); });
  const feedSeg = (resource, statuses) => {
    const seg = segmented(t('lobby.status'), (value) => change(resource, value));
    seg.options = [['', t('admin.allStatuses')], ...statuses.map((status) => [status, statusLabel(status)])];
    return seg;
  };
  const withdrawalSeg = feedSeg('withdrawals', WITHDRAWAL_STATUSES);
  const depositSeg = feedSeg('deposits', DEPOSIT_STATUSES);

  const open = (id) => (opener) => detail.open(() => specs[id], opener);

  // KPI cards. `needs` are the reports a card reads; `modes` where it applies.
  const kpiDefs = [
    { id: 'revenue', label: t('admin.revenue'), modes: ALL, needs: ['treasury', 'series'], chart: 'revenueTime',
      build: ({ ser }) => flow(ser.revenue, 'up') },
    { id: 'deposits', label: t('admin.deposits'), modes: ONCHAIN, needs: ['treasury', 'series'], chart: 'depositsTime',
      build: ({ ser }) => flow(ser.deposits, 'up') },
    { id: 'granted', label: t('admin.grants'), modes: ['play'], needs: ['treasury'], chart: 'flows',
      build: ({ row }) => ({ value: short(row.granted), note: t('admin.snapshot'), foot: caption(t('admin.chipUnits')) }) },
    { id: 'withdrawals', label: t('admin.withdrawals'), modes: ONCHAIN, needs: ['treasury', 'series'], chart: 'withdrawalsTime',
      build: ({ ser }) => flow(ser.withdrawals, 'neutral') },
    { id: 'players', label: t('admin.players'), modes: ALL, needs: ['series'], chart: 'newPlayers', perAsset: false,
      build: ({ ply }) => ({ value: count(ply.registered), series: ply.new.buckets.map(BigInt),
        change: relativeChange(ply.new.total, ply.new.previous), good: 'up',
        foot: h('span', { class: 'muted' }, h('span', null, t('admin.newPlayers'), ': ', count(ply.new.total)),
          h('span', null, t('admin.activePlayers'), ': ', count(ply.active.total))) }) },
    { id: 'funds', label: t('admin.liabilities'), modes: ALL, needs: ['treasury'], chart: 'funds',
      build({ row }) {
        const parts = Object.keys(FUNDS).map((field) => big(row[field]));
        const all = parts.reduce((a, b) => a + b, 0n);
        const share = (part) => (all === 0n ? 0 : Number(part * 10_000n / all) / 100);
        return { value: short(all), note: t('admin.snapshot'),
          foot: h('div', { class: 'admin-stack', 'aria-hidden': 'true' }, parts.map((part, i) =>
            h('span', { dataset: { part: i }, vars: { width: `${share(part)}%` } }))) };
      } },
    { id: 'games', label: t('admin.liveGames'), modes: ALL, needs: ['treasury'], chart: 'games', perAsset: false,
      build: ({ tr }) => ({ value: count(tr.games.tables + tr.games.tournaments), note: t('admin.snapshot'),
        foot: h('span', { class: 'muted' }, h('span', null, t('admin.liveTables'), ': ', count(tr.games.tables)),
          h('span', null, t('admin.liveTournaments'), ': ', count(tr.games.tournaments))) }) },
    { id: 'books', label: t('admin.books'), modes: ALL, needs: ['treasury'], chart: 'withdrawalStatus', perAsset: false,
      build: ({ tr }) => ({ value: invariant(tr.invariant_ok), note: t('admin.allAssets'),
        foot: h('span', { class: 'muted' }, t('admin.openWithdrawals'), ': ',
          count(tr.assets.reduce((all, asset) => all + asset.open_withdrawals, 0))) }) },
  ];

  // Compact charts, grouped by topic.
  const tileDefs = [
    { id: 'funds', group: 'treasury', title: t('admin.chart.funds'), modes: ALL, needs: ['treasury'],
      build({ row }) {
        const points = categories(FUNDS, row);
        return { spec: { kind: 'bars', unit: unit(), subtitle: symbolOf(row.asset), points }, summary: total(points) };
      } },
    { id: 'flows', group: 'treasury', title: t('admin.chart.flows'), modes: ALL, needs: ['treasury'],
      build({ row }) {
        const points = categories(FLOWS, row);
        return { spec: { kind: 'bars', unit: unit(), subtitle: symbolOf(row.asset), points }, summary: t('admin.chipUnits') };
      } },
    { id: 'coverage', group: 'treasury', title: t('admin.chart.coverage'), modes: ONCHAIN, needs: ['treasury'],
      build({ tr, row }) {
        const wallet = tr.hot_wallet?.balances?.[row.asset];
        if (!tr.hot_wallet || !wallet) return { empty: t('admin.noWallet') };
        if (wallet.chips == null) return { error: wallet.error || t('error.fallback') };
        const points = [{ label: t('admin.wallet'), value: big(wallet.chips) }, { label: t('admin.liabilities'), value: sum(row, Object.keys(FUNDS)) }];
        return { spec: { kind: 'bars', unit: unit(), subtitle: symbolOf(row.asset), points }, summary: t('admin.chipUnits') };
      } },
    { id: 'revenueTime', group: 'revenue', title: t('admin.chart.revenueTime'), modes: ALL, needs: ['treasury', 'series'],
      build: ({ ser, row, report }) => ({
        spec: { kind: 'columns', unit: unit(), subtitle: `${symbolOf(row.asset)} · ${t(PERIODS[days])}`,
          points: timePoints(ser.revenue.buckets, report) },
        summary: t('admin.total', { amount: fmtInt(ser.revenue.total) }),
      }) },
    { id: 'revenueSource', group: 'revenue', title: t('admin.chart.revenueSource'), modes: ALL, needs: ['treasury', 'series'],
      build({ ser, row }) {
        const points = categories(REVENUE, ser.kinds);
        return { spec: { kind: 'bars', unit: unit(), subtitle: `${symbolOf(row.asset)} · ${t(PERIODS[days])}`, points }, summary: total(points) };
      } },
    ...[['depositsTime', 'deposits', 'admin.chart.depositsTime'], ['withdrawalsTime', 'withdrawals', 'admin.chart.withdrawalsTime']]
      .map(([id, key, title]) => ({
        id, group: 'payments', title: t(title), modes: ONCHAIN, needs: ['treasury', 'series'],
        build: ({ ser, row, report }) => ({
          spec: { kind: 'columns', unit: unit(), subtitle: `${symbolOf(row.asset)} · ${t(PERIODS[days])}`,
            points: timePoints(ser[key].buckets, report) },
          summary: t('admin.total', { amount: fmtInt(ser[key].total) }),
        }),
      })),
    ...[['newPlayers', 'new', 'admin.chart.newPlayers'], ['activePlayers', 'active', 'admin.chart.activePlayers']]
      .map(([id, key, title]) => ({
        id, group: 'games', title: t(title), modes: ALL, needs: ['series'], perAsset: false,
        build: ({ ply, report }) => ({
          spec: { kind: 'columns', unit: countUnit(), subtitle: t(PERIODS[days]), points: timePoints(ply[key].buckets, report) },
          summary: t('admin.total', { amount: fmtInt(ply[key].total) }),
        }),
      })),
    { id: 'withdrawalStatus', group: 'payments', title: t('admin.chart.withdrawalStatus'), modes: ONCHAIN, needs: ['treasury'], perAsset: false,
      build({ tr }) {
        const points = WITHDRAWAL_STATUSES.map((status) => ({ label: statusLabel(status), value: big(tr.withdrawals[status]) }));
        return { spec: { kind: 'bars', unit: countUnit(), subtitle: t('admin.allAssets'), points }, summary: t('admin.allAssets') };
      } },
    { id: 'games', group: 'games', title: t('admin.chart.games'), modes: ALL, needs: ['treasury'], perAsset: false,
      build({ tr }) {
        const points = [{ label: t('admin.liveTables'), value: big(tr.games.tables) }, { label: t('admin.liveTournaments'), value: big(tr.games.tournaments) }];
        return { spec: { kind: 'bars', unit: countUnit(), subtitle: t('admin.snapshot'), points }, summary: t('admin.snapshot') };
      } },
  ];
  const GROUPS = [['treasury', 'admin.treasury'], ['revenue', 'admin.revenue'], ['payments', 'admin.group.payments'], ['games', 'admin.group.games']];

  for (const def of kpiDefs) def.card = kpiCard({ label: def.label, onexpand: open(def.chart) });
  for (const def of tileDefs) def.card = chartTile({ title: def.title, onexpand: open(def.id) });
  const groupEls = GROUPS.map(([id, label]) => ({
    id,
    el: h('section', { class: 'admin-group', 'aria-labelledby': `admin-group-${id}` },
      h('h2', { id: `admin-group-${id}` }, t(label)),
      h('div', { class: 'admin-tiles' }, tileDefs.filter((def) => def.group === id).map((def) => def.card.el))),
  }));

  const details = panel('admin-details', 'admin.assetDetails');
  const wallet = panel('admin-wallet', 'admin.wallet');
  const withdrawals = panel('admin-withdrawals', 'admin.withdrawals', withdrawalSeg.el);
  const deposits = panel('admin-deposits', 'admin.deposits', depositSeg.el);

  const content = h('div', { class: 'admin-content', inert: true },
    h('div', { class: 'admin-toolbar' },
      h('div', { class: 'admin-filters' }, modeSeg.el, assetSeg.el), periodSeg.el),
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

  /** The state and, once every needed report is in, the data context of a card. */
  function resolve(def, ctx) {
    const slots = def.needs.map((key) => reports[key]);
    if (slots.some((slot) => !slot || slot.pending)) return ['pending'];
    const failed = slots.find((slot) => slot.error || !slot.data);
    if (failed) return ['error', { message: failed.error ? reportError(failed.error) : t('error.fallback') }];
    if (def.perAsset !== false && !ctx.row) return ['empty', { message: t('admin.noAssets') }];
    const result = def.build(ctx);
    if (result.empty) return ['empty', { message: result.empty }];
    if (result.error) return ['error', { message: result.error }];
    return ['ready', result];
  }

  function context(tr) {
    const row = tr?.assets.find((asset) => asset.asset === assetId);
    const report = reports.series?.data;
    return { tr, row, report, ser: row && assetSeries(report, assetId), ply: playerSeries(report) };
  }

  function paint() {
    const tr = reports.treasury?.data;
    hasUnknown ||= [
      ...(tr?.assets ?? []), ...(reports.withdrawals?.data ?? []), ...(reports.deposits?.data ?? []),
    ].some((row) => assetMode(row.asset) === 'unknown') ||
      Object.keys(tr?.hot_wallet?.balances ?? {}).some((id) => assetMode(id) === 'unknown');
    const scoped = (rows) => rows.filter((row) => assetMode(row.asset) === mode);
    const assets = scoped(tr?.assets ?? []);
    if (!assets.some((row) => row.asset === assetId)) assetId = assets[0]?.asset ?? null;

    modeSeg.set(Object.entries(MODES).filter(([value]) => value !== 'unknown' || hasUnknown).map(([value, key]) => [value, t(key)]), mode);
    assetSeg.set(assets.map((row) => [row.asset, symbolOf(row.asset)]), assetId);
    periodSeg.set(Object.entries(PERIODS).map(([value, key]) => [value, t(key)]), days);
    withdrawalSeg.set(withdrawalSeg.options, filters.withdrawals);
    depositSeg.set(depositSeg.options, filters.deposits);
    refresh.disabled = Boolean(token) && REPORTS.some((key) => reports[key]?.pending);

    const ctx = context(tr);
    for (const def of kpiDefs) {
      def.card.el.hidden = !def.modes.includes(mode);
      if (!def.card.el.hidden) def.card.show(...resolve(def, ctx));
    }
    for (const def of tileDefs) {
      def.card.el.hidden = !def.modes.includes(mode);
      if (def.card.el.hidden) { delete specs[def.id]; continue; }
      const [state, data] = resolve(def, ctx);
      if (state === 'ready') specs[def.id] = { ...data.spec, title: def.title }; else delete specs[def.id];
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
    const fill = (p, keys, skeleton, draw) => {
      const [state, problem] = stateOf(keys);
      if (state === 'pending') render(p.body, skeleton);
      else if (state === 'error') render(p.body, h('p', { class: 'msg', role: 'alert', dataset: { kind: 'error' } }, problem));
      else render(p.body, draw());
      p.body.setAttribute('aria-busy', String(state === 'pending'));
    };

    const row = ctx.row;
    fill(details, ['treasury'], skFacts(8), () => !row ? caption(t('admin.noAssets')) : [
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
    ]);
    wallet.el.hidden = mode === 'play';
    if (wallet.el.hidden) render(wallet.body);
    else fill(wallet, ['treasury'], skTable(2), () => {
      const hotWallet = tr.hot_wallet;
      if (!hotWallet) return caption(t('admin.noWallet'));
      const balances = Object.entries(hotWallet.balances).filter(([id]) => assetMode(id) === mode);
      if (!balances.length) return caption(t('admin.noAssets'));
      return [code(hotWallet.address), table('admin.wallet', ['combo.label', 'pref.amounts.chips', 'admin.baseUnits'],
        balances.map(([id, balance]) => [assetName(id),
          balance.chips == null ? caption(balance.error || t('error.fallback')) : count(balance.chips),
          balance.base_units == null ? '—' : count(balance.base_units)]))];
    });
    // Play assets do not normally have on-chain receipts or withdrawals.
    // Still render any rows the API actually classifies to such an asset.
    for (const [resource, p] of [['withdrawals', withdrawals], ['deposits', deposits]]) {
      const rows = reports[resource]?.data;
      p.el.hidden = mode === 'play' && !scoped(rows ?? []).length;
      if (p.el.hidden) render(p.body);
      else fill(p, [resource], skTable(FEED_ROWS), () => activity(resource === 'deposits', scoped(rows)));
    }
  }

  render(root, page, dialog, detail.el);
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
