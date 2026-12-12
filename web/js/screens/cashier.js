// The cashier: balances, deposits, withdrawals and history across every
// network and token. Lists are virtual and follow the page's scroll, so a
// room with 1,000 tokens on 10 networks stays fast on a phone and nothing
// scrolls inside the page.

import * as api from '../core/api.js';
import { h, keyed, render } from '../core/dom.js';
import { assetLabel, baseAmount, compareText, fmtInt, fmtWhen, isOnchain, networkLabel, networkName, networkOf, PLAY_NETWORK, shorten, tokenAmount, tokenAmountPlain } from '../core/format.js';
import { hasMessage, t } from '../core/i18n.js';
import { go, href } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { account, allAssets, assetById, refreshAccount } from '../core/store.js';
import { button, iconButton } from '../ui/button.js';
import { chainOfNetwork, explorerTxUrl } from '../ui/chains.js';
import { assetCombobox, busy, cardTitle, chips, confirmButton, copyButton, emptyState, errorText, expandableSearch, messageSlot, notify, segmented, sk, skeleton, skRow, tokenAmountField, tokenMark, VirtualList } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';
import { qrSvg } from '../ui/qr.js';
import { infoTip, tip } from '../ui/tooltip.js';

// Tab and status labels are message keys (`cashier.tab.<key>`, `cashier.status.<status>`), translated where drawn.
const TABS = [
  { key: 'balances', icon: 'cash' },
  { key: 'deposit', icon: 'deposit' },
  { key: 'withdraw', icon: 'withdraw' },
  { key: 'history', icon: 'history' },
];
const OPEN = new Set(['pending', 'signed', 'broadcast']);
const statusText = (status) => (hasMessage(`cashier.status.${status}`) ? t(`cashier.status.${status}`) : status);
const view = { query: '', network: 'all', hideZero: false };
let depositAddress = null; // cached per session

/** The chips a deposit should bring to join a game (`?chips=`): a positive whole number, else 0. */
const neededChips = (value) => (/^\d+$/.test(value ?? '') && Number(value) > 0 ? Number(value) : 0);

export function mountCashier(root, route) {
  let tab = TABS.some((tb) => tb.key === route.tab) ? route.tab : 'balances';
  let wanted = route.params.get('asset');
  let needed = neededChips(route.params.get('chips'));
  let cleanup = [];

  const tabs = h('div', { class: 'cashier-tabs' });
  const body = h('div', { class: 'cashier-body' });
  const page = h('div', { class: 'page cashier' }, h('header', { class: 'cashier-head' }, h('h1', null, t('title.cashier')), tabs), body);
  render(root, page);

  function paintTabs() {
    const pending = (account.value?.withdrawals ?? []).filter((w) => OPEN.has(w.status)).length;
    render(tabs, segmented({ label: t('cashier.sections'), className: 'seg-compact', value: tab, items: TABS.map((tb) => ({ ...tb, label: t(`cashier.tab.${tb.key}`), badge: tb.key === 'history' && pending ? String(pending) : undefined })), onChange: (key) => go(href('cashier', key)) }));
  }

  function paintBody() {
    for (const c of cleanup) c();
    cleanup = [];
    body.dataset.tab = tab;
    if (!session.signedIn) {
      render(body, h('div', { class: 'card' }, cardTitle('cashier', t('cashier.guestTitle'), t('cashier.guestInfo')), joinPanel({ intro: t('cashier.guestJoin') })));
      return;
    }
    if (!account.value) {
      render(body, cashierSkeleton(tab));
      cleanup.push(account.changed.on(() => account.value && paintBody()));
      return;
    }
    const painter = { balances: paintBalances, deposit: paintDeposit, withdraw: paintWithdraw, history: paintHistory }[tab];
    cleanup.push(painter(body, wanted, needed));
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
      tab = TABS.some((tb) => tb.key === next.tab) ? next.tab : 'balances';
      wanted = next.params.get('asset');
      needed = neededChips(next.params.get('chips'));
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

// ----- skeletons: the boxes of the tab they stand for ---------------------------------

const skRows = (n, mark = 'circle') => Array.from({ length: n }, (_, i) => skRow(mark, [i % 2 ? 'w-40' : 'w-60', 'w-30']));

function depositSkeleton() {
  return skeleton(t('cashier.loadingDeposit'), [h('div', { class: 'sk-row' }, sk('pill'), sk('pill'), sk('pill')), h('div', { class: 'deposit-main' }, sk('square', 'sk-qr'), h('div', { class: 'sk-stack' }, sk('btn'), sk('line', 'w-50'), h('div', { class: 'sk-row' }, sk('pill'), sk('pill'))))]);
}

function cashierSkeleton(tab) {
  if (tab === 'balances') {
    return skeleton(t('cashier.loadingBalances'), [h('div', { class: 'bal-summary' }, sk('box'), sk('box')), h('div', { class: 'bal-tools' }, sk('btn', 'bt-search'), sk('btn', 'bt-toggle'), h('div', { class: 'sk-row bt-nets' }, sk('pill'), sk('pill'), sk('pill'))), h('div', { class: 'bal-list' }, skRows(5))]);
  }
  if (tab === 'deposit') return h('div', { class: 'card' }, depositSkeleton());
  if (tab === 'withdraw') {
    return h('div', { class: 'card' }, skeleton(t('cashier.loadingWithdraw'), [sk('btn', 'lg'), sk('btn', 'lg'), sk('btn'), sk('box'), sk('btn', 'lg')]));
  }
  return h('div', { class: 'card' }, skeleton(t('cashier.loadingHistory'), skRows(5), 'skeleton-history'));
}

// ----- balances -------------------------------------------------------------------

function networksOf(assets) {
  return [...new Set(assets.map(networkOf))].sort((a, b) => (a === PLAY_NETWORK) - (b === PLAY_NETWORK) || compareText(a, b));
}

function paintBalances(body) {
  const summary = h('div', { class: 'bal-summary' });
  const tools = h('div', { class: 'bal-tools' });
  const list = new VirtualList({
    rowHeight: 64,
    className: 'bal-list',
    label: t('cashier.balancesLabel'),
    page: true,
    renderRow: (asset) => {
      const chipsHeld = account.balance(asset.id);
      const onchain = isOnchain(asset);
      return h(
        'div',
        { class: `bal-row${chipsHeld ? '' : ' zero'}` },
        tokenMark(asset),
        h('span', { class: 'bal-name' }, h('strong', null, asset.symbol), h('small', null, networkLabel(asset))),
        tip(h('span', { class: 'bal-amount' }, h('strong', null, onchain ? tokenAmount(chipsHeld, asset) : fmtInt(chipsHeld)), h('small', null, onchain ? t('amount.chips', { count: chipsHeld }) : t('amount.playChips'))), t(onchain ? 'cashier.amountTip' : 'cashier.playTip')),
        onchain
          ? h(
              'span',
              { class: 'bal-actions' },
              iconButton({ icon: 'deposit', label: t('cashier.depositAsset', { asset: assetLabel(asset) }), variant: 'secondary', size: 'sm', href: `${href('cashier', 'deposit')}?asset=${encodeURIComponent(asset.id)}` }),
              iconButton({ icon: 'withdraw', label: t('cashier.withdrawAsset', { asset: assetLabel(asset) }), variant: 'secondary', size: 'sm', href: `${href('cashier', 'withdraw')}?asset=${encodeURIComponent(asset.id)}` }),
            )
          : h('span', { class: 'bal-actions' }),
      );
    },
    empty: () => h('div', { class: 'cb-empty' }, t('combo.empty')),
  });

  function rows() {
    return allAssets()
      .filter((a) => (view.network === 'all' || networkOf(a) === view.network) && (!view.hideZero || account.balance(a.id) > 0) && (!view.query || `${a.symbol} ${a.id} ${networkOf(a)} ${networkLabel(a)} ${a.contract ?? ''}`.toLowerCase().includes(view.query)))
      .sort((a, b) => (account.balance(b.id) > 0) - (account.balance(a.id) > 0) || compareText(a.symbol, b.symbol) || compareText(networkOf(a), networkOf(b)));
  }

  // The search keeps its element (and focus) while the chips around it repaint.
  const search = expandableSearch({ placeholder: t('cashier.searchPlaceholder'), label: t('cashier.searchLabel'), value: view.query, onInput: (q) => ((view.query = q), list.setItems(rows())) });
  let nets = null;
  let hide = null;
  function paintTools() {
    const names = networksOf(allAssets());
    const next = names.length > 1 ? chips({ label: t('common.network'), className: 'bt-nets chips-compact', value: view.network, items: [{ key: 'all', label: t('network.all'), chain: 'all' }, ...names.map((n) => ({ key: n, label: networkName(n), chain: chainOfNetwork(allAssets(), n) }))], onChange: (k) => ((view.network = k), paintTools(), list.setItems(rows())) }) : h('span', { class: 'bt-nets' });
    if (nets) nets.replaceWith(next);
    nets = next;
    if (!hide) {
      hide = iconButton({
        icon: 'eye',
        label: t('cashier.hideEmpty'),
        variant: 'secondary',
        class: 'bt-toggle',
        'aria-pressed': String(view.hideZero),
        onclick: () => {
          view.hideZero = !view.hideZero;
          hide.setAttribute('aria-pressed', String(view.hideZero));
          list.setItems(rows());
        },
      });
    }
    if (!tools.firstChild) render(tools, search.el, nets, hide);
  }

  function paintSummary() {
    const held = allAssets().filter((a) => account.balance(a.id) > 0).length;
    const games = account.value?.me?.games;
    const inPlay = (games?.tables?.length ?? 0) + (games?.tournaments?.length ?? 0);
    render(
      summary,
      h('div', { class: 'stat' }, h('small', null, t('cashier.held'), infoTip({ text: t('cashier.heldInfo', { held: fmtInt(held), total: fmtInt(allAssets().length) }), label: t('common.about', { topic: t('cashier.held') }) })), h('strong', null, fmtInt(held))),
      h('div', { class: 'stat' }, h('small', null, t('cashier.inPlay'), infoTip({ text: t('cashier.inPlayInfo'), label: t('common.about', { topic: t('cashier.inPlay') }) })), h('strong', null, fmtInt(inPlay))),
    );
  }

  render(body, summary, tools, list.el);
  paintTools();
  paintSummary();
  list.setItems(rows());
  const off = account.changed.on(() => {
    paintSummary();
    list.setItems(rows());
  });
  return () => {
    off();
    list.destroy();
  };
}

// ----- deposit ----------------------------------------------------------------------

function paintDeposit(body, wanted, needed = 0) {
  const onchain = allAssets().filter(isOnchain);
  if (!onchain.length) {
    render(body, emptyState({ iconName: 'cash', title: t('cashier.playOnlyDeposit') }));
    return () => {};
  }
  const card = h('div', { class: 'card deposit' }, depositSkeleton());
  const recent = h('div', { class: 'recent' });
  render(body, card, recent);
  const wantedAsset = assetById(wanted);
  let chainId = wantedAsset?.chain_id ?? null;
  let alive = true;

  async function load() {
    try {
      depositAddress ??= await api.get('/v1/deposit-address');
      if (alive) paint();
    } catch (error) {
      if (alive) render(card, emptyState({ iconName: 'info', title: t('cashier.depositUnavailable'), text: errorText(error), action: button({ label: t('common.tryAgain'), icon: 'refresh', variant: 'primary', collapse: false, onclick: () => (render(card, depositSkeleton()), load()) }) }));
    }
  }

  function paint() {
    const info = depositAddress;
    chainId ??= info.chains[0]?.chain_id;
    const chain = info.chains.find((c) => c.chain_id === chainId) ?? info.chains[0];
    const assets = chain.assets.map(assetById).filter(Boolean);
    render(
      card,
      cardTitle('deposit', t('cashier.tab.deposit'), t('cashier.depositInfo', { chain: chain.name })),
      // Coming from a game that needs more: the token and the amount to send, above the address.
      needed > 0 && wantedAsset ? h('div', { class: 'deposit-need' }, tokenMark(wantedAsset), h('p', null, t('cashier.depositNeeded', { amount: `${tokenAmount(needed, wantedAsset)} ${wantedAsset.symbol}` }))) : null,
      info.chains.length > 1 ? chips({ label: t('common.network'), className: 'chips-compact', value: chain.chain_id, items: info.chains.map((c) => ({ key: c.chain_id, label: c.name, chain: c.chain_id })), onChange: (k) => ((chainId = k), paint()) }) : null,
      h(
        'div',
        { class: 'deposit-main' },
        h('div', { class: 'qr-frame' }, qrSvg(info.address, t('cashier.qr', { chain: chain.name }))),
        h(
          'div',
          { class: 'deposit-info' },
          h('div', { class: 'address-row' }, h('code', { class: 'address', tabindex: '0', 'aria-label': t('cashier.addressLabel', { chain: chain.name }) }, info.address), copyButton(info.address, t('cashier.copyAddress'), { variant: 'secondary', iconOnly: true })),
          h('div', { class: 'accepts' }, h('p', { class: 'accepts-label' }, t('cashier.sendOnly', { chain: chain.name })), h('div', { class: 'accept-row' }, assets.map((a) => h('span', { class: 'accept' }, tokenMark(a), a.symbol)))),
        ),
      ),
    );
  }

  function paintRecent() {
    const deposits = (account.value?.deposits ?? []).slice(0, 8);
    keyed(recent, JSON.stringify(deposits.map((d) => d.transfer)), () =>
      deposits.length ? h('div', { class: 'card' }, cardTitle('history', t('cashier.recent')), h('ul', { class: 'history' }, deposits.map(depositRow))) : null,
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
    render(body, emptyState({ iconName: 'cash', title: t('cashier.playOnlyWithdraw') }));
    return () => {};
  }
  let asset = assetById(wanted) ?? assets.find((a) => account.balance(a.id) > 0) ?? assets[0];
  let chipsWanted = null;
  const form = h('form', { class: 'card withdraw', novalidate: true });
  const pending = h('div', { class: 'pending' });
  render(body, form, pending);

  const picker = assetCombobox({ assets, value: asset.id, balanceOf: (id) => account.balance(id), label: t('cashier.tokenToWithdraw'), onPick: (a) => ((asset = a), paintForm()) });
  const amountSlot = h('div', { class: 'wd-amount' });
  const address = h('input', { id: 'wd-address', class: 'input mono', type: 'text', placeholder: '0x...', autocomplete: 'off', spellcheck: 'false', value: account.value?.me?.payout_address ?? '' });
  const summary = h('div', { class: 'wd-summary' });
  const submit = button({ type: 'submit', label: t('cashier.tab.withdraw'), icon: 'withdraw', variant: 'primary', size: 'lg', block: true });
  const amountMsg = messageSlot();
  const addressMsg = messageSlot();
  address.setAttribute('aria-describedby', addressMsg.el.id);
  address.addEventListener('input', () => addressMsg.clear());

  function paintForm() {
    const balance = account.balance(asset.id);
    const field = tokenAmountField({ asset, onChange: (c) => ((chipsWanted = c), paintSummary()) });
    field.id = 'wd-amount';
    field.setAttribute('aria-describedby', amountMsg.el.id);
    const max = Math.min(asset.max_withdrawal ?? balance, Math.max(0, balance - (asset.withdrawal_fee ?? 0)));
    render(
      amountSlot,
      h('div', { class: 'section-row' }, h('label', { for: 'wd-amount' }, t('amount.inToken', { symbol: asset.symbol })), h('span', { class: 'muted' }, t('tournament.balance', { amount: `${tokenAmount(balance, asset)} ${asset.symbol}` }))),
      h('div', { class: 'wd-field' }, field, button({ label: t('lobby.presetMax'), icon: 'bolt', variant: 'secondary', size: 'lg', collapse: false, onclick: () => ((field.value = tokenAmountPlain(max, asset)), (chipsWanted = max), paintSummary()) })),
      amountMsg.el,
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
    if (chipsWanted === null) problem = t('cashier.enterAmount');
    else if (chipsWanted < min) problem = t('cashier.minimum', { amount: `${tokenAmount(min, asset)} ${asset.symbol}` });
    else if (chipsWanted > max) problem = t('cashier.maximum', { amount: `${tokenAmount(max, asset)} ${asset.symbol}` });
    else if (chipsWanted + fee > balance) problem = t('cashier.notEnoughFee');
    submit.disabled = Boolean(problem);
    render(
      summary,
      h('div', { class: 'wd-line' }, h('span', null, t('cashier.fee'), infoTip({ text: t('cashier.feeInfo'), label: t('cashier.feeLabel') })), h('strong', null, `${tokenAmount(fee, asset)} ${asset.symbol}`)),
      h('div', { class: 'wd-line total' }, h('span', null, t('cashier.receive', { chain: asset.chain })), h('strong', null, chipsWanted && !problem ? `${tokenAmount(chipsWanted, asset)} ${asset.symbol}` : '-')),
    );
    if (problem && chipsWanted !== null) amountMsg.error(problem);
    else amountMsg.clear();
  }

  render(
    form,
    cardTitle('withdraw', t('cashier.tab.withdraw')),
    picker.el,
    amountSlot,
    h('div', { class: 'field' }, h('label', { for: 'wd-address' }, t('cashier.toAddress'), infoTip({ text: t('cashier.toAddressInfo'), label: t('cashier.toAddressLabel') })), address, addressMsg.el),
    summary,
    submit,
  );
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    const dest = address.value.trim();
    if (dest && !/^0x[0-9a-fA-F]{40}$/.test(dest)) {
      addressMsg.error(t('cashier.invalidAddress'));
      address.focus();
      return;
    }
    busy(submit, async () => {
      await api.post('/v1/withdrawals', { asset: asset.id, chips: chipsWanted, ...(dest ? { address: dest } : {}) });
      notify(t('cashier.requested'));
      await refreshAccount();
      go(href('cashier', 'history'));
    });
  });
  paintForm();

  function paintPending() {
    const open = (account.value?.withdrawals ?? []).filter((w) => OPEN.has(w.status));
    keyed(pending, JSON.stringify(open.map((w) => `${w.id}:${w.status}`)), () => (open.length ? h('div', { class: 'card' }, cardTitle('clock', t('cashier.inProgress')), h('ul', { class: 'history' }, open.map(withdrawalRow))) : null));
  }
  paintPending();
  return account.changed.on(() => {
    paintPending();
    picker.setAssets(assets);
  });
}

// ----- history ------------------------------------------------------------------------

/** The explorer link of a transaction: an icon button, only when the chain's explorer is known. */
function explorerLink(chainId, hash) {
  const url = explorerTxUrl(allAssets(), chainId, hash);
  return url ? iconButton({ icon: 'external', label: t('cashier.explorer', { hash: shorten(hash) }), variant: 'ghost', size: 'sm', href: url, target: '_blank', rel: 'noopener noreferrer' }) : null;
}

function depositRow(d) {
  const asset = assetById(d.asset);
  const rejected = d.status === 'rejected';
  return h(
    'li',
    { class: 'tx in' },
    h('span', { class: 'tx-icon' }, icon('deposit')),
    h('span', { class: 'tx-main' }, h('strong', null, `${asset ? baseAmount(d.amount, asset) : d.amount} ${asset?.symbol ?? d.asset}`), h('small', null, `${networkLabel(asset)} | ${fmtWhen(d.created_at)}`)),
    h('span', { class: 'tx-side' }, h('span', { class: `pill pill-${rejected ? 'failed' : 'confirmed'}` }, rejected ? t('cashier.rejected') : `+${fmtInt(d.chips)}`), explorerLink(asset?.chain_id, d.tx)),
  );
}

function withdrawalRow(w) {
  const asset = assetById(w.asset);
  const cancel =
    w.status === 'pending'
      ? confirmButton({
          label: t('common.cancel'),
          confirmLabel: t('cashier.cancelConfirm'),
          icon: 'close',
          variant: 'ghost',
          size: 'sm',
          onConfirm: (b) =>
            busy(b, async () => {
              await api.del(`/v1/withdrawals/${w.id}`);
              notify(t('cashier.cancelled'));
              refreshAccount();
            }),
        })
      : null;
  return h(
    'li',
    { class: 'tx out' },
    h('span', { class: 'tx-icon' }, icon('withdraw')),
    h('span', { class: 'tx-main' }, h('strong', null, `${asset ? baseAmount(w.amount, asset) : w.amount} ${asset?.symbol ?? w.asset}`), h('small', null, `${networkLabel(asset)} | ${t('cashier.to', { address: shorten(w.address) })} | ${fmtWhen(w.created_at)}`), w.error ? h('small', { class: 'field-error' }, w.error) : null),
    h('span', { class: 'tx-side' }, h('span', { class: `pill pill-${w.status}` }, statusText(w.status)), explorerLink(w.chain_id, w.tx_hash), cancel),
  );
}

function paintHistory(body) {
  const list = h('div', { class: 'card' });
  render(body, list);
  function paint() {
    const items = [...(account.value?.deposits ?? []).map((d) => ({ at: d.created_at, el: () => depositRow(d) })), ...(account.value?.withdrawals ?? []).map((w) => ({ at: w.created_at, el: () => withdrawalRow(w) }))].sort((a, b) => b.at - a.at);
    keyed(list, JSON.stringify([account.value?.deposits?.map((d) => d.transfer), account.value?.withdrawals?.map((w) => `${w.id}:${w.status}`)]), () =>
      items.length ? h('ul', { class: 'history' }, items.map((i) => i.el())) : emptyState({ iconName: 'history', title: t('cashier.noTransactions') }),
    );
  }
  paint();
  return account.changed.on(paint);
}
