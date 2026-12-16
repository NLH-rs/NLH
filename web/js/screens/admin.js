import { ADMIN_LIST_LIMIT, DEPOSIT_STATUSES, WITHDRAWAL_STATUSES, adminMode, chartWidths, readAdmin } from '../core/admin.js';
import { serverNow } from '../core/api.js';
import { h, ltr, render } from '../core/dom.js';
import { fmtDateTime, fmtInt } from '../core/format.js';
import { t } from '../core/i18n.js';
import { go } from '../core/router.js';
import { assetById, assetsChanged } from '../core/store.js';
import { button } from '../ui/button.js';
import { sk } from '../ui/components.js';

const MODES = { real: 'admin.real', play: 'network.play', unknown: 'admin.unknown' };
const REPORTS = ['treasury', 'revenue', 'withdrawals', 'deposits'];
const LIABILITY = { balances: 'cashier.tab.balances', escrow: 'admin.escrow', holds: 'admin.holds' };
const REVENUE = { rake: 'admin.rake', tournament_fee: 'admin.tournamentFee', withdrawal_fee: 'admin.withdrawalFee' };
const PERIODS = { 0: 'admin.allTime', 7: 'admin.sevenDays', 30: 'admin.thirtyDays' };

const date = (ms) => h('time', { datetime: new Date(ms).toISOString() }, fmtDateTime(ms));
const count = (value) => ltr(fmtInt(value));
const code = (text) => h('code', null, text);
const caption = (text) => h('p', { class: 'muted' }, text);
const assetMode = (id) => adminMode(assetById(id));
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

/** Exact values remain visible and readable even where bar lengths are subpixel. */
function bars(entries) {
  const widths = chartWidths(entries.map(([, value]) => value));
  return h('dl', { class: 'admin-bars' }, entries.map(([label, value], i) =>
    h('div', null, h('dt', null, label), h('dd', null, count(value),
      h('span', { class: 'admin-bar', 'aria-hidden': 'true' },
        h('span', { vars: { width: `${widths[i]}%` } }))))));
}

function treasuryCard(row) {
  return h('article', { class: 'admin-asset-card' },
    h('header', null, h('h3', null, assetName(row.asset)), invariant(row.invariant_ok)),
    bars(Object.entries(LIABILITY).map(([field, label]) => [t(label), row[field]])),
    facts([
      ['admin.deposited', count(row.deposited)],
      ['admin.granted', count(row.granted)],
      ['admin.withdrawn', count(row.withdrawn)],
      ['admin.openWithdrawals', count(row.open_withdrawals)],
      ['admin.rejectedDeposits', count(row.rejected_deposits)],
      ['admin.dust', count(row.dust)],
      ['admin.rejectedAmount', count(row.rejected_base_units)],
    ]));
}

function revenueCard(row) {
  return h('article', { class: 'admin-asset-card' },
    h('header', null, h('h3', null, assetName(row.asset)), h('strong', null, t('admin.total', { amount: fmtInt(row.total) }))),
    bars(Object.entries(REVENUE).map(([field, label]) => [t(label), row[field]])));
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

function panel(id, label, control) {
  const body = h('div', { class: 'admin-panel-body' });
  return {
    body,
    el: h('section', { class: 'card admin-panel', 'aria-labelledby': id },
      h('header', null, h('h2', { id }, t(label)), control), body),
  };
}

function picker(label, choices, initial, onchange) {
  const select = h('select', { class: 'input', onchange: (event) => onchange(event.currentTarget.value) },
    choices.map(([id, text]) => h('option', { value: id }, text)));
  select.value = initial;
  return h('label', { class: 'admin-select' }, t(label), select);
}

function reportError(error) {
  // Never echo authentication responses or the credential itself.
  return error.code === 'admin_disabled' ? t('admin.disabled')
    : error.status === 401 || error.status === 403 ? t('admin.refused')
    : error.status === 0 ? t('error.network')
    : error.status ? t('error.request', { status: error.status }) : t('error.fallback');
}

const isAuthError = (error) => [401, 403].includes(error.status) || error.code === 'admin_disabled';

export function mountAdmin(root) {
  let token = null;
  let verifying = false;
  let destroyed = false;
  let mode = 'real';
  let hasUnknown = false;
  // Each request owns its slot. Replacing slots on lock (or a filter change)
  // makes every late response from the older request inert.
  let reports = {};
  const filters = { revenue: '0', withdrawals: '', deposits: '' };

  const refresh = button({ label: t('admin.refresh'), onclick: () => load(REPORTS) });
  const lockButton = button({ label: t('admin.lock'), variant: 'ghost', onclick: () => lock() });
  const modes = Object.entries(MODES).map(([value, label]) => button({
    label: t(label), 'aria-pressed': 'false', dataset: { mode: value },
    onclick: () => { mode = value; paint(); },
  }));

  const overview = panel('admin-overview', 'admin.overview');
  const treasury = panel('admin-treasury', 'admin.treasury');
  const revenue = panel('admin-revenue', 'admin.revenue',
    picker('admin.period', Object.entries(PERIODS).map(([id, key]) => [id, t(key)]), filters.revenue,
      (value) => change('revenue', value)));
  const wallet = panel('admin-wallet', 'admin.wallet');
  const withdrawals = panel('admin-withdrawals', 'admin.withdrawals',
    picker('lobby.status', [['', t('admin.allStatuses')], ...WITHDRAWAL_STATUSES.map((status) => [status, statusLabel(status)])],
      filters.withdrawals, (value) => change('withdrawals', value)));
  const deposits = panel('admin-deposits', 'admin.deposits',
    picker('lobby.status', [['', t('admin.allStatuses')], ...DEPOSIT_STATUSES.map((status) => [status, statusLabel(status)])],
      filters.deposits, (value) => change('deposits', value)));

  const lockedView = h('div', { class: 'admin-grid', 'aria-hidden': 'true' },
    Array.from({ length: 4 }, () => h('div', { class: 'card admin-placeholder' },
      sk('line', 'lg w-50'), sk('line', 'w-80'), sk('line', 'w-60'), sk('line', 'w-70'))));
  const content = h('div', { class: 'admin-content', hidden: true }, overview.el,
    h('div', { class: 'admin-modes', role: 'group', 'aria-label': t('admin.mode') }, modes),
    h('div', { class: 'admin-grid' }, treasury.el, revenue.el),
    wallet.el, withdrawals.el, deposits.el);
  const actions = h('div', { class: 'admin-actions', hidden: true }, refresh, lockButton);
  const heading = h('h1', { tabindex: -1 }, t('admin.title'));
  const page = h('div', { class: 'page admin-page' },
    h('header', { class: 'admin-head' }, h('div', null, heading, caption(t('admin.readOnly'))), actions),
    lockedView, content);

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
    progress.textContent = t('common.loading');
    load(REPORTS);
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
    hasUnknown = false;
    for (const p of [overview, treasury, revenue, wallet, withdrawals, deposits]) render(p.body);
    actions.hidden = content.hidden = true;
    lockedView.hidden = false;
    input.value = '';
    progress.textContent = '';
    message.textContent = error ? reportError(error) : '';
    input.disabled = submit.disabled = false;
  }

  function lock(error) {
    forget(error);
    if (!dialog.open) dialog.showModal();
    input.focus();
  }

  function change(resource, value) {
    filters[resource] = value;
    load([resource]);
  }

  function load(resources) {
    if (!token || destroyed) return;
    for (const resource of resources) {
      const slot = reports[resource] = { pending: true };
      const options = resource === 'revenue'
        ? { since: filters.revenue === '0' ? undefined : Math.max(0, serverNow() - Number(filters.revenue) * 86_400_000) }
        : { status: filters[resource] };
      readAdmin(resource, token, options).then(
        (data) => settle(resource, slot, data),
        (error) => settle(resource, slot, null, error),
      );
    }
    paint();
  }

  function settle(resource, slot, data, error) {
    if (destroyed || reports[resource] !== slot) return;
    if (error && isAuthError(error)) return lock(error);
    Object.assign(slot, { data, error, pending: false });
    if (verifying && !REPORTS.some((key) => reports[key].pending)) {
      const firstError = REPORTS.map((key) => reports[key].error).find(Boolean);
      if (REPORTS.every((key) => !reports[key].data)) return lock(firstError);
      verifying = false;
      progress.textContent = '';
      actions.hidden = content.hidden = false;
      lockedView.hidden = true;
      dialog.close();
      heading.focus();
    }
    paint();
  }

  function show(p, resource, draw) {
    const slot = reports[resource];
    if (slot?.pending) render(p.body, h('p', { class: 'muted', role: 'status' }, t('common.loading')));
    else if (slot?.error || !slot?.data) render(p.body, h('p', { class: 'msg', role: 'alert', dataset: { kind: 'error' } },
      slot?.error ? reportError(slot.error) : t('error.fallback')));
    else render(p.body, draw(slot.data));
  }

  function paint() {
    if (!token || verifying) return;
    const tr = reports.treasury?.data;
    hasUnknown ||= [
      ...(tr?.assets ?? []), ...(reports.revenue?.data?.assets ?? []),
      ...(reports.withdrawals?.data ?? []), ...(reports.deposits?.data ?? []),
    ].some((row) => assetMode(row.asset) === 'unknown') ||
      Object.keys(tr?.hot_wallet?.balances ?? {}).some((id) => assetMode(id) === 'unknown');
    for (const el of modes) {
      el.hidden = el.dataset.mode === 'unknown' && !hasUnknown;
      el.setAttribute('aria-pressed', String(el.dataset.mode === mode));
    }
    refresh.disabled = REPORTS.some((resource) => reports[resource]?.pending);
    const scoped = (rows) => rows.filter((row) => assetMode(row.asset) === mode);
    const cards = (rows, draw) => {
      const items = scoped(rows);
      return items.length ? [caption(t('admin.chipUnits')), items.map(draw)] : caption(t('admin.noAssets'));
    };

    show(overview, 'treasury', (data) => [
      invariant(data.invariant_ok),
      facts([['admin.liveTables', count(data.games.tables)], ['admin.liveTournaments', count(data.games.tournaments)]]),
      h('h3', null, t('admin.withdrawals')),
      bars(WITHDRAWAL_STATUSES.map((status) => [statusLabel(status), data.withdrawals[status] ?? 0])),
    ]);
    show(treasury, 'treasury', (data) => cards(data.assets, treasuryCard));
    show(revenue, 'revenue', (data) => cards(data.assets, revenueCard));
    wallet.el.hidden = mode === 'play';
    if (wallet.el.hidden) render(wallet.body);
    else show(wallet, 'treasury', ({ hot_wallet: hotWallet }) => {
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
      p.el.hidden = mode === 'play' && !scoped(reports[resource]?.data ?? []).length;
      if (p.el.hidden) render(p.body);
      else show(p, resource, (rows) => activity(resource === 'deposits', scoped(rows)));
    }
  }

  render(root, page, dialog);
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
      window.removeEventListener('pagehide', onPageHide);
      window.removeEventListener('pageshow', onPageShow);
      off();
    },
  };
}
