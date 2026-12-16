import assert from 'node:assert/strict';
import test from 'node:test';

const { VIDEO_DEBOUNCE_MS, VideoGate } = await import('../js/rtc/video-gate.js');

function setup(t) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = { wanted: true, open: true, sent: [] };
  const gate = new VideoGate({
    wanted: () => state.wanted,
    send: (enabled) => {
      if (!state.open) return false;
      state.sent.push(enabled);
      return true;
    },
  });
  const settle = () => t.mock.timers.tick(VIDEO_DEBOUNCE_MS);
  return { state, gate, settle };
}

test('nothing is sent while video stays wanted: the server forwards by default', (t) => {
  const { gate, settle, state } = setup(t);
  gate.update();
  settle();
  assert.deepEqual(state.sent, []);
});

test('hiding and showing the tiles is sent once per change, after the debounce', (t) => {
  const { gate, settle, state } = setup(t);
  state.wanted = false;
  gate.update();
  t.mock.timers.tick(VIDEO_DEBOUNCE_MS - 1);
  assert.deepEqual(state.sent, []);
  settle();
  assert.deepEqual(state.sent, [false]);
  gate.update();
  settle();
  assert.deepEqual(state.sent, [false], 'unchanged: not repeated');
  state.wanted = true;
  gate.update();
  settle();
  assert.deepEqual(state.sent, [false, true]);
});

test('flicker inside the debounce window sends nothing', (t) => {
  const { gate, settle, state } = setup(t);
  state.wanted = false;
  gate.update();
  t.mock.timers.tick(100);
  state.wanted = true;
  gate.update();
  settle();
  assert.deepEqual(state.sent, []);
});

test('a reconnect starts from the server default and resends a hidden state', (t) => {
  const { gate, settle, state } = setup(t);
  state.wanted = false;
  gate.update();
  settle();
  assert.deepEqual(state.sent, [false]);
  gate.cancel();
  gate.reset();
  settle();
  assert.deepEqual(state.sent, [false, false]);
});

test('a send that could not be delivered is retried on the next update', (t) => {
  const { gate, settle, state } = setup(t);
  state.wanted = false;
  state.open = false;
  gate.update();
  settle();
  assert.deepEqual(state.sent, []);
  state.open = true;
  gate.update();
  settle();
  assert.deepEqual(state.sent, [false]);
});

test('cancel drops a pending change', (t) => {
  const { gate, settle, state } = setup(t);
  state.wanted = false;
  gate.update();
  gate.cancel();
  settle();
  assert.deepEqual(state.sent, []);
});
