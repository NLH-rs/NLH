// Small building blocks shared by several views.

import { h, link } from './dom.js';
import { assetLabel, fmtInt, tokenAmount } from './format.js';
import { session } from './session.js';
import { store } from './store.js';

export function signInPrompt(what) {
  return h(
    'section',
    { class: 'card-panel' },
    h('h2', null, 'Sign in required'),
    h('p', null, `You need an account to ${what}.`),
    h('p', null, link('#/account', 'Create an account or sign in'), '.'),
  );
}

export function requireSession(root, what) {
  if (session.signedIn) return true;
  root.replaceChildren(signInPrompt(what));
  return false;
}

export function pageTitle(text, sub) {
  return h('div', { class: 'page-title' }, h('h1', null, text), sub ? h('p', { class: 'muted' }, sub) : null);
}

// "1,000" plus the exact token amount when the asset is on-chain.
export function chipsWithToken(chips, asset) {
  const token = tokenAmount(chips, asset);
  return h(
    'span',
    { class: 'amount' },
    fmtInt(chips),
    token === null ? null : h('small', { class: 'muted' }, ` (${token} ${asset.symbol})`),
  );
}

export function assetOptions(assets, selected) {
  return assets.map((a) => h('option', { value: a.id, selected: a.id === selected }, `${assetLabel(a)} (${a.id})`));
}

export function balanceList(assets = store.assets) {
  return h(
    'ul',
    { class: 'balances' },
    assets.map((asset) =>
      h(
        'li',
        null,
        h('span', { class: 'balance-asset' }, assetLabel(asset)),
        chipsWithToken(store.balance(asset.id), asset),
      ),
    ),
  );
}

export function badge(text, kind = '') {
  return h('span', { class: `badge ${kind}` }, text);
}

export function emptyState(text) {
  return h('p', { class: 'muted empty-state' }, text);
}

export async function busy(button, task) {
  button.disabled = true;
  try {
    return await task();
  } finally {
    button.disabled = false;
  }
}

export function copyButton(text, label = 'Copy') {
  const button = h('button', { type: 'button', class: 'secondary small' }, label);
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(text);
      button.textContent = 'Copied';
      setTimeout(() => (button.textContent = label), 1500);
    } catch {
      button.textContent = 'Copy failed';
    }
  });
  return button;
}
