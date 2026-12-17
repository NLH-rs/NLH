// How the dashboard writes a figure. A unit turns a BigInt into text, exactly
// (tables, tooltips) or compactly (tiles, axes), in the active language.
import { decimalPlain, fmtCompact, fmtInt, fmtNumber } from '../core/format.js';
import { numberFormat, t } from '../core/i18n.js';

const USD = { style: 'currency', currency: 'USD' };

/** Chips, or play chips: whole numbers. */
export const chipsUnit = () => ({
  id: 'chips', name: t('pref.amounts.chips'), suffix: t('pref.amounts.chips'),
  exact: (value) => fmtInt(value),
  average: (total, count) => fmtNumber(decimalPlain((total * 100n + BigInt(count) / 2n) / BigInt(count), 2)),
  compact: (value) => fmtCompact(Number(value)),
});

/** Counts of things (players, games): whole numbers, no suffix. */
export const countUnit = () => ({ ...chipsUnit(), id: 'count', name: t('admin.count'), suffix: '' });

/** US dollars from micro-USD (10^-6), the common value of real-money assets. */
export const usdUnit = () => ({
  id: 'usd', name: t('admin.usd'), suffix: '',
  // Whole cents, exact: the formatter takes a decimal string, so no float is involved.
  exact: (micro) => numberFormat(USD).format(decimalPlain(BigInt(micro) / 10_000n, 2)),
  average: (total, count) => numberFormat(USD).format(decimalPlain(total / BigInt(count), 6)),
  compact(micro) {
    const dollars = Number(micro) / 1e6;
    return Math.abs(dollars) < 100
      ? numberFormat(USD).format(dollars)
      : numberFormat({ ...USD, notation: 'compact', maximumFractionDigits: 1 }).format(dollars);
  },
});
