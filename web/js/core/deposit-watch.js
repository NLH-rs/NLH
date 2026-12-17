// Deposit arrivals: which credited deposits are new since the account was first
// read. The server credits a deposit once the network confirms it and then lists
// it (`GET /v1/deposits`, part of the account), so a deposit that appears in the
// list is a deposit that arrived, however it was sent.

import { Emitter } from './emitter.js';

/** Fires with the array of newly listed deposits (newest first). */
export const depositArrived = new Emitter();

/** Deposits in `deposits` that `seen` (a Set of transfer ids) does not know yet; `seen` then knows them. */
export function takeFresh(seen, deposits) {
  const fresh = [];
  for (const deposit of deposits ?? []) {
    if (seen.has(deposit.transfer)) continue;
    seen.add(deposit.transfer);
    fresh.push(deposit);
  }
  return fresh;
}

/** What a deposit amounts to for the reader. */
export function outcome(deposit) {
  if (deposit.status === 'rejected') return 'rejected';
  return deposit.chips > 0 ? 'credited' : 'dust';
}

/**
 * Follows `account` (store.js): the first account read is the baseline, every later
 * deposit is announced once through `depositArrived`. A sign-out starts over.
 */
export function followDeposits(account) {
  let seen = null;
  return account.changed.on((data) => {
    if (!data) {
      seen = null;
      return;
    }
    if (!seen) {
      seen = new Set();
      takeFresh(seen, data.deposits);
      return;
    }
    const fresh = takeFresh(seen, data.deposits);
    if (fresh.length) depositArrived.emit(fresh);
  });
}
