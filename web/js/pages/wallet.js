import * as api from '../api.js';
import { externalLink, h, render } from '../dom.js';
import { amountText, assetLabel, baseAmount, fmtInt, fmtTime, isOnchain, shorten, tokenAmount, txUrl } from '../format.js';
import { session } from '../session.js';
import { events, refreshAccount, store } from '../store.js';
import { fail, notify } from '../toast.js';
import { assetOptions, badge, balanceList, busy, copyButton, emptyState, pageTitle, requireSession } from '../views.js';

const STATUS_KIND = { confirmed: 'good', credited: 'good', failed: 'bad', rejected: 'bad', cancelled: 'muted' };

function txCell(chainId, hash) {
  if (!hash) return '—';
  const url = txUrl(chainId, hash);
  return url ? externalLink(url, shorten(hash)) : h('code', null, shorten(hash));
}

function th(labels) {
  return h('thead', null, h('tr', null, labels.map((t) => h('th', { scope: 'col' }, t || h('span', { class: 'sr-only' }, 'Actions')))));
}

function depositSection() {
  const section = h('section', { class: 'card-panel' }, h('h2', null, 'Deposit'), h('p', { class: 'muted' }, 'Loading…'));
  if (!store.assets.some(isOnchain)) {
    render(section, h('h2', null, 'Deposit'), h('p', { class: 'muted' }, 'Deposits are not enabled on this server.'));
    return section;
  }
  api
    .get('/v1/deposit-address')
    .then((info) => {
      const accepted = (id) => {
        const asset = store.asset(id);
        return h('li', null, h('strong', null, asset?.symbol ?? id), asset ? ` · 1 chip = ${tokenAmount(1, asset)} ${asset.symbol}` : '');
      };
      render(
        section,
        h('h2', null, 'Deposit'),
        h('p', { class: 'warning', role: 'note' }, 'Send only the assets listed below, and only on the listed chains. Anything else is lost. Deposits are credited after confirmation, rounded down to whole chips.'),
        h('p', { class: 'address-row' }, h('code', { class: 'address' }, info.address), copyButton(info.address, 'Copy address')),
        h('p', { class: 'muted' }, 'The same address works on every chain below.'),
        h(
          'ul',
          { class: 'chain-list' },
          info.chains.map((chain) =>
            h('li', null, h('h3', null, chain.name, h('small', { class: 'muted' }, ` chain id ${chain.chain_id}`)), h('ul', null, chain.assets.map(accepted))),
          ),
        ),
      );
    })
    .catch((error) => {
      const unavailable = error.status === 404;
      render(section, h('h2', null, 'Deposit'), h('p', { class: unavailable ? 'muted' : 'warning' }, unavailable ? 'Deposits are not enabled on this server.' : error.message));
    });
  return section;
}

function depositHistory() {
  const rows = store.account?.deposits ?? [];
  return h(
    'section',
    { class: 'card-panel' },
    h('h2', null, 'Deposits'),
    rows.length === 0
      ? emptyState('No deposits yet.')
      : h(
          'div',
          { class: 'table-wrap' },
          h(
            'table',
            null,
            th(['Time', 'Asset', 'Received', 'Credited', 'Status', 'Transaction']),
            h(
              'tbody',
              null,
              rows.map((d) => {
                const asset = store.asset(d.asset);
                return h(
                  'tr',
                  null,
                  h('td', null, fmtTime(d.created_at)),
                  h('td', null, asset ? assetLabel(asset) : d.asset),
                  h('td', null, asset ? `${baseAmount(d.amount, asset)} ${asset.symbol}` : d.amount),
                  h('td', null, fmtInt(d.chips)),
                  h('td', null, badge(d.status, STATUS_KIND[d.status]), d.reason ? h('small', { class: 'muted' }, ` ${d.reason}`) : null),
                  h('td', null, txCell(asset?.chain_id, d.tx)),
                );
              }),
            ),
          ),
        ),
  );
}

// Returns the form element with a `refresh()` method that re-reads balances.
function withdrawForm() {
  const assets = store.assets.filter(isOnchain);
  if (assets.length === 0) return h('section', { class: 'card-panel' }, h('h2', null, 'Withdraw'), emptyState('Withdrawals are not available.'));

  const asset = h('select', { id: 'wd-asset', name: 'asset' }, assetOptions(assets));
  const chips = h('input', { id: 'wd-chips', name: 'chips', type: 'number', min: 1, step: 1, required: true, inputmode: 'numeric' });
  const address = h('input', { id: 'wd-address', name: 'address', value: store.account?.me.payout_address ?? '', placeholder: '0x…', autocomplete: 'off', spellcheck: 'false', required: true });
  const info = h('p', { class: 'muted', 'aria-live': 'polite' });
  const submit = h('button', { type: 'submit' }, 'Request withdrawal');

  const refresh = () => {
    const a = store.asset(asset.value);
    const amount = Number.parseInt(chips.value, 10);
    chips.min = a.min_withdrawal;
    chips.max = a.max_withdrawal;
    const lines = [`Min ${fmtInt(a.min_withdrawal)}, max ${fmtInt(a.max_withdrawal)} chips. Fee ${fmtInt(a.withdrawal_fee)} chips on top. Available ${fmtInt(store.balance(a.id))} chips.`];
    if (amount > 0) lines.push(`You receive ${amountText(amount, a)}; ${fmtInt(BigInt(amount) + BigInt(a.withdrawal_fee))} chips are debited.`);
    info.textContent = lines.join(' ');
  };
  asset.addEventListener('change', refresh);
  chips.addEventListener('input', refresh);
  refresh();

  const form = h('form', { class: 'card-panel form' }, h('h2', null, 'Withdraw'), h('label', { for: 'wd-asset' }, 'Asset'), asset, h('label', { for: 'wd-chips' }, 'Chips to send'), chips, h('label', { for: 'wd-address' }, 'Destination address'), address, info, submit);
  form.refresh = refresh;
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    await busy(submit, async () => {
      try {
        await api.post('/v1/withdrawals', { asset: asset.value, chips: Number(chips.value), address: address.value.trim() });
        notify('Withdrawal requested.');
        chips.value = '';
        refresh();
        await refreshAccount();
      } catch (error) {
        fail(error);
      }
    });
  });
  return form;
}

function withdrawalList() {
  const rows = store.account?.withdrawals ?? [];
  const cancel = (button, id) =>
    busy(button, async () => {
      try {
        await api.del(`/v1/withdrawals/${id}`);
        notify('Withdrawal cancelled and refunded.');
        await refreshAccount();
      } catch (error) {
        fail(error);
      }
    });
  return h(
    'section',
    { class: 'card-panel' },
    h('h2', null, 'Withdrawals'),
    rows.length === 0
      ? emptyState('No withdrawals yet.')
      : h(
          'div',
          { class: 'table-wrap' },
          h(
            'table',
            null,
            th(['Time', 'Amount', 'Fee', 'To', 'Status', 'Transaction', '']),
            h(
              'tbody',
              null,
              rows.map((w) => {
                const asset = store.asset(w.asset);
                const button = h('button', { type: 'button', class: 'secondary small' }, 'Cancel');
                button.addEventListener('click', () => cancel(button, w.id));
                return h(
                  'tr',
                  null,
                  h('td', null, fmtTime(w.created_at)),
                  h('td', null, asset ? `${baseAmount(w.amount, asset)} ${asset.symbol}` : w.amount, h('small', { class: 'muted' }, ` ${fmtInt(w.chips)} chips`)),
                  h('td', null, fmtInt(w.fee)),
                  h('td', null, h('code', { title: w.address }, shorten(w.address))),
                  h('td', null, badge(w.status, STATUS_KIND[w.status]), w.error ? h('small', { class: 'muted' }, ` ${w.error}`) : null),
                  h('td', null, txCell(w.chain_id, w.tx_hash)),
                  h('td', null, w.status === 'pending' ? button : null),
                );
              }),
            ),
          ),
        ),
  );
}

function payoutForm() {
  const me = store.account?.me;
  const address = h('input', { id: 'po-address', name: 'address', value: me?.payout_address ?? '', placeholder: '0x… (empty to clear)', autocomplete: 'off', spellcheck: 'false' });
  const auto = h('input', { id: 'po-auto', name: 'auto_withdraw', type: 'checkbox', checked: me?.auto_withdraw === true });
  const submit = h('button', { type: 'submit' }, 'Save payout settings');
  const form = h(
    'form',
    { class: 'card-panel form' },
    h('h2', null, 'Payout settings'),
    h('label', { for: 'po-address' }, 'Payout address'),
    address,
    h('label', { class: 'check', for: 'po-auto' }, auto, ' Withdraw automatically when chips return from a table or a prize is paid'),
    h('p', { class: 'muted' }, 'Auto-withdraw needs an address and only sends amounts within the asset limits.'),
    submit,
  );
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    await busy(submit, async () => {
      try {
        await api.put('/v1/me/payout', { address: address.value.trim() || null, auto_withdraw: auto.checked });
        notify('Payout settings saved.');
        await refreshAccount();
      } catch (error) {
        fail(error);
      }
    });
  });
  return form;
}

export function mountWallet(root) {
  if (!requireSession(root, 'use the wallet')) return { destroy() {} };

  // The forms are built once so typing is never interrupted; the balance and
  // history lists follow live updates.
  const balances = h('section', { class: 'card-panel' });
  const deposits = h('div');
  const withdrawals = h('div');
  const forms = h('div', { class: 'stack' });
  let withdraw = null;

  const drawLists = () => {
    render(balances, h('h2', null, 'Balances'), store.account ? balanceList() : h('p', { class: 'muted' }, 'Loading…'));
    render(deposits, depositHistory());
    render(withdrawals, withdrawalList());
    withdraw?.refresh?.();
  };
  const drawForms = () => {
    withdraw = withdrawForm();
    render(forms, withdraw, payoutForm());
  };

  drawLists();
  if (store.account) drawForms();
  root.append(pageTitle('Wallet'), h('div', { class: 'grid-2' }, h('div', { class: 'stack' }, balances, depositSection(), deposits), h('div', { class: 'stack' }, forms, withdrawals)));

  const off = events.on((name) => {
    if (name !== 'account' || !session.signedIn) return;
    drawLists();
    if (!withdraw && store.account) drawForms();
  });
  return { destroy: off };
}
