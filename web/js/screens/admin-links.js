// References the operator can follow: a player's page and a block explorer.
// Both open in a new tab, because leaving this page forgets the admin token.
// A reference is always readable in full to assistive technology and copyable;
// sighted users see it shortened, with the full value in the tooltip.
import { h } from '../core/dom.js';
import { shorten } from '../core/format.js';
import { t } from '../core/i18n.js';
import { href } from '../core/router.js';
import { allAssets } from '../core/store.js';
import { explorerAddressUrl, explorerTxUrl } from '../ui/chains.js';
import { copyButton } from '../ui/components.js';
import { icon } from '../ui/icons.js';

const NEW_TAB = { target: '_blank', rel: 'noopener noreferrer' };

/**
 * A mono reference. `url` makes it an external link named `label`; `full`
 * shows the whole value (for details) instead of the shortened one, and
 * `onlyLinked` shows a dash instead of a reference that has no link.
 */
function reference(value, { url = null, label = null, full = false, copy = true, onlyLinked = false } = {}) {
  if (value === null || value === undefined || value === '' || (onlyLinked && !url)) return h('span', { class: 'muted' }, '—');
  const text = full ? value : shorten(value, 8, 6);
  const body = url
    ? h('a', { class: 'admin-ref-link', href: url, ...NEW_TAB, 'aria-label': label, 'data-tip': label }, h('code', null, text), icon('external'))
    : h('code', { class: 'admin-ref-text', 'data-tip': full ? null : value }, h('span', { 'aria-hidden': full ? null : 'true' }, text), full ? null : h('span', { class: 'sr-only' }, value));
  return h('span', { class: 'admin-ref', dataset: full ? { full: '' } : null }, body,
    copy && copyButton(value, t('admin.copyValue', { value: shorten(value, 8, 6) }), { size: 'sm', iconOnly: true }));
}

/** An account id that opens the player's public page. */
export const accountRef = (id, options) => reference(id, {
  url: id ? href('player', id) : null, label: t('admin.openPlayer', { id: shorten(id, 8, 6) }), ...options,
});

/** A transaction hash that opens the chain's explorer when it has one. */
export function txRef(chainId, hash, options) {
  const url = explorerTxUrl(allAssets(), chainId, hash);
  return reference(hash, { url, label: url && t('admin.explorerTx', { hash: shorten(hash, 8, 6) }), ...options });
}

/** An on-chain address that opens the chain's explorer when it has one. */
export function addressRef(chainId, address, options) {
  const url = explorerAddressUrl(allAssets(), chainId, address);
  return reference(address, { url, label: url && t('admin.explorerAddress', { address: shorten(address, 8, 6) }), ...options });
}
