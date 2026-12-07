// Inline sign-up and sign-in, shown wherever an action needs an account
// (taking a seat, registering, the cashier). Never a modal: it replaces the
// action it guards and continues it when done.

import { h, render } from '../core/dom.js';
import { session } from '../core/session.js';
import { busy, copyButton } from './components.js';
import { icon } from './icons.js';

/**
 * `onReady()` runs once the account exists and its key was acknowledged.
 * `intro` explains why an account is needed here.
 */
export function joinPanel({ intro = 'Pick a table name to play. No e-mail, no password: your device keeps a private key.', onReady = () => {} } = {}) {
  const root = h('div', { class: 'join' });
  let mode = 'new';

  function paintForm() {
    const field = h('input', {
      type: mode === 'new' ? 'text' : 'password',
      class: 'input',
      maxlength: '32',
      autocomplete: mode === 'new' ? 'nickname' : 'current-password',
      placeholder: mode === 'new' ? 'Your table name' : 'nlh_…',
      'aria-label': mode === 'new' ? 'Table name' : 'Account key',
      spellcheck: 'false',
      enterkeyhint: 'go',
    });
    const submit = h('button', { type: 'submit', class: 'btn btn-primary btn-block' }, mode === 'new' ? 'Create my player' : 'Sign in');
    const form = h(
      'form',
      { class: 'join-form', novalidate: true },
      h('p', { class: 'join-intro' }, mode === 'new' ? intro : 'Paste the key you saved when you created your player.'),
      field,
      submit,
      h(
        'button',
        {
          type: 'button',
          class: 'btn btn-link',
          onclick: () => {
            mode = mode === 'new' ? 'key' : 'new';
            paintForm();
          },
        },
        mode === 'new' ? 'I already have a key' : 'Create a new player instead',
      ),
    );
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      const value = field.value.trim();
      if (!value) {
        field.focus();
        return;
      }
      busy(submit, async () => {
        if (mode === 'new') paintKey(await session.register(value));
        else {
          await session.signIn(value);
          onReady();
        }
      });
    });
    render(root, form);
    queueMicrotask(() => field.focus({ preventScroll: true }));
  }

  function paintKey(token) {
    const ack = h('input', { type: 'checkbox' });
    const go = h('button', { type: 'button', class: 'btn btn-primary btn-block', disabled: true, onclick: () => {
        session.announce();
        onReady();
      } }, 'Continue');
    ack.addEventListener('change', () => {
      go.disabled = !ack.checked;
    });
    render(
      root,
      h(
        'div',
        { class: 'key-reveal' },
        h('div', { class: 'key-head' }, icon('key'), h('strong', null, 'Save your account key')),
        h('p', null, 'This key is your login on any device. It is shown only now; anyone who has it controls your balance.'),
        h('code', { class: 'key-value', tabindex: '0' }, token),
        copyButton(token, 'Copy key'),
        h('label', { class: 'check' }, ack, h('span', null, 'I stored the key somewhere safe')),
        go,
      ),
    );
  }

  paintForm();
  return root;
}

