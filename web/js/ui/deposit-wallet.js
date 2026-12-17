import { createWalletFlow, watchToken, watchWallets } from '../core/deposit-wallet.js';
import { h, render, s } from '../core/dom.js';
import { chipsFromToken, shorten, tokenAmountPlain } from '../core/format.js';
import { allAssets } from '../core/store.js';
import { t } from '../core/i18n.js';
import { button } from './button.js';
import { explorerAddressUrl } from './chains.js';
import { icon } from './icons.js';
import { tokenAmountField, tokenMark } from './components.js';
import { infoTip } from './tooltip.js';

const STATUS = {
  connecting: 'cashier.walletConnecting',
  switching: 'cashier.walletSwitching',
  signing: 'cashier.walletSigning',
  submitted: 'cashier.walletSubmitted',
  confirmed: 'cashier.walletConfirmed',
};
const ERRORS = {
  rejected: 'cashier.walletRejected',
  pending: 'cashier.walletPending',
  reverted: 'cashier.walletReverted',
  failed: 'cashier.walletFailed',
};

/** The picture a wallet announced (already restricted to data: images), else a generic wallet. */
function walletMark(wallet) {
  if (wallet.icon) return h('img', { class: 'wallet-mark', src: wallet.icon, alt: '', width: 20, height: 20, decoding: 'async', referrerpolicy: 'no-referrer' });
  return s('svg', { class: 'wallet-mark wallet-glyph', viewBox: '0 0 24 24', fill: 'none', stroke: 'currentColor', 'stroke-width': '1.8', 'stroke-linecap': 'round', 'stroke-linejoin': 'round', 'aria-hidden': 'true' },
    s('path', { d: 'M4 7.5A2.5 2.5 0 0 1 6.5 5H18v3' }),
    s('path', { d: 'M4 7.5V17a2 2 0 0 0 2 2h13a1 1 0 0 0 1-1V9a1 1 0 0 0-1-1H6.5A2.5 2.5 0 0 1 4 5.5' }),
    s('path', { d: 'M16 13.5h.01' }));
}

/**
 * The browser-wallet payment. The block stays hidden until a wallet exists, and
 * is never removed once shown. `signal` ends discovery, wallet listeners and any
 * payment still in flight.
 */
export function depositWallet(needed, signal, { onPhase } = {}) {
  let address = null;
  let wallets = [];
  let selected = 0;
  let asset;
  let input;
  const status = h('p', { class: 'deposit-wallet-status', role: 'status' });
  const cancel = button({ label: t('common.cancel'), size: 'sm', hidden: true, onclick: () => flow.reset(t('cashier.walletCancelled')) });
  const token = h('div', { class: 'deposit-wallet-token' });
  const amount = h('div');
  const contract = h('div', { class: 'deposit-wallet-contract' });
  const choices = h('div', { class: 'deposit-wallet-choices', role: 'radiogroup', 'aria-label': t('cashier.wallet') });
  const fields = h('fieldset', { class: 'deposit-wallet-fields' });
  const submit = button({ label: t('cashier.walletReview'), icon: 'send', variant: 'primary', type: 'submit', collapse: false });
  const form = h('form', { onsubmit: pay }, choices, fields, h('div', { class: 'deposit-wallet-feedback' }, status, cancel));
  fields.append(token, amount, submit, contract);
  const summary = h('summary', null, walletMark({}), h('span', null, t('cashier.walletOpen')));
  const element = h('details', { class: 'deposit-wallet', hidden: true }, summary, form);
  let unwatch = () => {};

  const flow = createWalletFlow({ onChange: paintFlow });

  function paintFlow({ status: phase, reason, notice } = flow.state) {
    const text = phase === 'error' ? t(ERRORS[reason] ?? ERRORS.failed) : STATUS[phase] ? t(STATUS[phase]) : notice ?? '';
    // A changed wallet account or network is a notice, not an error: say so, and point at the button.
    const changed = phase === 'idle' && Boolean(text);
    status.replaceChildren(...(changed ? [icon('warning'), h('span', null, text)] : [text]));
    status.dataset.state = changed ? 'notice' : phase;
    submit.classList.toggle('attention', changed);
    onPhase?.(phase);
    cancel.hidden = !flow.busy;
    if (flow.busy) element.setAttribute('aria-busy', 'true');
    else element.removeAttribute('aria-busy');
    ready();
  }

  function ready() {
    // Only an open wallet prompt locks the form, and Cancel always releases it. An unusable amount
    // is explained when the button is pressed, never by a button that stays dead.
    submit.disabled = flow.busy || !wallets.length;
  }

  function edited() {
    input?.removeAttribute('aria-invalid');
    if (flow.state.status !== 'idle') flow.reset();
    else ready();
  }

  function setAsset(next, prefill) {
    asset = next;
    input = tokenAmountField({ asset, onChange: edited });
    input.required = true;
    input.maxLength = 110;
    if (prefill) input.value = tokenAmountPlain(prefill, asset);
    // One compact box: the coin's symbol sits at its end, and the full name is the field's label.
    render(amount, h('label', { class: 'deposit-wallet-amount' }, h('span', { class: 'sr-only' }, t('amount.inToken', { symbol: asset.symbol })), input, h('span', { class: 'deposit-wallet-unit', 'aria-hidden': 'true' }, asset.symbol)));
    paintContract();
    flow.reset();
    ready();
  }

  /** A token is named by its contract: show it, link it, and offer to teach the wallet its name. */
  function paintContract() {
    if (asset.kind !== 'erc20') return render(contract);
    const url = explorerAddressUrl(allAssets(), asset.chain_id, asset.contract);
    const code = h('code', { dir: 'ltr' }, shorten(asset.contract));
    const add = button({ label: t('cashier.addToWallet', { symbol: asset.symbol }), icon: 'plus', size: 'sm', variant: 'ghost', collapse: false, onclick: async () => {
      const provider = wallets[selected]?.provider;
      if (!provider) return;
      add.disabled = true;
      try { await watchToken(provider, asset); } catch { /* Declined or unsupported: the payment still works. */ } finally { add.disabled = false; }
    } });
    render(contract, h('span', null, t('cashier.tokenContract'), infoTip({ text: t('cashier.tokenUnknownHint'), label: t('cashier.tokenContract') })),
      url ? h('a', { href: url, target: '_blank', rel: 'noopener noreferrer', 'aria-label': `${t('cashier.tokenContract')} ${asset.contract}` }, code, icon('external')) : code, add);
  }

  function setNetwork(assets) {
    if (assets.length > 1) {
      // The coin is chosen with icon buttons: the symbol is each one's name and tooltip.
      const pick = (index) => {
        buttons.forEach((el, i) => el.setAttribute('aria-checked', String(i === index)));
        setAsset(assets[index], 0);
      };
      const buttons = assets.map((a, i) => h('button', { type: 'button', class: 'chip', role: 'radio', 'aria-checked': String(i === 0), 'data-tip': a.symbol, 'aria-label': a.symbol, onclick: () => pick(i) }, tokenMark(a, '', { badge: false })));
      render(token, h('div', { class: 'deposit-wallet-coins chips chips-icons', role: 'radiogroup', 'aria-label': t('pref.amounts.coin') }, buttons));
    } else render(token);
    setAsset(assets[0], needed);
  }

  async function pay(event) {
    event.preventDefault();
    const wallet = wallets[selected];
    const chips = chipsFromToken(input.value, asset);
    if (flow.busy || signal.aborted || !address || !wallet) return;
    if (!(chips > 0)) {
      input.setAttribute('aria-invalid', 'true');
      input.focus();
      status.dataset.state = 'error';
      status.textContent = `${t('amount.inToken', { symbol: asset.symbol })} > 0`;
      return;
    }
    if (await flow.start(wallet.provider, asset, address, chips) && !signal.aborted && input) {
      input.value = '';
      ready();
    }
  }

  // Account and network changes invalidate a review; our own network switch does not.
  let listening = null;
  function listen(provider) {
    if (listening?.provider === provider) return;
    listening?.stop();
    listening = null;
    if (typeof provider?.on !== 'function') return;
    const changed = () => {
      if (flow.state.status !== 'switching' && flow.state.status !== 'connecting') flow.reset(flow.state.status === 'idle' ? undefined : t('cashier.walletChanged'));
    };
    provider.on('accountsChanged', changed);
    provider.on('chainChanged', changed);
    listening = { provider, stop() {
      const off = provider.removeListener ?? provider.off;
      off?.call(provider, 'accountsChanged', changed);
      off?.call(provider, 'chainChanged', changed);
    } };
  }

  function paintWallets() {
    const many = wallets.length > 1;
    // With one wallet its picture heads the block; with several they are choices.
    summary.replaceChildren(walletMark(many ? {} : wallets[0] ?? {}), h('span', null, t('cashier.walletOpen')), many || !wallets[0]?.name ? null : h('small', null, wallets[0].name));
    render(choices, wallets.map((wallet, index) => {
      const name = h('span', null, wallet.name ?? t('cashier.wallet'));
      if (!many) return null;
      const radio = h('input', { type: 'radio', name: 'deposit-wallet', value: index, checked: index === selected,
        onchange: () => { selected = index; listen(wallet.provider); flow.reset(); paintWallets(); } });
      return h('label', { class: 'wallet-choice' }, radio, walletMark(wallet), name);
    }));
    element.hidden = !wallets.length;
    listen(wallets[selected]?.provider);
  }

  watchWallets((next) => {
    const previous = wallets[selected]?.provider;
    wallets = next;
    selected = Math.max(0, wallets.findIndex((wallet) => wallet.provider === previous));
    paintWallets();
    ready();
  }, signal);
  signal.addEventListener('abort', () => {
    listening?.stop();
    flow.reset();
  }, { once: true });
  ready();
  return { element, setNetwork, flow, setAddress(next) { address = next; } };
}
