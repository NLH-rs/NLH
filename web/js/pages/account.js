import * as api from '../api.js';
import { h, link, render } from '../dom.js';
import { fmtInt, fmtTime } from '../format.js';
import { prefs, prefsChanged } from '../prefs.js';
import { session } from '../session.js';
import { events, store } from '../store.js';
import { fail } from '../toast.js';
import { avatar, confirmSheet, segmented } from '../ui.js';
import { busy, copyButton } from '../views.js';

// A token is shown exactly once. The code that obtained it parks it here for
// the next mount of this page, which takes it over and clears it.
let reveal = null;
let mode = 'create';

function tokenNotice(token, onDone) {
  return h(
    'section',
    { class: 'panel stack notice', role: 'alert' },
    h('h2', null, 'Save your token now'),
    h('p', null, 'This is the only time it is shown. It is your password: anyone holding it controls the account, and it cannot be recovered.'),
    h('code', { class: 'secret' }, h('output', { 'aria-label': 'Account token' }, token)),
    h('div', { class: 'row' }, copyButton(token, 'Copy token'), h('button', { type: 'button', onclick: onDone }, 'I have saved it')),
  );
}

function preferences() {
  const toggle = (label, on, flip) => h('label', { class: 'row' }, h('input', { type: 'checkbox', checked: on, onchange: flip }), label);
  return h(
    'section',
    { class: 'panel stack' },
    h('h2', null, 'Display'),
    toggle('Light theme', prefs.theme === 'light', (e) => (prefs.theme = e.target.checked ? 'light' : 'dark')),
    toggle('Four-colour deck (clubs green, diamonds blue)', prefs.deck === 'four', (e) => (prefs.deck = e.target.checked ? 'four' : 'two')),
  );
}

export function mountAccount(root) {
  let notice = reveal;
  reveal = null;
  const main = h('div', { class: 'page-body' });
  root.append(h('div', { class: 'page' }, h('div', { class: 'page-head' }, h('h1', null, 'Account')), main));

  const done = () => {
    notice = null;
    draw();
  };

  const signedOut = () => {
    const tabs = segmented(
      [
        { key: 'create', label: 'Create account' },
        { key: 'signin', label: 'Sign in' },
      ],
      mode,
      (key) => {
        mode = key;
        draw();
      },
      'Account access',
    );
    let form;
    if (mode === 'create') {
      const name = h('input', { id: 'signup-name', name: 'name', required: true, maxlength: 32, autocomplete: 'username', placeholder: 'Your table name' });
      form = h('form', { class: 'panel stack' }, h('div', { class: 'field' }, h('label', { for: 'signup-name' }, 'Display name'), name), h('button', { type: 'submit' }, 'Create account'), h('p', { class: 'muted' }, 'Every new account gets free play chips. Real-money tables use deposited tokens.'));
      form.addEventListener('submit', async (event) => {
        event.preventDefault();
        await busy(form.querySelector('button'), async () => {
          try {
            const created = await session.create(name.value.trim());
            reveal = { token: created.token };
            session.start(created);
          } catch (error) {
            fail(error);
          }
        });
      });
    } else {
      const token = h('input', { id: 'signin-token', name: 'token', type: 'password', required: true, autocomplete: 'current-password', placeholder: 'nlh_…', spellcheck: 'false' });
      form = h('form', { class: 'panel stack' }, h('div', { class: 'field' }, h('label', { for: 'signin-token' }, 'API token'), token), h('button', { type: 'submit' }, 'Sign in'));
      form.addEventListener('submit', async (event) => {
        event.preventDefault();
        await busy(form.querySelector('button'), async () => {
          try {
            await session.signIn(token.value.trim());
          } catch (error) {
            fail(error.status === 401 ? new Error('That token is not valid.') : error);
          }
        });
      });
    }
    return h('div', { class: 'stack' }, tabs, form, preferences());
  };

  const signedIn = () => {
    const rotate = h('button', { type: 'button', class: 'ghost' }, 'Rotate token');
    rotate.addEventListener('click', async () => {
      if (!(await confirmSheet('Rotate the token?', 'The current token stops working immediately; the new one is shown once.', 'Rotate'))) return;
      await busy(rotate, async () => {
        try {
          const { token } = await api.post('/v1/me/token');
          reveal = { token };
          session.start({ token, id: session.id, name: session.name });
        } catch (error) {
          fail(error);
        }
      });
    });
    const signOut = h('button', { type: 'button', class: 'danger' }, 'Sign out');
    signOut.addEventListener('click', async () => {
      if (await confirmSheet('Sign out?', 'Without a saved copy of your token you cannot get back into this account.', 'Sign out', 'danger')) session.end();
    });
    const me = store.account?.me;
    const funded = store.assets.filter((a) => store.balance(a.id) > 0).length;
    return h(
      'div',
      { class: 'stack' },
      notice ? tokenNotice(notice.token, done) : null,
      h(
        'section',
        { class: 'panel stack' },
        h('div', { class: 'row nowrap' }, avatar(session.name, session.id), h('div', { class: 'grow' }, h('h2', null, session.name), h('p', { class: 'muted' }, me ? `Member since ${fmtTime(me.created_at)}` : ''))),
        h('p', null, `${fmtInt(funded)} tokens with a balance. `, link('#/wallet', 'Open the wallet')),
        h('p', { class: 'muted' }, 'Account ', h('code', null, session.id)),
      ),
      preferences(),
      h('section', { class: 'panel stack' }, h('h2', null, 'Security'), h('p', null, 'Your token is stored in this browser only.'), h('div', { class: 'row' }, rotate, signOut)),
    );
  };

  function draw() {
    render(main, session.signedIn ? signedIn() : signedOut());
  }
  draw();
  const off = events.on((name) => name === 'account' && session.signedIn && !notice && draw());
  const offPrefs = prefsChanged.on(() => !notice && draw());
  return {
    destroy() {
      off();
      offPrefs();
    },
  };
}
