import { API_ORIGIN } from '../../config.js';
import { playPrompt, promptAddresses, promptDefaults } from '../core/agent-prompt.js';
import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { room } from '../core/room.js';
import { allAssets } from '../core/store.js';
import { inMode, playMoney } from '../core/mode.js';
import { copyButton } from './components.js';

export function promptBox({ invitation, token, label = t('agents.copyMessage') }) {
  const addresses = promptAddresses(room.web_url || API_ORIGIN, API_ORIGIN, invitation);
  const symbols = [...new Set(allAssets().filter(a => inMode(a.id)).map(a => a.symbol))];
  const play = allAssets().find(a => a.kind === 'play');
  const defaults = promptDefaults(symbols, playMoney() ? play?.symbol : null);
  const initial = defaults.symbol;
  // A goal belongs to the owner's agent: an invitation asks a friend to play.
  const value = token ? defaults.limit : '';
  const goal = h('input', { type: 'checkbox', checked: !!value, autocomplete: 'off' });
  const limit = h('input', { class: 'input', type: 'number', value, min: '0', step: 'any', required: true, dir: 'ltr', inputmode: 'decimal' });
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
  const warning = h('p', { class: 'muted small' }, t('agents.loop'));
  const error = h('p', { class: 'field-error', role: 'status' });
  const quote = h('pre', { class: 'agent-quote', tabindex: '0', 'aria-label': t('agents.messageLabel') });
  const copy = copyButton(() => quote.textContent, label, { variant: 'primary', block: true, collapse: false });
  function update() {
    limit.disabled = !goal.checked;
    choices.hidden = !goal.checked || symbols.length < 2;
    const amount = `${limit.value || '…'} ${currency.textContent}`;
    warning.hidden = !goal.checked;
    copy.disabled = goal.checked && (!limit.validity.valid || limit.valueAsNumber <= 0);
    const amountLabel = t('amount.inToken', { symbol: currency.textContent });
    limit.setAttribute('aria-label', amountLabel);
    limit.setAttribute('aria-invalid', String(copy.disabled));
    error.hidden = !copy.disabled;
    error.textContent = copy.disabled ? `${amountLabel} > 0` : '';
    quote.textContent = playPrompt(t, addresses, { token, limit: goal.checked ? amount : null });
  }
  goal.addEventListener('change', update);
  limit.addEventListener('input', update);
  update();
  return h('div', { class: 'agent-prompt' },
    initial && h('div', { class: 'prompt-goal row-actions', role: 'group', 'aria-label': '/goal' },
      h('label', { class: 'check', dir: 'ltr' }, goal, ' /goal'),
      h('label', { dir: 'ltr' }, '± ', limit, currency)),
    error, choices, warning, quote, copy);
}
