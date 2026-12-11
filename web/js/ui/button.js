// The one button. Every button in the app is an icon plus a label, built here:
//
//   button({ label, icon, variant, size, iconOnly, collapse, block, href, ...attrs })
//
//   variant   'primary' (the screen's main action), 'secondary' (default),
//             'ghost' (quiet, toolbars and navigation) or 'danger'
//   size      'sm' (--h-sm, 36), 'md' (--h, 44, default) or 'lg' (--h-lg, 52)
//   iconOnly  a square icon button; `label` is its accessible name and tooltip
//   collapse  on narrow, mobile-like screens the label is hidden (kept for
//             screen readers and as a tooltip) and the button becomes a square
//             icon button. Default: every variant but 'primary'. Primary
//             actions whose meaning depends on the words (Fold, Call 50, Buy in,
//             Register, Withdraw) keep their text; pass `collapse: true` or
//             `false` to override.
//   detail    a value shown with the label: under it on narrow screens, after it
//             on wide ones (the amount of "Call 50", "Raise 120")
//   block     fills the width of its container
//   href      renders a link (`<a>`) that looks the same
//   ...attrs  any other attribute or listener (`onclick`, `disabled`, `aria-*`, `class`, ...)
//   extra     further arguments are appended as children (a badge)
//
// `setButton(el, { icon, label, detail })` repaints one (a copy button turns into a
// check). The CSS is in css/base.css (`.btn`), the tooltips in tooltip.js.

import { h } from '../core/dom.js';
import { icon as iconSvg } from './icons.js';

const SIZES = new Set(['sm', 'md', 'lg']);

/** The inside of a button: its icon and, unless icon-only, its label. */
function content({ icon, label, detail, iconOnly }) {
  return [icon ? iconSvg(icon) : null, iconOnly ? null : h('span', { class: 'btn-label' }, label), detail === undefined || detail === null ? null : h('b', { class: 'btn-detail' }, detail)];
}

export function button({ label, detail = null, icon = null, variant = 'secondary', size = 'md', iconOnly = false, collapse, block = false, href = null, type = 'button', class: className = '', ...attrs }, ...extra) {
  const collapses = !iconOnly && Boolean(icon) && (collapse ?? variant !== 'primary');
  const classes = [
    'btn',
    `btn-${variant}`,
    SIZES.has(size) ? `btn-${size}` : null,
    iconOnly ? 'btn-icon' : null,
    collapses ? 'btn-collapse' : null,
    block ? 'btn-block' : null,
    className,
  ].filter(Boolean).join(' ');
  const props = { class: classes, ...attrs };
  if (iconOnly) {
    props['aria-label'] = label;
    props['data-tip'] = label;
  } else if (collapses) {
    props['data-tip'] = label;
    props['data-tip-when'] = 'collapsed';
  }
  if (href) {
    props.href = href;
    return h('a', props, ...content({ icon, label, detail, iconOnly }), ...extra);
  }
  props.type = type;
  return h('button', props, ...content({ icon, label, detail, iconOnly }), ...extra);
}

/** An icon-only button: `iconButton({ icon: 'close', label: 'Close', onclick })`. */
export const iconButton = (options, ...extra) => button({ ...options, iconOnly: true, variant: options.variant ?? 'ghost' }, ...extra);

/** Repaints a button built by `button()`: a new icon and/or label. */
export function setButton(el, { icon, label, detail }) {
  const iconOnly = el.classList.contains('btn-icon');
  const old = el.querySelector(':scope > svg.icon');
  if (icon !== undefined) {
    const next = icon ? iconSvg(icon) : null;
    if (old && next) old.replaceWith(next);
    else if (old) old.remove();
    else if (next) el.prepend(next);
  }
  if (detail !== undefined) {
    let node = el.querySelector(':scope > .btn-detail');
    if (detail === null) node?.remove();
    else if (node) node.textContent = detail;
    else el.querySelector(':scope > .btn-label').after(h('b', { class: 'btn-detail' }, detail));
  }
  if (label !== undefined) {
    if (iconOnly) {
      el.setAttribute('aria-label', label);
      el.dataset.tip = label;
    } else {
      el.querySelector('.btn-label').textContent = label;
      if (el.dataset.tip !== undefined) el.dataset.tip = label;
    }
  }
}
