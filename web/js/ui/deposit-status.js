// What a person sees between sending money and having it: a calm "waiting" line
// that says nothing needs doing, then, the moment the deposit is listed, a
// confirmation with the amount, the balance and the next step. The same words
// reach people who closed the window, as a toast.

import { depositArrived, outcome } from '../core/deposit-watch.js';
import { h } from '../core/dom.js';
import { baseAmount, tokenAmount } from '../core/format.js';
import { t } from '../core/i18n.js';
import { account, assetById } from '../core/store.js';
import { button } from './button.js';
import { toast } from './components.js';
import { icon } from './icons.js';
import { infoTip } from './tooltip.js';

let watching = 0; // open deposit views: they show arrivals themselves

const credited = (deposit, asset) => `${tokenAmount(deposit.chips, asset) ?? deposit.chips} ${asset?.symbol ?? deposit.asset}`;
const received = (deposit, asset) => `${baseAmount(deposit.amount, asset)} ${asset?.symbol ?? deposit.asset}`;

/** `{ kind, text }` for one arrived deposit: `success` when credited, else `warning`. */
export function describe(deposit) {
  const asset = assetById(deposit.asset);
  switch (outcome(deposit)) {
    case 'credited': return { kind: 'success', text: t('cashier.depositCredited', { amount: credited(deposit, asset) }) };
    case 'dust': return { kind: 'warning', text: t('cashier.depositDust', { amount: received(deposit, asset) }) };
    default: return { kind: 'warning', text: t('cashier.depositRejected', { amount: received(deposit, asset) }) };
  }
}

/** Toasts for deposits that arrive while no deposit view is open. Call once at start-up. */
export function announceDeposits() {
  return depositArrived.on((list) => {
    if (watching) return;
    for (const deposit of list) {
      const { kind, text } = describe(deposit);
      toast(text, { kind: kind === 'success' ? 'success' : 'error', timeout: 8000 });
    }
  });
}

/**
 * The status block of a deposit view. `asset` and `needed` (chips) are what a game
 * asked for, if any; `onDone` closes the dialog it sits in (a page has none).
 * Returns `{ el, setPhase, destroy }`; `setPhase('submitted' | 'confirmed' | null)`
 * follows a browser-wallet payment.
 */
export function depositStatus({ asset = null, needed = 0, onDone = null } = {}) {
  const el = h('div', { class: 'deposit-status', role: 'status', 'aria-live': 'polite' });
  let arrivals = [];
  let phase = null;

  function waiting() {
    const pulse = h('span', { class: 'deposit-pulse', 'aria-hidden': 'true' });
    if (phase) return [pulse, h('p', null, t(phase === 'confirmed' ? 'cashier.walletConfirmed' : 'cashier.walletSubmitted'))];
    // One short line; the reassurance (credited automatically, safe to close) is one tap away.
    return [pulse, h('p', null, t('cashier.depositListening')), infoTip({ text: t('cashier.depositWaiting'), label: t('cashier.depositListening') })];
  }

  function done() {
    const lines = arrivals.slice(0, 4).map(describe);
    const good = lines.some((line) => line.kind === 'success');
    // The reader's next step when a game is waiting for this money.
    let next = null;
    let enough = false;
    if (good && asset && needed > 0) {
      const have = account.balance(asset.id);
      enough = have >= needed;
      next = enough ? t('cashier.depositReady') : t('cashier.depositShort', { amount: `${tokenAmount(needed - have, asset)} ${asset.symbol}` });
    }
    const more = () => { arrivals = []; phase = null; paint(); };
    return [
      h('span', { class: `deposit-done-mark${good ? '' : ' is-warning'}` }, icon(good ? 'check' : 'warning')),
      h('div', { class: 'deposit-done-body' },
        h('strong', null, t(good ? 'cashier.depositReceived' : 'cashier.depositAttention')),
        h('ul', null, lines.map((line) => h('li', { class: line.kind }, line.text))),
        next ? h('p', { class: 'deposit-next' }, next) : null),
      h('div', { class: 'deposit-done-actions' },
        onDone ? button({ label: t(enough ? 'cashier.depositContinue' : 'cashier.depositDone'), icon: 'check', variant: 'primary', collapse: false, onclick: onDone }) : null,
        button({ label: t('cashier.depositMore'), icon: 'plus', variant: onDone ? 'ghost' : 'primary', collapse: false, onclick: more })),
    ];
  }

  function paint() {
    const finished = arrivals.length > 0;
    el.dataset.state = finished ? 'done' : phase ? 'sent' : 'waiting';
    el.replaceChildren(...(finished ? done() : waiting()));
  }

  watching += 1;
  const off = depositArrived.on((list) => { arrivals = [...list, ...arrivals]; paint(); });
  paint();
  return {
    el,
    setPhase(next) {
      phase = next === 'submitted' || next === 'confirmed' ? next : null;
      if (!arrivals.length) paint();
    },
    destroy() {
      watching -= 1;
      off();
    },
  };
}
