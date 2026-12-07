import * as api from '../api.js';
import { h, render } from '../dom.js';
import { fmtTime } from '../format.js';
import { session } from '../session.js';
import { events, store } from '../store.js';
import { fail } from '../toast.js';
import { balanceList, busy, copyButton, pageTitle } from '../views.js';

// A token is shown exactly once. The code that obtained it parks it here for
// the next mount of this page, which takes it over and clears it.
let reveal = null;

function tokenNotice(token, onDone) {
  return h(
    'section',
    { class: 'card-panel notice', role: 'alert' },
    h('h2', null, 'Save your token now'),
    h('p', null, 'This is the only time it is shown. It is your password: anyone holding it controls the account, and it cannot be recovered.'),
    h('p', { class: 'secret' }, h('output', { 'aria-label': 'Account token' }, token)),
    h('div', { class: 'row' }, copyButton(token, 'Copy token'), h('button', { type: 'button', onclick: onDone }, 'I have saved it')),
  );
}

export function mountAccount(root) {
  let notice = reveal;
  reveal = null;
  const main = h('div', { class: 'stack' });
  root.append(pageTitle('Account'), main);

  const done = () => {
    notice = null;
    draw();
  };

  const signedOut = () => {
    const name = h('input', { id: 'signup-name', name: 'name', required: true, maxlength: 32, autocomplete: 'username', placeholder: 'Your table name' });
    const create = h('form', { class: 'card-panel form' }, h('h2', null, 'Create an account'), h('label', { for: 'signup-name' }, 'Display name'), name, h('button', { type: 'submit' }, 'Create account'));
    create.addEventListener('submit', async (event) => {
      event.preventDefault();
      await busy(create.querySelector('button'), async () => {
        try {
          const created = await session.create(name.value.trim());
          reveal = { token: created.token };
          session.start(created);
        } catch (error) {
          fail(error);
        }
      });
    });

    const token = h('input', { id: 'signin-token', name: 'token', type: 'password', required: true, autocomplete: 'current-password', placeholder: 'nlh_…', spellcheck: 'false' });
    const signIn = h('form', { class: 'card-panel form' }, h('h2', null, 'Sign in with token'), h('label', { for: 'signin-token' }, 'API token'), token, h('button', { type: 'submit' }, 'Sign in'));
    signIn.addEventListener('submit', async (event) => {
      event.preventDefault();
      await busy(signIn.querySelector('button'), async () => {
        try {
          await session.signIn(token.value.trim());
        } catch (error) {
          fail(error.status === 401 ? new Error('That token is not valid.') : error);
        }
      });
    });
    return [create, signIn];
  };

  const signedIn = () => {
    const rotate = h('button', { type: 'button', class: 'secondary' }, 'Rotate token');
    rotate.addEventListener('click', async () => {
      if (!confirm('Rotate the token? The current token stops working immediately.')) return;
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
    signOut.addEventListener('click', () => {
      if (confirm('Sign out? Without a saved copy of your token you cannot get back into this account.')) session.end();
    });
    const me = store.account?.me;
    return [
      notice ? tokenNotice(notice.token, done) : null,
      h(
        'section',
        { class: 'card-panel' },
        h('h2', null, session.name),
        h('p', { class: 'muted' }, 'Account ', h('code', null, session.id), me ? ` · created ${fmtTime(me.created_at)}` : ''),
        h('h3', null, 'Balances'),
        me ? balanceList() : h('p', { class: 'muted' }, 'Loading…'),
        h('p', { class: 'muted' }, 'Chips sitting at a table or in a tournament are not included.'),
      ),
      h('section', { class: 'card-panel' }, h('h2', null, 'Security'), h('p', null, 'Your token is stored in this browser only.'), h('div', { class: 'row' }, rotate, signOut)),
    ];
  };

  function draw() {
    render(main, session.signedIn ? signedIn() : signedOut());
  }

  draw();
  const off = events.on((name) => name === 'account' && session.signedIn && draw());
  return {
    destroy: off,
  };
}
