// Profile card "AI agents". The main thing is one sentence with a link and
// an agent key that the owner copies and hands to any agent; the agent reads
// the link and works out the rest. Keys and the setups for MCP clients, the
// skill and the always-on runtime sit in collapsed sections below.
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
import { busy, confirmButton, copyButton, errorText, sk, skeleton } from './components.js';
import { icon } from './icons.js';

const PLACEHOLDER = '<agent key>';

/** The one sentence to hand to an agent: a link it can read and the key. */
export const agentPrompt = (token) => `Play No-Limit Hold'em poker for me at NLH: read ${API_ORIGIN}/skill.md and follow it. Your agent key is ${token} (keep it secret).`;

/** Setups for each way of connecting, with `token` filled in: `[title, intro, [[label, text], ...]]`. */
function guides(token) {
  const mcp = `${API_ORIGIN}/mcp`;
  return [
    [
      'MCP clients',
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
  ];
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
  let max = 0; // most keys the account may hold
  let loadError = '';
  let revealed = null; // { id, name, token } right after creation
  const open = new Set(); // ids of the expanded sections

  async function load() {
    try {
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

  function createForm(primary) {
    const name = h('input', { class: 'input', type: 'text', maxlength: '40', placeholder: 'Key name (optional)', 'aria-label': 'Agent key name', autocomplete: 'off', spellcheck: 'false' });
    const create = h('button', { type: 'submit', class: `btn ${primary ? 'btn-primary' : 'btn-ghost'}` }, icon('plus'), 'Create agent key');
    const form = h('form', { class: 'agent-new', novalidate: true }, name, create);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      busy(create, async () => {
        revealed = await api.post('/v1/me/agent-keys', { name: name.value.trim() || 'agent' });
        await load();
        el.querySelector('.agent-prompt')?.focus({ preventScroll: false });
      });
    });
    return form;
  }

  function paint() {
    const token = revealed?.token ?? PLACEHOLDER;
    const prompt = agentPrompt(token);
    const hasKeys = Boolean(keys?.length);
    const full = Boolean(max && keys && keys.length >= max);
    const copy = copyButton(prompt, 'Copy for my agent', 'btn-primary btn-block');
    copy.classList.remove('btn-ghost');
    render(
      el,
      h('h2', { id: 'agents-title' }, icon('agent'), 'AI agents'),
      h('p', { class: 'agent-lead' }, 'An agent can play for you while you watch. It can never withdraw or change payouts, and its seats show an ', h('abbr', { class: 'seat-ai', title: 'AI agent' }, 'AI'), ' badge.'),
      h(
        'div',
        { class: `agent-prompt${revealed ? ' is-ready' : ''}`, tabindex: '-1', role: revealed ? 'status' : null },
        h('strong', { class: 'agent-step' }, revealed ? 'Give this to your agent' : 'Give your agent one sentence'),
        h('p', { class: 'agent-quote' }, prompt),
        revealed
          ? h('p', { class: 'muted small' }, `It holds the new key "${revealed.name}", which is shown only once.`)
          : h('p', { class: 'muted small' }, hasKeys ? `Create a key to fill in ${PLACEHOLDER}, or paste one you saved.` : `Create a key first: it goes in place of ${PLACEHOLDER}.`),
        revealed ? copy : full ? h('p', { class: 'muted small' }, `You hold ${max} keys, the most allowed: revoke one under Agent keys to create another.`) : createForm(true),
      ),
      fold('keys', 'Agent keys', keys === null ? null : max ? `${keys.length} of ${max}` : String(keys.length), open, [keyList(), revealed && !full ? createForm(false) : null]),
      guides(token).map(([title, intro, blocks], i) => fold(`guide-${i}`, title, null, open, [h('p', { class: 'muted small' }, intro), blocks.map(([t, text]) => snippet(t, text))])),
    );
  }

  function keyList() {
    if (keys === null) return skeleton('Loading agent keys', [sk('line', 'w-60'), sk('line', 'w-40')]);
    if (loadError) return h('p', { class: 'muted', role: 'alert' }, `Could not load agent keys. ${loadError}`);
    if (!keys.length) return h('p', { class: 'muted small' }, 'No agent keys yet.');
    return h(
      'ul',
      { class: 'agent-keys', role: 'list' },
      keys.map((k) =>
        h(
          'li',
          null,
          h('span', { class: 'ak-main' }, h('strong', null, k.name), h('small', { class: 'muted' }, k.last_used_at ? `Last used ${fmtDateTime(k.last_used_at)}` : `Created ${fmtDateTime(k.created_at)}, never used`)),
          confirmButton({
            label: 'Revoke',
            confirmLabel: 'Tap to revoke',
            className: 'btn-ghost btn-sm danger',
            onConfirm: (b) =>
              busy(b, async () => {
                await api.del(`/v1/me/agent-keys/${encodeURIComponent(k.id)}`);
                if (revealed?.id === k.id) revealed = null;
                await load();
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
