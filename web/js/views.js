// Small building blocks shared by several views.

import { h, link } from './dom.js';
import { session } from './session.js';

export function signInPanel(what) {
  return h(
    'div',
    { class: 'page' },
    h('section', { class: 'panel stack' }, h('h1', null, 'Sign in required'), h('p', null, `You need an account to ${what}.`), link('#/account', 'Create an account or sign in', { class: 'button' })),
  );
}

export function requireSession(root, what) {
  if (session.signedIn) return true;
  root.replaceChildren(signInPanel(what));
  return false;
}

export function badge(text, kind = '') {
  return h('span', { class: `badge ${kind}` }, text);
}

export function fact(label, value) {
  return h('div', null, h('dt', null, label), h('dd', null, value));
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
  const button = h('button', { type: 'button', class: 'ghost small' }, label);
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
