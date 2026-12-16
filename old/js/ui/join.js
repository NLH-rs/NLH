// Inline sign-up and sign-in, shown wherever an action needs an account
// (taking a seat, registering, the cashier). The host owns the panel's
// lifetime, including when it sits inside a game dialog.

import { Proof } from '../core/altcha.js';
import { h, render } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { clearInvitation, invitedBy } from '../core/invitations.js';
import { session } from '../core/session.js';
import { button, setButton } from './button.js';
import { copyButton, errorText, messageSlot } from './components.js';
import { icon } from './icons.js';
import { infoTip } from './tooltip.js';

// A screen or tray can repaint while signup is underway. Reuse its proof and
// let the replacement panel follow the same request instead of starting over.
const signupProof = new Proof();
let registration = null;

/**
 * `onReady()` runs once the account exists and its key was acknowledged.
 * `intro` says why an account is needed here; it sits behind an info icon
 * (beside the title, or beside the field when there is none), not in a
 * paragraph. `title` gives the panel its own heading and card (where nothing
 * around it names the step); without it the panel fills the card, tray or
 * welcome it is placed in.
 */
export function joinPanel({ title = null, intro = t('join.intro'), onReady = () => {}, autofocus = true } = {}) {
  const club = document.documentElement.hasAttribute('data-club');
  const root = h('div', { class: `join${title ? ' join-card' : ''}` });
  let mode = 'new';
  const canRestoreFocus = () => root.isConnected && (root.contains(document.activeElement) || document.activeElement === document.body);

  function paintForm(focus = true) {
    const isNew = mode === 'new';
    const field = h('input', {
      type: isNew ? 'text' : 'password',
      class: 'input',
      // Limit names without truncating pasted account keys.
      maxlength: isNew ? '32' : null,
      autocomplete: isNew ? 'nickname' : 'current-password',
      dir: isNew ? null : 'ltr',
      autocapitalize: 'none',
      autocorrect: 'off',
      placeholder: isNew ? t('join.namePlaceholder') : 'nlh_...',
      'aria-label': isNew ? t('join.name') : t('join.key'),
      spellcheck: 'false',
      enterkeyhint: 'go',
    });
    const submitLabel = isNew ? t('join.create') : t('join.signIn');
    const submit = button({ type: 'submit', label: submitLabel, icon: isNew ? 'user_plus' : 'login', variant: 'primary', block: true, class: isNew ? 'join-submit' : '' });
    const info = infoTip({ text: isNew ? intro : t('join.signInInfo'), label: t(isNew ? 'join.aboutPlayer' : 'join.aboutKey') });
    const head = title ? h('div', { class: 'join-head' }, h('span', { class: 'join-badge', 'aria-hidden': 'true' }, icon(isNew ? 'seat' : 'key')), h('h3', null, isNew ? title : t('join.signInTitle')), info) : null;
    const msg = messageSlot({ control: field });
    const status = isNew ? h('p', { class: 'sr-only', role: 'status' }) : null;
    let submitting = false;

    const showProblem = (message) => {
      if (message) msg.error(message);
      else msg.clear();
    };

    const switchMode = button({
      label: t(isNew ? 'join.useKey' : 'join.useName'),
      icon: isNew ? 'key' : 'user_plus',
      variant: 'ghost',
      size: 'sm',
      block: true,
      collapse: false,
      onclick: () => {
        if (submitting) return;
        mode = isNew ? 'key' : 'new';
        paintForm();
      },
    });

    const setSubmitting = (pending) => {
      submitting = pending;
      submit.disabled = pending;
      switchMode.disabled = pending;
      if (isNew) {
        field.readOnly = pending;
        submit.setAttribute('aria-busy', String(pending));
        setButton(submit, { label: pending ? t('join.creating') : submitLabel });
        if (pending) {
          // Keep one announcement across proof fetching, solving and retries.
          // The live region is already present when its text is updated.
          queueMicrotask(() => {
            if (submitting) status.textContent = t('join.creating');
          });
        } else status.textContent = '';
      }
    };

    const form = h(
      'form',
      { class: 'join-form', novalidate: true },
      head,
      isNew && invitedBy ? button({
        label: t('invite.dismiss', { number: invitedBy }), icon: 'close', size: 'sm', variant: 'ghost', collapse: false,
        onclick: (event) => {
          if (submitting) return;
          clearInvitation();
          event.currentTarget.remove();
          showProblem(null);
          field.focus();
        },
      }) : null,
      h('div', { class: 'field' },
        h('div', { class: 'join-input' },
          club ? h('label', null, h('span', null, t(isNew ? 'join.name' : 'join.key')), field) : field,
          title ? null : info),
        msg.el),
      submit,
      status,
      switchMode,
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
    field.addEventListener('input', () => msg.text && showProblem(null));
    render(root, form);
    if (isNew && registration) followRegistration();
    else {
      // Prewarm in the background without showing progress until submission.
      if (isNew) signupProof.start();
      if (focus) queueMicrotask(() => {
        // The cash sheet deliberately focuses its back button on open. Keep
        // the game facts visible until the visitor chooses to type.
        if (club && root.closest('.seat-sheet') && !canRestoreFocus()) return;
        field.focus({ preventScroll: true });
      });
    }
  }

  function paintKey(token, focus = false) {
    const heading = h('strong', { tabindex: '-1' }, t('join.saveKey'));
    const ack = h('input', { type: 'checkbox' });
    const go = button({ label: t('join.continue'), icon: 'arrow_right', variant: 'primary', block: true, disabled: true, onclick: () => {
        session.announce();
        onReady();
      } });
    ack.addEventListener('change', () => {
      go.disabled = !ack.checked;
    });
    render(
      root,
      h(
        'div',
        { class: 'key-reveal' },
        h('div', { class: 'key-head' }, icon('key'), heading, club ? null : infoTip({ text: t('join.keyInfo'), label: t('join.aboutKey') })),
        club ? h('p', null, t('join.keyInfo')) : null,
        h('code', { class: 'key-value', tabindex: '0', dir: 'ltr', translate: 'no' }, token),
        copyButton(token, t('join.copyKey'), { variant: 'secondary', collapse: false, block: true }),
        h('label', { class: 'check' }, ack, h('span', null, t('join.stored'))),
        go,
      ),
    );
    if (focus) heading.focus();
  }

  // A repaint of the screen (or leaving and coming back) must not lose the
  // key of an account that was created but not acknowledged yet.
  if (session.pendingKey) paintKey(session.pendingKey);
  else paintForm(autofocus);
  return root;
}
