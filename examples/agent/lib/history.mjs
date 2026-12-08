// Reconstructs a readable action log of the live hand by diffing consecutive table views.
// The live view has no action list (the history API only has finished hands) and pushes are
// coalesced, so this is best effort: it can miss an intermediate action but never invents one.
import { cardsStr } from './cards.mjs';

export class HandTracker {
  constructor() { this.reset(null); }
  reset(handNumber) { this.handNumber = handNumber; this.prev = null; this.lines = []; }

  /** @param nameOf (seat) => display name */
  observe(table, nameOf) {
    const hand = table.hand;
    if (!hand || table.hand_number == null) return;
    if (table.hand_number !== this.handNumber) this.reset(table.hand_number);
    const prev = this.prev;
    if (prev) {
      if (hand.street !== prev.street) this.lines.push(`-- ${hand.street}: ${cardsStr(hand.board)}`);
      for (const p of hand.players) {
        if (!p.occupied) continue;
        const o = prev.players.find((x) => x.seat === p.seat);
        if (!o) continue;
        const who = nameOf(p.seat);
        if (p.folded && !o.folded) this.lines.push(`${who} folds`);
        else if (hand.street === prev.street && p.street_bet > o.street_bet) {
          const verb = p.all_in ? 'all-in' : o.street_bet === 0 && prev.current_bet === 0 ? 'bets' : p.street_bet > prev.current_bet ? 'raises' : 'calls';
          this.lines.push(`${who} ${verb} to ${p.street_bet}`);
        } else if (hand.street === prev.street && prev.actor === p.seat && hand.actor !== p.seat && !p.folded && p.committed === o.committed) {
          this.lines.push(`${who} checks`);
        }
      }
    } else {
      this.lines.push(`blinds ${hand.small_blind}/${hand.big_blind}, button ${nameOf(hand.button)}`);
    }
    this.prev = { street: hand.street, actor: hand.actor, current_bet: hand.current_bet, players: hand.players.map((p) => ({ ...p })) };
  }
}
