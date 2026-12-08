// Counters and latency percentiles for the run summary.
export class Stats {
  constructor() { this.counts = new Map(); this.lat = { decision: [], llm: [] }; this.fallbacks = []; this.invalid = []; this.tokens = { prompt: 0, completion: 0 }; }
  bump(k, n = 1) { this.counts.set(k, (this.counts.get(k) ?? 0) + n); }
  latency(kind, ms) { this.lat[kind].push(ms); }
  static pct(arr, p) { if (!arr.length) return null; const s = [...arr].sort((a, b) => a - b); return s[Math.min(s.length - 1, Math.ceil((p / 100) * s.length) - 1)]; }
  summary() {
    const lat = (a) => ({ n: a.length, p50: Stats.pct(a, 50), p95: Stats.pct(a, 95), max: a.length ? Math.max(...a) : null });
    const reasons = {};
    for (const r of this.fallbacks) reasons[r] = (reasons[r] ?? 0) + 1;
    return {
      decision_ms: lat(this.lat.decision), llm_ms: lat(this.lat.llm),
      fallbacks: this.fallbacks.length, fallback_reasons: reasons,
      invalid_llm_moves: this.invalid.length, invalid_reasons: this.invalid.slice(0, 20),
      tokens: this.tokens, counters: Object.fromEntries(this.counts),
    };
  }
}
