// Operator credentials are passed explicitly and never become a player session.
import { get } from './api.js';

export const WITHDRAWAL_STATUSES = ['pending', 'signed', 'broadcast', 'confirmed', 'failed', 'cancelled'];
export const DEPOSIT_STATUSES = ['rejected', 'credited'];
export const ADMIN_LIST_LIMIT = 50;

export function readAdmin(resource, token, { status, since } = {}) {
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
