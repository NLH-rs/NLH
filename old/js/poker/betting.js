// The price already includes the call. Only the pot grows by to_call.
export function raisePresets({ current_bet, pot, legal }) {
  const { min_raise_to: min, max_raise_to: max, to_call } = legal;
  const presets = [{ key: 'table.min', value: min }];
  for (const [key, fraction] of [['table.halfPot', 0.5], ['table.threeQuarterPot', 0.75], ['table.pot', 1]]) {
    const value = current_bet + Math.round((pot + to_call) * fraction);
    if (value > presets.at(-1).value && value < max) presets.push({ key, value });
  }
  presets.push({ key: 'table.tag.allin', value: max });
  return presets;
}

// A short stack can still shove over a call without making a full raise.
// Do not offer a second button when going all-in would only call.
export function shoveOnly({ current_bet, legal }) {
  return legal.all_in_to > current_bet && (legal.min_raise_to == null || legal.min_raise_to === legal.max_raise_to);
}

export function preActionType(choice, legal) {
  if (choice.kind === 'check_fold') return legal.can_check ? 'check' : legal.can_fold ? 'fold' : null;
  if (choice.kind === 'fold' && legal.can_fold) return 'fold';
  if (legal.can_check && ['check', 'call_any'].includes(choice.kind)) return 'check';
  if (legal.can_call && (choice.kind === 'call_any' || choice.call === legal.to_call)) return 'call';
  return null;
}
