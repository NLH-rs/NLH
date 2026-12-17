// The cashier: balances, deposits, withdrawals and history across every
// network and token. Lists are virtual and follow the page's scroll, so a
// room with 1,000 tokens on 10 networks stays fast on a phone and nothing
// scrolls inside the page.

import * as api from '../core/api.js';
import { walletHint } from '../core/deposit-wallet.js';
import { h, keyed, render } from '../core/dom.js';
import { assetLabel, baseAmount, compareText, fmtInt, fmtWhen, isOnchain, networkLabel, networkName, networkOf, PLAY_NETWORK, shorten, tokenAmount, tokenAmountPlain } from '../core/format.js';
import { hasMessage, t } from '../core/i18n.js';
import { hasPlay, inMode, playMoney, setPlayMoney } from '../core/mode.js';
import { payoutChange, validDestination } from '../core/payout.js';
import { go, href, routeChanged } from '../core/router.js';
import { session, sessionChanged } from '../core/session.js';
import { account, allAssets, assetById, assetsChanged, refreshAccount } from '../core/store.js';
import { button, iconButton, setButton } from '../ui/button.js';
import { chainLogo, chainOfNetwork, explorerTxUrl } from '../ui/chains.js';
import { assetCombobox, busy, cardTitle, chips, confirmButton, emptyState, errorText, expandableSearch, messageSlot, notify, segmented, sk, skeleton, tokenAmountField, tokenMark, VirtualList } from '../ui/components.js';
import { depositStatus } from '../ui/deposit-status.js';
import { depositWallet } from '../ui/deposit-wallet.js';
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
const cashierTab = (key) => TABS.some((tab) => tab.key === key) ? key : 'balances';
const OPEN = new Set(['pending', 'signed', 'broadcast']);
const BALANCE_ROW_HEIGHT = 64;
const statusText = (status) => (hasMessage(`cashier.status.${status}`) ? t(`cashier.status.${status}`) : status);
const view = { query: '', network: 'all', hideZero: false };

/**
 * What may be withdrawn now, in chips of the balance (fee included), and how many deposited
 * chips are still locked until they are played. A server that does not report it allows the balance.
 */
export function withdrawLimits(me, assetId) {
  const balance = me?.balances?.[assetId] ?? 0;
  const withdrawable = Math.min(balance, me?.withdrawable?.[assetId] ?? balance);
  return { balance, withdrawable, locked: Math.min(balance, me?.locked?.[assetId] ?? 0) };
}

/** The chips a deposit should bring to join a game (`?chips=`): a positive whole number, else 0. */
const neededChips = (value) => (/^\d+$/.test(value ?? '') && Number.isSafeInteger(Number(value)) ? Number(value) : 0);

export function mountCashier(root, route) {
  let tab = cashierTab(route.tab);
  let wanted = route.params.get('asset');
  let needed = neededChips(route.params.get('chips'));
  let cleanup = [];

  const tabs = h('div', { class: 'cashier-tabs' });
  const body = h('div', { class: 'cashier-body', id: 'cashier-panel', role: 'tabpanel', tabindex: '0' });
  const page = h('div', { class: 'page cashier' }, h('header', { class: 'cashier-head' }, h('h1', null, t('title.cashier')), tabs), body);
  render(root, page);

  function paintTabs() {
    const pending = (account.value?.withdrawals ?? []).filter((w) => OPEN.has(w.status)).length;
    const restoreFocus = tabs.contains(document.activeElement);
    const changed = keyed(tabs, `${tab}:${pending}`, () => {
      const nav = segmented({ label: t('cashier.sections'), value: tab, items: TABS.map((tb) => ({ ...tb, label: t(`cashier.tab.${tb.key}`), badge: tb.key === 'history' && pending ? String(pending) : undefined })), onChange: (key) => go(href('cashier', key)) });
      nav.querySelectorAll('[role="tab"]').forEach((el, i) => {
        el.id = `cashier-tab-${TABS[i].key}`;
        el.setAttribute('aria-controls', body.id);
      });
      return nav;
    });
    body.setAttribute('aria-labelledby', `cashier-tab-${tab}`);
    if (changed && restoreFocus) tabs.querySelector('[aria-selected="true"]').focus({ preventScroll: true });
  }

  function paintBody() {
    for (const c of cleanup) c();
    cleanup = [];
    body.dataset.tab = tab;
    if (!session.signedIn) {
      render(body, guestCard());
      return;
    }
    if (!account.value) {
      render(body, cashierSkeleton(tab, wanted, needed));
      cleanup.push(account.changed.on(() => account.value && paintBody()));
      return;
    }
    const painter = { balances: paintBalances, deposit: paintDeposit, withdraw: paintWithdraw, history: paintHistory }[tab];
    cleanup.push(painter(body, wanted, needed));
  }

  const offAccount = account.changed.on(paintTabs);
  const offSession = sessionChanged.on(() => {
    paintTabs();
    paintBody();
  });
  paintTabs();
  paintBody();

  return {
    update(next) {
      if (next.name !== 'cashier') return false;
      tab = cashierTab(next.tab);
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

function balancesToolsSkeleton() {
  const assets = allAssets();
  const multiNetwork = !assets.length || networksOf(assets.filter((a) => inMode(a.id))).length > 1;
  return h('div', { class: 'bal-tools' }, sk('btn', 'bt-search'),
    h('div', { class: 'bt-nets' }, multiNetwork && h('div', { class: 'chips' }, sk('pill'), sk('pill'), sk('pill'))),
    (!assets.length || hasPlay()) && sk('btn', 'bt-mode'), sk('btn', 'bt-toggle'));
}

function depositSkeleton(wanted, needed = 0) {
  return skeleton(t('cashier.loadingDeposit'), [
    sk('btn', 'sk-status'),
    wanted
      ? h('div', { class: 'deposit-need' }, sk('circle'), h('div', { class: 'sk-stack' }, sk('line', 'w-60'), needed > 0 && sk('line', 'w-40')))
      : [sk('btn'), h('div', { class: 'accepts' }, h('div', { class: 'accept-row' }, sk('pill'), sk('pill')))],
    h('div', { class: 'deposit-main' }, sk('square', 'sk-qr'),
      h('div', { class: 'deposit-info' },
        sk('line', 'lg w-40'), sk('btn', 'sk-address'), sk('btn'))),
    walletHint() && sk('btn', 'sk-wallet'),
  ], 'deposit-content');
}

const depositCard = (content, modal = false) => h('section', { class: 'card deposit' },
  !modal && cardTitle('deposit', t('cashier.tab.deposit')), h('div', { class: 'deposit-slot' }, content));
const withdrawFields = (amount, address) => h('div', { class: 'wd-fields' }, amount, address);
const fieldParts = (label, input, feedback = null) => [label, input, h('div', { class: 'wd-feedback' }, feedback)];
const withdrawField = (kind, ...parts) => h('div', { class: `wd-control wd-${kind}` }, fieldParts(...parts));
const ledger = (rows) => h('ul', { class: 'history' }, rows);

// Use the same grid, virtual row geometry and form slots as the loaded club sheets.
export function cashierSkeleton(tab, wanted, needed = 0) {
  tab = cashierTab(tab);
  if (tab === 'balances') {
    const stat = () => h('div', { class: 'stat' }, sk('line', 'lg w-70'), sk('line', 'xl w-40'));
    const assets = allAssets();
    const visible = assets.filter((a) => inMode(a.id));
    const count = assets.length ? Math.min(5, visible.length) : 5;
    const onchain = !assets.length || visible.some(isOnchain);
    return skeleton(t('cashier.loadingBalances'), [
      h('div', { class: 'bal-summary' }, stat(), stat()),
      balancesToolsSkeleton(),
      h('div', { class: `bal-list${count ? '' : ' is-empty'}`, vars: { 'balance-row-h': `${BALANCE_ROW_HEIGHT}px` } }, Array.from({ length: count }, () =>
        h('div', { class: 'bal-row' }, sk('circle', 'sk-token-mark'),
          h('span', { class: 'bal-name' }, sk('line', 'w-40'), sk('line', 'w-60')),
          h('span', { class: 'bal-amount' }, sk('line'), sk('line', 'w-70')),
          h('span', { class: 'bal-actions' }, onchain && [sk('square'), sk('square')])))),
    ], 'bal-layout balances-loading');
  }
  if (tab === 'deposit') return depositCard(depositSkeleton(wanted, needed));
  if (tab === 'withdraw') {
    return skeleton(t('cashier.loadingWithdraw'), [
      cardTitle('withdraw', t('cashier.tab.withdraw')),
      h('div', { class: 'cb-field' }, sk('circle'), h('div', { class: 'sk-stack' }, sk('line', 'w-30'), sk('line', 'w-20')), sk('box', 'sk-chevron')),
      withdrawFields(
        withdrawField('amount', h('div', { class: 'wd-label' }, sk('line', 'w-30'), sk('line', 'w-40')),
          h('div', { class: 'wd-field' }, sk('btn', 'lg sk-token-input'), sk('btn', 'lg sk-max'))),
        withdrawField('address', h('div', { class: 'wd-label' }, sk('line', 'w-30')), sk('btn', 'lg'))),
      payoutOptions(h('div', null, sk('box'), sk('line', 'w-70')), h('div', null, sk('box'), sk('line', 'w-60')), sk('btn'), sk('btn')),
      h('div', { class: 'wd-summary' },
        h('div', { class: 'wd-line' }, sk('line', 'w-20'), sk('line', 'w-30')),
        h('div', { class: 'wd-line total' }, sk('line', 'w-40'), sk('line', 'w-20'))),
      sk('btn', 'lg btn-block'),
    ], 'card withdraw');
  }
  return skeleton(t('cashier.loadingHistory'), [
    cardTitle('history', t('cashier.tab.history')),
    ledger(Array.from({ length: 5 }, () =>
      h('li', { class: 'tx' }, sk('circle', 'sk-tx-icon'),
        h('div', { class: 'tx-main' }, sk('line', 'w-30'), sk('line', 'w-70')),
        h('div', { class: 'tx-side' }, sk('pill'), sk('square'))))),
  ], 'card cashier-ledger');
}

// ----- balances -------------------------------------------------------------------

function networksOf(assets) {
  return [...new Set(assets.map(networkOf))].sort((a, b) => (a === PLAY_NETWORK) - (b === PLAY_NETWORK) || compareText(a, b));
}

function paintBalances(body) {
  let assets;
  const summary = h('div', { class: 'bal-summary' });
  const tools = h('div', { class: 'bal-tools' });
  const list = new VirtualList({
    rowHeight: BALANCE_ROW_HEIGHT,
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
              iconButton({ icon: 'deposit', label: t('cashier.depositAsset', { asset: assetLabel(asset) }), variant: 'secondary', size: 'sm', 'aria-haspopup': 'dialog', onclick: () => openDeposit(asset.id) }),
              iconButton({ icon: 'withdraw', label: t('cashier.withdrawAsset', { asset: assetLabel(asset) }), variant: 'secondary', size: 'sm', href: `${href('cashier', 'withdraw')}?asset=${encodeURIComponent(asset.id)}` }),
            )
          : h('span', { class: 'bal-actions' }),
      );
    },
    empty: () => h('div', { class: 'cb-empty' }, t('combo.empty')),
  });

  function rows() {
    return assets
      .filter((a) => (view.network === 'all' || networkOf(a) === view.network) && (!view.hideZero || account.balance(a.id) > 0) && (!view.query || `${a.symbol} ${a.id} ${networkOf(a)} ${networkLabel(a)} ${a.contract ?? ''}`.toLowerCase().includes(view.query)))
      .sort((a, b) => (account.balance(b.id) > 0) - (account.balance(a.id) > 0) || compareText(a.symbol, b.symbol) || compareText(networkOf(a), networkOf(b)));
  }

  // The search keeps its element (and focus) while the chips around it repaint.
  const search = expandableSearch({ placeholder: t('cashier.searchPlaceholder'), label: t('cashier.searchLabel'), value: view.query, onInput: (q) => ((view.query = q), list.setItems(rows())) });
  const nets = h('div', { class: 'bt-nets' });
  const mode = h('button', {
    type: 'button', class: 'practice bt-mode',
    onclick() {
      setPlayMoney(!playMoney());
      view.network = 'all';
      search.input.value = view.query = '';
      search.close();
      paintAssets();
    },
  }, h('i', { 'aria-hidden': 'true' }), t('network.play'));
  const hide = iconButton({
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

  function paintTools() {
    const names = networksOf(assets);
    if (!names.includes(view.network)) view.network = 'all';
    render(nets, names.length > 1 ? chips({
      label: t('common.network'), className: 'chips-compact', value: view.network,
      items: [{ key: 'all', label: t('network.all'), chain: 'all' }, ...names.map((n) => ({ key: n, label: networkName(n), chain: chainOfNetwork(assets, n) }))],
      onChange(k) {
        const left = nets.firstChild.scrollLeft;
        view.network = k;
        paintTools();
        nets.firstChild.scrollLeft = left;
        nets.querySelector('[aria-checked="true"]').focus({ preventScroll: true });
        list.setItems(rows());
      },
    }) : null);
    mode.hidden = !hasPlay();
    mode.setAttribute('aria-pressed', String(playMoney()));
  }

  function paintSummary() {
    const held = assets.filter((a) => account.balance(a.id) > 0).length;
    const games = account.value?.me?.games;
    const inPlay = [...(games?.tables ?? []), ...(games?.tournaments ?? [])].filter((g) => inMode(g.asset)).length;
    render(
      summary,
      h('div', { class: 'stat' }, h('small', null, t('cashier.held'), infoTip({ text: t('cashier.heldInfo', { held: fmtInt(held), total: fmtInt(assets.length) }), label: t('common.about', { topic: t('cashier.held') }) })), h('strong', null, fmtInt(held))),
      h('div', { class: 'stat' }, h('small', null, t('cashier.inPlay'), infoTip({ text: t('cashier.inPlayInfo'), label: t('common.about', { topic: t('cashier.inPlay') }) })), h('strong', null, fmtInt(inPlay))),
    );
  }

  function paintAssets() {
    assets = allAssets().filter((a) => inMode(a.id));
    paintTools();
    paintSummary();
    list.setItems(rows());
  }

  render(tools, search.el, nets, mode, hide);
  render(body, h('div', { class: 'bal-layout' }, summary, tools, list.el));
  paintAssets();
  const offAccount = account.changed.on(() => {
    paintSummary();
    list.setItems(rows());
  });
  const offAssets = assetsChanged.on(paintAssets);
  return () => {
    offAccount();
    offAssets();
    list.destroy();
  };
}

// ----- deposit ----------------------------------------------------------------------

function guestCard() {
  return h('div', { class: 'card' }, cardTitle('cashier', t('cashier.guestTitle'), t('cashier.guestInfo')), joinPanel({ intro: t('cashier.guestJoin') }));
}

/** Open a deposit without leaving the current game. Pass the shortfall in chips. */
export function openDeposit(assetId = null, chipsNeeded = 0) {
  const body = h('div', { class: 'cashier-body' });
  const dialog = h('dialog', { class: 'deposit-dialog', 'aria-label': t('cashier.tab.deposit') },
    h('header', null, cardTitle('deposit', t('cashier.tab.deposit')),
      iconButton({ icon: 'close', label: t('cashier.closeDeposit'), autofocus: true, onclick: () => dialog.close() })),
    body,
  );
  let cleanup = null;
  function show() {
    if (session.signedIn) cleanup = paintDeposit(body, assetId, neededChips(chipsNeeded), true, () => dialog.close());
    else render(body, guestCard());
  }
  const offSession = sessionChanged.on(() => {
    if (cleanup) dialog.close();
    else if (dialog.open) show();
  });
  const offRoute = routeChanged.on(() => dialog.close());
  dialog.addEventListener('close', () => {
    cleanup?.();
    offSession();
    offRoute();
    dialog.remove();
  });
  document.body.append(dialog);
  dialog.showModal();
  show();
}

// Feedback must live inside the dialog: a page toast is inert behind it.
function depositCopy(address) {
  const label = t('cashier.copyAddress');
  const feedback = h('div', { class: 'deposit-feedback', role: 'status' });
  const copy = button({ label, icon: 'copy', variant: 'primary', block: true, class: 'copy', 'aria-live': 'polite' });
  let reset;
  copy.addEventListener('click', async () => {
    if (copy.getAttribute('aria-busy') === 'true') return;
    clearTimeout(reset);
    copy.setAttribute('aria-busy', 'true');
    feedback.textContent = '';
    try {
      await navigator.clipboard.writeText(address);
      setButton(copy, { icon: 'check', label: t('common.copied') });
      reset = setTimeout(() => setButton(copy, { icon: 'copy', label }), 1800);
    } catch {
      setButton(copy, { icon: 'copy', label });
      feedback.textContent = t('common.copyBlocked');
    } finally {
      copy.setAttribute('aria-busy', 'false');
    }
  });
  return [copy, feedback];
}

function paintDeposit(body, wanted, needed = 0, modal = false, onDone = null) {
  const onchain = allAssets().filter(isOnchain);
  const card = depositCard(null, modal);
  const slot = card.querySelector('.deposit-slot');
  const recent = modal ? null : h('div', { class: 'recent' });
  render(body, card, recent);
  if (!onchain.length) {
    renderContent(emptyState({ iconName: 'cash', title: t('cashier.playOnlyDeposit') }));
    return () => {};
  }
  const wantedAsset = assetById(wanted);
  let alive = true;
  const walletDiscovery = new AbortController();
  // Discovery starts now, during the address request, so the block is known before the first paint.
  const status = depositStatus({ asset: wantedAsset, needed: wantedAsset ? needed : 0, onDone });
  const wallet = depositWallet(wantedAsset ? needed : 0, walletDiscovery.signal, { onPhase: (phase) => status.setPhase(phase) });

  async function load() {
    render(slot, depositSkeleton(wanted, needed));
    try {
      const info = await api.get('/v1/deposit-address');
      if (alive) paint(info);
    } catch (error) {
      if (alive) renderContent(emptyState({ iconName: 'info', title: t('cashier.depositUnavailable'), text: errorText(error), action: button({ label: t('common.tryAgain'), icon: 'refresh', variant: 'primary', collapse: false, onclick: load }) }));
    }
  }

  function renderContent(...children) {
    render(slot, h('div', { class: 'deposit-content' }, children));
  }

  function paint(info) {
    // A game needs one particular token on one network. Never silently
    // substitute a different chain when that token isn't accepting deposits.
    const chains = info.chains.map((chain) => ({
      ...chain,
      assets: chain.assets.map(assetById).filter((asset) => isOnchain(asset) && asset.chain_id === chain.chain_id),
    })).filter(({ assets }) => wanted ? assets.includes(wantedAsset) : assets.length);
    if (!chains.length || typeof info.address !== 'string' || !validDestination(info.address) || /^0x0+$/.test(info.address)) {
      renderContent(emptyState({ iconName: 'info', title: t('cashier.depositUnavailable') }));
      return;
    }
    const first = chains[0];
    wallet.setAddress(info.address);
    const chainButtons = chains.length > 1 ? chains.map((chain) =>
      h('button', { class: 'chip', type: 'button', 'aria-pressed': 'false',
        onclick: () => { if (chain !== selected) showNetwork(chain); } },
      chainLogo(chain.chain_id), h('span', null, chain.name))) : [];
    let selected;
    const network = wantedAsset
      ? h('div', { class: 'deposit-need' }, tokenMark(wantedAsset),
          h('p', null, t('cashier.sendAsset', { asset: wantedAsset.symbol, chain: first.name }),
            needed > 0 && h('span', null, t('cashier.depositNeeded', { amount: `${tokenAmount(needed, wantedAsset)} ${wantedAsset.symbol}` }))))
      : h('div', { class: 'deposit-network' },
          chainButtons.length ? h('div', { class: 'deposit-chains', role: 'group', 'aria-label': t('common.network') }, chainButtons)
            : h('span', { class: 'chip' }, chainLogo(first.chain_id), first.name));
    const accepts = h('div', { class: 'accepts', 'aria-live': 'polite' });
    const title = h('div', { class: 'deposit-title' });
    const qr = qrSvg(info.address, t('cashier.qr', { chain: first.name }));
    // The address is shared. Keep the network buttons, QR and copy control mounted.
    function showNetwork(chain) {
      const { name, assets } = chain;
      selected = chain;
      chainButtons.forEach((control, index) => control.setAttribute('aria-pressed', String(chains[index] === chain)));
      wallet.setNetwork(wantedAsset ? [wantedAsset] : assets);
      if (!wantedAsset) {
        render(accepts, h('div', { class: 'accept-row' }, assets.map((a) => h('span', { class: 'accept' }, tokenMark(a), h('bdi', null, a.symbol)))),
          infoTip({ text: t('cashier.sendOnly', { chain: name }), label: t('common.about', { topic: name }) }));
      }
      // The long explanation is one tap away instead of a paragraph under every deposit.
      render(title, h('strong', null, t('cashier.addressLabel', { chain: name })), infoTip({ text: t('cashier.depositInfo', { chain: name }), label: t('common.about', { topic: name }) }));
      qr.setAttribute('aria-label', t('cashier.qr', { chain: name }));
    }
    showNetwork(first);
    renderContent(status.el, network, !wantedAsset && accepts,
      h('div', { class: 'deposit-main' },
        h('div', { class: 'qr-frame' }, qr),
        h('div', { class: 'deposit-info' }, title,
          h('code', { class: 'address', tabindex: '0', dir: 'ltr' }, info.address),
          depositCopy(info.address))),
      wallet.element);
  }

  function paintRecent() {
    const deposits = (account.value?.deposits ?? []).slice(0, 8);
    keyed(recent, JSON.stringify(deposits.map((d) => d.transfer)), () =>
      deposits.length ? h('section', { class: 'card cashier-ledger' }, cardTitle('history', t('cashier.recent')), ledger(deposits.map(depositRow))) : null,
    );
  }

  load();
  function close() {
    alive = false;
    walletDiscovery.abort();
    status.destroy();
  }
  if (modal) return close;
  paintRecent();
  const off = account.changed.on(paintRecent);
  return () => {
    close();
    off();
  };
}

// ----- withdraw ---------------------------------------------------------------------

function payoutOptions(remember, auto, save, clear) {
  return h('div', { class: 'payout-options' },
    h('div', { class: 'payout-checks' }, remember, auto),
    h('div', { class: 'payout-actions' }, save, clear));
}

function paintWithdraw(body, wanted) {
  const assets = allAssets().filter(isOnchain);
  if (!assets.length) {
    render(body, h('section', { class: 'card withdraw' }, cardTitle('withdraw', t('cashier.tab.withdraw')),
      emptyState({ iconName: 'cash', title: t('cashier.playOnlyWithdraw') })));
    return () => {};
  }
  let asset = assets.find((a) => a.id === wanted) ?? assets.find((a) => account.balance(a.id) > 0) ?? assets[0];
  let chipsWanted = null;
  const form = h('form', { class: 'card withdraw', novalidate: true });
  const pending = h('div', { class: 'pending' });
  render(body, form, pending);

  const picker = assetCombobox({ assets, value: asset.id, balanceOf: (id) => account.balance(id), label: t('cashier.tokenToWithdraw'), onPick: (a) => ((asset = a), paintForm()) });
  const amountSlot = h('div', { class: 'wd-control wd-amount' });
  const address = h('input', { id: 'wd-address', class: 'input mono', type: 'text', placeholder: '0x...', autocomplete: 'off', spellcheck: 'false', value: account.value?.me?.payout_address ?? '' });
  const summary = h('div', { class: 'wd-summary' });
  const submit = button({ type: 'submit', label: t('cashier.tab.withdraw'), icon: 'withdraw', variant: 'primary', size: 'lg', block: true });
  let amountMsg;
  const addressMsg = messageSlot({ control: address });
  let saved = { address: address.value, auto_withdraw: Boolean(account.value.me?.auto_withdraw) };
  const remember = h('input', { type: 'checkbox', autocomplete: 'off' });
  const auto = h('input', { type: 'checkbox', autocomplete: 'off' });
  const save = button({ label: t('profile.payout.save'), icon: 'check', collapse: false, onclick: () => apply(false) });
  const forgetLabel = t('payout.forget');
  const confirmForget = t('payout.confirmForget');
  const clear = confirmButton({
    label: forgetLabel, confirmLabel: confirmForget, icon: 'trash', collapse: false, variant: 'danger', class: 'payout-clear',
    onConfirm: () => apply(false, true),
  });
  // Both labels count toward the button's height, even when a translation wraps.
  clear.append(h('span', { class: 'payout-caption-size', 'aria-hidden': 'true' }, forgetLabel),
    h('span', { class: 'payout-caption-size', 'aria-hidden': 'true' }, confirmForget));
  let pendingRequest = false;
  let consentAddress;
  function resetConsent() {
    consentAddress = address.value.trim();
    remember.checked = Boolean(saved.address && consentAddress === saved.address);
    remember.disabled = remember.checked; // Forgetting a saved address requires confirmation.
    auto.checked = remember.checked && saved.auto_withdraw;
    showOptions();
  }
  function showOptions() {
    auto.disabled = !remember.checked;
    if (!remember.checked) auto.checked = false;
    save.disabled = pendingRequest || !remember.checked || (address.value.trim() === saved.address && auto.checked === saved.auto_withdraw);
    clear.disabled = pendingRequest || !saved.address || address.value.trim() !== saved.address;
  }
  address.addEventListener('input', () => { addressMsg.clear(); resetConsent(); });
  remember.addEventListener('change', showOptions);
  auto.addEventListener('change', showOptions);
  resetConsent();

  function paintForm() {
    const balance = account.balance(asset.id);
    const field = tokenAmountField({ asset, onChange: (c) => ((chipsWanted = c), paintSummary()) });
    field.id = 'wd-amount';
    amountMsg = messageSlot({ control: field });
    const maxChips = () => Math.min(asset.max_withdrawal ?? Infinity, Math.max(0, withdrawLimits(account.value?.me, asset.id).withdrawable - (asset.withdrawal_fee ?? 0)));
    render(amountSlot, fieldParts(
      h('div', { class: 'wd-label' }, h('label', { for: 'wd-amount' }, t('amount.inToken', { symbol: asset.symbol })), h('span', { class: 'muted' }, t('tournament.balance', { amount: `${tokenAmount(balance, asset)} ${asset.symbol}` }))),
      h('div', { class: 'wd-field' }, field, button({ label: t('lobby.presetMax'), icon: 'bolt', variant: 'secondary', size: 'lg', collapse: false, onclick: () => { const max = maxChips(); field.value = tokenAmountPlain(max, asset); chipsWanted = max; paintSummary(); } })),
      amountMsg.el,
    ));
    chipsWanted = null;
    paintSummary();
  }

  function paintSummary() {
    const fee = asset.withdrawal_fee ?? 0;
    const min = asset.min_withdrawal ?? 1;
    const max = asset.max_withdrawal ?? Infinity;
    const { balance, withdrawable, locked } = withdrawLimits(account.value?.me, asset.id);
    let problem = null;
    if (chipsWanted === null) problem = t('cashier.enterAmount');
    else if (chipsWanted < min) problem = t('cashier.minimum', { amount: `${tokenAmount(min, asset)} ${asset.symbol}` });
    else if (chipsWanted > max) problem = t('cashier.maximum', { amount: `${tokenAmount(max, asset)} ${asset.symbol}` });
    else if (chipsWanted + fee > balance) problem = t('cashier.notEnoughFee');
    else if (chipsWanted + fee > withdrawable) problem = t('cashier.lockedMax', { amount: `${tokenAmount(Math.max(0, withdrawable - fee), asset)} ${asset.symbol}` });
    submit.disabled = pendingRequest || Boolean(problem);
    render(
      summary,
      locked > 0 ? h('p', { class: 'wd-note muted' }, t('cashier.lockedNote', { amount: `${tokenAmount(locked, asset)} ${asset.symbol}` })) : null,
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
    withdrawFields(amountSlot, withdrawField('address',
      h('div', { class: 'wd-label' }, h('label', { for: 'wd-address' }, t('cashier.toAddress')), infoTip({ text: t('cashier.toAddressInfo'), label: t('cashier.toAddressLabel') })),
      address, addressMsg.el)),
    payoutOptions(
      h('div', null, h('label', null, remember, h('span', null, t('payout.remember'))), infoTip({ text: t('profile.payout.addressInfo'), label: t('profile.payout.address') })),
      h('div', null, h('label', null, auto, h('span', null, t('profile.payout.auto'))), infoTip({ text: t('profile.payout.autoHint'), label: t('profile.payout.auto') })),
      save, clear),
    summary,
    submit,
  );
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    if (!submit.disabled) apply(true);
  });
  async function apply(withdraw, forget = false) {
    if (pendingRequest) return;
    const dest = address.value.trim();
    // Autofill can change the value without dispatching an input event.
    if (dest !== consentAddress) {
      resetConsent();
      address.focus();
      return;
    }
    if (!forget && !validDestination(dest)) {
      addressMsg.error(t('cashier.invalidAddress'));
      address.focus();
      return;
    }
    const change = forget ? { address: null, auto_withdraw: false } : payoutChange(saved, dest, remember.checked, auto.checked);
    const request = { asset: asset.id, chips: chipsWanted, address: dest };
    const owner = session.token;
    pendingRequest = true;
    form.inert = true;
    try {
      await busy(withdraw ? submit : forget ? clear : save, async () => {
        // A rejected withdrawal must not modify settings. Once accepted, never
        // offer a retry of the transfer if only the settings request fails.
        if (withdraw) {
          await api.post('/v1/withdrawals', request);
          if (session.token !== owner) return;
          notify(t('cashier.requested'));
        }
        try {
          if (change) {
            await api.put('/v1/me/payout', change);
            if (session.token !== owner) return;
            saved = change;
            if (forget) address.value = '';
            resetConsent();
            notify(t('profile.payout.saved'));
          }
        } finally {
          if (withdraw && session.token === owner && form.isConnected) go(href('cashier', 'history'));
          await refreshAccount();
        }
      });
    } finally {
      form.inert = pendingRequest = false;
      // busy() reenables the initiating button; restore the actual dirty state.
      showOptions();
      paintSummary();
    }
  }
  paintForm();

  function paintPending() {
    const open = (account.value?.withdrawals ?? []).filter((w) => OPEN.has(w.status));
    keyed(pending, JSON.stringify(open.map((w) => `${w.id}:${w.status}`)), () => (open.length ? h('section', { class: 'card cashier-ledger' }, cardTitle('clock', t('cashier.inProgress')), ledger(open.map(withdrawalRow))) : null));
  }
  paintPending();
  return account.changed.on(() => {
    paintPending();
    picker.setAssets(assets);
    paintSummary();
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

/** Tells when a pending withdrawal will be sent, while the delay has not passed yet. */
export const waitingText = (w, now = Date.now()) => (w.status === 'pending' && w.available_at > now ? h('small', { class: 'wd-wait' }, t('cashier.sendsAt', { when: fmtWhen(w.available_at, now) })) : null);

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
    h('span', { class: 'tx-main' }, h('strong', null, `${asset ? baseAmount(w.amount, asset) : w.amount} ${asset?.symbol ?? w.asset}`), h('small', null, `${networkLabel(asset)} | ${t('cashier.to', { address: shorten(w.address) })} | ${fmtWhen(w.created_at)}`), waitingText(w), w.error ? h('small', { class: 'field-error' }, w.error) : null),
    h('span', { class: 'tx-side' }, h('span', { class: `pill pill-${w.status}` }, statusText(w.status)), explorerLink(w.chain_id, w.tx_hash), cancel),
  );
}

function paintHistory(body) {
  const list = h('div');
  render(body, h('section', { class: 'card cashier-ledger' }, cardTitle('history', t('cashier.tab.history')), list));
  function paint() {
    const items = [...(account.value?.deposits ?? []).map((d) => ({ at: d.created_at, el: () => depositRow(d) })), ...(account.value?.withdrawals ?? []).map((w) => ({ at: w.created_at, el: () => withdrawalRow(w) }))].sort((a, b) => b.at - a.at);
    keyed(list, JSON.stringify([account.value?.deposits?.map((d) => d.transfer), account.value?.withdrawals?.map((w) => `${w.id}:${w.status}`)]), () =>
      items.length ? ledger(items.map((i) => i.el())) : emptyState({ iconName: 'history', title: t('cashier.noTransactions') }),
    );
  }
  paint();
  return account.changed.on(paint);
}
