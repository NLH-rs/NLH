import { h } from './dom.js';

let region = null;

function show(message, kind) {
  region ??= document.getElementById('toasts');
  const toast = h('p', { class: `toast ${kind}`, role: kind === 'error' ? 'alert' : 'status' }, message);
  region.append(toast);
  setTimeout(() => toast.remove(), kind === 'error' ? 7000 : 4000);
}

export const notify = (message) => show(message, 'info');
export const fail = (error) => show(error?.message ?? String(error), 'error');
