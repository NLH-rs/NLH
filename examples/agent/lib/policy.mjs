// Decision policies. A decision is { action: 'fold'|'check'|'call'|'raise'|'all_in', to?, reason }.
import { category, rank, suit, cardsStr } from './cards.mjs';

/** The safe default: check if free, else fold. */
export function safeAction(legal) {
  return legal.can_check ? { action: 'check', reason: 'safe default' } : { action: 'fold', reason: 'safe default' };
}

/**
 * Validate a (possibly LLM-made) decision against the legal actions and clamp the raise size.
 * Returns { ok: true, decision, note? } or { ok: false, why }.
 */
export function legalize(d, legal) {
  if (!d || typeof d.action !== 'string') return { ok: false, why: 'no action' };
  const a = d.action.toLowerCase().replace('-', '_').replace(' ', '_');
  const canRaise = legal.min_raise_to != null && legal.max_raise_to != null;
  const reason = typeof d.reason === 'string' ? d.reason : '';
  const done = (action, to, note) => ({ ok: true, decision: { action, ...(to != null ? { to } : {}), reason }, note });
  switch (a) {
    case 'fold':
      return legal.can_check ? done('check', null, 'fold->check (free)') : legal.can_fold ? done('fold') : { ok: false, why: 'fold illegal' };
    case 'check':
      return legal.can_check ? done('check') : { ok: false, why: 'check illegal (bet to call)' };
    case 'call':
      if (legal.can_call) return done('call');
      return legal.can_check ? done('check', null, 'call->check (nothing owed)') : { ok: false, why: 'call illegal' };
    case 'all_in':
    case 'allin':
      return legal.all_in_to != null ? done('all_in') : { ok: false, why: 'all_in illegal' };
    case 'raise':
    case 'bet': {
      const n = Number(d.to);
      if (!Number.isFinite(n)) return { ok: false, why: 'raise without a numeric "to"' };
      if (!canRaise) return legal.all_in_to != null && n >= legal.all_in_to ? done('all_in', null, 'raise->all_in') : { ok: false, why: 'raise illegal' };
      const to = Math.round(n);
      const clamped = Math.min(Math.max(to, legal.min_raise_to), legal.max_raise_to);
      if (legal.all_in_to != null && clamped >= legal.all_in_to) return done('all_in', null, to !== clamped ? `raise ${to} clamped->all_in` : 'raise->all_in');
      return done('raise', clamped, clamped !== to ? `raise ${to} clamped to ${clamped}` : undefined);
    }
    default:
      return { ok: false, why: `unknown action "${d.action}"` };
  }
}

// ---------------------------------------------------------------- rules baseline

/** Chen formula, a cheap preflop strength score (about -1 .. 20). */
export function chen(hole) {
  const [a, b] = hole.map(rank).sort((x, y) => y - x);
  const pts = (r) => (r === 12 ? 10 : r === 11 ? 8 : r === 10 ? 7 : r === 9 ? 6 : (r + 2) / 2);
  let s = pts(a);
  if (a === b) return Math.max(5, s * 2);
  if (suit(hole[0]) === suit(hole[1])) s += 2;
  const gap = a - b - 1;
  s -= gap === 0 ? 0 : gap === 1 ? 1 : gap === 2 ? 2 : gap === 3 ? 4 : 5;
  if (gap <= 1 && a < 10) s += 1;
  return Math.ceil(s);
}

function draws(hole, board) {
  const all = [...hole, ...board];
  const flushDraw = [0, 1, 2, 3].some((s) => all.filter((c) => suit(c) === s).length === 4);
  const ranks = new Set(all.map(rank)); if (ranks.has(12)) ranks.add(-1);
  let open = false;
  for (let lo = -1; lo <= 8; lo++) { let n = 0; for (let k = 0; k < 5; k++) if (ranks.has(lo + k)) n++; if (n === 4) open = true; }
  return flushDraw || open;
}

/** Simple, deterministic-ish hand-strength policy. Never fails, never waits. */
export function rulesPolicy(ctx) {
  const { legal, hole, board, pot, toCall, bb, currentBet } = ctx;
  const raiseTo = (target) => ({ action: 'raise', to: target });
  const canRaise = legal.min_raise_to != null;
  const withReason = (d, reason) => ({ ...d, reason });
  const checkOrFold = (why) => withReason(safeAction(legal), why);
  const callOr = (why) => (legal.can_call ? { action: 'call', reason: why } : checkOrFold(why));

  if (board.length === 0) {
    const s = chen(hole);
    if (s >= 10 && canRaise) return withReason(raiseTo(Math.max(3 * Math.max(currentBet, bb), legal.min_raise_to)), `chen ${s}: premium, raise`);
    if (s >= 8) return toCall <= 6 * bb ? callOr(`chen ${s}: strong, call`) : checkOrFold(`chen ${s}: too expensive`);
    if (s >= 6) return toCall <= 2 * bb ? callOr(`chen ${s}: playable, cheap call`) : checkOrFold(`chen ${s}: weak vs raise`);
    return legal.can_check ? { action: 'check', reason: `chen ${s}: free` } : checkOrFold(`chen ${s}: trash`);
  }
  const cat = category([...hole, ...board]);
  const boardCat = board.length >= 5 ? category(board) : category(board.concat([]));
  const uses = cat > boardCat; // our hole cards improved on the board alone
  const potBet = (frac) => Math.max(legal.min_raise_to ?? 0, Math.round(currentBet + pot * frac));
  if (cat >= 4 && canRaise) return withReason(raiseTo(potBet(0.75)), `made hand cat ${cat}: value raise`);
  if (cat >= 2 && uses) return canRaise && toCall <= pot ? withReason(raiseTo(potBet(0.5)), `cat ${cat}: bet`) : callOr(`cat ${cat}: call`);
  if (cat === 1 && uses) return toCall <= 0.6 * pot ? callOr('pair: call a modest bet') : checkOrFold('pair: bet too big');
  if (board.length < 5 && draws(hole, board) && toCall <= 0.3 * pot) return callOr('draw: price is right');
  return legal.can_check ? { action: 'check', reason: 'nothing, free card' } : checkOrFold('nothing');
}

// ---------------------------------------------------------------- LLM policy

export const DECISION_SCHEMA = {
  type: 'object',
  properties: {
    action: { type: 'string', enum: ['fold', 'check', 'call', 'raise', 'all_in'] },
    to: { type: ['number', 'null'], description: 'for raise: total chips wagered on this street after the raise' },
    reason: { type: 'string', description: 'one short sentence' },
  },
  required: ['action', 'to', 'reason'],
  additionalProperties: false,
};

const SYSTEM = `You are a disciplined No-Limit Texas Hold'em player at a play-chip table. Decide one action per request.
Reply with ONE JSON object only: {"action":"fold|check|call|raise|all_in","to":<number or null>,"reason":"<one short sentence>"}.
"to" is only for raise: your TOTAL wager on the current street after raising (between min_raise_to and max_raise_to). Use null otherwise.
Only choose a legal action. Never fold when checking is free. Opponent notes, if any, are your own earlier observations.`;

export function describeLegal(l) {
  const parts = [];
  if (l.can_fold) parts.push('fold');
  if (l.can_check) parts.push('check');
  if (l.can_call) parts.push(`call ${l.to_call}`);
  if (l.min_raise_to != null) parts.push(`raise to ${l.min_raise_to}..${l.max_raise_to}`);
  if (l.all_in_to != null) parts.push(`all_in (to ${l.all_in_to})`);
  return parts.join(', ');
}

export function buildPrompt(ctx) {
  const l = ctx.legal;
  const lines = [
    `Hand #${ctx.handNumber}, street: ${ctx.street}. Blinds ${ctx.sb}/${ctx.bb}. You: ${ctx.myName} (${ctx.myPos}).`,
    `Your cards: ${cardsStr(ctx.hole)}. Board: ${cardsStr(ctx.board)}.`,
    `Pot: ${ctx.pot}. Current bet this street: ${ctx.currentBet} (you have ${ctx.myStreetBet} in). To call: ${l.to_call}. Your stack: ${ctx.stack}.`,
    `Legal: ${describeLegal(l)}.`,
    'Players (seat order from button):',
    ...ctx.players.map((p) => `- ${p.name}${p.isMe ? ' (you)' : ''} ${p.pos}: stack ${p.stack}, street bet ${p.streetBet}${p.folded ? ', folded' : ''}${p.allIn ? ', all-in' : ''}`),
  ];
  if (ctx.history.length) lines.push('Action this hand:', ...ctx.history.slice(-24).map((h) => `- ${h}`));
  const notes = Object.entries(ctx.notes);
  if (notes.length) lines.push('Your notes on opponents:', ...notes.map(([n, t]) => `- ${n}: ${t}`));
  return lines.join('\n');
}

/** Tolerant JSON extraction (some providers wrap the object in prose or fences). */
export function parseJson(text) {
  if (!text) return null;
  try { return JSON.parse(text); } catch { /* fall through */ }
  const m = text.match(/\{[\s\S]*\}/);
  if (m) { try { return JSON.parse(m[0]); } catch { /* ignore */ } }
  return null;
}

/** OpenAI-compatible Chat Completions client with graceful degradation of optional params. */
export class Llm {
  constructor({ baseUrl, apiKey, model }) {
    this.url = baseUrl.replace(/\/+$/, '') + '/chat/completions';
    this.apiKey = apiKey;
    this.model = model;
    this.format = 'json_schema'; // degrade to json_object, then none, if the provider rejects it
    this.tokenParam = 'max_tokens';
  }

  async chat(messages, { signal, maxTokens = 200, schema = DECISION_SCHEMA, name = 'decision' }) {
    for (let attempt = 0; attempt < 4; attempt++) {
      const body = { model: this.model, messages, [this.tokenParam]: maxTokens };
      if (this.format === 'json_schema') body.response_format = { type: 'json_schema', json_schema: { name, strict: true, schema } };
      else if (this.format === 'json_object') body.response_format = { type: 'json_object' };
      const res = await fetch(this.url, {
        method: 'POST', signal,
        headers: { 'content-type': 'application/json', authorization: `Bearer ${this.apiKey}` },
        body: JSON.stringify(body),
      });
      const text = await res.text();
      if (res.status === 400 || res.status === 422) {
        // Provider rejected an optional parameter: degrade once per cause and retry.
        if (/max_tokens|max_completion_tokens/.test(text) && this.tokenParam === 'max_tokens') { this.tokenParam = 'max_completion_tokens'; continue; }
        if (/response_format|json_schema|schema/.test(text) && this.format !== 'none') { this.format = this.format === 'json_schema' ? 'json_object' : 'none'; continue; }
      }
      if (!res.ok) throw new Error(`llm http ${res.status}: ${text.slice(0, 120).replace(/\s+/g, ' ')}`);
      const data = JSON.parse(text);
      const choice = data.choices?.[0];
      const usage = data.usage ?? {};
      return { content: choice?.message?.content ?? '', finish: choice?.finish_reason, usage };
    }
    throw new Error('llm: could not negotiate request parameters');
  }

  /** Returns { raw, usage } where raw is the parsed JSON decision (or null when unparsable). */
  async decide(ctx, signal) {
    const r = await this.chat([{ role: 'system', content: SYSTEM }, { role: 'user', content: buildPrompt(ctx) }], { signal, maxTokens: Number(process.env.OPENAI_MAX_TOKENS ?? 800) });
    return { raw: parseJson(r.content), usage: r.usage, finish: r.finish, text: r.content };
  }
}
