// Wallet: balances, deposit address, withdrawals and history. Built for many
// networks and tokens: searchable virtual lists and pickers, no <select>.

import * as api from '../api.js';
import { externalLink, h, render } from '../dom.js';
import { assetLabel, assetSearch, baseAmount, fmtInt, fmtTime, isOnchain, networkOf, shorten, tokenAmount, txUrl } from '../format.js';
import { events, refreshAccount, store } from '../store.js';
import { fail, notify } from '../toast.js';
import { VirtualList, chipGroup, confirmSheet, icon, pick, searchBox, segmented } from '../ui.js';
import { badge, busy, copyButton, requireSession } from '../views.js';
import { assetAvatar } from './lobby.js';

const TABS = [
  { key: 'balances', label: 'Balances' },
  { key: 'deposit', label: 'Deposit' },
  { key: 'withdraw', label: 'Withdraw' },
  { key: 'history', label: 'History' },
];
const STATUS_KIND = { confirmed: 'good', credited: 'good', failed: 'bad', rejected: 'bad', cancelled: '' };
const state = { tab: 'balances', query: '', nonZero: true, withdrawAsset: null, history: 'withdrawals' };

export function mountWallet(root) {
  if (!requireSession(root, 'use the wallet')) return { destroy() {} };
  const tabs = h('div');
  const body = h('div', { class: 'page-body' });
  root.append(h('div', { class: 'page' }, h('div', { class: 'page-head' }, h('h1', null, 'Wallet'), tabs), body));
  let list = null;
  let deposit = null; // cached deposit address

  function switchTo(tab) {
    state.tab = tab;
    draw();
  }

  function draw() {
    render(tabs, segmented(TABS, state.tab, switchTo, 'Wallet sections'));
    list?.destroy();
    list = null;
    if (state.tab === 'balances') drawBalances();
    else if (state.tab === 'deposit') drawDeposit();
    else if (state.tab === 'withdraw') drawWithdraw();
    else drawHistory();
  }

  // ----- balances -------------------------------------------------------------

  function drawBalances() {
    list = new VirtualList({
      rowHeight: 64,
      empty: state.nonZero ? 'No funds yet. Deposit to start playing for real.' : 'No tokens match.',
      renderRow: (a) => {
        const chips = store.balance(a.id);
        const token = tokenAmount(chips, a);
        return h(
          'button',
          {
            type: 'button',
            class: 'list-row',
            onclick: () => {
              if (!isOnchain(a)) return;
              state.withdrawAsset = a.id;
              switchTo(chips > 0 ? 'withdraw' : 'deposit');
            },
          },
          assetAvatar(a),
          h('span', { class: 'main' }, h('span', { class: 'title' }, a.symbol), h('span', { class: 'sub' }, networkOf(a))),
          h('span', { class: 'side' }, h('strong', { class: 'num' }, fmtInt(chips)), token === null ? h('span', { class: 'muted' }, 'chips') : h('span', { class: 'muted num' }, `${token} ${a.symbol}`)),
        );
      },
    });
    const refresh = () => {
      const q = state.query;
      const items = store.assets
        .filter((a) => (!state.nonZero || store.balance(a.id) > 0) && (!q || assetSearch(a).includes(q)))
        .sort((x, y) => store.balance(y.id) - store.balance(x.id) || assetLabel(x).localeCompare(assetLabel(y)));
      list.set(items);
    };
    const head = h(
      'div',
      { class: 'list-head' },
      h('div', { class: 'grow' }, searchBox('Search tokens or networks', (q) => {
        state.query = q;
        refresh();
      }, state.query)),
    );
    const chips = chipGroup([{ key: true, label: 'With balance' }, { key: false, label: 'All tokens' }], state.nonZero, (key) => {
      state.nonZero = key;
      draw();
    }, 'Show');
    render(body, h('div', { class: 'stack' }, chips, h('div', { class: 'list-panel balances-panel' }, head, list.el)));
    refresh();
  }

  // ----- deposit -------------------------------------------------------------------

  function drawDeposit() {
    const onchain = store.assets.filter(isOnchain);
    if (onchain.length === 0) {
      render(body, h('section', { class: 'panel' }, h('p', null, 'Deposits are not enabled on this server.')));
      return;
    }
    const slot = h('div', { class: 'stack' }, h('section', { class: 'panel' }, h('p', { class: 'muted' }, 'Loading your address…')));
    render(body, slot);
    const show = (info) => {
      const chains = info.chains.map((c) => {
        const assets = c.assets.map((id) => store.asset(id)).filter(Boolean);
        const shown = assets.slice(0, 12);
        return h(
          'section',
          { class: 'panel stack' },
          h('div', { class: 'row' }, h('h2', { class: 'grow' }, c.name), h('span', { class: 'muted' }, `chain id ${c.chain_id}`)),
          h(
            'div',
            { class: 'chips' },
            shown.map((a) => h('button', { type: 'button', class: 'chip', onclick: () => notify(`${assetLabel(a)}: 1 chip = ${tokenAmount(1, a)} ${a.symbol}${a.contract ? ` · contract ${shorten(a.contract)}` : ''}`) }, a.symbol)),
            assets.length > shown.length
              ? h('button', { type: 'button', class: 'chip', onclick: () => pick(`Tokens on ${c.name}`, assets.map((a) => ({ key: a.id, title: a.symbol, sub: a.contract ?? 'native coin', lead: assetAvatar(a), search: assetSearch(a) }))) }, `+${assets.length - shown.length} more`)
              : null,
          ),
        );
      });
      render(
        slot,
        h(
          'section',
          { class: 'panel stack' },
          h('h2', null, 'Your deposit address'),
          h('div', { class: 'row nowrap' }, h('code', { class: 'grow' }, info.address), copyButton(info.address)),
          h('p', { class: 'notice' }, 'The same address works on every network below. Send only the listed tokens, each on its own network; anything else is lost. Deposits are credited after confirmation, rounded down to whole chips.'),
        ),
        chains,
      );
    };
    if (deposit) show(deposit);
    else
      api
        .get('/v1/deposit-address')
        .then((info) => {
          deposit = info;
          if (state.tab === 'deposit') show(info);
        })
        .catch((error) => render(slot, h('section', { class: 'panel' }, h('p', null, error.message))));
  }

  // ----- withdraw ---------------------------------------------------------------------

  function drawWithdraw() {
    const assets = store.assets.filter(isOnchain);
    if (assets.length === 0) {
      render(body, h('section', { class: 'panel' }, h('p', null, 'Withdrawals are not available.')));
      return;
    }
    if (!store.asset(state.withdrawAsset) || !isOnchain(store.asset(state.withdrawAsset))) {
      state.withdrawAsset = [...assets].sort((x, y) => store.balance(y.id) - store.balance(x.id))[0].id;
    }
    const me = store.account?.me;
    const a = store.asset(state.withdrawAsset);
    const balance = store.balance(a.id);
    const spendable = Math.max(0, Math.min(a.max_withdrawal, balance - a.withdrawal_fee));

    const chooser = h(
      'button',
      {
        type: 'button',
        class: 'ghost',
        'aria-haspopup': 'dialog',
        onclick: async () => {
          const items = [...assets]
            .sort((x, y) => store.balance(y.id) - store.balance(x.id))
            .map((x) => ({ key: x.id, title: assetLabel(x), sub: `Balance ${fmtInt(store.balance(x.id))}`, lead: assetAvatar(x), search: assetSearch(x) }));
          const key = await pick('Token to withdraw', items, { selected: a.id, placeholder: 'Search tokens' });
          if (key) {
            state.withdrawAsset = key;
            draw();
          }
        },
      },
      assetAvatar(a),
      h('span', { class: 'grow' }, assetLabel(a)),
      icon('chevron'),
    );
    const chips = h('input', { id: 'wd-chips', type: 'number', min: a.min_withdrawal, max: spendable, step: 1, inputmode: 'numeric', placeholder: `${fmtInt(a.min_withdrawal)}–${fmtInt(spendable)}` });
    const address = h('input', { id: 'wd-address', type: 'text', value: me?.payout_address ?? '', placeholder: '0x…', autocomplete: 'off', spellcheck: 'false' });
    const info = h('p', { class: 'muted', 'aria-live': 'polite' });
    const submit = h('button', { type: 'submit' }, 'Withdraw');
    const sync = () => {
      const n = Number(chips.value) || 0;
      const token = tokenAmount(n, a);
      info.textContent = n > 0 ? `You receive ${token} ${a.symbol} on ${networkOf(a)}. Fee ${fmtInt(a.withdrawal_fee)} chips (${tokenAmount(a.withdrawal_fee, a)} ${a.symbol}); ${fmtInt(n + a.withdrawal_fee)} chips leave your balance.` : `Balance ${fmtInt(balance)} chips. Fee ${fmtInt(a.withdrawal_fee)} chips. Limits ${fmtInt(a.min_withdrawal)}–${fmtInt(a.max_withdrawal)}.`;
    };
    chips.addEventListener('input', sync);
    sync();
    const preset = (label, n) => h('button', { type: 'button', class: 'chip', onclick: () => ((chips.value = n), sync()) }, label);
    const form = h(
      'form',
      { class: 'panel stack' },
      h('h2', null, 'Withdraw'),
      h('div', { class: 'field' }, h('label', null, 'Token'), chooser),
      h('div', { class: 'field' }, h('label', { for: 'wd-chips' }, 'Chips to send'), chips, h('div', { class: 'chips' }, preset('25%', Math.floor(spendable / 4)), preset('50%', Math.floor(spendable / 2)), preset('Max', spendable))),
      h('div', { class: 'field' }, h('label', { for: 'wd-address' }, `Destination address on ${networkOf(a)}`), address),
      info,
      submit,
    );
    form.addEventListener('submit', async (event) => {
      event.preventDefault();
      const n = Number(chips.value);
      const to = address.value.trim();
      if (!Number.isInteger(n) || n < a.min_withdrawal || n > spendable) return fail(new Error(`Enter ${fmtInt(a.min_withdrawal)}–${fmtInt(spendable)} chips.`));
      const ok = await confirmSheet('Confirm withdrawal', `Send ${tokenAmount(n, a)} ${a.symbol} on ${networkOf(a)} to ${to || 'your payout address'}? The fee is ${fmtInt(a.withdrawal_fee)} chips. Transfers cannot be reversed.`, 'Withdraw');
      if (!ok) return;
      await busy(submit, async () => {
        try {
          await api.post('/v1/withdrawals', { asset: a.id, chips: n, ...(to ? { address: to } : {}) });
          notify('Withdrawal queued. It is sent within moments.');
          chips.value = '';
          await refreshAccount();
          state.history = 'withdrawals';
          switchTo('history');
        } catch (error) {
          fail(error);
        }
      });
    });

    const payoutAddress = h('input', { id: 'po-address', type: 'text', value: me?.payout_address ?? '', placeholder: '0x… (empty to clear)', autocomplete: 'off', spellcheck: 'false' });
    const auto = h('input', { id: 'po-auto', type: 'checkbox', checked: me?.auto_withdraw === true });
    const save = h('button', { type: 'submit', class: 'ghost' }, 'Save payout settings');
    const payout = h(
      'form',
      { class: 'panel stack' },
      h('h2', null, 'Payout settings'),
      h('div', { class: 'field' }, h('label', { for: 'po-address' }, 'Default payout address'), payoutAddress),
      h('label', { class: 'row' }, auto, 'Withdraw automatically when chips return from a table or a tournament prize'),
      save,
    );
    payout.addEventListener('submit', async (event) => {
      event.preventDefault();
      await busy(save, async () => {
        try {
          await api.put('/v1/me/payout', { address: payoutAddress.value.trim() || null, auto_withdraw: auto.checked });
          notify('Payout settings saved.');
          await refreshAccount();
        } catch (error) {
          fail(error);
        }
      });
    });
    render(body, h('div', { class: 'grid-2' }, form, payout));
  }

  // ----- history ---------------------------------------------------------------------

  function drawHistory() {
    const account = store.account;
    const switcher = chipGroup([{ key: 'withdrawals', label: 'Withdrawals' }, { key: 'deposits', label: 'Deposits' }], state.history, (key) => {
      state.history = key;
      draw();
    }, 'History');
    if (!account) {
      render(body, h('div', { class: 'stack' }, switcher, h('p', { class: 'muted' }, 'Loading…')));
      return;
    }
    const rows =
      state.history === 'withdrawals'
        ? account.withdrawals.map((w) => {
            const a = store.asset(w.asset);
            const url = txUrl(w.chain_id, w.tx_hash);
            const cancel = w.status === 'pending' ? h('button', { type: 'button', class: 'ghost small' }, 'Cancel') : null;
            cancel?.addEventListener('click', () =>
              busy(cancel, async () => {
                try {
                  await api.del(`/v1/withdrawals/${w.id}`);
                  await refreshAccount();
                } catch (error) {
                  fail(error);
                }
              }),
            );
            return historyRow(a, `${a ? baseAmount(w.amount, a) : w.amount} ${a?.symbol ?? w.asset}`, `${fmtTime(w.created_at)} · to ${shorten(w.address)}${w.error ? ` · ${w.error}` : ''}`, w.status, url ? externalLink(url, shorten(w.tx_hash)) : null, cancel);
          })
        : account.deposits.map((d) => {
            const a = store.asset(d.asset);
            const url = a ? txUrl(a.chain_id, d.tx) : null;
            return historyRow(a, `${a ? baseAmount(d.amount, a) : d.amount} ${a?.symbol ?? d.asset}`, `${fmtTime(d.created_at)} · ${fmtInt(d.chips)} chips${d.dust !== '0' ? ` · dust ${d.dust}` : ''}${d.reason ? ` · ${d.reason}` : ''}`, d.status, url ? externalLink(url, shorten(d.tx)) : null, null);
          });
    render(body, h('div', { class: 'stack' }, switcher, rows.length ? h('div', { class: 'panel stack history' }, rows) : h('p', { class: 'empty' }, 'Nothing yet.')));
  }

  function historyRow(a, amount, sub, status, link, action) {
    return h(
      'div',
      { class: 'list-row' },
      assetAvatar(a),
      h('span', { class: 'main' }, h('span', { class: 'title num' }, amount), h('span', { class: 'sub' }, sub)),
      h('span', { class: 'side' }, badge(status, STATUS_KIND[status] ?? 'accent'), link, action),
    );
  }

  draw();
  const off = events.on((name) => {
    if (name !== 'account') return;
    // Forms keep what the user typed; lists follow the balances.
    if (state.tab === 'balances' || state.tab === 'history') draw();
  });
  return {
    destroy() {
      off();
      list?.destroy();
    },
  };
}

