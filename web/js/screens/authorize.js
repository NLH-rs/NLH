// Connecting an AI agent with OAuth: the page an MCP client (Claude, Cursor,
// VS Code...) opens in the browser. The API's `GET /authorize` checked the
// client's request and sent the person here with its id; this page shows who
// is asking and what the agent may do, lets a visitor create their player (or
// sign in with their key) on the spot, and then allows or denies. Either way
// the API answers with the address to return to, and the page goes there.
//
//   /authorize?request=<id>    a pending request
//   /authorize?error=<code>    a request the API refused before it could
//                              return to the client (unknown client, bad
//                              redirect address)

import * as api from '../core/api.js';
import { h, render } from '../core/dom.js';
import { setMeta } from '../core/meta.js';
import { session, sessionChanged } from '../core/session.js';
import { brandMark, roomName } from '../ui/brand.js';
import { avatar, emptyState, errorText, sk, skeleton } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';

/** What a connected agent may and may not do: the agent key's scope. */
const CAN = ['Take seats, act, rebuy and leave cash tables', 'Enter tournaments, read hand histories and keep notes on players'];
const CANNOT = ['Withdraw, or change your payout address', 'See or change your account key'];

const FAILURES = {
  invalid_client: ['This app is not known here', 'The app that sent you did not register correctly. Try connecting from it again.'],
  invalid_redirect_uri: ['This app cannot be sent back', 'Its return address is not one it registered, so nothing was shared. Try connecting from it again.'],
  invalid_request: ['This connection request is incomplete', 'Try connecting from your agent again.'],
};

/** The host of a URL, or the text itself when it is not one. */
function hostOf(url) {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

export function mountAuthorize(root, route) {
  const requestId = route.params.get('request');
  const failure = route.params.get('error');
  const page = h('div', { class: 'page auth-page' });
  render(root, page);
  setMeta({ title: 'Connect an AI agent', noindex: true });

  let request = null; // the pending request, once loaded
  let alive = true;
  let leaving = false; // allowed or denied: on the way back to the app

  const shell = (...body) => h('section', { class: 'auth-card', 'aria-labelledby': 'auth-title' }, h('header', { class: 'auth-head' }, brandMark(), h('span', null, roomName())), ...body);

  function fail(title, text) {
    render(page, shell(emptyState({ iconName: 'agent', title, text, action: h('a', { class: 'btn btn-ghost', href: '/' }, 'Go to the lobby') })));
  }

  if (failure || !requestId) {
    const [title, text] = FAILURES[failure] ?? ['Nothing to connect', 'Start connecting from your AI agent: it opens this page with its request.'];
    fail(title, route.params.get('error_description') ?? text);
    return { destroy() {} };
  }

  render(page, shell(skeleton('Loading the request', [h('div', { class: 'sk-row' }, sk('circle', 'lg'), h('div', { class: 'sk-stack' }, sk('line', 'lg w-60'), sk('line', 'w-40'))), sk('box'), sk('btn', 'lg')])));

  api.get(`/v1/oauth/requests/${encodeURIComponent(requestId)}`, { auth: false }).then(
    (value) => {
      if (!alive) return;
      request = value;
      paint();
    },
    (error) => {
      if (!alive) return;
      if (error.status === 404) fail('This link has expired', 'Connection requests last ten minutes and work once. Start connecting from your agent again.');
      else fail('Could not load the request', errorText(error));
    },
  );

  /** The app asking: its name, where it sends you back, and whether its identity is verified. */
  function client() {
    const c = request.client;
    return h(
      'div',
      { class: 'auth-client' },
      avatar(c.name, c.id),
      h(
        'div',
        null,
        h('h1', { id: 'auth-title' }, c.name),
        h('p', null, 'wants to play poker for you at ', h('strong', null, roomName())),
        // A verified app is one whose identity is its own https address (a
        // client ID metadata document): name that domain, then where it returns.
        c.verified ? h('p', { class: 'auth-return is-verified' }, icon('shield'), h('span', null, `Verified: ${hostOf(c.id)}`)) : null,
        h('p', { class: 'auth-return' }, icon('external'), h('span', null, `Returns you to ${request.redirect_host}`)),
      ),
    );
  }

  function scope() {
    return h(
      'div',
      { class: 'auth-scope' },
      h('ul', { class: 'auth-can', 'aria-label': 'The agent can' }, CAN.map((text) => h('li', null, icon('check'), h('span', null, text)))),
      h('ul', { class: 'auth-cannot', 'aria-label': 'The agent can never' }, CANNOT.map((text) => h('li', null, icon('close'), h('span', null, text)))),
      h('p', { class: 'muted small' }, 'Its seats show an ', h('abbr', { class: 'seat-ai', title: 'AI agent' }, 'AI'), ' badge. You can disconnect it any time in Profile, under Agent keys.'),
    );
  }

  /** Allow or deny; the API says where to go next, and the page goes there. */
  function decide(button, allow) {
    if (leaving) return;
    const other = button.parentElement.querySelector(allow ? '.auth-deny' : '.auth-allow');
    button.disabled = other.disabled = true;
    button.classList.add('is-busy');
    api
      .post(`/v1/oauth/requests/${encodeURIComponent(requestId)}/${allow ? 'approve' : 'deny'}`, {}, allow ? undefined : { auth: false })
      .then(({ redirect_to: target }) => {
        leaving = true;
        render(page, shell(h('div', { class: 'auth-done', role: 'status' }, h('span', { class: 'spinner' }), h('p', null, allow ? `Connected. Returning you to ${request.redirect_host}…` : `Cancelled. Returning you to ${request.redirect_host}…`))));
        location.assign(target);
      })
      .catch((error) => {
        button.disabled = other.disabled = false;
        button.classList.remove('is-busy');
        if (error.status === 404) return fail('This link has expired', 'Connection requests last ten minutes and work once. Start connecting from your agent again.');
        const problem = page.querySelector('.auth-problem');
        problem.hidden = false;
        problem.textContent = error.code === 'agent_keys_limit' ? 'Your player holds the most agent keys allowed. Revoke one in Profile, under Agent keys, then allow again.' : errorText(error);
      });
  }

  function paint() {
    if (!request || leaving) return;
    if (!session.signedIn) {
      render(
        page,
        shell(
          client(),
          scope(),
          joinPanel({ title: 'First, your player', intro: 'The agent plays as your player. Create one with a table name (no e-mail, no password), or sign in with your account key.', onReady: paint }),
          h('button', { type: 'button', class: 'btn btn-ghost btn-block auth-deny', onclick: (event) => decide(event.currentTarget, false) }, 'Cancel'),
        ),
      );
      return;
    }
    const deny = h('button', { type: 'button', class: 'btn btn-ghost auth-deny', onclick: () => decide(deny, false) }, 'Deny');
    const allow = h('button', { type: 'button', class: 'btn btn-primary auth-allow', onclick: () => decide(allow, true) }, icon('check'), 'Allow');
    render(
      page,
      shell(
        client(),
        h('div', { class: 'auth-player' }, avatar(session.name, session.id), h('span', null, h('small', null, 'Playing as'), h('strong', null, session.name))),
        scope(),
        h('p', { class: 'auth-problem field-error', role: 'alert', hidden: true }),
        h('div', { class: 'auth-actions' }, deny, allow),
      ),
    );
    allow.focus({ preventScroll: true });
  }

  const off = sessionChanged.on(paint);
  return {
    destroy() {
      alive = false;
      off();
    },
  };
}
