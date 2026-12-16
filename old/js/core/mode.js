// A room preference, not a permission. Seats and history remain accessible
// through direct links even if the player switches lobbies mid-hand.
import { room } from './room.js';
import { session, sessionChanged } from './session.js';
import { allAssets, assetById, assetsChanged } from './store.js';

const choices = new Map();
const key = () => `nlh.playMoney.${session.id ?? 'guest'}`;
let available = false;
assetsChanged.on(() => { available = allAssets().some((asset) => asset.kind === 'play'); });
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

sessionChanged.on((event) => {
  if (!event?.registered) return;
  const guest = selected('nlh.playMoney.guest');
  if (guest !== null) setPlayMoney(guest);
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
}
