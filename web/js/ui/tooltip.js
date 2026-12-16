// Tooltips: one shared bubble for every element that carries `data-tip`.
//
//   infoTip({ text, label })   a small (i) button that explains something in
//                              a sentence, in place of the sentence
//   tip(el, text)              puts a tooltip on any element (an icon-only
//                              button gets one from `button()` already)
//
// The bubble shows on mouse hover, on keyboard focus and, for an info button,
// on tap (and stays until the next tap elsewhere, Escape or a scroll). It lives
// in the top layer (a manual popover) and is placed with fixed coordinates, so
// it never takes room, shifts layout or gets clipped, and it is kept inside
// the viewport (above its trigger when there is room, else below). An info
// button describes itself to screen readers with `aria-describedby`; an
// icon-only button's tooltip repeats its accessible name, so it is visual only.

import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { icon } from './icons.js';

const MARGIN = 8;
const GAP = 8;
const HOVER_DELAY = 220;

let bubble = null;
let current = null; // { trigger, sticky }
let hoverTimer = 0;
let watchdog = 0;
let counter = 0;

function ensureBubble() {
  if (bubble) return bubble;
  bubble = h('div', { class: 'tip', role: 'tooltip', id: 'tip', popover: 'manual' });
  document.body.append(bubble);
  return bubble;
}

/** The text a trigger shows now, or '' when it has none to show. */
function textOf(trigger) {
  const text = trigger.dataset.tip ?? '';
  // A button or chip that shows its label on wide screens repeats it only when collapsed.
  if (trigger.dataset.tipWhen === 'collapsed') {
    const label = trigger.querySelector('.btn-label, .chip-label, .pill-label');
    if (!label || label.offsetWidth > 2) return '';
  }
  return text;
}

function place(trigger) {
  const rect = trigger.getBoundingClientRect();
  const { clientWidth: vw, clientHeight: vh } = document.documentElement;
  const { offsetWidth: w, offsetHeight: hh } = bubble;
  const above = rect.top - GAP - hh >= MARGIN;
  const y = above ? rect.top - GAP - hh : Math.min(rect.bottom + GAP, Math.max(MARGIN, vh - hh - MARGIN));
  const x = Math.max(MARGIN, Math.min(rect.left + rect.width / 2 - w / 2, vw - w - MARGIN));
  bubble.style.setProperty('--tip-x', `${Math.round(x)}px`);
  bubble.style.setProperty('--tip-y', `${Math.round(y)}px`);
}

function show(trigger, sticky = false) {
  const text = textOf(trigger);
  if (!text) return;
  window.clearTimeout(hoverTimer);
  ensureBubble();
  bubble.textContent = text;
  bubble.classList.add('is-measuring');
  if (!bubble.matches(':popover-open')) bubble.showPopover();
  place(trigger);
  bubble.classList.remove('is-measuring');
  if (current && current.trigger !== trigger) current.trigger.removeAttribute('data-tip-open');
  current = { trigger, sticky };
  trigger.setAttribute('data-tip-open', '');
  window.clearInterval(watchdog);
  watchdog = window.setInterval(() => !current?.trigger.isConnected && hide(), 400);
}

function hide() {
  window.clearTimeout(hoverTimer);
  window.clearInterval(watchdog);
  if (current) current.trigger.removeAttribute('data-tip-open');
  current = null;
  if (bubble?.matches(':popover-open')) bubble.hidePopover();
}

const triggerOf = (event) => (event.target instanceof Element ? event.target.closest('[data-tip]') : null);

// Focus shows a tip only when the keyboard moved it. A script that focuses a
// control (a dialog opening on its close button) must not raise one, and
// touch never does; `:focus-visible` alone cannot tell these apart on mobile.
let keyboard = false;

function install() {
  document.addEventListener('keydown', () => { keyboard = true; }, true);
  document.addEventListener('pointerdown', () => { keyboard = false; }, true);
  document.addEventListener('pointerover', (event) => {
    if (event.pointerType === 'touch') return;
    const trigger = triggerOf(event);
    if (!trigger || current?.sticky) return;
    if (current?.trigger === trigger) return;
    window.clearTimeout(hoverTimer);
    hoverTimer = window.setTimeout(() => trigger.isConnected && trigger.matches(':hover') && show(trigger), current ? 0 : HOVER_DELAY);
  });
  document.addEventListener('pointerout', (event) => {
    if (event.pointerType === 'touch') return;
    const trigger = triggerOf(event);
    if (!trigger || trigger.contains(event.relatedTarget) || current?.sticky) return;
    window.clearTimeout(hoverTimer);
    if (current?.trigger === trigger && !trigger.matches(':focus-visible')) hide();
  });
  document.addEventListener('focusin', (event) => {
    const trigger = triggerOf(event);
    if (keyboard && trigger?.matches(':focus-visible')) show(trigger);
  });
  document.addEventListener('focusout', (event) => {
    const trigger = triggerOf(event);
    if (trigger && current?.trigger === trigger) hide();
  });
  // A tap (or click) on an info button toggles its tip; anywhere else closes it.
  document.addEventListener('click', (event) => {
    const info = event.target instanceof Element ? event.target.closest('.info-tip') : null;
    if (info) {
      if (current?.trigger === info && current.sticky) hide();
      else show(info, true);
      return;
    }
    if (current?.sticky) hide();
  });
  // Any press ends a tip, except one on the info button that owns it (its click toggles).
  document.addEventListener('pointerdown', (event) => {
    const info = event.target instanceof Element ? event.target.closest('.info-tip') : null;
    window.clearTimeout(hoverTimer);
    if (current && info !== current.trigger) hide();
  });
  // Escape closes the tip first, before it can close whatever holds the trigger.
  document.addEventListener(
    'keydown',
    (event) => {
      if (event.key === 'Escape' && current) {
        hide();
        event.stopPropagation();
      }
    },
    true,
  );
  window.addEventListener('scroll', () => current && hide(), true);
  window.addEventListener('resize', () => current && hide());
}

if (typeof document !== 'undefined') install();

/** Puts a tooltip on `el` (visual only: `el` keeps its own accessible name). */
export function tip(el, text) {
  el.dataset.tip = text;
  return el;
}

/**
 * A small info button: hover, focus or tap shows `text`. Use it instead of a
 * sentence of explanation. `label` is the button's accessible name.
 */
export function infoTip({ text, label = t('common.moreInfo'), className = '' }) {
  const id = `tip-text-${(counter += 1)}`;
  return h(
    'button',
    { type: 'button', class: `info-tip ${className}`.trim(), 'aria-label': label, 'aria-describedby': id, dataset: { tip: text } },
    icon('info'),
    h('span', { class: 'sr-only', id }, text),
  );
}
