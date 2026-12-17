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

/** EIP-1193 payment. The wallet, not the room, asks for approval and broadcasts.
 * `step` reports `connecting`, `switching` and `signing`; `onHash` gets the transaction hash. */
export async function sendDeposit(provider, asset, recipient, chips, current = () => true, { step, onHash } = {}) {
  const transaction = depositTransaction(asset, recipient, chips);
  if (!Number.isSafeInteger(asset.chain_id) || asset.chain_id <= 0) throw new RangeError('Invalid chain');
  const chainId = quantity(asset.chain_id);
  step?.('connecting');
  const [from] = await provider.request({ method: 'eth_requestAccounts' });
  if (!current()) return false;
  if (!address(from)) throw new RangeError('Invalid wallet account');
  const chain = () => provider.request({ method: 'eth_chainId' });
  if (await chain() !== chainId) {
    if (!current()) return false;
    step?.('switching');
    await provider.request({ method: 'wallet_switchEthereumChain', params: [{ chainId }] });
    if (!current()) return false;
    if (await chain() !== chainId) throw new Error('Wallet is on a different chain');
  }
  if (!current()) return false;
  step?.('signing');
  const hash = await provider.request({ method: 'eth_sendTransaction', params: [{ from, chainId, ...transaction }] });
  if (!/^0x[0-9a-f]{64}$/i.test(hash)) throw new Error('Wallet did not return a transaction hash');
  onHash?.(hash);
  return true;
}

/**
 * Asks the wallet to list an ERC-20 token, so it can name it (a wallet shows "Unknown" for a
 * token it has not seen). Connects and switches to the token's network first, as a payment does.
 */
export async function watchToken(provider, asset) {
  if (asset.kind !== 'erc20' || !address(asset.contract) || !Number.isSafeInteger(asset.chain_id) || asset.chain_id <= 0) throw new RangeError('Invalid token');
  const chainId = quantity(asset.chain_id);
  await provider.request({ method: 'eth_requestAccounts' });
  if (await provider.request({ method: 'eth_chainId' }) !== chainId) await provider.request({ method: 'wallet_switchEthereumChain', params: [{ chainId }] });
  return provider.request({ method: 'wallet_watchAsset', params: { type: 'ERC20', options: { address: asset.contract, symbol: asset.symbol, decimals: asset.decimals } } });
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** Poll for the receipt: `confirmed`, `failed` (reverted) or `pending` (gave up or abandoned). */
export async function waitForReceipt(provider, hash, current = () => true, { interval = 3000, timeout = 180000, wait = sleep } = {}) {
  for (let elapsed = 0; elapsed <= timeout && current(); elapsed += interval) {
    try {
      const receipt = await provider.request({ method: 'eth_getTransactionReceipt', params: [hash] });
      if (receipt && current()) return receipt.status === '0x0' ? 'failed' : 'confirmed';
    } catch { /* A busy node is not a failed payment; ask again. */ }
    await wait(interval);
  }
  return 'pending';
}

/** Why a wallet request failed: the user declined, a prompt is already open, or something else. */
export function walletErrorKind(error) {
  const code = error?.code ?? error?.error?.code;
  if (code === 4001 || code === 'ACTION_REJECTED') return 'rejected';
  if (code === -32002) return 'pending';
  return 'failed';
}

const BUSY = new Set(['connecting', 'switching', 'signing']);

/**
 * The payment state machine: idle, connecting, switching, signing, submitted,
 * confirmed or error. Only the three wallet-prompt states are busy. `reset`
 * abandons whatever is in flight, so a closed or stuck wallet window can never
 * leave the form locked, and late results of an abandoned payment are ignored.
 */
export function createWalletFlow({ send = sendDeposit, receipt = waitForReceipt, onChange } = {}) {
  let state = { status: 'idle' };
  let token = 0;
  const set = (next) => {
    state = next;
    onChange?.(state);
  };
  return {
    get state() { return state; },
    get busy() { return BUSY.has(state.status); },
    async start(provider, asset, recipient, chips) {
      if (BUSY.has(state.status)) return false;
      const id = ++token;
      const current = () => id === token;
      set({ status: 'connecting' });
      try {
        const sent = await send(provider, asset, recipient, chips, current, {
          step: (status) => current() && set({ status }),
          onHash(hash) {
            if (!current()) return;
            set({ status: 'submitted', hash });
            receipt(provider, hash, current).then((result) => {
              if (current() && result !== 'pending') set(result === 'confirmed' ? { status: 'confirmed', hash } : { status: 'error', reason: 'reverted', hash });
            }, () => {});
          },
        });
        return sent && current();
      } catch (error) {
        if (current()) set({ status: 'error', reason: walletErrorKind(error) });
        return false;
      }
    },
    /** Back to idle; `notice` says why (account or chain changed, form edited). */
    reset(notice) {
      token++;
      if (state.status !== 'idle' || notice) set({ status: 'idle', notice });
    },
  };
}

/** Only inline raster or SVG pictures: an <img> never runs scripts, and nothing remote is fetched. */
export function safeWalletIcon(value) {
  return typeof value === 'string' && value.length <= 200000 && /^data:image\/(?:png|jpeg|gif|webp|svg\+xml);base64,[A-Za-z0-9+/]+={0,2}$/.test(value) ? value : null;
}

/**
 * EIP-6963 discovery, with a legacy injected provider when none announces.
 * A legacy entry is upgraded in place if the same provider announces later,
 * so an offered wallet never disappears and reappears.
 */
export function watchWallets(update, signal) {
  const wallets = new Map();
  const legacy = 'legacy';
  function announce({ detail }) {
    const { info, provider } = detail ?? {};
    if (typeof info?.uuid !== 'string' || typeof info.name !== 'string' || !info.name.trim() ||
      typeof provider?.request !== 'function' || wallets.has(info.uuid)) return;
    const same = [...wallets].find(([, wallet]) => wallet.provider === provider);
    if (same && same[0] !== legacy) return;
    wallets.delete(legacy);
    wallets.set(info.uuid, {
      name: info.name.trim().slice(0, 80),
      icon: safeWalletIcon(info.icon),
      rdns: typeof info.rdns === 'string' ? info.rdns.slice(0, 120) : null,
      provider,
    });
    update([...wallets.values()]);
  }
  window.addEventListener('eip6963:announceProvider', announce, { signal });
  window.dispatchEvent(new Event('eip6963:requestProvider'));
  if (!wallets.size && typeof window.ethereum?.request === 'function') {
    wallets.set(legacy, { provider: window.ethereum });
    update([...wallets.values()]);
  }
}

/** Whether a browser wallet is likely present right now (before any announcement). */
export const walletHint = () => typeof window !== 'undefined' && typeof window.ethereum?.request === 'function';
