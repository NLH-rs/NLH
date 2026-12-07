// Minimal element builder. Never uses innerHTML, so server strings (names,
// errors) are always inert text.

const PROPERTIES = new Set(['value', 'checked', 'disabled', 'hidden', 'selected', 'open']);

export function h(tag, props, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value === null || value === undefined || value === false) continue;
    if (key === 'class') el.className = value;
    else if (key.startsWith('on')) el.addEventListener(key.slice(2), value);
    else if (PROPERTIES.has(key)) el[key] = value;
    else el.setAttribute(key, value === true ? '' : String(value));
  }
  append(el, children);
  return el;
}

function append(parent, children) {
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (Array.isArray(child)) append(parent, child);
    else parent.append(child instanceof Node ? child : String(child));
  }
}

export function render(parent, ...children) {
  parent.replaceChildren();
  append(parent, children);
}

// Re-renders `slot` only when `key` changed, so focused inputs survive updates.
export function keyed(slot, key, build) {
  if (slot.dataset.key === key) return;
  slot.dataset.key = key;
  render(slot, build());
}

export function link(href, text, props) {
  return h('a', { href, ...props }, text);
}

export function externalLink(href, text) {
  return h('a', { href, target: '_blank', rel: 'noopener noreferrer' }, text);
}
