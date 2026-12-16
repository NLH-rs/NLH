// Turn alerts: a short synthesized chime and a vibration, both optional
// (Profile > Preferences). No audio files are loaded.

import { prefs } from '../core/prefs.js';

let context = null;

function tone(freq, start, duration, gain) {
  const osc = context.createOscillator();
  const amp = context.createGain();
  osc.type = 'sine';
  osc.frequency.value = freq;
  amp.gain.setValueAtTime(0.0001, context.currentTime + start);
  amp.gain.exponentialRampToValueAtTime(gain, context.currentTime + start + 0.015);
  amp.gain.exponentialRampToValueAtTime(0.0001, context.currentTime + start + duration);
  osc.connect(amp).connect(context.destination);
  osc.start(context.currentTime + start);
  osc.stop(context.currentTime + start + duration + 0.02);
}

/** Browsers allow audio only after a user gesture: unlock on the first one. */
function unlock() {
  if (context || !window.AudioContext) return;
  context = new AudioContext();
}
window.addEventListener('pointerdown', unlock, { once: true, capture: true });
window.addEventListener('keydown', unlock, { once: true, capture: true });

export function yourTurn() {
  if (prefs.sound && context) {
    if (context.state === 'suspended') context.resume();
    tone(880, 0, 0.18, 0.08);
    tone(1320, 0.11, 0.22, 0.06);
  }
  buzz([40, 60, 40]);
}

/** Vibrates when allowed: browsers refuse (and log) it before the visitor has touched the page. */
function buzz(pattern) {
  if (prefs.haptics && (navigator.userActivation?.hasBeenActive ?? true)) navigator.vibrate?.(pattern);
}

export function hurry() {
  if (prefs.sound && context) tone(660, 0, 0.12, 0.05);
  buzz(25);
}
