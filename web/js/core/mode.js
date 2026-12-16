// A room preference, not a permission. Seats and history remain accessible
// through direct links even if the player switches lobbies mid-hand.
import { Emitter } from './emitter.js';
import { room } from './room.js';
import { session, sessionChanged } from './session.js';
import { allAssets, assetById, assetsChanged } from './store.js';

/** Fires with the new `playMoney()` value after the visitor (or a sign-in) changes the mode. */
export const modeChanged = new Emitter();
const choices = new Map();
const key = () => `nlh.playMoney.${session.id ?? 'guest'}`;
let available = false;
assetsChanged.on(() => {
  available = allAssets().some((asset) => asset.kind === 'play');
  announce();
});
export const hasPlay = () => available;

function selected(id = key()) {
  if (!choices.has(id)) {
    let saved;
    try {
      saved = localStorage.getItem(id);
    } catch { /* Storage is optional. */ }
    choices.set(id, saved == null ? null : saved === 'true');
  }
  return choices.get(id);
}

export const playMoney = () => hasPlay() && (selected() ?? room.play_money_default);

// Every way the effective mode can change (the toggle, a sign-in with another
// saved choice, the play currency appearing) is announced once, as a change.
let announced = false; // no play currency is known before the assets arrive
function announce() {
  const now = playMoney();
  if (now === announced) return;
  announced = now;
  modeChanged.emit(now);
}

sessionChanged.on((event) => {
  if (event?.registered) {
    const guest = selected('nlh.playMoney.guest');
    if (guest !== null) setPlayMoney(guest);
  }
  announce();
});

export function inMode(id) {
  const asset = assetById(id);
  return Boolean(asset) && (asset.kind === 'play') === playMoney();
}

export function setPlayMoney(enabled) {
  const id = key();
  choices.set(id, enabled);
  try {
    localStorage.setItem(id, String(enabled));
  } catch { /* Keep the selection for this session. */ }
  announce();
}
