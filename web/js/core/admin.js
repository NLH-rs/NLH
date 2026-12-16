// Operator credentials are passed explicitly and never become a player session.
import { get } from './api.js';

export const WITHDRAWAL_STATUSES = ['pending', 'signed', 'broadcast', 'confirmed', 'failed', 'cancelled'];
export const DEPOSIT_STATUSES = ['rejected', 'credited'];
export const ADMIN_LIST_LIMIT = 50;

export const SERIES_PERIODS = { 7: '7d', 30: '30d', 0: 'all' };

export function readAdmin(resource, token, { status, since, period } = {}) {
  if (typeof token !== 'string' || !token.trim()) throw new TypeError('Admin bearer required');
  // The API's omitted deposit status means "rejected", not "all".
  if (resource === 'deposits' && !status) {
    return Promise.all(DEPOSIT_STATUSES.map((status) => readAdmin('deposits', token, { status })))
      .then((lists) => lists.flat().sort((a, b) => b.created_at - a.created_at).slice(0, ADMIN_LIST_LIMIT));
  }
  const query = new URLSearchParams();
  switch (resource) {
    case 'treasury':
      break;
    case 'revenue':
      if (since != null) query.set('since', since);
      break;
    case 'series':
      query.set('period', period ?? SERIES_PERIODS[7]);
      break;
    case 'deposits':
    case 'withdrawals':
      query.set('limit', ADMIN_LIST_LIMIT);
      if (status) query.set('status', status);
      break;
    default:
      throw new TypeError('Unknown admin resource');
  }
  return get(`/v1/admin/${resource}${query.size ? `?${query}` : ''}`, { auth: false, bearer: token });
}

/** Historic ledger assets can outlive their configuration. Never guess their kind. */
export function adminMode(asset) {
  if (asset?.kind === 'play') return 'play';
  if (asset?.kind === 'native' || asset?.kind === 'erc20') return 'real';
  return 'unknown';
}

/** Per-asset charts use a common scale within each chart, not across assets. */
export function chartWidths(amounts) {
  const values = amounts.map((amount) => BigInt(amount));
  const max = values.reduce((highest, value) => value > highest ? value : highest, 0n);
  return values.map((value) => max === 0n ? 0 : Number(value * 1_000_000n / max) / 10_000);
}

// ---- Dashboard arithmetic -------------------------------------------------
// `GET /v1/admin/series` buckets revenue, deposits, withdrawals and player
// counts on the server. Amounts are decimal strings; they become BigInt here.

export const DAY = 86_400_000;

const amounts = ({ total, previous, buckets }) => ({
  total: BigInt(total),
  previous: previous == null ? null : BigInt(previous),
  buckets: buckets.map((amount) => BigInt(amount)),
});

/** Bucket boundaries `[start, end)` of a series report, oldest first. */
export function bucketRanges({ from, bucket_ms: step, players }) {
  return Array.from({ length: players.new.buckets.length }, (_, k) => ({ start: from + k * step, end: from + (k + 1) * step }));
}

/** One asset's exact series (zeros when the report has no row for it), or null without a report. */
export function assetSeries(report, id) {
  if (!report) return null;
  const row = report.assets.find((entry) => entry.asset === id);
  const zero = { total: '0', previous: report.previous_from === report.from ? null : '0', buckets: report.players.new.buckets.map(() => '0') };
  return {
    revenue: amounts(row?.revenue ?? zero),
    deposits: amounts(row?.deposits ?? zero),
    withdrawals: amounts(row?.withdrawals ?? zero),
    kinds: { rake: BigInt(row?.rake ?? 0), tournament_fee: BigInt(row?.tournament_fee ?? 0), withdrawal_fee: BigInt(row?.withdrawal_fee ?? 0) },
  };
}

/** Player counts of a series report (numbers; `previous` is null without a baseline). */
export const playerSeries = (report) => report && {
  registered: report.players.registered,
  new: report.players.new,
  active: report.players.active,
};

/** Change from `previous` to `current` as a fraction (0.25 = +25%); null when there is no (or a zero) baseline. */
export function relativeChange(current, previous) {
  if (previous == null) return null;
  const before = BigInt(previous);
  if (before === 0n) return null;
  return Number((BigInt(current) - before) * 10_000n / before) / 10_000;
}

/** Whole-number axis ticks from 0 up to a "nice" top that is at least `max`. */
export function niceTicks(max, count = 4) {
  const top = Math.max(1, Math.ceil(Number(max)));
  const rough = top / count;
  const base = 10 ** Math.floor(Math.log10(rough));
  const step = Math.max(1, ([1, 2, 5, 10].find((m) => m * base >= rough) ?? 10) * base);
  const ticks = [];
  for (let value = 0; value < top + step; value += step) {
    ticks.push(value);
    if (value >= top) break;
  }
  return ticks;
}

/** Points of a polyline in a `width` x `height` box, scaled to the largest value. */
export function sparkPoints(values, width, height, pad = 2) {
  const nums = values.map(Number);
  const max = Math.max(1, ...nums);
  const step = nums.length > 1 ? (width - 2 * pad) / (nums.length - 1) : 0;
  return nums.map((value, i) => [
    Math.round((pad + i * step) * 100) / 100,
    Math.round((height - pad - (value / max) * (height - 2 * pad)) * 100) / 100,
  ]);
}
