// Inline sign-up and sign-in, shown wherever an action needs an account
// (taking a seat, registering, the cashier). Never a modal: it replaces the
// action it guards and continues it when done.

import { Proof } from '../core/altcha.js';
import { h, render } from '../core/dom.js';
import { session } from '../core/session.js';
import { copyButton, errorText } from './components.js';
import { icon } from './icons.js';

/**
 * `onReady()` runs once the account exists and its key was acknowledged.
 * `intro` explains why an account is needed here.
 */
export function joinPanel({ intro = 'Pick a table name to play. No e-mail, no password: your device keeps a private key.', onReady = () => {} } = {}) {
  const root = h('div', { class: 'join' });
  let mode = 'new';
  // Solved in a worker while the visitor types, so submitting rarely waits.
  const proof = new Proof();
  let offProof = () => {};

  function paintForm() {
    const isNew = mode === 'new';
    const field = h('input', {
      type: isNew ? 'text' : 'password',
      class: 'input',
      // The name is short; a pasted account key is longer and must not be cut.
      maxlength: isNew ? '32' : null,
      autocomplete: isNew ? 'nickname' : 'current-password',
      placeholder: isNew ? 'Your table name' : 'nlh_…',
      'aria-label': isNew ? 'Table name' : 'Account key',
      'aria-describedby': 'join-problem',
      spellcheck: 'false',
      enterkeyhint: 'go',
    });
    const label = h('span', null, isNew ? 'Create my player' : 'Sign in');
    const submit = h('button', { type: 'submit', class: 'btn btn-primary btn-block' }, label);
    const problem = h('p', { class: 'field-error', id: 'join-problem', role: 'alert', hidden: true });
    const verifying = h('p', { class: 'join-verify', role: 'status', hidden: true }, h('span', { class: 'spinner', 'aria-hidden': 'true' }), 'Verifying you’re human…');
    let submitting = false;

    const showProblem = (message) => {
      problem.textContent = message ?? '';
      problem.hidden = !message;
      field.setAttribute('aria-invalid', String(Boolean(message)));
    };
    // The proof is usually done before the visitor submits; if it is not, the
    // button says what it is waiting for.
    const paintProof = () => {
      const solving = proof.state === 'solving' || proof.state === 'idle';
      verifying.hidden = !isNew || !solving || submitting;
      if (!isNew) return;
      submit.classList.toggle('is-working', submitting);
      label.textContent = submitting ? (solving ? 'Verifying you’re human…' : 'Creating your player…') : 'Create my player';
    };
    offProof();
    offProof = isNew ? proof.changed.on(paintProof) : () => {};
    if (isNew) proof.start();

    const form = h(
      'form',
      { class: 'join-form', novalidate: true },
      h('p', { class: 'join-intro' }, isNew ? intro : 'Paste the key you saved when you created your player.'),
      field,
      problem,
      verifying,
      submit,
      h(
        'button',
        {
          type: 'button',
          class: 'btn btn-link',
          onclick: () => {
            mode = isNew ? 'key' : 'new';
            paintForm();
          },
        },
        isNew ? 'I already have a key' : 'Create a new player instead',
      ),
    );
    form.addEventListener('submit', async (event) => {
      event.preventDefault();
      const value = field.value.trim();
      if (!value) {
        field.focus();
        return;
      }
      if (submitting) return;
      submitting = true;
      showProblem(null);
      submit.disabled = true;
      paintProof();
      try {
        if (isNew) paintKey(await session.register(value, proof));
        else {
          await session.signIn(value);
          onReady();
        }
        return;
      } catch (error) {
        showProblem(errorText(error));
        field.focus();
      }
      submitting = false;
      submit.disabled = false;
      paintProof();
    });
    field.addEventListener('input', () => !problem.hidden && showProblem(null));
    render(root, form);
    paintProof();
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

  // A repaint of the screen (or leaving and coming back) must not lose the
  // key of an account that was created but not acknowledged yet.
  if (session.pendingKey) paintKey(session.pendingKey);
  else paintForm();
  return root;
}

