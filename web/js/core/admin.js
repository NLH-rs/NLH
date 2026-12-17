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

// ---- Open withdrawals ------------------------------------------------------

export const OPEN_WITHDRAWALS = ['pending', 'signed', 'broadcast'];

/**
 * Every withdrawal that still needs the operator's attention, oldest first,
 * read per status (the feed filter must not hide them). Lists hold the newest
 * rows, so a full list may be missing older ones: `truncated` says so.
 */
export async function readOpenWithdrawals(token) {
  const lists = await Promise.all(OPEN_WITHDRAWALS.map((status) => readAdmin('withdrawals', token, { status })));
  return {
    rows: lists.flat().sort((a, b) => a.created_at - b.created_at),
    truncated: lists.some((list) => list.length >= ADMIN_LIST_LIMIT),
  };
}

// ---- All-assets aggregation ------------------------------------------------
// Real-money assets have different units, so they are added up in a common
// value: micro-USD (10^-6 USD) from the asset's `usd_price`. Play chips are
// already one unit. Everything is BigInt; the only float, the price quote, is
// turned into an exact fixed-point integer first. An asset without a usable
// price is left out (never guessed) and reported as excluded.

const PRICE_DIGITS = 12;
const USD_DIGITS = 6;

/** `usd_price` as an integer of 10^-12 USD per whole token, or null when absent, stale or absurd. */
function priceFixed(price) {
  if (typeof price !== 'number' || !Number.isFinite(price) || price <= 0 || price >= 1e15) return null;
  const scaled = BigInt(price.toFixed(PRICE_DIGITS).replace('.', ''));
  return scaled > 0n ? scaled : null;
}

/** Chips of an on-chain asset in micro-USD (rounded down), or null without a price. */
export function usdMicro(chips, asset) {
  const price = asset?.unit == null || asset.decimals == null ? null : priceFixed(asset.usd_price);
  if (price === null) return null;
  return BigInt(chips) * BigInt(asset.unit) * price / 10n ** BigInt(asset.decimals + PRICE_DIGITS - USD_DIGITS);
}

/** Chips in the common unit of their mode: chips for play assets, micro-USD for priced on-chain ones, else null. */
export const commonValue = (asset, chips) => (asset?.kind === 'play' ? BigInt(chips) : usdMicro(chips, asset));

/** Splits asset ids into those that can be added up and those that cannot (no price, unknown asset). */
export function splitAssets(ids, assetOf) {
  const included = [];
  const excluded = [];
  for (const id of ids) (commonValue(assetOf(id), 0n) === null ? excluded : included).push(id);
  return { included, excluded };
}

/** Compare the same assets on both sides. An unreadable balance is not zero. */
export function walletComparison({ row, rows, agg, included, tr }, fields, assetOf) {
  const balances = tr.hot_wallet?.balances ?? {};
  const scope = agg ? rows.filter(({ asset }) => included.includes(asset)) : [row];
  const unreadable = [];
  let wallet = 0n;
  let owed = 0n;
  for (const entry of scope) {
    const chips = balances[entry.asset]?.chips;
    if (chips == null) {
      unreadable.push(entry.asset);
      continue;
    }
    const value = (amount) => agg ? commonValue(assetOf(entry.asset), amount) : BigInt(amount);
    wallet += value(chips);
    owed += fields.reduce((total, field) => total + value(entry[field] ?? 0), 0n);
  }
  return { wallet, owed, unreadable, available: scope.length > unreadable.length };
}

/** The largest contributors, as `[{ asset, value, share }]` (share 0..100, one decimal), plus what the rest add up to. */
export function topParts(parts, count = 3) {
  const items = parts.filter(({ value }) => value > 0n).sort((a, b) => (a.value < b.value ? 1 : a.value > b.value ? -1 : 0));
  const total = items.reduce((all, { value }) => all + value, 0n);
  const share = (value) => (total === 0n ? 0 : Number(value * 1000n / total) / 10);
  const top = items.slice(0, count).map(({ asset, value }) => ({ asset, value, share: share(value) }));
  const rest = items.slice(count).reduce((all, { value }) => all + value, 0n);
  return { top, rest: { value: rest, share: share(rest), count: Math.max(0, items.length - count) }, total };
}

/** Sum of treasury `fields` over `ids` in the common unit, with each asset's part. Assets without a value are skipped. */
export function sumRows(rows, fields, assetOf) {
  const parts = [];
  for (const row of rows) {
    const asset = assetOf(row.asset);
    if (commonValue(asset, 0n) === null) continue;
    parts.push({ asset: row.asset, value: fields.reduce((all, field) => all + commonValue(asset, row[field] ?? 0), 0n) });
  }
  return { total: parts.reduce((all, { value }) => all + value, 0n), parts };
}

/**
 * The series report of several assets as one, in the common unit. Same shape
 * as `assetSeries` (revenue, deposits, withdrawals, kinds) plus `parts`, each
 * asset's period total per flow, and the ids that were `included` or `excluded`.
 */
export function aggregateSeries(report, ids, assetOf) {
  if (!report) return null;
  const { included, excluded } = splitAssets(ids, assetOf);
  const baseline = report.previous_from !== report.from;
  const blank = () => ({ total: 0n, previous: baseline ? 0n : null, buckets: report.players.new.buckets.map(() => 0n) });
  const result = { revenue: blank(), deposits: blank(), withdrawals: blank(), kinds: { rake: 0n, tournament_fee: 0n, withdrawal_fee: 0n } };
  const parts = { revenue: [], deposits: [], withdrawals: [] };
  for (const id of included) {
    const asset = assetOf(id);
    const own = assetSeries(report, id);
    for (const flow of Object.keys(parts)) {
      const into = result[flow];
      const from = own[flow];
      into.total += commonValue(asset, from.total);
      if (into.previous !== null) into.previous = from.previous === null ? null : into.previous + commonValue(asset, from.previous);
      from.buckets.forEach((amount, i) => { into.buckets[i] += commonValue(asset, amount); });
      parts[flow].push({ asset: id, value: commonValue(asset, from.total) });
    }
    for (const kind of Object.keys(result.kinds)) result.kinds[kind] += commonValue(asset, own.kinds[kind]);
  }
  return { ...result, parts, included, excluded };
}

/** Deposits minus withdrawals of a (possibly aggregated) series: total, previous period and buckets. */
export function netFlow({ deposits, withdrawals }) {
  return {
    total: deposits.total - withdrawals.total,
    previous: deposits.previous === null || withdrawals.previous === null ? null : deposits.previous - withdrawals.previous,
    buckets: deposits.buckets.map((amount, i) => amount - withdrawals.buckets[i]),
  };
}

/** Signed relative change of two possibly negative BigInts (fraction of |previous|), null without a baseline. */
export function signedChange(current, previous) {
  if (previous === null || previous === undefined || previous === 0n) return null;
  const base = previous < 0n ? -previous : previous;
  return Number((current - previous) * 10_000n / base) / 10_000;
}

// ---- Health ----------------------------------------------------------------

/**
 * What needs the operator's attention, from the treasury report, the open
 * withdrawals and the series report (any may be missing). Plain data: the
 * screen words it. `assetOf(id)` is the configured asset or null.
 */
export function healthReport({ treasury, open, report, assetOf }) {
  const rows = treasury?.assets ?? [];
  const wallet = treasury?.hot_wallet ?? null;
  const holds = (row) => BigInt(row.holds ?? 0);
  const failing = rows.filter((row) => !row.invariant_ok).map((row) => row.asset);
  const short = [];
  const unreadable = [];
  const gas = new Map();
  for (const row of rows) {
    const balance = wallet?.balances?.[row.asset];
    if (!balance) continue;
    if (balance.chips == null) unreadable.push(row.asset);
    else if (BigInt(balance.chips) < holds(row)) short.push({ asset: row.asset, wallet: BigInt(balance.chips), holds: holds(row) });
  }
  for (const [id, balance] of Object.entries(wallet?.balances ?? {})) {
    const asset = assetOf(id);
    if (asset?.kind !== 'native' || gas.has(asset.chain_id)) continue;
    if (balance.base_units == null || BigInt(balance.base_units) === 0n) gas.set(asset.chain_id, { chainId: asset.chain_id, chain: asset.chain, asset: id });
  }
  const held = rows.some((row) => holds(row) > 0n);
  return {
    ledger: { ok: Boolean(treasury) && treasury.invariant_ok !== false && !failing.length, failing },
    coverage: { short, unreadable, noWallet: Boolean(treasury) && !wallet && held, hasWallet: Boolean(wallet) },
    gas: [...gas.values()],
    withdrawals: {
      open: rows.reduce((all, row) => all + row.open_withdrawals, 0),
      assets: rows.filter((row) => row.open_withdrawals > 0).map((row) => row.asset),
      oldest: open?.rows.length ? open.rows[0].created_at : null,
      oldestStatus: open?.rows.length ? open.rows[0].status : null,
      truncated: Boolean(open?.truncated),
    },
    rejected: {
      count: rows.reduce((all, row) => all + row.rejected_deposits, 0),
      assets: rows.filter((row) => row.rejected_deposits > 0).map((row) => row.asset),
    },
    games: { tables: treasury?.games?.tables ?? 0, tournaments: treasury?.games?.tournaments ?? 0 },
    players: report ? { registered: report.players.registered, active: report.players.active.total } : null,
  };
}
