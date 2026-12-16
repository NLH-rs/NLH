import { sendDeposit, watchWallets } from '../core/deposit-wallet.js';
import { h, render } from '../core/dom.js';
import { chipsFromToken, tokenAmountPlain } from '../core/format.js';
import { t } from '../core/i18n.js';
import { button } from './button.js';
import { tokenAmountField } from './components.js';

export function depositWallet(address, needed, signal) {
  let wallets = [];
  let asset;
  let input;
  let pending = false;
  let revision = 0;
  const status = h('p', { class: 'deposit-wallet-status', role: 'status' });
  const provider = h('select', { 'aria-label': t('cashier.wallet') });
  const token = h('div', { class: 'deposit-wallet-token' });
  const amount = h('div');
  const fields = h('fieldset', { class: 'deposit-wallet-fields' });
  const submit = button({ label: t('cashier.walletReview'), variant: 'primary', type: 'submit' });
  const hint = h('p', { class: 'accepts-label' }, t('cashier.walletUnavailable'));
  const form = h('form', { onsubmit: pay }, fields);
  fields.append(provider, token, amount, submit);
  const element = h('details', { class: 'deposit-wallet' },
    h('summary', null, t('cashier.walletOpen')), hint, form, status);

  function ready() {
    form.hidden = !wallets.length;
    hint.hidden = !!wallets.length;
    fields.disabled = pending;
    submit.disabled = !(chipsFromToken(input?.value, asset) > 0);
  }

  function setAsset(next, prefill) {
    asset = next;
    input = tokenAmountField({ asset, onChange: () => {
      status.textContent = '';
      ready();
    } });
    input.required = true;
    input.maxLength = 110;
    if (prefill) input.value = tokenAmountPlain(prefill, asset);
    render(amount, h('label', null, t('amount.inToken', { symbol: asset.symbol }), input));
    status.textContent = '';
    ready();
  }

  function setNetwork(assets) {
    revision++;
    if (assets.length > 1) {
      const select = h('select', { onchange: () => setAsset(assets[select.selectedIndex], 0) },
        assets.map((a) => h('option', { value: a.id }, a.symbol)));
      render(token, h('label', null, t('pref.amounts.coin'), select));
    } else render(token);
    setAsset(assets[0], needed);
  }

  async function pay(event) {
    event.preventDefault();
    if (pending || signal.aborted) return;
    const wallet = wallets[provider.selectedIndex] ?? wallets[0];
    const chips = chipsFromToken(input.value, asset);
    if (!wallet || !(chips > 0)) return;
    const start = revision;
    const current = () => revision === start && !signal.aborted;
    pending = true;
    status.textContent = '';
    element.setAttribute('aria-busy', 'true');
    ready();
    try {
      if (await sendDeposit(wallet.provider, asset, address, chips, current) && !signal.aborted) {
        if (current()) input.value = '';
        status.textContent = t('cashier.walletSubmitted');
      }
    } catch {
      if (current()) status.textContent = t('cashier.walletFailed');
    } finally {
      pending = false;
      element.removeAttribute('aria-busy');
      ready();
    }
  }

  watchWallets((next) => {
    const previous = wallets[provider.selectedIndex]?.provider;
    wallets = next;
    render(provider, wallets.map((wallet, index) => h('option', { value: index }, wallet.name ?? t('cashier.wallet'))));
    provider.hidden = wallets.length < 2;
    provider.selectedIndex = Math.max(0, wallets.findIndex((wallet) => wallet.provider === previous));
    ready();
  }, signal);
  ready();
  return { element, setNetwork };
}
