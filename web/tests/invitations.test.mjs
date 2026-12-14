import assert from 'node:assert/strict';
import test from 'node:test';
import { playerNumber, invitationLink, captureInvitation, clearInvitation, invitedBy } from '../js/core/invitations.js';

test('only canonical decimal player numbers are invitations', () => {
  for (const search of ['?', '?0', '?-2', '?001', '?123&foo', '?9007199254740992', '?request=123']) {
    assert.equal(playerNumber(search), null);
  }
  assert.equal(playerNumber('?123'), 123);
  assert.equal(invitationLink('https://room.test', '/table/game?key=secret#token', 123), 'https://room.test/table/game?123');
});

test('an invitation survives navigation and is consumed once', () => {
  const storage = new Map();
  globalThis.sessionStorage = { setItem: storage.set.bind(storage), getItem: storage.get.bind(storage), removeItem: storage.delete.bind(storage) };
  captureInvitation('?456');
  captureInvitation('');
  assert.equal(invitedBy, 456);
  clearInvitation();
  captureInvitation('');
  assert.equal(invitedBy, null);
});
