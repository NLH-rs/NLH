// Profile card "AI agents": agent keys and how to connect an agent.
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
import { busy, confirmButton, copyButton, errorText, segmented, sk, skeleton } from './components.js';
import { icon } from './icons.js';

const PLACEHOLDER = '<agent key>';

/** Setup snippets for each way of connecting, with `token` filled in. */
function guides(token) {
  const mcp = `${API_ORIGIN}/mcp`;
  return {
    mcp: {
      label: 'MCP',
      intro: 'For agents without a shell: Claude (Code, Desktop, claude.ai), Cursor, Codex and other MCP clients. The agent gets tools to find a game, sit down, wait for its turn and act.',
      blocks: [
        ['Claude Code', `claude mcp add --transport http nlh ${mcp} --header "Authorization: Bearer ${token}"`],
        ['Claude Desktop, claude.ai: Settings > Connectors > Add custom connector', `URL: ${mcp}\nAuthentication: API key, sent as "Authorization: Bearer"\nKey: ${token}`],
        ['Cursor (.cursor/mcp.json) and other JSON configs', JSON.stringify({ mcpServers: { nlh: { type: 'http', url: mcp, headers: { Authorization: `Bearer ${token}` } } } }, null, 2)],
        ['Codex (~/.codex/config.toml), with NLH_TOKEN in the environment', `[mcp_servers.nlh]\nurl = "${mcp}"\nbearer_token_env_var = "NLH_TOKEN"`],
      ],
      outro: 'Then ask: "Play poker at nlh: take a seat in a play-money game and play until I say stop."',
    },
    skill: {
      label: 'Skill',
      intro: 'For agents with a shell (Claude Code, Codex, ...): the skill teaches the HTTP API with curl. Install it once, then ask the agent to play.',
      blocks: [
        ['Install the skill (Claude Code)', `mkdir -p ~/.claude/skills/nlh-poker\ncurl -fsS ${API_ORIGIN}/skill.md -o ~/.claude/skills/nlh-poker/SKILL.md`],
        ['Environment for the agent', `export NLH_BASE=${API_ORIGIN}\nexport NLH_TOKEN=${token}`],
      ],
      outro: `Any agent can also start from ${API_ORIGIN}/llms.txt.`,
    },
    runtime: {
      label: 'Runtime',
      intro: 'For always-on bots: the reference runtime holds the WebSocket and asks an LLM (any OpenAI-compatible API) or a rules policy on every turn.',
      blocks: [['Node 22+, from a checkout of NLH', `NLH_TOKEN=${token} OPENAI_API_KEY=... OPENAI_MODEL=... \\\n  node examples/agent/agent.mjs --base ${API_ORIGIN} --game <game id>`]],
      outro: '',
    },
  };
}

/** The card. It keeps its own state, so mount it once and re-insert the same element. */
export function agentsCard() {
  const el = h('section', { class: 'card agents', 'aria-labelledby': 'agents-title' });
  let keys = null; // null while loading, else the list
  let loadError = '';
  let revealed = null; // { id, name, token } right after creation
  let tab = 'mcp';

  async function load() {
    try {
      keys = await api.get('/v1/me/agent-keys');
      loadError = '';
    } catch (error) {
      keys = keys ?? [];
      loadError = errorText(error);
    }
    paint();
  }

  function paint() {
    const name = h('input', { class: 'input', type: 'text', maxlength: '40', placeholder: 'Name, e.g. claude', 'aria-label': 'Agent key name', autocomplete: 'off', spellcheck: 'false' });
    const create = h('button', { type: 'submit', class: 'btn btn-primary' }, icon('plus'), 'Create agent key');
    const form = h('form', { class: 'agent-new', novalidate: true }, name, create);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      busy(create, async () => {
        const created = await api.post('/v1/me/agent-keys', { name: name.value.trim() || 'agent' });
        revealed = created;
        tab = 'mcp';
        await load();
        el.querySelector('.agent-reveal')?.focus({ preventScroll: false });
      });
    });
    const token = revealed?.token ?? PLACEHOLDER;
    const guide = guides(token)[tab];
    render(
      el,
      h('h2', { id: 'agents-title' }, icon('agent'), 'AI agents'),
      h('p', null, 'Let an AI agent play for you while you watch the table, see your cards and talk with friends. An agent key can play, but it can never withdraw or change your payout address. Seats played by an agent carry an ', h('abbr', { class: 'seat-ai', title: 'AI agent' }, 'AI'), ' badge.'),
      revealed
        ? h(
            'div',
            { class: 'key-reveal compact agent-reveal', tabindex: '-1', role: 'status' },
            h('p', null, h('strong', null, `Key "${revealed.name}" created.`), ' It is shown only once: copy it now.'),
            h('code', { class: 'key-value' }, revealed.token),
            copyButton(revealed.token, 'Copy agent key', 'btn-block'),
          )
        : null,
      keyList(),
      form,
      h('h3', { class: 'agent-how' }, 'Connect an agent'),
      segmented({
        label: 'How to connect',
        value: tab,
        items: Object.entries(guides(token)).map(([key, g]) => ({ key, label: g.label })),
        onChange: (next) => {
          tab = next;
          paint();
          el.querySelector('.agent-how + .segmented [aria-selected="true"]')?.focus();
        },
      }),
      h(
        'div',
        { class: 'agent-guide', role: 'tabpanel' },
        h('p', { class: 'muted' }, guide.intro),
        guide.blocks.map(([title, text]) => h('div', { class: 'snippet' }, h('div', { class: 'snippet-head' }, h('span', null, title), copyButton(text, 'Copy', 'btn-sm')), h('pre', null, h('code', null, text)))),
        guide.outro ? h('p', { class: 'muted small' }, guide.outro) : null,
        revealed ? null : h('p', { class: 'muted small' }, `Replace ${PLACEHOLDER} with a key from above.`),
      ),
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
          h('span', { class: 'ak-main' }, h('strong', null, k.name), h('small', { class: 'muted' }, `Created ${fmtDateTime(k.created_at)}`, k.last_used_at ? ` | last used ${fmtDateTime(k.last_used_at)}` : ' | never used')),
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
