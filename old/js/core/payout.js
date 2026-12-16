export const validDestination = (address) => /^0x[0-9a-fA-F]{40}$/.test(address);

// Consent applies to one exact destination. Editing it never carries an
// existing automatic payout instruction over to a different wallet.
export function payoutChange(saved, destination, remember, auto) {
  if (!remember) return null;
  if (!validDestination(destination)) throw new RangeError('Invalid payout address');
  if (destination === saved.address && auto === saved.auto_withdraw) return null;
  return { address: destination, auto_withdraw: auto };
}
