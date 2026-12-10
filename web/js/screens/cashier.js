// The cashier: balances, deposits, withdrawals and history across every
// network and token. Lists are virtual and searchable, so a room with 1,000
// tokens on 10 networks stays fast on a phone.

import * as api from '../core/api.js';
import { h, keyed, render } from '../core/dom.js';
import { assetLabel, baseAmount, fmtInt, fmtWhen, isOnchain, networkOf, PLAY_NETWORK, shorten, tokenAmount, txUrl } from '../core/format.js';
import { go, href } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { account, allAssets, assetById, refreshAccount } from '../core/store.js';
import { assetCombobox, busy, chips, confirmButton, copyButton, emptyState, errorText, notify, searchField, segmented, sk, skeleton, skRow, toggle, tokenAmountField, tokenMark, VirtualList } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';
import { qrSvg } from '../ui/qr.js';

const TABS = [
  { key: 'balances', label: 'Balances', icon: 'cash' },
  { key: 'deposit', label: 'Deposit', icon: 'down_arrow' },
  { key: 'withdraw', label: 'Withdraw', icon: 'up_arrow' },
  { key: 'history', label: 'History', icon: 'history' },
];
const OPEN = new Set(['pending', 'signed', 'broadcast']);
const view = { query: '', network: 'all', hideZero: false };
let depositAddress = null; // cached per session

export function mountCashier(root, route) {
  let tab = TABS.some((t) => t.key === route.tab) ? route.tab : 'balances';
  let wanted = route.params.get('asset');
  let cleanup = [];

  const tabs = h('div', { class: 'cashier-tabs' });
  const body = h('div', { class: 'cashier-body' });
  const page = h('div', { class: 'page cashier' }, h('header', { class: 'page-head' }, h('h1', null, 'Cashier'), h('p', null, 'Every network, every token, one balance sheet.')), tabs, body);
  render(root, page);

  function paintTabs() {
    const pending = (account.value?.withdrawals ?? []).filter((w) => OPEN.has(w.status)).length;
    render(tabs, segmented({ label: 'Cashier sections', value: tab, items: TABS.map((t) => (t.key === 'history' && pending ? { ...t, badge: String(pending) } : t)), onChange: (key) => go(href('cashier', key)) }));
  }

  function paintBody() {
    for (const c of cleanup) c();
    cleanup = [];
    if (!session.signedIn) {
      render(body, h('div', { class: 'card' }, h('h2', null, icon('cashier'), 'Your bankroll lives here'), joinPanel({ intro: 'Create your player to get a balance in every token, a deposit address and withdrawals.' })));
      return;
    }
    if (!account.value) {
      render(body, cashierSkeleton(tab));
      cleanup.push(account.changed.on(() => account.value && paintBody()));
      return;
    }
    const painter = { balances: paintBalances, deposit: paintDeposit, withdraw: paintWithdraw, history: paintHistory }[tab];
    cleanup.push(painter(body, wanted));
  }

  const offAccount = account.changed.on(paintTabs);
  const offSession = sessionChanged.on(() => {
    depositAddress = null;
    paintTabs();
    paintBody();
  });
  paintTabs();
  paintBody();

  return {
    update(next) {
      if (next.name !== 'cashier') return false;
      tab = TABS.some((t) => t.key === next.tab) ? next.tab : 'balances';
      wanted = next.params.get('asset');
      paintTabs();
      paintBody();
      return true;
    },
    destroy() {
      for (const c of cleanup) c();
      offAccount();
      offSession();
    },
  };
}

// ----- skeletons ------------------------------------------------------------------

const skRows = (n, mark = 'circle') => Array.from({ length: n }, (_, i) => skRow(mark, [i % 2 ? 'w-40' : 'w-60', 'w-30']));

function depositSkeleton() {
  return skeleton('Loading your deposit address', [h('div', { class: 'sk-row' }, sk('pill'), sk('pill'), sk('pill')), h('div', { class: 'deposit-main' }, sk('square', 'sk-qr'), h('div', { class: 'sk-stack' }, sk('line', 'w-50'), sk('line', 'lg'), sk('btn', 'w-50'), sk('line', 'w-70')))]);
}

function cashierSkeleton(tab) {
  if (tab === 'balances') {
    return skeleton('Loading balances', [
      h('div', { class: 'bal-summary' }, sk('box'), sk('box')),
      sk('btn'),
      h('div', { class: 'sk-row' }, sk('pill'), sk('pill'), sk('pill')),
      h('div', { class: 'card' }, skRows(5)),
    ]);
  }
  if (tab === 'deposit') return h('div', { class: 'card' }, depositSkeleton());
  if (tab === 'withdraw') {
    return h('div', { class: 'card' }, skeleton('Loading the withdrawal form', [sk('line', 'w-20'), sk('btn', 'lg'), sk('line', 'w-40'), sk('btn', 'lg'), sk('line', 'w-30'), sk('btn'), sk('box'), sk('btn', 'lg')]));
  }
  return h('div', { class: 'card' }, skeleton('Loading history', skRows(5), 'skeleton-history'));
}

// ----- balances -------------------------------------------------------------------

function networksOf(assets) {
  return [...new Set(assets.map(networkOf))].sort((a, b) => (a === PLAY_NETWORK) - (b === PLAY_NETWORK) || a.localeCompare(b));
}

function paintBalances(body) {
  const summary = h('div', { class: 'bal-summary' });
  const filters = h('div', { class: 'bal-filters' });
  const list = new VirtualList({
    rowHeight: 68,
    className: 'bal-list',
    label: 'Balances',
    renderRow: (asset) => {
      const chipsHeld = account.balance(asset.id);
      return h(
        'div',
        { class: `bal-row${chipsHeld ? '' : ' zero'}` },
        tokenMark(asset),
        h('span', { class: 'bal-name' }, h('strong', null, asset.symbol), h('small', null, networkOf(asset))),
        h('span', { class: 'bal-amount' }, h('strong', null, isOnchain(asset) ? tokenAmount(chipsHeld, asset) : fmtInt(chipsHeld)), h('small', null, isOnchain(asset) ? `${fmtInt(chipsHeld)} chips` : 'play chips')),
        isOnchain(asset)
          ? h(
              'span',
              { class: 'bal-actions' },
              h('a', { class: 'icon-btn', href: `${href('cashier', 'deposit')}?asset=${encodeURIComponent(asset.id)}`, 'aria-label': `Deposit ${assetLabel(asset)}` }, icon('down_arrow')),
              h('a', { class: 'icon-btn', href: `${href('cashier', 'withdraw')}?asset=${encodeURIComponent(asset.id)}`, 'aria-label': `Withdraw ${assetLabel(asset)}` }, icon('up_arrow')),
            )
          : h('span', { class: 'bal-actions' }),
      );
    },
    empty: () => h('div', { class: 'cb-empty' }, 'No token matches.'),
  });
  list.el.tabIndex = 0;
  list.el.setAttribute('role', 'region');
  list.el.setAttribute('aria-label', 'Token balances');

  function rows() {
    return allAssets()
      .filter((a) => (view.network === 'all' || networkOf(a) === view.network) && (!view.hideZero || account.balance(a.id) > 0) && (!view.query || `${a.symbol} ${a.id} ${networkOf(a)} ${a.contract ?? ''}`.toLowerCase().includes(view.query)))
      .sort((a, b) => (account.balance(b.id) > 0) - (account.balance(a.id) > 0) || a.symbol.localeCompare(b.symbol) || networkOf(a).localeCompare(networkOf(b)));
  }

  function paintFilters() {
    const nets = networksOf(allAssets());
    render(
      filters,
      searchField({ placeholder: 'Search token, network or contract', value: view.query, onInput: (q) => ((view.query = q), list.setItems(rows())) }),
      nets.length > 1 ? chips({ label: 'Network', value: view.network, items: [{ key: 'all', label: 'All networks' }, ...nets.map((n) => ({ key: n, label: n }))], onChange: (k) => ((view.network = k), paintFilters(), list.setItems(rows())) }) : null,
      toggle({ label: 'Hide empty balances', checked: view.hideZero, onChange: (v) => ((view.hideZero = v), list.setItems(rows())) }),
    );
  }

  function paintSummary() {
    const held = allAssets().filter((a) => account.balance(a.id) > 0).length;
    const games = account.value?.me?.games;
    const inPlay = (games?.tables?.length ?? 0) + (games?.tournaments?.length ?? 0);
    render(
      summary,
      h('div', { class: 'stat' }, h('small', null, 'Tokens held'), h('strong', null, fmtInt(held)), h('span', null, `of ${fmtInt(allAssets().length)} supported`)),
      h('div', { class: 'stat' }, h('small', null, 'In play'), h('strong', null, fmtInt(inPlay)), h('span', null, 'tables and tournaments')),
    );
  }

  render(body, summary, filters, list.el);
  paintFilters();
  paintSummary();
  list.setItems(rows());
  return account.changed.on(() => {
    paintSummary();
    list.setItems(rows());
  });
}

// ----- deposit ----------------------------------------------------------------------

function paintDeposit(body, wanted) {
  const onchain = allAssets().filter(isOnchain);
  if (!onchain.length) {
    render(body, emptyState({ iconName: 'cash', title: 'Play chips only', text: 'This room runs on play money. Every new player starts with free chips.' }));
    return () => {};
  }
  const card = h('div', { class: 'card deposit' }, depositSkeleton());
  const recent = h('div', { class: 'recent' });
  render(body, card, recent);
  let chainId = assetById(wanted)?.chain_id ?? null;
  let alive = true;

  async function load() {
    try {
      depositAddress ??= await api.get('/v1/deposit-address');
      if (alive) paint();
    } catch (error) {
      if (alive) render(card, emptyState({ iconName: 'info', title: 'Deposits are unavailable', text: errorText(error), action: h('button', { type: 'button', class: 'btn btn-primary', onclick: () => (render(card, depositSkeleton()), load()) }, 'Try again') }));
    }
  }

  function paint() {
    const info = depositAddress;
    chainId ??= info.chains[0]?.chain_id;
    const chain = info.chains.find((c) => c.chain_id === chainId) ?? info.chains[0];
    const assets = chain.assets.map(assetById).filter(Boolean);
    render(
      card,
      info.chains.length > 1 ? chips({ label: 'Network', value: chain.chain_id, items: info.chains.map((c) => ({ key: c.chain_id, label: c.name })), onChange: (k) => ((chainId = k), paint()) }) : null,
      h(
        'div',
        { class: 'deposit-main' },
        h('div', { class: 'qr-frame' }, qrSvg(info.address, `QR code of your deposit address on ${chain.name}`)),
        h(
          'div',
          { class: 'deposit-info' },
          h('small', null, `Your deposit address on ${chain.name}`),
          h('code', { class: 'address', tabindex: '0' }, info.address),
          copyButton(info.address, 'Copy address'),
          h('div', { class: 'accepts' }, h('small', null, 'Send only these tokens, only on this network:'), h('div', { class: 'accept-row' }, assets.map((a) => h('span', { class: 'accept' }, tokenMark(a), a.symbol)))),
        ),
      ),
      h('p', { class: 'notice' }, icon('shield'), `The same address works on every listed network, but each token is credited only on its own network. Deposits are credited automatically after ${chain.name} confirms them. Amounts below one chip stay as dust.`),
    );
  }

  function paintRecent() {
    const deposits = (account.value?.deposits ?? []).slice(0, 8);
    keyed(recent, JSON.stringify(deposits.map((d) => d.transfer)), () =>
      deposits.length ? h('div', { class: 'card' }, h('h3', null, 'Recent deposits'), h('ul', { class: 'history' }, deposits.map(depositRow))) : null,
    );
  }

  load();
  paintRecent();
  const off = account.changed.on(paintRecent);
  return () => {
    alive = false;
    off();
  };
}

// ----- withdraw ---------------------------------------------------------------------

function paintWithdraw(body, wanted) {
  const assets = allAssets().filter(isOnchain);
  if (!assets.length) {
    render(body, emptyState({ iconName: 'cash', title: 'Nothing to withdraw', text: 'Play chips stay in the room.' }));
    return () => {};
  }
  let asset = assetById(wanted) ?? assets.find((a) => account.balance(a.id) > 0) ?? assets[0];
  let chipsWanted = null;
  const form = h('form', { class: 'card withdraw', novalidate: true });
  const pending = h('div', { class: 'pending' });
  render(body, form, pending);

  const picker = assetCombobox({ assets, value: asset.id, balanceOf: (id) => account.balance(id), label: 'Token to withdraw', onPick: (a) => ((asset = a), paintForm()) });
  const amountSlot = h('div', { class: 'wd-amount' });
  const address = h('input', { class: 'input mono', type: 'text', placeholder: '0x...', autocomplete: 'off', spellcheck: 'false', 'aria-label': 'Destination address', value: account.value?.me?.payout_address ?? '' });
  const summary = h('div', { class: 'wd-summary' });
  const submit = h('button', { type: 'submit', class: 'btn btn-primary btn-block btn-lg' }, icon('up_arrow'), 'Withdraw');

  function paintForm() {
    const balance = account.balance(asset.id);
    const field = tokenAmountField({ asset, onChange: (c) => ((chipsWanted = c), paintSummary()) });
    const max = Math.min(asset.max_withdrawal ?? balance, Math.max(0, balance - (asset.withdrawal_fee ?? 0)));
    render(
      amountSlot,
      h('div', { class: 'section-row' }, h('label', null, `Amount in ${asset.symbol}`), h('span', { class: 'muted' }, `Balance ${tokenAmount(balance, asset)} ${asset.symbol}`)),
      h('div', { class: 'wd-field' }, field, h('button', { type: 'button', class: 'btn btn-ghost btn-sm', onclick: () => ((field.value = tokenAmount(max, asset)), (chipsWanted = max), paintSummary()) }, 'Max')),
    );
    chipsWanted = null;
    paintSummary();
  }

  function paintSummary() {
    const fee = asset.withdrawal_fee ?? 0;
    const min = asset.min_withdrawal ?? 1;
    const max = asset.max_withdrawal ?? Infinity;
    const balance = account.balance(asset.id);
    let problem = null;
    if (chipsWanted === null) problem = 'Enter an amount.';
    else if (chipsWanted < min) problem = `The minimum is ${tokenAmount(min, asset)} ${asset.symbol}.`;
    else if (chipsWanted > max) problem = `The maximum is ${tokenAmount(max, asset)} ${asset.symbol}.`;
    else if (chipsWanted + fee > balance) problem = 'Not enough balance including the fee.';
    submit.disabled = Boolean(problem);
    render(
      summary,
      h('div', { class: 'wd-line' }, h('span', null, 'Network fee (paid by you)'), h('strong', null, `${tokenAmount(fee, asset)} ${asset.symbol}`)),
      h('div', { class: 'wd-line total' }, h('span', null, `You receive on ${asset.chain}`), h('strong', null, chipsWanted && !problem ? `${tokenAmount(chipsWanted, asset)} ${asset.symbol}` : 'Not available')),
      problem && chipsWanted !== null ? h('p', { class: 'field-error', role: 'alert' }, problem) : null,
    );
  }

  render(
    form,
    h('div', { class: 'field' }, h('label', null, 'Token'), picker.el),
    amountSlot,
    h('div', { class: 'field' }, h('label', null, 'To address'), address, h('small', { class: 'muted' }, 'Use an address you control on the same network as the token. Your saved payout address is used by default.')),
    summary,
    submit,
  );
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    busy(submit, async () => {
      const dest = address.value.trim();
      await api.post('/v1/withdrawals', { asset: asset.id, chips: chipsWanted, ...(dest ? { address: dest } : {}) });
      notify('Withdrawal requested. It is signed and sent automatically.');
      await refreshAccount();
      go(href('cashier', 'history'));
    });
  });
  paintForm();

  function paintPending() {
    const open = (account.value?.withdrawals ?? []).filter((w) => OPEN.has(w.status));
    keyed(pending, JSON.stringify(open.map((w) => `${w.id}:${w.status}`)), () => (open.length ? h('div', { class: 'card' }, h('h3', null, 'In progress'), h('ul', { class: 'history' }, open.map(withdrawalRow))) : null));
  }
  paintPending();
  return account.changed.on(() => {
    paintPending();
    picker.setAssets(assets);
  });
}

// ----- history ------------------------------------------------------------------------

function depositRow(d) {
  const asset = assetById(d.asset);
  const url = txUrl(asset?.chain_id, d.tx);
  return h(
    'li',
    { class: 'tx in' },
    h('span', { class: 'tx-icon' }, icon('down_arrow')),
    h('span', { class: 'tx-main' }, h('strong', null, `${asset ? baseAmount(d.amount, asset) : d.amount} ${asset?.symbol ?? d.asset}`), h('small', null, networkOf(asset)), h('small', null, fmtWhen(d.created_at))),
    h('span', { class: 'tx-side' }, h('span', { class: `pill pill-${d.status === 'rejected' ? 'failed' : 'confirmed'}` }, d.status === 'rejected' ? 'Rejected' : `+${fmtInt(d.chips)} chips`), url ? h('a', { href: url, target: '_blank', rel: 'noopener noreferrer', class: 'tx-link' }, shorten(d.tx), icon('external')) : null),
  );
}

function withdrawalRow(w) {
  const asset = assetById(w.asset);
  const url = txUrl(w.chain_id, w.tx_hash);
  const cancel =
    w.status === 'pending'
      ? confirmButton({
          label: 'Cancel',
          confirmLabel: 'Tap to confirm',
          className: 'btn-ghost btn-sm',
          onConfirm: (b) =>
            busy(b, async () => {
              await api.del(`/v1/withdrawals/${w.id}`);
              notify('Withdrawal cancelled and refunded.');
              refreshAccount();
            }),
        })
      : null;
  return h(
    'li',
    { class: 'tx out' },
    h('span', { class: 'tx-icon' }, icon('up_arrow')),
    h('span', { class: 'tx-main' }, h('strong', null, `${asset ? baseAmount(w.amount, asset) : w.amount} ${asset?.symbol ?? w.asset}`), h('small', null, `${networkOf(asset)} | To ${shorten(w.address)}`), h('small', null, fmtWhen(w.created_at)), w.error ? h('small', { class: 'field-error' }, w.error) : null),
    h('span', { class: 'tx-side' }, h('span', { class: `pill pill-${w.status}` }, w.status), url ? h('a', { href: url, target: '_blank', rel: 'noopener noreferrer', class: 'tx-link' }, shorten(w.tx_hash), icon('external')) : null, cancel),
  );
}

function paintHistory(body) {
  const list = h('div', { class: 'card' });
  render(body, list);
  function paint() {
    const items = [...(account.value?.deposits ?? []).map((d) => ({ at: d.created_at, el: () => depositRow(d) })), ...(account.value?.withdrawals ?? []).map((w) => ({ at: w.created_at, el: () => withdrawalRow(w) }))].sort((a, b) => b.at - a.at);
    keyed(list, JSON.stringify([account.value?.deposits?.map((d) => d.transfer), account.value?.withdrawals?.map((w) => `${w.id}:${w.status}`)]), () =>
      items.length ? h('ul', { class: 'history' }, items.map((i) => i.el())) : emptyState({ iconName: 'history', title: 'No transactions yet', text: 'Deposits and withdrawals on every network show up here.' }),
    );
  }
  paint();
  return account.changed.on(paint);
}
