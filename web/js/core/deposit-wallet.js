import { validDestination } from './payout.js';

const address = (value) => typeof value === 'string' && validDestination(value) && !/^0x0+$/.test(value);
const quantity = (value) => `0x${value.toString(16)}`;

/** Build a single transfer, never a token approval or signature. */
export function depositTransaction(asset, recipient, chips) {
  if (!address(recipient) || !Number.isSafeInteger(chips) || chips <= 0) throw new RangeError('Invalid deposit');
  const units = BigInt(asset.unit) * BigInt(chips);
  if (units <= 0n || units >= 1n << 256n) throw new RangeError('Invalid amount');
  if (asset.kind === 'native') return { to: recipient, value: quantity(units) };
  if (asset.kind !== 'erc20' || !address(asset.contract)) throw new RangeError('Invalid token');
  // transfer(address,uint256), ABI-encoded as two 32-byte words.
  return { to: asset.contract, data: `0xa9059cbb${recipient.slice(2).toLowerCase().padStart(64, '0')}${units.toString(16).padStart(64, '0')}` };
}

/** EIP-1193 payment. The wallet, not the room, asks for approval and broadcasts. */
export async function sendDeposit(provider, asset, recipient, chips, current = () => true) {
  const transaction = depositTransaction(asset, recipient, chips);
  if (!Number.isSafeInteger(asset.chain_id) || asset.chain_id <= 0) throw new RangeError('Invalid chain');
  const chainId = quantity(asset.chain_id);
  const [from] = await provider.request({ method: 'eth_requestAccounts' });
  if (!current()) return false;
  if (!address(from)) throw new RangeError('Invalid wallet account');
  const chain = () => provider.request({ method: 'eth_chainId' });
  if (await chain() !== chainId) {
    if (!current()) return false;
    await provider.request({ method: 'wallet_switchEthereumChain', params: [{ chainId }] });
    if (!current()) return false;
    if (await chain() !== chainId) throw new Error('Wallet is on a different chain');
  }
  if (!current()) return false;
  const hash = await provider.request({ method: 'eth_sendTransaction', params: [{ from, chainId, ...transaction }] });
  if (!/^0x[0-9a-f]{64}$/i.test(hash)) throw new Error('Wallet did not return a transaction hash');
  return true;
}

/** EIP-6963 discovery, with a legacy injected provider when none announces. */
export function watchWallets(update, signal) {
  const wallets = new Map();
  function announce({ detail }) {
    const { info, provider } = detail ?? {};
    if (typeof info?.uuid !== 'string' || typeof info.name !== 'string' || !info.name.trim() ||
      typeof provider?.request !== 'function' || wallets.has(info.uuid) ||
      [...wallets.values()].some((wallet) => wallet.provider === provider)) return;
    wallets.set(info.uuid, { name: info.name.slice(0, 80), provider });
    update([...wallets.values()]);
  }
  window.addEventListener('eip6963:announceProvider', announce, { signal });
  window.dispatchEvent(new Event('eip6963:requestProvider'));
  if (!wallets.size && typeof window.ethereum?.request === 'function') update([{ provider: window.ethereum }]);
}
