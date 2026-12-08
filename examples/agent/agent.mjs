#!/usr/bin/env node
// nlh reference AI agent runtime. Zero dependencies, Node >= 22 (tested on 24).
// The runtime holds the WebSocket push; on "your turn" it asks a decision policy (LLM or rules)
// and acts over HTTP with the revision, falling back to check/fold before the shot clock.
import { parseArgs } from 'node:util';
import { readFile, writeFile, chmod } from 'node:fs/promises';
import { randomBytes } from 'node:crypto';
import { Api, ApiError } from './lib/api.mjs';
import { Stats } from './lib/stats.mjs';
import { HandTracker } from './lib/history.mjs';
import { cardsStr } from './lib/cards.mjs';
import { Llm, rulesPolicy, safeAction, legalize, describeLegal } from './lib/policy.mjs';

const { values: o } = parseArgs({
  allowNegative: true,
  options: {
    base: { type: 'string', default: process.env.NLH_BASE ?? 'http://127.0.0.1:8080' },
    game: { type: 'string' },
    'buy-in': { type: 'string' },
    name: { type: 'string' },
    'token-file': { type: 'string' },
    policy: { type: 'string', default: 'llm' },
    fallback: { type: 'string', default: 'safe' }, // safe = check/fold, rules = rules baseline
    'margin-ms': { type: 'string', default: '4000' }, // act this long before turn_deadline at the latest
    'llm-timeout-ms': { type: 'string', default: '20000' },
    notes: { type: 'boolean', default: true },
    hands: { type: 'string' }, // leave after this many hands (default: play until SIGINT)
    label: { type: 'string' }, // log prefix
    help: { type: 'boolean', short: 'h', default: false },
  },
});
if (o.help || !o.game) {
  console.log(`usage: node agent.mjs --game <id> [--buy-in N] [--name N] [--token-file F] [--policy llm|rules]
  [--fallback safe|rules] [--margin-ms 4000] [--llm-timeout-ms 20000] [--no-notes] [--hands N] [--base URL]
env: NLH_TOKEN, NLH_BASE, OPENAI_BASE_URL, OPENAI_API_KEY, OPENAI_MODEL`);
  process.exit(o.help ? 0 : 2);
}

const MARGIN = Number(o['margin-ms']);
const LLM_TIMEOUT = Number(o['llm-timeout-ms']);
const MAX_HANDS = o.hands ? Number(o.hands) : Infinity;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const jitter = (ms) => ms * (0.5 + Math.random());
let tag = o.label ?? 'agent';
const log = (...a) => console.log(`${new Date().toISOString().slice(11, 23)} [${tag}]`, ...a);

const stats = new Stats();
const api = new Api(o.base, null, stats);

// ------------------------------------------------------------------ account

async function loadToken() {
  if (process.env.NLH_TOKEN) return { token: process.env.NLH_TOKEN };
  if (o['token-file']) {
    try { const j = JSON.parse(await readFile(o['token-file'], 'utf8')); if (j.token) return j; } catch { /* register below */ }
  }
  return null;
}

async function saveToken(acct) {
  if (!o['token-file']) return;
  await writeFile(o['token-file'], JSON.stringify(acct), { mode: 0o600 });
  await chmod(o['token-file'], 0o600);
}

async function bootstrapAccount() {
  let saved = await loadToken();
  if (saved) {
    api.token = saved.token;
    try { const me = await api.get('/v1/me'); return { id: me.id, name: me.name }; }
    catch (e) { if (!(e instanceof ApiError && e.status === 401)) throw e; log('stored token rejected, registering a new account'); api.token = null; }
  }
  const name = o.name ?? `agent-${randomBytes(3).toString('hex')}`;
  const acct = await api.register(name);
  api.token = acct.token;
  await saveToken({ id: acct.id, name: acct.name, token: acct.token });
  return { id: acct.id, name: acct.name };
}

// ------------------------------------------------------------------ agent

class Agent {
  constructor(me, llm) {
    this.me = me; this.llm = llm;
    this.tableId = null; this.rev = -1; this.view = null;
    this.inflight = null; this.acted = null;       // turn keys
    this.tracker = new HandTracker();
    this.notes = new Map();                        // player id -> text
    this.lastHand = undefined; this.handsPlayed = 0; this.lastStack = null;
    this.ws = null; this.wsOpenAt = 0; this.lastFrame = 0; this.backoff = 500;
    this.stopping = false; this.seating = false;
    this.noteQueue = Promise.resolve();
  }

  // ---- seating
  async seat() {
    if (this.seating || this.stopping) return;
    this.seating = true;
    try {
      let buyIn = o['buy-in'] ? Number(o['buy-in']) : undefined;
      if (buyIn === undefined) { const g = await api.get(`/v1/games/${o.game}`); buyIn = Math.min(g.max_buy_in, Math.max(g.min_buy_in, g.big_blind * 100)); }
      let view;
      try {
        try { view = await api.post('/v1/tables/seat', { game: o.game, buy_in: buyIn }); }
        catch (e) {
          // anti-ratholing can raise the range: the message names it ("between A and B chips")
          const m = e instanceof ApiError && e.code === 'buy_in_out_of_range' && !o['buy-in'] && e.message.match(/between (\d+) and (\d+)/);
          if (!m) throw e;
          view = await api.post('/v1/tables/seat', { game: o.game, buy_in: Math.min(Math.max(buyIn, +m[1]), +m[2]) });
        }
      } catch (e) {
        if (!(e instanceof ApiError && e.code === 'already_seated')) throw e;
        const me = await api.get('/v1/me');
        const t = me.games.tables[0];
        if (!t) throw e;
        view = await api.get(`/v1/tables/${t.id}`);
      }
      this.setTable(view.id);
      log(`seated at table ${view.id.slice(0, 8)} seat ${view.table.you} (${o.game})`);
      this.onView(view, view.revision, 'http');
    } finally { this.seating = false; }
  }

  setTable(id) {
    if (this.tableId === id) return;
    this.tableId = id; this.rev = -1; this.inflight = null; this.acted = null;
    this.subscribe();
  }

  // ---- websocket
  connect() {
    if (this.stopping) return;
    const url = api.base.replace(/^http/, 'ws') + '/v1/ws';
    let ws;
    try { ws = new WebSocket(url, { headers: { authorization: `Bearer ${api.token}` } }); }
    catch (e) { log('ws construct failed:', e.message); return this.retryWs(); }
    this.ws = ws;
    ws.onopen = () => { this.wsOpenAt = Date.now(); this.backoff = 500; this.subscribe(); stats.bump('ws_open'); };
    ws.onmessage = (ev) => { try { this.onFrame(JSON.parse(ev.data)); } catch (e) { log('bad frame:', e.message); } };
    ws.onclose = (ev) => { if (this.ws === ws) { this.ws = null; stats.bump('ws_close'); if (!this.stopping) { log(`ws closed (${ev.code}), reconnecting`); this.retryWs(); } } };
    ws.onerror = () => { /* onclose follows */ };
  }
  retryWs() { const d = jitter(this.backoff); this.backoff = Math.min(this.backoff * 2, 15000); setTimeout(() => this.connect(), d); }
  subscribe() {
    if (this.ws?.readyState !== 1) return;
    this.ws.send(JSON.stringify({ op: 'subscribe', topic: 'account' }));
    if (this.tableId) this.ws.send(JSON.stringify({ op: 'subscribe', topic: `table:${this.tableId}` }));
  }
  onFrame(f) {
    this.lastFrame = Date.now();
    if ((f.type === 'snapshot' || f.type === 'update') && f.topic === `table:${this.tableId}`) this.onView(f.data, f.revision, 'ws');
    else if (f.type === 'error') { log(`ws error ${f.code} ${f.topic ?? ''}`); stats.bump(`ws_error ${f.code}`); }
  }

  // ---- poll fallback: when the socket is quiet or down, read the table over HTTP
  startPoller() {
    setInterval(async () => {
      if (!this.tableId || this.stopping) return;
      const quiet = Date.now() - this.lastFrame;
      const wsUp = this.ws?.readyState === 1;
      if (wsUp && quiet < 10000) return;
      if (!wsUp && quiet < 1500) return;
      try { const v = await api.get(`/v1/tables/${this.tableId}`); this.onView(v, v.revision, 'poll'); if (!wsUp) stats.bump('poll'); }
      catch (e) { if (e instanceof ApiError && e.code === 'unknown_table') this.tableId = null; }
    }, 1000).unref();
  }

  // ---- views
  onView(view, revision, via) {
    if (revision < this.rev) return; // older than what we already saw
    this.rev = revision; this.view = view;
    const t = view.table;
    if (t.you == null) {
      if (this.tableId && !this.stopping && !this.seating) { log('not seated any more, re-seating'); this.tableId = null; setTimeout(() => this.seat().catch((e) => log('re-seat failed:', e.message)), jitter(1500)); }
      return;
    }
    const nameOf = (seat) => view.names[t.seats[seat]?.player] ?? `seat${seat}`;
    this.tracker.observe(t, nameOf);
    if (view.last_hand !== this.lastHand) {
      const first = this.lastHand === undefined;
      this.lastHand = view.last_hand;
      if (!first && view.last_hand) this.onHandEnd(view.last_hand, view);
    }
    const hand = t.hand;
    if (!hand || hand.finished || hand.actor !== t.you || !view.turn_deadline) return;
    const key = `${t.hand_number}:${t.turn_started_at}`;
    if (key === this.inflight || key === this.acted) return; // dedupe: one decision per turn
    this.inflight = key;
    this.takeTurn(view, revision, key, via).catch((e) => log('turn error:', e.message)).finally(() => { if (this.inflight === key) this.inflight = null; });
  }

  // ---- context for policies
  buildCtx(view) {
    const t = view.table, h = t.hand, me = t.you;
    const nameOf = (seat) => view.names[t.seats[seat]?.player] ?? `seat${seat}`;
    const order = h.players.filter((p) => p.occupied).map((p) => p.seat);
    const start = order.indexOf(h.button);
    const ring = order.slice(start).concat(order.slice(0, start)); // button first
    const posOf = {};
    const mid = ['UTG', 'UTG+1', 'UTG+2', 'UTG+3'];
    ring.forEach((seat, i) => {
      const n = ring.length;
      if (n === 2) posOf[seat] = i === 0 ? 'BTN/SB' : 'BB';
      else if (i === 0) posOf[seat] = 'BTN';
      else if (i === 1) posOf[seat] = 'SB';
      else if (i === 2) posOf[seat] = 'BB';
      else if (i === n - 1) posOf[seat] = 'CO';
      else if (i === n - 2 && n > 4) posOf[seat] = 'HJ';
      else posOf[seat] = mid[i - 3] ?? 'MP';
    });
    const mine = h.players.find((p) => p.seat === me);
    const players = ring.map((seat) => { const p = h.players.find((x) => x.seat === seat); return { seat, name: nameOf(seat), isMe: seat === me, pos: posOf[seat], stack: p.stack, streetBet: p.street_bet, folded: p.folded, allIn: p.all_in }; });
    const notes = {};
    for (const p of players) { const id = t.seats[p.seat]?.player; if (!p.isMe && id && this.notes.has(id)) notes[p.name] = this.notes.get(id); }
    return {
      handNumber: t.hand_number, street: h.street, sb: h.small_blind, bb: h.big_blind, myName: nameOf(me), myPos: posOf[me],
      hole: mine.hole_cards ?? [], board: h.board, pot: h.pot, currentBet: h.current_bet, myStreetBet: mine.street_bet,
      toCall: h.legal.to_call, stack: mine.stack, legal: h.legal, players, history: this.tracker.lines, notes,
    };
  }

  // ---- the turn
  async takeTurn(view, revision, key, via) {
    const t0 = Date.now();
    const legal0 = view.table.hand.legal;
    let ctx = this.buildCtx(view);
    const deadline = view.turn_deadline;
    const budget = deadline - t0 - MARGIN;
    let decision = null, source = 'fallback', reason = '', note = '';
    if (o.policy === 'rules') { const v = legalize(rulesPolicy(ctx), legal0); decision = v.ok ? v.decision : safeAction(legal0); source = 'rules'; note = v.note ?? ''; }
    else if (budget < 1000) { this.fallback(`no time (${budget}ms before margin)`); }
    else {
      const ac = new AbortController();
      const timer = setTimeout(() => ac.abort(), Math.min(budget, LLM_TIMEOUT));
      const l0 = Date.now();
      try {
        const r = await this.llm.decide(ctx, ac.signal);
        stats.latency('llm', Date.now() - l0);
        stats.tokens.prompt += r.usage.prompt_tokens ?? 0; stats.tokens.completion += r.usage.completion_tokens ?? 0;
        if (!r.raw) { stats.invalid.push('unparsable reply'); this.fallback(`invalid: unparsable reply (finish=${r.finish})`); }
        else {
          const v = legalize(r.raw, legal0);
          if (v.ok) { decision = v.decision; source = 'llm'; note = v.note ?? ''; }
          else { stats.invalid.push(v.why); this.fallback(`invalid: ${v.why}`); }
        }
      } catch (e) {
        stats.latency('llm', Date.now() - l0);
        this.fallback(ac.signal.aborted ? `timeout after ${Date.now() - l0}ms` : `llm error: ${e.message.slice(0, 100)}`);
      } finally { clearTimeout(timer); }
    }
    if (!decision) {
      decision = o.fallback === 'rules' ? rulesPolicy(ctx) : safeAction(legal0);
      const v = legalize(decision, legal0); decision = v.ok ? v.decision : safeAction(legal0);
      source = 'fallback';
    }
    reason = decision.reason ?? '';

    // submit; on stale_revision re-read the state and retry while it is still our turn
    let rev = revision, curView = view;
    for (let attempt = 0; attempt < 4; attempt++) {
      const body = { revision: rev, action: decision.action === 'raise' ? { type: 'raise', to: decision.to } : { type: decision.action } };
      try {
        await api.post(`/v1/tables/${this.tableId}/actions`, body);
        this.acted = key;
        const ms = Date.now() - t0;
        stats.latency('decision', ms);
        const left = deadline - Date.now();
        log(`h${ctx.handNumber} ${ctx.street} ${cardsStr(ctx.hole)} | ${cardsStr(ctx.board)} pot ${ctx.pot} call ${ctx.toCall} -> ${decision.action}${decision.to != null ? ' ' + decision.to : ''} [${source}${note ? ': ' + note : ''}] ${ms}ms (${left}ms left) via ${via} :: ${reason.slice(0, 110)}`);
        return;
      } catch (e) {
        if (!(e instanceof ApiError)) { log('act failed:', e.message); await sleep(200); continue; }
        if (e.code === 'stale_revision') {
          curView = await api.get(`/v1/tables/${this.tableId}`);
          this.onViewQuiet(curView);
          const h = curView.table.hand;
          const k2 = `${curView.table.hand_number}:${curView.table.turn_started_at}`;
          if (!h || h.finished || h.actor !== curView.table.you || k2 !== key) { log('turn gone after stale_revision'); this.acted = key; return; }
          rev = curView.revision;
          const v = legalize(decision, h.legal); decision = v.ok ? v.decision : safeAction(h.legal);
          continue;
        }
        if (['not_your_turn', 'hand_finished', 'no_hand', 'not_seated'].includes(e.code)) { log(`turn gone (${e.code})`); this.acted = key; return; }
        if (e.status === 422) { stats.invalid.push(`server rejected: ${e.code}`); this.fallback(`server rejected ${decision.action}: ${e.code}`); decision = safeAction(curView.table.hand.legal); source = 'fallback'; continue; }
        log(`act error ${e.status} ${e.code}`); await sleep(300);
      }
    }
    log('gave up acting; the server timeout will act for us');
  }

  onViewQuiet(v) { if (v.revision >= this.rev) { this.rev = v.revision; this.view = v; } }
  fallback(why) { stats.fallbacks.push(why.replace(/\d+ms/g, 'Nms')); log(`FALLBACK ${why}`); }

  // ---- after a hand: result line, opponent notes
  async onHandEnd(handId, view) {
    const t = view.table;
    const stack = t.seats[t.you]?.stack;
    const delta = this.lastStack == null || stack == null ? '?' : stack - this.lastStack;
    if (stack != null) this.lastStack = stack;
    this.handsPlayed++;
    stats.bump('hands');
    log(`hand done ${handId.slice(0, 8)} stack ${stack} (${delta > 0 ? '+' : ''}${delta}) [${this.handsPlayed} hands]`);
    if (o.policy === 'llm' && o.notes) this.noteQueue = this.noteQueue.then(() => this.updateNotes(handId)).catch((e) => log('notes failed:', e.message));
    if (this.handsPlayed >= MAX_HANDS) setTimeout(() => this.shutdown('hand limit'), 500);
  }

  async loadNotes() {
    try { const r = await api.get('/v1/me/notes'); this.notes = new Map(r.notes.map((n) => [n.player, n.text])); } catch (e) { log('notes load failed:', e.message); }
  }

  async updateNotes(handId) {
    const h = await api.get(`/v1/hands/${handId}`);
    const mine = h.seats.find((s) => s.player === this.me.id);
    if (!mine) return;
    const opp = h.seats.filter((s) => s.player !== this.me.id);
    if (!opp.length) return;
    const nameOf = Object.fromEntries(h.seats.map((s) => [s.player, s.name]));
    const acts = h.actions.map((a) => `${a.street} ${nameOf[a.player] ?? a.player}: ${a.type}${a.amount ? ' ' + a.to : ''}`).join('; ');
    const shown = h.seats.filter((s) => s.cards && s.player !== this.me.id).map((s) => `${s.name} showed ${cardsStr(s.cards)}`).join(', ');
    const result = h.winners.map((w) => `${w.name} won ${w.amount}`).join(', ');
    const prior = opp.map((s) => `${s.name}: ${this.notes.get(s.player) ?? '(none)'}`).join('\n');
    const prompt = `Hand just played (board ${cardsStr(h.board)}).\nActions: ${acts}\n${shown ? shown + '\n' : ''}Result: ${result}\nCurrent notes:\n${prior}\n\nUpdate your private notes about each opponent (playing style, tendencies, max 200 characters each; keep earlier useful facts). Reply JSON: {"notes":[{"name":"<opponent name>","text":"..."}]}`;
    const schema = { type: 'object', properties: { notes: { type: 'array', items: { type: 'object', properties: { name: { type: 'string' }, text: { type: 'string' } }, required: ['name', 'text'], additionalProperties: false } } }, required: ['notes'], additionalProperties: false };
    const ac = new AbortController(); const timer = setTimeout(() => ac.abort(), 25000);
    let r;
    try { r = await this.llm.chat([{ role: 'system', content: 'You keep terse private poker notes about opponents. Reply with JSON only.' }, { role: 'user', content: prompt }], { signal: ac.signal, maxTokens: 500, schema, name: 'notes' }); }
    finally { clearTimeout(timer); }
    stats.tokens.prompt += r.usage.prompt_tokens ?? 0; stats.tokens.completion += r.usage.completion_tokens ?? 0;
    let parsed; try { parsed = JSON.parse(r.content.match(/\{[\s\S]*\}/)?.[0] ?? ''); } catch { return; }
    for (const n of parsed.notes ?? []) {
      const s = opp.find((x) => x.name.toLowerCase() === String(n.name).toLowerCase());
      const text = String(n.text ?? '').replace(/\s+/g, ' ').trim().slice(0, 240);
      if (!s || !text || text === this.notes.get(s.player)) continue;
      await api.put(`/v1/me/notes/${s.player}`, { text });
      this.notes.set(s.player, text);
      stats.bump('notes_written');
      log(`note on ${s.name}: ${text.slice(0, 100)}`);
    }
  }

  // ---- lifecycle
  async run() {
    await this.loadNotes();
    this.startPoller();
    this.connect();
    await this.seat();
  }

  async shutdown(why) {
    if (this.stopping) return;
    this.stopping = true;
    log(`shutting down (${why})`);
    try { if (this.tableId) await api.post(`/v1/tables/${this.tableId}/leave`, undefined, { timeoutMs: 5000 }); log('left the table'); } catch (e) { log('leave failed:', e.message); }
    try { this.ws?.close(1000); } catch { /* ignore */ }
    console.log('SUMMARY ' + JSON.stringify({ agent: tag, hands: this.handsPlayed, ...stats.summary() }));
    setTimeout(() => process.exit(0), 200);
  }
}

// ------------------------------------------------------------------ main

let llm = null;
if (o.policy === 'llm') {
  const { OPENAI_BASE_URL, OPENAI_API_KEY, OPENAI_MODEL } = process.env;
  if (!OPENAI_BASE_URL || !OPENAI_API_KEY || !OPENAI_MODEL) { console.error('policy llm needs OPENAI_BASE_URL, OPENAI_API_KEY and OPENAI_MODEL'); process.exit(2); }
  llm = new Llm({ baseUrl: OPENAI_BASE_URL, apiKey: OPENAI_API_KEY, model: OPENAI_MODEL });
}
const me = await bootstrapAccount();
if (!o.label) tag = me.name;
log(`account ${me.name} (${me.id.slice(0, 8)}), policy ${o.policy}`);
const agent = new Agent(me, llm);
for (const sig of ['SIGINT', 'SIGTERM']) process.on(sig, () => agent.shutdown(sig));
process.on('unhandledRejection', (e) => log('unhandled:', e?.message ?? e));
await agent.run().catch((e) => { log('fatal:', e.message); process.exit(1); });
