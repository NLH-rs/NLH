import { API_ORIGIN } from '../../config.js';
import { playPrompt, promptAddresses } from '../core/agent-prompt.js';
import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { room } from '../core/room.js';
import { allAssets } from '../core/store.js';
import { inMode } from '../core/mode.js';
import { copyButton } from './components.js';

export function promptBox({ invitation, token, label = t('agents.copyMessage') }) {
  const addresses = promptAddresses(room.web_url || API_ORIGIN, API_ORIGIN, invitation);
  const symbols = [...new Set(allAssets().filter(a => inMode(a.id)).map(a => a.symbol))];
  const initial = symbols.includes('USDC') ? 'USDC' : symbols[0];
  const goal = h('input', { type: 'checkbox', autocomplete: 'off' });
  const limit = h('input', { class: 'input', type: 'number', value: initial === 'USDC' ? '10' : '', min: '0', step: 'any', required: true, dir: 'ltr' });
  const currency = h('span', null, initial);
  const choices = h('div', { class: 'row-actions' }, symbols.map(symbol =>
    h('button', { class: 'chip', type: 'button', 'aria-pressed': String(initial === symbol),
      onclick() {
        if (currency.textContent === symbol) return;
        currency.textContent = symbol;
        for (const option of choices.children) option.setAttribute('aria-pressed', String(option.textContent === symbol));
        limit.value = '';
        limit.focus();
        update();
      },
    }, symbol)));
  const example = h('p', { class: 'muted small' });
  const quote = h('pre', { class: 'agent-quote', tabindex: '0', 'aria-label': t('agents.messageLabel') });
  const copy = copyButton(() => quote.textContent, label, { variant: 'primary', block: true, collapse: false });
  function update() {
    limit.disabled = !goal.checked;
    choices.hidden = !goal.checked || symbols.length < 2;
    const amount = `${limit.value || '…'} ${currency.textContent}`;
    example.textContent = t('agents.stop', { limit: amount });
    example.hidden = goal.checked;
    copy.disabled = goal.checked && (!limit.validity.valid || limit.valueAsNumber <= 0);
    quote.textContent = playPrompt(t, addresses, { token, limit: goal.checked ? amount : null });
  }
  goal.addEventListener('change', update);
  limit.addEventListener('input', update);
  update();
  return h('div', { class: 'agent-prompt' },
    copy, quote,
    initial && h('div', { class: 'prompt-goal row-actions' },
      h('label', null, goal, ' /goal'),
      h('label', null, '± ', limit, currency)), choices, initial && example,
    h('details', { class: 'agent-fold' }, h('summary', null, 'Ralph Loop'), h('p', { class: 'muted small' }, t('agents.loop'))));
}
