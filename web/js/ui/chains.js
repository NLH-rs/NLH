// Network logos: the multi-colour set, separate from the line icons. One
// variant (the solid, brand-coloured disc), drawn on the same 24 grid with a
// 21-unit disc so it stays crisp at 14-20 px. Keyed by EIP-155 chain id, with
// a neutral generic logo for chains that have none and one for play money.
//
//   chainLogo(1)                    Ethereum
//   chainLogo(null)                 play money (no chain)
//   chainLogo('all')                "all networks" (filter chips)
//   chainLogo(asset.chain_id)       any chain, unknown ones get the generic logo
//   assetChainLogo(asset)           the same, from an asset
//
// Sized by CSS (`svg.chain-logo`, 18px by default; `.tm-chain` is the badge on
// token marks). Pass a `label` for a standalone logo, else it is decorative.

import { s } from '../core/dom.js';
import { networkOf } from '../core/format.js';
import { t } from '../core/i18n.js';

const DISC = (fill) => ({ tag: 'circle', cx: 12, cy: 12, r: 10.5, fill });
const path = (d, attrs = {}) => ({ tag: 'path', d, ...attrs });

/** Logos by key. Each is a list of shapes (tag + attributes). */
const LOGOS = {
  1: {
    name: 'Ethereum',
    shapes: [
      DISC('#627EEA'),
      path('M12 4.3 7.3 12.1 12 14.8 16.7 12.1ZM7.3 13.4 12 19.7 16.7 13.4 12 16.2Z', { fill: '#fff' }),
      path('M12 4.3v10.5l4.7-2.7Z', { fill: '#fff', opacity: '.45' }),
    ],
  },
  8453: { name: 'Base', shapes: [DISC('#0000FF'), { tag: 'rect', x: 6.2, y: 6.2, width: 11.6, height: 11.6, rx: 0.4, fill: '#fff' }] },
  137: {
    name: 'Polygon',
    shapes: [DISC('#8247E5'), path('m10 10.3-2.4-1.4-3 1.8v3.6l3 1.8 4.4-2.6V9.7l4.4-2.6 3 1.8v3.6l-3 1.8-2.4-1.4', { fill: 'none', stroke: '#fff', 'stroke-width': 1.9, 'stroke-linecap': 'round', 'stroke-linejoin': 'round' })],
  },
  42161: {
    name: 'Arbitrum One',
    shapes: [
      DISC('#213147'),
      path('M12 5.6 17.9 9v6L12 18.4 6.1 15V9Z', { fill: '#12AAFF', 'fill-opacity': '.16', stroke: '#9DCCEA', 'stroke-width': 0.9, 'stroke-linejoin': 'round' }),
      path('m9.6 16.6 2.1-5.8', { fill: 'none', stroke: '#fff', 'stroke-width': 1.5, 'stroke-linecap': 'round' }),
      path('m12.4 16.9 3.1-8.4', { fill: 'none', stroke: '#12AAFF', 'stroke-width': 1.5, 'stroke-linecap': 'round' }),
      path('m12.3 9.6 1.1 3', { fill: 'none', stroke: '#fff', 'stroke-width': 1.5, 'stroke-linecap': 'round' }),
    ],
  },
  56: {
    name: 'BNB Smart Chain',
    shapes: [DISC('#F3BA2F'), path('m12 4.5 4.7 4.7-1.9 1.9L12 8.3l-2.8 2.8-1.9-1.9ZM12 19.5l-4.7-4.7 1.9-1.9 2.8 2.8 2.8-2.8 1.9 1.9ZM4.5 12l1.9-1.9L8.3 12l-1.9 1.9Zm5.6 0 1.9-1.9 1.9 1.9-1.9 1.9Zm5.6 0 1.9-1.9 1.9 1.9-1.9 1.9Z', { fill: '#17202C' })],
  },
  // Not a chain: the room's play chips.
  play: {
    shapes: [
      // The disc takes the player's accent (css/base.css), so it has no fixed fill.
      { tag: 'circle', cx: 12, cy: 12, r: 10.5, class: 'logo-accent' },
      { tag: 'g', fill: 'none', stroke: '#fff', 'stroke-width': 1.35, children: [{ tag: 'circle', cx: 12, cy: 12, r: 7 }, { tag: 'circle', cx: 12, cy: 12, r: 4.8 }, path('M12 5v2.2m0 9.6V19M5 12h2.2m9.6 0H19M7.05 7.05l1.56 1.56m6.78 6.78 1.56 1.56M7.05 16.95l1.56-1.56m6.78-6.78 1.56-1.56')] },
      path('M12 8.8c-1.1 1.5-3 2.5-3 4a1.8 1.8 0 0 0 2.8 1.5l-.8 1.3h2l-.8-1.3a1.8 1.8 0 0 0 2.8-1.5c0-1.5-1.9-2.5-3-4Z', { fill: '#fff' }),
    ],
  },
  all: {
    shapes: [DISC('#627EEA'), { tag: 'g', fill: 'none', stroke: '#fff', 'stroke-width': 1.6, 'stroke-linecap': 'round', 'stroke-linejoin': 'round', children: [path('M12 5.5 18.5 9 12 12.5 5.5 9Z M5.5 12.2 12 15.7 18.5 12.2 M5.5 15.4 12 18.9 18.5 15.4')] }],
  },
  // A chain without a logo of its own.
  generic: {
    shapes: [
      DISC('#5B6578'),
      { tag: 'g', fill: 'none', stroke: '#fff', 'stroke-width': 1.5, 'stroke-linecap': 'round', 'stroke-linejoin': 'round', children: [path('M10.2 13.8a2.6 2.6 0 0 0 3.7 0l2-2a2.6 2.6 0 0 0-3.7-3.7l-.6.6'), path('M13.8 10.2a2.6 2.6 0 0 0-3.7 0l-2 2a2.6 2.6 0 0 0 3.7 3.7l.6-.6')] },
    ],
  },
};

/** The logo's key for a chain id (number or numeric string), 'play', 'all' or null. */
function keyOf(chain) {
  if (chain === null || chain === undefined || chain === 'play') return 'play';
  if (chain === 'all') return 'all';
  const id = Number(chain);
  return LOGOS[id] ? id : 'generic';
}

/** The network's name for a chain id, for labels and tooltips. */
const NAME_KEYS = { play: 'network.play', all: 'network.all', generic: 'network.generic' };
export function chainName(chain) {
  const key = keyOf(chain);
  return key in NAME_KEYS ? t(NAME_KEYS[key]) : LOGOS[key].name;
}

function build({ tag, children, ...attrs }) {
  return s(tag, attrs, children?.map(build));
}

/** A network logo (an `<svg>`); `className` is added to its classes. */
export function chainLogo(chain, { className = '', label = null } = {}) {
  const logo = LOGOS[keyOf(chain)];
  return s(
    'svg',
    {
      class: `chain-logo ${className}`.trim(),
      viewBox: '0 0 24 24',
      'aria-hidden': label ? null : 'true',
      role: label ? 'img' : null,
      'aria-label': label,
    },
    logo.shapes.map(build),
  );
}

/** The logo for an asset's network (play money has its own). */
export const assetChainLogo = (asset, options) => chainLogo(asset?.chain_id ?? null, options);

/** The chain id of a network by name (as `networkOf` says it), null for play money: for filter chips. */
export const chainOfNetwork = (assets, name) => assets.find((a) => networkOf(a) === name)?.chain_id ?? null;

/** The https origin of a chain's block explorer, or null. The server names it on the chain's assets (`explorer_url`). */
function explorerBase(assets, chainId) {
  if (chainId === null || chainId === undefined) return null;
  const base = assets.find((a) => a.chain_id === chainId && a.explorer_url)?.explorer_url;
  return base && /^https:\/\//.test(base) ? base.replace(/\/+$/, '') : null;
}

// Only plain path characters reach a URL: ids and hashes come from the server.
const SAFE = /^[A-Za-z0-9]+$/;

/** The explorer link of a transaction on `chainId`, or null. Only an https explorer is used. */
export function explorerTxUrl(assets, chainId, hash) {
  const base = hash && SAFE.test(hash) && explorerBase(assets, chainId);
  return base ? `${base}/tx/${hash}` : null;
}

/** The explorer link of an address (`<explorer>/address/<address>`) on `chainId`, or null. */
export function explorerAddressUrl(assets, chainId, address) {
  const base = address && SAFE.test(address) && explorerBase(assets, chainId);
  return base ? `${base}/address/${address}` : null;
}
