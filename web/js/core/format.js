// Numbers, money, assets and dates, formatted for the active language
// (core/i18n.js; every formatter follows a language switch). Chips are
// integers. Token amounts are exact (chips * unit / 10^decimals in BigInt),
// never floating point. Digits are Latin in every language (see NUMBERING in
// i18n.js); grouping and decimal separators follow the language.
//
// Two spellings of a token amount exist on purpose: the *display* string
// (`tokenAmount`, "1,234.5" or "1.234,5") and the *plain* one
// (`tokenAmountPlain`, "1234.5": dot, no grouping) that goes into an input
// field. `chipsFromToken` reads either decimal separator.

import { collator, dateFormat, listFormat, numberFormat, relativeFormat, t } from './i18n.js';

const compactFormat = () => numberFormat({ notation: 'compact', maximumSignificantDigits: 3 });

export const fmtInt = (n) => numberFormat().format(BigInt(n));

/** A number with the language's grouping, for any numeric value (percentages are `fmtPercent`). */
export const fmtNumber = (n, options) => numberFormat(options).format(n);

/** A fraction (0.25) as a percentage ("25%"). */
export const fmtPercent = (fraction) => numberFormat({ style: 'percent', maximumFractionDigits: 2 }).format(fraction);

/** 1,965, 12.4K, 125K, 1.25M: three significant digits, for tight places (seat stacks, tiles). Below 10,000 it is exact. */
export const fmtCompact = (n) => (Math.abs(n) < 10000 ? fmtInt(n) : compactFormat().format(n));

/** The language's decimal separator ("." or ","). */
const decimalMark = () => numberFormat().formatToParts(1.1).find((part) => part.type === 'decimal')?.value ?? '.';

/** A plain decimal ("-1234.50") with the language's grouping and decimal mark. */
function localizeDecimal(plain) {
  const negative = plain.startsWith('-');
  const [whole, fraction = ''] = (negative ? plain.slice(1) : plain).split('.');
  return `${negative ? '-' : ''}${fmtInt(whole)}${fraction ? `${decimalMark()}${fraction}` : ''}`;
}

/** Items as a plain list in the language's own punctuation: "A, B, C". */
export const fmtList = (items) => listFormat({ type: 'unit', style: 'short' }).format(items);

/** The text that sorts two names the way the active language does (for lists of tokens and networks). */
export const compareText = (a, b) => collator().compare(a, b);

/**
 * A *plain* token amount (`tokenAmountPlain`: "1234.5") to about three
 * significant digits for tight places, in the language's format:
 * "0.00019654" -> "0.000196", "1.23456" -> "1.23", "12.3456" -> "12.3",
 * "1234.5" -> "1,234", "1250000" -> "1.25M". Truncated, never rounded up,
 * so it never overstates; the exact amount belongs in a title or label.
 */
export function compactDecimal(plain) {
  const [whole, fraction = ''] = String(plain).split('.');
  if (whole.length > 4) return compactFormat().format(Number(whole));
  const lead = whole === '0' ? fraction.length - fraction.replace(/^0+/, '').length : 0;
  const keep = whole === '0' ? lead + 3 : Math.max(0, 3 - whole.length);
  const kept = fraction.slice(0, keep).replace(/0+$/, '');
  return localizeDecimal(kept ? `${whole}.${kept}` : whole);
}

/** Base units as a plain decimal: "1234.5" (a dot, no grouping), for input fields and arithmetic. */
export function decimalPlain(units, decimals) {
  const value = BigInt(units);
  const digits = (value < 0n ? -value : value).toString().padStart(decimals + 1, '0');
  const whole = digits.slice(0, digits.length - decimals);
  const fraction = digits.slice(digits.length - decimals).replace(/0+$/, '');
  return `${value < 0n ? '-' : ''}${whole}${fraction ? `.${fraction}` : ''}`;
}

/** Base units as a decimal for people: "1,234.5" in English, "1.234,5" in Portuguese. */
export const decimalString = (units, decimals) => localizeDecimal(decimalPlain(units, decimals));

export const isOnchain = (asset) => asset?.unit != null;

/** Exact token amount of `chips` ("0.00002", in the language's format), or null for play assets. */
export function tokenAmount(chips, asset) {
  if (!isOnchain(asset)) return null;
  return decimalString(BigInt(chips) * BigInt(asset.unit), asset.decimals);
}

/** The same amount as plain text ("1234.5": a dot, no grouping): what goes into an input field. */
export function tokenAmountPlain(chips, asset) {
  if (!isOnchain(asset)) return null;
  return decimalPlain(BigInt(chips) * BigInt(asset.unit), asset.decimals);
}

/** Decimal text of a base-unit string (deposit and withdrawal `amount`). */
export const baseAmount = (base, asset) => decimalString(BigInt(base), asset?.decimals ?? 0);

/**
 * Chips for a decimal token amount typed by the user, or null if not exact.
 * A comma is read as the decimal mark when there is no dot ("0,5"), and
 * spaces are ignored, so a keyboard of any language works.
 */
export function chipsFromToken(text, asset) {
  let typed = String(text ?? '').replace(/[\s\u00a0\u202f]/g, '');
  if (!typed.includes('.') && typed.split(',').length === 2) typed = typed.replace(',', '.');
  const match = /^(\d*)(?:\.(\d*))?$/.exec(typed);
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
 * is on chain) or 'bb' (big blinds when `bigBlind` is known). "BB" is poker
 * notation and is not translated.
 */
export function money(chips, asset, { mode = 'chips', bigBlind = 0, compact = false } = {}) {
  if (mode === 'bb' && bigBlind > 0) {
    const bb = chips / bigBlind;
    if (compact && bb >= 10000) return `${fmtCompact(Math.round(bb))} BB`;
    return `${fmtNumber(bb >= 100 ? Math.round(bb) : Math.round(bb * 10) / 10)} BB`;
  }
  if (mode === 'coin' && isOnchain(asset)) {
    return `${compact ? compactDecimal(tokenAmountPlain(chips, asset)) : tokenAmount(chips, asset)} ${asset.symbol}`;
  }
  return compact ? fmtCompact(chips) : fmtInt(chips);
}

/** Both units, for example "2,000 chips (0.000002 ETH)". */
export function amountLine(chips, asset) {
  const token = tokenAmount(chips, asset);
  return token === null ? t('amount.chips', { count: chips }) : t('amount.chipsAndToken', { count: chips, token, symbol: asset.symbol });
}

/** The network of play-money assets. It is also the key the filters use: show it with `networkName`. */
export const PLAY_NETWORK = 'Play money';
export const networkOf = (asset) => asset?.chain ?? PLAY_NETWORK;

/** A network's name for people: the room's own name for a chain, "Play money" translated. */
export const networkName = (network) => (network === PLAY_NETWORK ? t('network.play') : network);

/** The network of `asset`, for display. */
export const networkLabel = (asset) => networkName(networkOf(asset));

export function assetLabel(asset) {
  if (!asset) return '';
  return asset.chain ? `${asset.symbol} (${asset.chain})` : asset.symbol;
}

/** Lower-case text a search box matches against (the network in English and in the active language). */
export const assetSearchText = (asset) =>
  `${asset.symbol} ${asset.id} ${networkOf(asset)} ${networkLabel(asset)} ${asset.contract ?? ''}`.toLowerCase();

export const shorten = (value, head = 6, tail = 4) =>
  value && value.length > head + tail + 3 ? `${value.slice(0, head)}...${value.slice(-tail)}` : value ?? '';

const dateTime = () => dateFormat({ dateStyle: 'medium', timeStyle: 'short' });
const monthDayTime = () => dateFormat({ month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
const timeOnly = () => dateFormat({ timeStyle: 'short' });
/** A full date and time: "Dec 8, 2026, 3:59 AM". */
export const fmtDateTime = (ms) => dateTime().format(new Date(ms));
/** A short date for lists: "Today, 3:59 AM", "Dec 8, 3:59 AM", the year only when it is not this one. */
export function fmtWhen(ms, now = Date.now()) {
  const date = new Date(ms);
  const today = new Date(now);
  if (date.toDateString() === today.toDateString()) return t('time.today', { time: timeOnly().format(date) });
  return date.getFullYear() === today.getFullYear() ? monthDayTime().format(date) : dateTime().format(date);
}
export const fmtTime = (ms) => timeOnly().format(new Date(ms));
/** A month and year: "Dec 2026". */
export const fmtMonth = (ms) => dateFormat({ month: 'short', year: 'numeric' }).format(new Date(ms));

/** "1:05", "12:00", "1:02:03" (a clock reads the same in every language). */
export function fmtClock(seconds) {
  const total = Math.max(0, Math.ceil(seconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const sec = String(total % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${sec}` : `${m}:${sec}`;
}

const unitText = (value, unit) => numberFormat({ style: 'unit', unit, unitDisplay: 'short' }).format(value);

/** A length of time in the language's own units: "2 min", "1 hr 5 min", "45 sec". */
export function fmtSpan(seconds) {
  const s = Math.max(0, Math.round(seconds));
  if (s < 60) return unitText(s, 'second');
  const m = Math.round(s / 60);
  if (m < 60) return unitText(m, 'minute');
  const hours = unitText(Math.floor(m / 60), 'hour');
  return m % 60 ? `${hours} ${unitText(m % 60, 'minute')}` : hours;
}

/** Stable hue (0..359) for avatars and token marks. */
export function hue(text) {
  let x = 2166136261;
  for (const ch of String(text)) x = Math.imul(x ^ ch.codePointAt(0), 16777619);
  return (x >>> 0) % 360;
}

/** "in 23 hours", "5 minutes ago": a time relative to `now`, in the largest fitting unit. */
export function fmtRelative(ms, now = Date.now()) {
  const relative = relativeFormat({ numeric: 'auto' });
  const seconds = (ms - now) / 1000;
  for (const [unit, size] of [['day', 86400], ['hour', 3600], ['minute', 60]]) {
    if (Math.abs(seconds) >= size) return relative.format(Math.round(seconds / size), unit);
  }
  return relative.format(Math.round(seconds), 'second');
}
