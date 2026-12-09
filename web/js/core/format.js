// Numbers, money and assets. Chips are integers. Token amounts are exact
// (chips * unit / 10^decimals in BigInt), never floating point.

const intFormat = new Intl.NumberFormat('en-US');
const compactFormat = new Intl.NumberFormat('en-US', { notation: 'compact', maximumSignificantDigits: 3 });

export const fmtInt = (n) => intFormat.format(BigInt(n));

/** 1,965, 12.4K, 125K, 1.25M: three significant digits, for tight places (seat stacks, tiles). Below 10,000 it is exact. */
export const fmtCompact = (n) => (Math.abs(n) < 10000 ? fmtInt(n) : compactFormat.format(n));

export const plural = (n, one, many = `${one}s`) => `${fmtInt(n)} ${n === 1 ? one : many}`;

/**
 * A token amount to about three significant digits for tight places:
 * "0.00019654" -> "0.000196", "1.23456" -> "1.23", "12.3456" -> "12.3",
 * "1,234.5" -> "1,234", "1,250,000" -> "1.25M". Truncated, never rounded up,
 * so it never overstates; the exact amount belongs in a title or label.
 */
export function compactDecimal(text) {
  const [whole, fraction = ''] = String(text).split('.');
  const digits = whole.replaceAll(',', '');
  if (digits.length > 4) return compactFormat.format(Number(digits));
  const lead = digits === '0' ? fraction.length - fraction.replace(/^0+/, '').length : 0;
  const keep = digits === '0' ? lead + 3 : Math.max(0, 3 - digits.length);
  const kept = fraction.slice(0, keep).replace(/0+$/, '');
  return kept ? `${whole}.${kept}` : whole;
}

export function decimalString(units, decimals) {
  const value = BigInt(units);
  const digits = (value < 0n ? -value : value).toString().padStart(decimals + 1, '0');
  const whole = digits.slice(0, digits.length - decimals);
  const fraction = digits.slice(digits.length - decimals).replace(/0+$/, '');
  return `${value < 0n ? '-' : ''}${intFormat.format(BigInt(whole))}${fraction ? `.${fraction}` : ''}`;
}

export const isOnchain = (asset) => asset?.unit != null;

/** Exact token amount of `chips` ("0.00002"), or null for play assets. */
export function tokenAmount(chips, asset) {
  if (!isOnchain(asset)) return null;
  return decimalString(BigInt(chips) * BigInt(asset.unit), asset.decimals);
}

/** Decimal text of a base-unit string (deposit and withdrawal `amount`). */
export const baseAmount = (base, asset) => decimalString(BigInt(base), asset?.decimals ?? 0);

/** Chips for a decimal token amount typed by the user, or null if not exact. */
export function chipsFromToken(text, asset) {
  const match = /^\s*(\d*)(?:\.(\d*))?\s*$/.exec(text ?? '');
  if (!match || (!match[1] && !match[2]) || !isOnchain(asset)) return null;
  const fraction = (match[2] ?? '').padEnd(asset.decimals, '0');
  if (fraction.length > asset.decimals) return null;
  const base = BigInt(match[1] || '0') * 10n ** BigInt(asset.decimals) + BigInt(fraction || '0');
  const unit = BigInt(asset.unit);
  if (base % unit !== 0n) return null;
  const chips = base / unit;
  return chips <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(chips) : null;
}

/**
 * An amount for display. `mode`: 'chips', 'coin' (token units when the asset
 * is on chain) or 'bb' (big blinds when `bigBlind` is known).
 */
export function money(chips, asset, { mode = 'chips', bigBlind = 0, compact = false } = {}) {
  if (mode === 'bb' && bigBlind > 0) {
    const bb = chips / bigBlind;
    if (compact && bb >= 10000) return `${fmtCompact(Math.round(bb))} BB`;
    return `${bb >= 100 ? Math.round(bb) : Math.round(bb * 10) / 10} BB`;
  }
  if (mode === 'coin' && isOnchain(asset)) {
    const amount = tokenAmount(chips, asset);
    return `${compact ? compactDecimal(amount) : amount} ${asset.symbol}`;
  }
  return compact ? fmtCompact(chips) : fmtInt(chips);
}

/** Formats both units, for example "2,000 chips (0.000002 ETH)". */
export function amountLine(chips, asset) {
  const token = tokenAmount(chips, asset);
  return token === null ? `${fmtInt(chips)} chips` : `${fmtInt(chips)} chips (${token} ${asset.symbol})`;
}

export const PLAY_NETWORK = 'Play money';
export const networkOf = (asset) => asset?.chain ?? PLAY_NETWORK;

export function assetLabel(asset) {
  if (!asset) return '';
  return asset.chain ? `${asset.symbol} (${asset.chain})` : asset.symbol;
}

/** Lower-case text a search box matches against. */
export const assetSearchText = (asset) =>
  `${asset.symbol} ${asset.id} ${networkOf(asset)} ${asset.contract ?? ''}`.toLowerCase();

const EXPLORERS = {
  1: 'https://etherscan.io',
  10: 'https://optimistic.etherscan.io',
  56: 'https://bscscan.com',
  137: 'https://polygonscan.com',
  324: 'https://explorer.zksync.io',
  8453: 'https://basescan.org',
  42161: 'https://arbiscan.io',
  43114: 'https://snowtrace.io',
  59144: 'https://lineascan.build',
  534352: 'https://scrollscan.com',
  11155111: 'https://sepolia.etherscan.io',
};

export function txUrl(chainId, hash) {
  const base = EXPLORERS[chainId];
  return base && hash ? `${base}/tx/${hash}` : null;
}

export const shorten = (value, head = 6, tail = 4) =>
  value && value.length > head + tail + 3 ? `${value.slice(0, head)}...${value.slice(-tail)}` : value ?? '';

const dateTime = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
const monthDayTime = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const timeOnly = new Intl.DateTimeFormat(undefined, { timeStyle: 'short' });
/** A full date and time: "Dec 8, 2026, 3:59 AM". */
export const fmtDateTime = (ms) => dateTime.format(new Date(ms));
/** A short date for lists: "Today, 3:59 AM", "Dec 8, 3:59 AM", the year only when it is not this one. */
export function fmtWhen(ms, now = Date.now()) {
  const date = new Date(ms);
  const today = new Date(now);
  if (date.toDateString() === today.toDateString()) return `Today, ${timeOnly.format(date)}`;
  return date.getFullYear() === today.getFullYear() ? monthDayTime.format(date) : dateTime.format(date);
}
export const fmtTime = (ms) => timeOnly.format(new Date(ms));
const monthYear = new Intl.DateTimeFormat(undefined, { month: 'short', year: 'numeric' });
/** A month and year: "Dec 2026". */
export const fmtMonth = (ms) => monthYear.format(new Date(ms));

/** "1:05", "12:00", "1:02:03". */
export function fmtClock(seconds) {
  const total = Math.max(0, Math.ceil(seconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const sec = String(total % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${sec}` : `${m}:${sec}`;
}

/** "2 min", "1 h 5 min", "45 s". */
export function fmtSpan(seconds) {
  const s = Math.max(0, Math.round(seconds));
  if (s < 60) return `${s} s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min`;
  return `${Math.floor(m / 60)} h${m % 60 ? ` ${m % 60} min` : ''}`;
}

/** Stable hue (0..359) for avatars and token marks. */
export function hue(text) {
  let x = 2166136261;
  for (const ch of String(text)) x = Math.imul(x ^ ch.codePointAt(0), 16777619);
  return (x >>> 0) % 360;
}

const relative = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });
/** "in 23 hours", "5 minutes ago": a time relative to `now`, in the largest fitting unit. */
export function fmtRelative(ms, now = Date.now()) {
  const seconds = (ms - now) / 1000;
  for (const [unit, size] of [['day', 86400], ['hour', 3600], ['minute', 60]]) {
    if (Math.abs(seconds) >= size) return relative.format(Math.round(seconds / size), unit);
  }
  return relative.format(Math.round(seconds), 'second');
}
