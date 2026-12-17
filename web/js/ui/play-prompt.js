import { API_ORIGIN } from '../../config.js';
import { playPrompt, promptAddresses, promptDefaults } from '../core/agent-prompt.js';
import { h } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { room } from '../core/room.js';
import { allAssets } from '../core/store.js';
import { inMode, playMoney } from '../core/mode.js';
import { infoTip } from './tooltip.js';
import { copyButton, tokenMark } from './components.js';

let promptId = 0;

export function promptBox({ invitation, token, label = t('agents.copyMessage') }) {
  const addresses = promptAddresses(room.web_url || API_ORIGIN, API_ORIGIN, invitation);
  const symbols = [...new Set(allAssets().filter(a => inMode(a.id)).map(a => a.symbol))];
  const play = allAssets().find(a => a.kind === 'play');
  const { symbol: initial, limit: value } = promptDefaults(symbols, playMoney() ? play?.symbol : null);
  const goal = h('input', { type: 'checkbox', checked: !!value, autocomplete: 'off' });
  const limit = h('input', { class: 'input', type: 'number', value, min: '0', step: 'any', required: true, dir: 'ltr', inputmode: 'decimal' });
  // The currency is chosen with icon buttons (a token mark each; the symbol is its name and tooltip),
  // in the same markup as `chips()` so they look like every other strip.
  let symbol = initial ?? '';
  const tokens = symbols.map(key => h('button', {
    type: 'button', class: 'chip', role: 'radio', 'data-tip': key, 'aria-label': key,
    onclick() {
      if (symbol === key) return;
      // The amount stays: the message below always names the currency chosen beside it.
      symbol = key;
      update();
    },
  }, tokenMark(allAssets().find(a => a.symbol === key && inMode(a.id)), '', { badge: false })));
  const currency = h('div', { class: 'goal-tokens chips chips-icons', role: 'radiogroup', 'aria-label': t('pref.amounts.coin') }, tokens);
  const warning = infoTip({ text: t('agents.loop'), label: t('common.about', { topic: '/goal' }) });
  // Spoken, not drawn: an extra line would push the card around. The field's red border and the
  // disabled copy button show the problem, and the tooltip words it.
  const error = h('p', { class: 'sr-only', id: `goal-error-${++promptId}`, role: 'status' });
  const quote = h('pre', { class: 'agent-quote', tabindex: '0', role: 'region', 'aria-label': t('agents.messageLabel') });
  const copy = copyButton(() => quote.textContent, label, { variant: 'primary', block: true, collapse: false });
  function update() {
    limit.disabled = !goal.checked;
    const locked = !goal.checked || symbols.length < 2;
    tokens.forEach((chip, i) => {
      chip.setAttribute('aria-checked', String(symbols[i] === symbol));
      chip.disabled = locked;
    });
    const amount = `${limit.value || '…'} ${symbol}`;
    copy.disabled = goal.checked && (!limit.validity.valid || limit.valueAsNumber <= 0);
    const amountLabel = t('amount.inToken', { symbol });
    limit.setAttribute('aria-label', amountLabel);
    if (copy.disabled) {
      limit.setAttribute('aria-invalid', 'true');
      limit.setAttribute('aria-errormessage', error.id);
    } else {
      limit.removeAttribute('aria-invalid');
      limit.removeAttribute('aria-errormessage');
    }
    error.textContent = copy.disabled ? `${amountLabel} > 0` : '';
    if (copy.disabled) limit.setAttribute('data-tip', error.textContent);
    else limit.removeAttribute('data-tip');
    const message = playPrompt(t, addresses, { token, limit: goal.checked ? amount : null });
    if (quote.textContent !== message) {
      quote.textContent = message;
      quote.scrollTop = 0;
    }
  }
  goal.addEventListener('change', update);
  limit.addEventListener('input', update);
  update();
  return h('div', { class: 'agent-prompt' },
    initial ? h('div', { class: 'prompt-goal', role: 'group', 'aria-label': '/goal' },
      h('label', { class: 'check', dir: 'ltr' }, goal, ' /goal'),
      warning, h('div', { class: 'goal-value', dir: 'ltr' }, '± ', limit), currency, error) : null,
    quote, copy);
}
