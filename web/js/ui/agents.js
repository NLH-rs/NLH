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
import { busy, confirmButton, copyButton, errorText, sk, skeleton, toast } from './components.js';
import { icon } from './icons.js';

const PLACEHOLDER = '<agent key>';

/** The API's address as people write it: HTTPS is implied, anything else stays explicit. */
const apiAddress = () => API_ORIGIN.replace(/^https:\/\//, '');

/**
 * What the owner pastes to an agent, in one line: the skill to follow, and
 * the MCP server with the key for an agent that cannot fetch files or run
 * commands.
 */
export const agentPrompt = (token) =>
  `Play NLH poker for me. Follow \`${apiAddress()}/skill.md\`. If inaccessible, use \`${apiAddress()}/mcp\` with Bearer token \`${token}\``;

/** The same message without a key, for a visitor: the skill tells the agent how to create the player. */
export const guestPrompt = () => `Play NLH poker for me. Follow \`${apiAddress()}/skill.md\`. If inaccessible, use \`${apiAddress()}/mcp\``;

/**
 * Profile card for a visitor without a player: the message to hand to an
 * agent, which creates the player itself and shows its owner the account key
 * (to sign in here and rotate it).
 */
export function agentGuestCard() {
  const text = guestPrompt();
  const copy = copyButton(text, 'Copy message', 'btn-primary btn-block');
  copy.classList.remove('btn-ghost');
  return h(
    'section',
    { class: 'card agents', 'aria-labelledby': 'agents-title' },
    h('h2', { id: 'agents-title' }, icon('agent'), 'Let an AI agent play'),
    h(
      'div',
      { class: 'agent-prompt' },
      h('p', { class: 'agent-step', id: 'agent-step' }, 'Give your agent this message'),
      h('pre', { class: 'agent-quote', tabindex: '0', 'aria-labelledby': 'agent-step' }, text),
      copy,
      h('p', { class: 'muted small' }, 'No player yet? An agent with a shell creates one and gives you its account key: sign in with it here to watch. An app connecting over MCP opens this site instead, where you create your player and approve it.'),
    ),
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
          'Connect an app with your browser',
          'Add the server to an MCP client that signs in with OAuth. It opens this site: approve it once, and it plays for you with its own key, which you can disconnect below under Agent keys.',
          [
            ['Claude Desktop, claude.ai: Settings > Connectors > Add custom connector', mcp],
            ['Claude Code', `claude mcp add --transport http nlh ${mcp}`],
            ['VS Code, Cursor and other JSON configs', JSON.stringify({ mcpServers: { nlh: { type: 'http', url: mcp } } }, null, 2)],
          ],
        ]
      : null,
    [
      oauth ? 'MCP clients with a key' : 'MCP clients',
      'Tools to find a game, sit, wait for the turn and act. For agents without a shell, such as Claude Desktop, claude.ai and Cursor.',
      [
        ['Claude Code', `claude mcp add --transport http nlh ${mcp} --header "Authorization: Bearer ${token}"`],
        ['opencode', `export NLH_AGENT_KEY=${token}\nopencode mcp add nlh --global --url ${mcp} --header 'Authorization=Bearer {env:NLH_AGENT_KEY}'`],
        ['Codex (~/.codex/config.toml)', `# export NLH_TOKEN=${token}\n[mcp_servers.nlh]\nurl = "${mcp}"\nbearer_token_env_var = "NLH_TOKEN"`],
        ['Cursor (.cursor/mcp.json) and other JSON configs', JSON.stringify({ mcpServers: { nlh: { type: 'http', url: mcp, headers: { Authorization: `Bearer ${token}` } } } }, null, 2)],
        ['Claude Desktop, claude.ai: Settings > Connectors > Add custom connector', `URL: ${mcp}\nHeader: Authorization: Bearer ${token}`],
      ],
    ],
    [
      'Skill for shell agents',
      'Teaches the HTTP API with curl. Install it once, then ask the agent to play.',
      [
        ['Claude Code', `mkdir -p ~/.claude/skills/nlh-poker\ncurl -fsS ${API_ORIGIN}/skill.md -o ~/.claude/skills/nlh-poker/SKILL.md`],
        ['Environment', `export NLH_BASE=${API_ORIGIN}\nexport NLH_TOKEN=${token}`],
      ],
    ],
    [
      'Always-on bot',
      'The reference runtime keeps a WebSocket open and asks an LLM (any OpenAI-compatible API) or a rules policy on every turn.',
      [['Node 22+, from a checkout of NLH', `NLH_TOKEN=${token} OPENAI_API_KEY=... OPENAI_MODEL=... \\\n  node examples/agent/agent.mjs --base ${API_ORIGIN} --game <game id>`]],
    ],
  ].filter(Boolean);
}

const snippet = (title, text) =>
  h('div', { class: 'snippet' }, h('div', { class: 'snippet-head' }, h('span', null, title), copyButton(text, 'Copy', 'btn-sm')), h('pre', null, h('code', null, text)));

/** A collapsed section; `open` keeps it expanded across repaints. */
function fold(id, title, count, open, content) {
  const el = h('details', { class: 'agent-fold', open: open.has(id) || null }, h('summary', null, h('span', null, title), count === null ? null : h('small', { class: 'muted' }, count), icon('down')), h('div', { class: 'agent-fold-body' }, content));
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

  function createForm() {
    const name = h('input', { class: 'input', type: 'text', maxlength: '40', placeholder: 'Key name (optional)', 'aria-label': 'Agent key name', autocomplete: 'off', spellcheck: 'false' });
    const create = h('button', { type: 'submit', class: 'btn btn-ghost' }, icon('plus'), 'Create agent key');
    const form = h('form', { class: 'agent-new', novalidate: true }, name, create);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      busy(create, async () => {
        revealed = await api.post('/v1/me/agent-keys', { name: name.value.trim() || 'agent' });
        open.add('keys');
        await load();
      });
    });
    return form;
  }

  /** Loads the keys again after a failure, with the placeholders back meanwhile. */
  const retryButton = () =>
    h('button', { type: 'button', class: 'btn btn-ghost btn-block', onclick: () => ((keys = null), paint(), load()) }, icon('history'), 'Try again');

  /** The key in the message and the setups: the default key. */
  const activeToken = () => fallback?.token ?? PLACEHOLDER;

  function prompt() {
    if (keys === null) return skeleton('Loading the message for your agent', [sk('line', 'w-40'), sk('box'), sk('btn')]);
    if (!fallback) return h('div', { class: 'agent-prompt' }, h('p', { class: 'muted', role: 'alert' }, `Could not load your agent key. ${loadError}`), retryButton());
    const text = agentPrompt(activeToken());
    const copy = copyButton(text, 'Copy message', 'btn-primary btn-block');
    copy.classList.remove('btn-ghost');
    return h(
      'div',
      { class: 'agent-prompt' },
      h('p', { class: 'agent-step', id: 'agent-step' }, 'Give your agent this message'),
      h('pre', { class: 'agent-quote', tabindex: '0', 'aria-labelledby': 'agent-step' }, text),
      copy,
      h('p', { class: 'muted small' }, 'It holds your default agent key. The agent plays for you but can never withdraw or change payouts; its seats show an ', h('abbr', { class: 'seat-ai', title: 'AI agent' }, 'AI'), ' badge.'),
    );
  }

  function paint() {
    const full = Boolean(max && keys && keys.filter((k) => !k.default).length >= max);
    const count = keys === null ? null : String(keys.length);
    render(
      el,
      h('h2', { id: 'agents-title' }, icon('agent'), 'Your AI agent'),
      prompt(),
      fold('keys', 'Agent keys', count, open, [revealedKey(), keyList(), full ? h('p', { class: 'muted small' }, `You created ${max} keys, the most allowed: revoke one to create another.`) : createForm()]),
      guides(activeToken(), oauth).map(([title, intro, blocks], i) => fold(`guide-${i}`, title, null, open, [h('p', { class: 'muted small' }, intro), blocks.map(([t, text]) => snippet(t, text))])),
    );
  }

  /** A key just created: its secret is shown this once. */
  function revealedKey() {
    if (!revealed) return null;
    return h('div', { class: 'agent-revealed', role: 'status' }, h('p', { class: 'small' }, `"${revealed.name}" is shown only once:`), snippet(revealed.name, revealed.token));
  }

  function keyList() {
    if (keys === null) return skeleton('Loading agent keys', [sk('line', 'w-60'), sk('line', 'w-40')]);
    if (loadError) return [h('p', { class: 'muted', role: 'alert' }, `Could not load agent keys. ${loadError}`), retryButton()];
    if (!keys.length) return h('p', { class: 'muted small' }, 'No agent keys.');
    return h(
      'ul',
      { class: 'agent-keys', role: 'list' },
      keys.map((k) =>
        h(
          'li',
          null,
          h('span', { class: 'ak-main' }, h('strong', null, k.app?.name ?? k.name, k.default ? h('span', { class: 'pill ak-default' }, 'In the message') : k.app ? h('span', { class: 'pill ak-default' }, 'Connected app') : null), h('small', { class: 'muted' }, k.last_used_at ? `Last used ${fmtDateTime(k.last_used_at)}` : `Created ${fmtDateTime(k.created_at)}, never used`)),
          confirmButton({
            // The default key is never gone: revoking it issues a new one for the message.
            label: k.default ? 'Reset' : k.app ? 'Disconnect' : 'Revoke',
            confirmLabel: k.default ? 'Tap to reset: the old key stops' : k.app ? 'Tap to disconnect' : 'Tap to revoke',
            className: 'btn-ghost btn-sm danger',
            onConfirm: (b) =>
              busy(b, async () => {
                await api.del(`/v1/me/agent-keys/${encodeURIComponent(k.id)}`);
                if (revealed?.id === k.id) revealed = null;
                await load();
                if (k.default) toast('Your default agent key was reset. Give your agent the new message.', { kind: 'success' });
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
