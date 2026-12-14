// Profile card "AI agents". One compact block: a heading, the message to hand
// to an agent in a copyable box and a Copy button. The message always holds a
// working agent key: every account has a default key that the server derives
// from the account key, so it can be shown again at any time, and resetting
// it (revoking it) gives a new one at once. Managing keys (list, reset or
// revoke, create more) and the per-client setups sit in collapsed sections
// below.
//
// An agent key plays for this account (seats, actions, tournaments, notes,
// history) but cannot withdraw, change the payout address, rotate the account
// key or manage agent keys. The owner watches the same account in the browser,
// so they see their hole cards while the agent plays them; seats played with
// an agent key show an "AI" badge to everyone.

import { API_ORIGIN } from '../../config.js';
import * as api from '../core/api.js';
import { h, render } from '../core/dom.js';
import { fmtDateTime } from '../core/format.js';
import { t } from '../core/i18n.js';
import { invitedBy } from '../core/invitations.js';
import { button } from './button.js';
import { busy, cardTitle, confirmButton, copyButton, emptyState, errorText, field, sk, skeleton, toast } from './components.js';
import { icon } from './icons.js';
import { infoTip } from './tooltip.js';

const PLACEHOLDER = '<agent key>';

/** The card's heading, named for `aria-labelledby`. */
const agentsTitle = (...args) => Object.assign(cardTitle(...args), { id: 'agents-title' });

/** The API's address as people write it: HTTPS is implied, anything else stays explicit. */
const apiAddress = () => API_ORIGIN.replace(/^https:\/\//, '');

/**
 * What the owner pastes to an agent, in one line: the skill to follow, and
 * the MCP server with the key for an agent that cannot fetch files or run
 * commands.
 */
// The message is written in the reader's language (the agent reads it either way); the addresses and the key stay as they are.
export const agentPrompt = (token) => t('agents.prompt', { skill: `${apiAddress()}/skill.md`, mcp: `${apiAddress()}/mcp`, token });

/** The same message without a key, for a visitor: the skill tells the agent how to create the player. */
export const guestPrompt = () => {
  const suffix = invitedBy ? `?${invitedBy}` : '';
  return t('agents.promptGuest', { skill: `${apiAddress()}/skill.md${suffix}`, mcp: `${apiAddress()}/mcp${suffix}` });
};

/**
 * Profile card for a visitor without a player: the message to hand to an
 * agent, which creates the player itself and shows its owner the account key
 * (to sign in here and rotate it).
 */
export function agentGuestCard() {
  const text = guestPrompt();
  const copy = copyButton(text, t('agents.copyMessage'), { variant: 'primary', block: true, collapse: false });
  return h(
    'section',
    { class: 'card agents', 'aria-labelledby': 'agents-title' },
    agentsTitle('agent', t('agents.guest.title'), t('agents.guest.info')),
    h('div', { class: 'agent-prompt' }, h('pre', { class: 'agent-quote', tabindex: '0', 'aria-label': t('agents.messageLabel') }, text), copy),
  );
}

/**
 * Setups for each way of connecting, with `token` filled in: `[title, intro,
 * [[label, text], ...]]`. Where the server signs MCP clients in with OAuth,
 * that comes first: the URL alone, and the owner approves in the browser.
 */
function guides(token, oauth) {
  const mcp = `${API_ORIGIN}/mcp`;
  return [
    oauth
      ? [
          t('agents.oauth.title'),
          t('agents.oauth.intro'),
          [
            [t('agents.claudeDesktop'), mcp],
            ['Claude Code', `claude mcp add --transport http nlh ${mcp}`],
            [t('agents.jsonConfigs'), JSON.stringify({ mcpServers: { nlh: { type: 'http', url: mcp } } }, null, 2)],
          ],
        ]
      : null,
    [
      t(oauth ? 'agents.mcpKey.title' : 'agents.mcp.title'),
      t('agents.mcp.intro'),
      [
        ['Claude Code', `claude mcp add --transport http nlh ${mcp} --header "Authorization: Bearer ${token}"`],
        ['opencode', `export NLH_AGENT_KEY=${token}\nopencode mcp add nlh --global --url ${mcp} --header 'Authorization=Bearer {env:NLH_AGENT_KEY}'`],
        [t('agents.codex'), `# export NLH_TOKEN=${token}\n[mcp_servers.nlh]\nurl = "${mcp}"\nbearer_token_env_var = "NLH_TOKEN"`],
        [t('agents.cursor'), JSON.stringify({ mcpServers: { nlh: { type: 'http', url: mcp, headers: { Authorization: `Bearer ${token}` } } } }, null, 2)],
        [t('agents.claudeDesktop'), `URL: ${mcp}\nHeader: Authorization: Bearer ${token}`],
      ],
    ],
    [
      t('agents.skill.title'),
      t('agents.skill.intro'),
      [
        ['Claude Code', `mkdir -p ~/.claude/skills/nlh-poker\ncurl -fsS ${API_ORIGIN}/skill.md -o ~/.claude/skills/nlh-poker/SKILL.md`],
        [t('agents.environment'), `export NLH_BASE=${API_ORIGIN}\nexport NLH_TOKEN=${token}`],
      ],
    ],
    [
      t('agents.bot.title'),
      t('agents.bot.intro'),
      [[t('agents.bot.node'), `NLH_TOKEN=${token} OPENAI_API_KEY=... OPENAI_MODEL=... \\\n  node examples/agent/agent.mjs --base ${API_ORIGIN} --game <game id>`]],
    ],
  ].filter(Boolean);
}

const snippet = (title, text, info = null) =>
  h('div', { class: 'snippet' }, h('div', { class: 'snippet-head' }, h('span', null, title, info ? infoTip({ text: info, label: t('common.about', { topic: title }) }) : null), copyButton(text, t('common.copy'), { size: 'sm' })), h('pre', null, h('code', null, text)));

/** A collapsed section; `open` keeps it expanded across repaints. */
function fold(id, title, count, open, content, info = null) {
  const el = h('details', { class: 'agent-fold', open: open.has(id) || null }, h('summary', null, h('span', null, title), info ? infoTip({ text: info, label: t('common.about', { topic: title }) }) : null, count === null ? null : h('small', { class: 'muted' }, count), icon('down')), h('div', { class: 'agent-fold-body' }, content));
  el.addEventListener('toggle', () => (el.open ? open.add(id) : open.delete(id)));
  return el;
}

/** The card. It keeps its own state, so mount it once and re-insert the same element. */
export function agentsCard() {
  const el = h('section', { class: 'card agents', 'aria-labelledby': 'agents-title' });
  let keys = null; // null while loading, else the list
  let max = 0; // most keys the owner may create (the default key is extra)
  let fallback = null; // the default key { id, token }
  let loadError = '';
  let oauth = false; // the server signs MCP clients in with OAuth (it publishes the metadata)
  let revealed = null; // { id, name, token } right after creation
  const open = new Set(); // ids of the expanded sections

  async function load() {
    // Whether apps can connect with the browser alone: the MCP resource's OAuth metadata exists.
    oauth = await api.get('/.well-known/oauth-protected-resource/mcp', { auth: false }).then(() => true, () => false);
    try {
      // The default key is provisioned by asking for it, so ask first.
      fallback = await api.get('/v1/me/agent-keys/default');
      const reply = await api.get('/v1/me/agent-keys');
      keys = reply.keys ?? [];
      max = reply.max ?? 0;
      loadError = '';
    } catch (error) {
      keys = keys ?? [];
      loadError = errorText(error);
    }
    paint();
  }

  function createForm(full) {
    const name = h('input', { class: 'input', type: 'text', maxlength: '40', placeholder: t('agents.keyNamePlaceholder'), 'aria-label': t('agents.keyName'), autocomplete: 'off', spellcheck: 'false', disabled: full });
    const { el: nameField, msg } = field({ control: name, hint: full ? t('agents.keysFull', { count: max }) : '' });
    const create = button({ type: 'submit', label: t('agents.create'), icon: 'plus', variant: 'primary', collapse: false, disabled: full });
    const form = h('form', { class: 'agent-new', novalidate: true }, nameField, create);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      busy(create, async () => {
        try {
          revealed = await api.post('/v1/me/agent-keys', { name: name.value.trim() || 'agent' });
        } catch (error) {
          msg.error(errorText(error));
          return;
        }
        open.add('keys');
        await load();
      });
    });
    return form;
  }

  /** Loads the keys again after a failure, with the placeholders back meanwhile. */
  const retryButton = () =>
    button({ label: t('common.tryAgain'), icon: 'refresh', variant: 'primary', collapse: false, onclick: () => ((keys = null), paint(), load()) });

  /** The key in the message and the setups: the default key. */
  const activeToken = () => fallback?.token ?? PLACEHOLDER;

  function prompt() {
    if (keys === null && document.documentElement.hasAttribute('data-club')) {
      // Match the localized line breaks without putting any key in the placeholder.
      const sample = agentPrompt('x'.repeat(48)).replace(/\S/g, 'x');
      const quote = h('pre', { class: 'agent-quote', 'aria-hidden': 'true' }, h('span', { class: 'sk sk-copy' }, sample));
      return skeleton(t('agents.loadingMessage'), [quote, sk('btn')], 'agent-prompt');
    }
    if (keys === null) return skeleton(t('agents.loadingMessage'), [sk('line', 'w-40'), sk('box'), sk('btn')]);
    if (!fallback) return h('div', { class: 'agent-prompt' }, emptyState({ iconName: 'warning', title: t('agents.loadKeyFailed'), text: loadError, action: retryButton() }));
    const text = agentPrompt(activeToken());
    const copy = copyButton(text, t('agents.copyMessage'), { variant: 'primary', block: true, collapse: false });
    return h('div', { class: 'agent-prompt' }, h('pre', { class: 'agent-quote', tabindex: '0', 'aria-label': t('agents.messageLabel') }, text), copy);
  }

  function paint() {
    const full = Boolean(max && keys && keys.filter((k) => !k.default).length >= max);
    const count = keys === null ? null : String(keys.length);
    render(
      el,
      agentsTitle('agent', t('agents.title'), t('agents.info')),
      prompt(),
      fold('keys', t('agents.keys'), count, open, [revealedKey(), keyList(), createForm(full)]),
      guides(activeToken(), oauth).map(([title, intro, blocks], i) => fold(`guide-${i}`, title, null, open, blocks.map(([label, text]) => snippet(label, text)), intro)),
    );
  }

  /** A key just created: its secret is shown this once. */
  function revealedKey() {
    if (!revealed) return null;
    return h('div', { class: 'agent-revealed', role: 'status' }, snippet(revealed.name, revealed.token, t('agents.shownOnce')));
  }

  function keyList() {
    if (keys === null && document.documentElement.hasAttribute('data-club')) {
      const name = h('span', { class: 'ak-main' }, sk('line', 'w-40'), sk('line', 'w-70'));
      return skeleton(t('agents.loadingKeys'), h('ul', { class: 'agent-keys', 'aria-hidden': 'true' }, h('li', null, name, sk('btn', 'sk-reset'))));
    }
    if (keys === null) return skeleton(t('agents.loadingKeys'), [sk('line', 'w-60'), sk('line', 'w-40')]);
    if (loadError) return emptyState({ iconName: 'warning', title: t('agents.loadKeysFailed'), text: loadError, action: retryButton() });
    if (!keys.length) return h('p', { class: 'muted small' }, t('agents.none'));
    return h(
      'ul',
      { class: 'agent-keys', role: 'list' },
      keys.map((k) =>
        h(
          'li',
          null,
          h('span', { class: 'ak-main' }, h('strong', null, k.app?.name ?? k.name, k.default ? h('span', { class: 'pill ak-default' }, t('agents.inMessage')) : k.app ? h('span', { class: 'pill ak-default' }, t('agents.connectedApp')) : null), h('small', { class: 'muted' }, k.last_used_at ? t('agents.lastUsed', { date: fmtDateTime(k.last_used_at) }) : t('agents.neverUsed', { date: fmtDateTime(k.created_at) }))),
          confirmButton({
            // The default key is never gone: revoking it issues a new one for the message.
            label: t(k.default ? 'agents.reset' : k.app ? 'agents.disconnect' : 'agents.revoke'),
            confirmLabel: t(k.default ? 'agents.resetConfirm' : k.app ? 'agents.disconnectConfirm' : 'agents.revokeConfirm'),
            variant: 'danger',
            size: 'sm',
            icon: k.default ? 'refresh' : 'trash',
            onConfirm: (b) =>
              busy(b, async () => {
                await api.del(`/v1/me/agent-keys/${encodeURIComponent(k.id)}`);
                if (revealed?.id === k.id) revealed = null;
                await load();
                if (k.default) toast(t('agents.wasReset'), { kind: 'success' });
              }),
          }),
        ),
      ),
    );
  }

  paint();
  load();
  return el;
}
