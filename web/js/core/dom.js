// DOM builders. Nothing here uses innerHTML, so server strings (names, error
// messages) are always inert text, and nothing sets a `style` attribute, so
// the strict CSP (`style-src 'self'`) holds. Dynamic geometry goes through
// the CSSOM (`el.style.setProperty`), which a CSP does not restrict.

const PROPERTIES = new Set(['value', 'checked', 'disabled', 'hidden', 'open', 'indeterminate']);
const SVG_NS = 'http://www.w3.org/2000/svg';

function assign(el, props) {
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value === null || value === undefined || value === false) continue;
    if (key === 'class') el.setAttribute('class', value);
    else if (key === 'dataset') Object.assign(el.dataset, value);
    else if (key === 'vars') for (const [name, v] of Object.entries(value)) el.style.setProperty(`--${name}`, String(v));
    else if (key.startsWith('on') && typeof value === 'function') el.addEventListener(key.slice(2), value);
    else if (PROPERTIES.has(key)) el[key] = value;
    else el.setAttribute(key, value === true ? '' : String(value));
  }
}

function append(parent, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) append(parent, child);
    else parent.append(child instanceof Node ? child : String(child));
  }
}

/** An HTML element: `h('button', { class: 'x', onclick }, 'Text')`. */
export function h(tag, props, ...children) {
  const el = document.createElement(tag);
  assign(el, props);
  append(el, children);
  return el;
}

/** An SVG element, same signature as `h`. */
export function s(tag, props, ...children) {
  const el = document.createElementNS(SVG_NS, tag);
  assign(el, props);
  append(el, children);
  return el;
}

/** Replaces the children of `parent`. */
export function render(parent, ...children) {
  parent.replaceChildren();
  append(parent, children);
  return parent;
}

/** Rebuilds `slot` only when `key` changes, so inputs keep focus across updates. */
export function keyed(slot, key, build) {
  if (slot.dataset.key === key) return false;
  slot.dataset.key = key;
  render(slot, build());
  return true;
}

/** Sets CSS custom properties on `el`. */
export function vars(el, values) {
  for (const [name, value] of Object.entries(values)) el.style.setProperty(`--${name}`, String(value));
}

/** Toggles a set of classes from a `{ name: bool }` map. */
export function classes(el, map) {
  for (const [name, on] of Object.entries(map)) el.classList.toggle(name, Boolean(on));
}

/**
 * Figures that read left to right inside right-to-left text: `ltr('10 / 20')`
 * keeps "10 / 20" in that order in a Persian or Urdu page, where the browser
 * would reverse the numbers around a space and a slash. An isolate, so it also
 * stops the surrounding text from reordering its edges. Use it for ranges,
 * blinds, "a + b", "alive / total", never for words.
 */
export const ltr = (text) => h('bdi', { dir: 'ltr' }, text);
