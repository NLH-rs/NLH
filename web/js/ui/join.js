// Inline sign-up and sign-in, shown wherever an action needs an account
// (taking a seat, registering, the cashier). Never a modal: it replaces the
// action it guards and continues it when done.

import { Proof } from '../core/altcha.js';
import { h, render } from '../core/dom.js';
import { session } from '../core/session.js';
import { copyButton, errorText } from './components.js';
import { icon } from './icons.js';

// A screen or tray can repaint while signup is underway. Reuse its proof and
// let the replacement panel follow the same request instead of starting over.
const signupProof = new Proof();
let registration = null;

/**
 * `onReady()` runs once the account exists and its key was acknowledged.
 * `intro` explains why an account is needed here. `title` gives the panel
 * its own heading and card (where nothing around it names the step); without
 * it the panel fills the card, tray or welcome it is placed in.
 */
export function joinPanel({ title = null, intro = 'Pick a table name to play. No e-mail, no password: your device keeps a private key.', onReady = () => {} } = {}) {
  const root = h('div', { class: `join${title ? ' join-card' : ''}` });
  let mode = 'new';
  const canRestoreFocus = () => root.isConnected && (root.contains(document.activeElement) || document.activeElement === document.body);

  function paintForm() {
    const isNew = mode === 'new';
    const field = h('input', {
      type: isNew ? 'text' : 'password',
      class: 'input',
      // Limit names without truncating pasted account keys.
      maxlength: isNew ? '32' : null,
      autocomplete: isNew ? 'nickname' : 'current-password',
      placeholder: isNew ? 'Your table name' : 'nlh_...',
      'aria-label': isNew ? 'Table name' : 'Account key',
      'aria-describedby': 'join-problem',
      spellcheck: 'false',
      enterkeyhint: 'go',
    });
    const submit = h('button', { type: 'submit', class: `btn btn-primary btn-block${isNew ? ' join-submit' : ''}` }, isNew ? 'Create my player' : 'Sign in');
    const head = title
      ? h('div', { class: 'join-head' }, h('span', { class: 'join-badge', 'aria-hidden': 'true' }, icon(isNew ? 'seat' : 'key')), h('div', null, h('h3', null, isNew ? title : 'Sign in with your key'), h('p', { class: 'join-intro' }, isNew ? intro : 'Paste the key you saved when you created your player.')))
      : h('p', { class: 'join-intro' }, isNew ? intro : 'Paste the key you saved when you created your player.');
    const problem = h('p', { class: 'field-error', id: 'join-problem', role: 'alert', hidden: true });
    const status = isNew ? h('p', { class: 'sr-only', role: 'status' }) : null;
    let submitting = false;

    const showProblem = (message) => {
      problem.hidden = !message;
      problem.textContent = message ?? '';
      field.setAttribute('aria-invalid', String(Boolean(message)));
    };

    const switchMode = h('button', {
      type: 'button',
      class: 'btn btn-link',
      onclick: () => {
        if (submitting) return;
        mode = isNew ? 'key' : 'new';
        paintForm();
      },
    }, isNew ? 'Sign in' : 'Create one');

    const setSubmitting = (pending) => {
      submitting = pending;
      submit.disabled = pending;
      switchMode.disabled = pending;
      if (isNew) {
        field.readOnly = pending;
        submit.setAttribute('aria-busy', String(pending));
        submit.textContent = pending ? 'Creating your player...' : 'Create my player';
        if (pending) {
          // Keep one announcement across proof fetching, solving and retries.
          // The live region is already present when its text is updated.
          queueMicrotask(() => {
            if (submitting) status.textContent = submit.textContent;
          });
        } else status.textContent = '';
      }
    };

    const form = h(
      'form',
      { class: 'join-form', novalidate: true },
      head,
      field,
      problem,
      submit,
      status,
      h('p', { class: 'join-alt' }, h('span', null, isNew ? 'Already have an account key?' : 'No player yet?'), switchMode),
    );

    async function complete(request) {
      showProblem(null);
      setSubmitting(true);
      try {
        const key = await request;
        if (isNew) paintKey(key, canRestoreFocus());
        else onReady();
      } catch (error) {
        setSubmitting(false);
        showProblem(errorText(error));
        if (canRestoreFocus()) field.focus();
      }
    }

    function followRegistration() {
      field.value = registration.name;
      void complete(registration.result);
    }

    form.addEventListener('submit', (event) => {
      event.preventDefault();
      if (submitting) return;
      if (session.pendingKey) {
        paintKey(session.pendingKey, canRestoreFocus());
        return;
      }
      if (isNew && registration) {
        followRegistration();
        return;
      }
      const value = field.value.trim();
      if (!value) {
        field.focus();
        return;
      }
      if (isNew) {
        const result = session.register(value, signupProof).finally(() => {
          registration = null;
        });
        registration = { name: value, result };
        void complete(result);
      } else if (!registration) void complete(session.signIn(value));
    });
    field.addEventListener('input', () => !problem.hidden && showProblem(null));
    render(root, form);
    if (isNew && registration) followRegistration();
    else {
      // Prewarm in the background without showing progress until submission.
      if (isNew) signupProof.start();
      queueMicrotask(() => field.focus({ preventScroll: true }));
    }
  }

  function paintKey(token, focus = false) {
    const heading = h('strong', { tabindex: '-1' }, 'Save your account key');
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
        h('div', { class: 'key-head' }, icon('key'), heading),
        h('p', null, 'Use this key to sign in on any device. Save it now and keep it private. Anyone with the key can access your balance.'),
        h('code', { class: 'key-value', tabindex: '0' }, token),
        copyButton(token, 'Copy key'),
        h('label', { class: 'check' }, ack, h('span', null, 'I stored the key somewhere safe')),
        go,
      ),
    );
    if (focus) heading.focus();
  }

  // A repaint of the screen (or leaving and coming back) must not lose the
  // key of an account that was created but not acknowledged yet.
  if (session.pendingKey) paintKey(session.pendingKey);
  else paintForm();
  return root;
}
