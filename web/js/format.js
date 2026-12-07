// Number, money and asset formatting. Chip amounts are integers; token
// amounts are computed exactly with BigInt (chips * unit / 10^decimals).

export const fmtInt = (n) => BigInt(n).toLocaleString('en-US');

// "1 table", "3 tables".
export const plural = (n, one, many = `${one}s`) => `${fmtInt(n)} ${n === 1 ? one : many}`;

export function decimalString(units, decimals) {
  const digits = BigInt(units).toString().padStart(decimals + 1, '0');
  const whole = digits.slice(0, digits.length - decimals);
  const fraction = digits.slice(digits.length - decimals).replace(/0+$/, '');
  return BigInt(whole).toLocaleString('en-US') + (fraction ? `.${fraction}` : '');
}

export const isOnchain = (asset) => asset?.unit != null;

// Exact token amount of `chips`, e.g. "0.000002", or null for play assets.
export function tokenAmount(chips, asset) {
  if (!isOnchain(asset)) return null;
  return decimalString(BigInt(chips) * BigInt(asset.unit), asset.decimals);
}

// Decimal text of a base-unit string (deposit and withdrawal `amount`).
export const baseAmount = (base, asset) => decimalString(BigInt(base), asset.decimals);

// "2,000 chips" or "2,000 chips (0.002 ETH)".
export function amountText(chips, asset) {
  const token = tokenAmount(chips, asset);
  const base = `${fmtInt(chips)} chips`;
  return token === null ? base : `${base} (${token} ${asset.symbol})`;
}

// The network an asset lives on; play chips have none.
export const PLAY_NETWORK = 'Play money';
export const networkOf = (asset) => asset?.chain ?? PLAY_NETWORK;

// Lower-case text a search box matches against.
export const assetSearch = (asset) => `${asset.symbol} ${asset.id} ${networkOf(asset)} ${asset.contract ?? ''}`.toLowerCase();

export function assetLabel(asset) {
  if (!asset) return '';
  return asset.chain ? `${asset.symbol} on ${asset.chain}` : asset.symbol;
}

const EXPLORERS = {
  8453: 'https://basescan.org',
  42161: 'https://arbiscan.io',
};

export function txUrl(chainId, hash) {
  const base = EXPLORERS[chainId];
  return base && hash ? `${base}/tx/${hash}` : null;
}

export const shorten = (value) => (value.length > 14 ? `${value.slice(0, 8)}…${value.slice(-6)}` : value);

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: 'short', timeStyle: 'short' });
export const fmtTime = (ms) => dateFormat.format(new Date(ms));

export function fmtDuration(seconds) {
  const s = Math.max(0, Math.round(seconds));
  const m = Math.floor(s / 60);
  return m > 0 ? `${m}m ${String(s % 60).padStart(2, '0')}s` : `${s}s`;
}
