// Profile: identity and key, payout settings, display preferences and the
// room's fair-play rules.

import { API_ORIGIN } from '../../config.js';
import * as api from '../core/api.js';
import { h, render } from '../core/dom.js';
import { fmtDateTime } from '../core/format.js';
import { felts, prefs, prefsChanged, setPref } from '../core/prefs.js';
import { allNotes, notesChanged } from '../core/players.js';
import { href } from '../core/router.js';
import { room } from '../core/room.js';
import { session, sessionChanged } from '../core/session.js';
import { account, refreshAccount } from '../core/store.js';
import { card } from '../poker/cards.js';
import { brandMark, roomName } from '../ui/brand.js';
import { avatar, busy, confirmButton, copyButton, emptyState, errorText, notify, segmented, sk, skeleton, skRow, toggle } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { joinPanel } from '../ui/join.js';
import { handRow } from '../ui/hands.js';
import { agentGuestCard, agentsCard } from '../ui/agents.js';

const FAIR_PLAY = [
  ['shield', 'One seat per player', 'An account sits at a table once, and plays a limited number of tables at a time.'],
  ['spark', 'Random seating', 'Quick seat picks a random table and seat, so friends cannot arrange to sit together.'],
  ['cards', 'Secure shuffle', 'The room uses the operating system\'s cryptographic random generator to shuffle each deck. Other players cannot see your hole cards during play.'],
  ['topup', 'No ratholing', 'Leave a game with a big stack and come back within the hour: you bring at least what you left with.'],
  ['clock', 'Shot clock', 'Every decision has a timer. Players who keep timing out are removed from the table.'],
  ['users', 'Network checks', 'The room can keep accounts from the same connection apart at the same table and tournament.'],
];

export function mountProfile(root) {
  const page = h('div', { class: 'page profile' });
  render(root, page);
  let revealed = null;
  let handsDialog = null;
  let handsButton = null;
  let agents = null; // the AI agents card: kept across repaints (it shows a new key once)

  function paint() {
    if (handsDialog && handsDialog.player !== session.id) closeHands(false);
    if (!session.signedIn) {
      handsButton = null;
      render(
        page,
        h('section', { class: 'welcome' }, brandMark(), h('h1', null, `Welcome to ${roomName()}`), room.description ? h('p', null, room.description) : null, joinPanel({ onReady: paint })),
        agentGuestCard(),
        preferences(),
        fairPlay(),
        about(),
      );
      return;
    }
    const me = account.value?.me;
    const restoreHandsFocus = handsButton && document.activeElement === handsButton;
    handsButton = h('button', { type: 'button', class: 'btn profile-hands-open', 'aria-haspopup': 'dialog', onclick: openHands }, icon('history'), 'My hands', icon('chevron'));
    agents ??= agentsCard();
    render(page, identity(me), handsButton, notesCard(), keyCard(), agents, me ? payoutCard(me) : payoutSkeleton(), preferences(), fairPlay(), about());
    if (restoreHandsFocus) handsButton.focus({ preventScroll: true });
  }

  function payoutSkeleton() {
    return h('section', { class: 'card' }, h('h2', null, icon('up_arrow'), 'Payouts'), skeleton('Loading payout settings', [sk('line', 'w-30'), sk('btn'), skRow('pill', ['w-60', 'w-80']), sk('btn', 'lg')]));
  }

  function identity(me) {
    return h(
      'section',
      { class: 'card identity' },
      avatar(session.name, session.id, 'xl'),
      h('div', null, h('h1', null, session.name), me ? h('p', { class: 'muted' }, `Playing since ${fmtDateTime(me.created_at)}`) : sk('line', 'w-60'), h('code', { class: 'muted small' }, session.id)),
    );
  }

  function closeHands(restoreFocus = true) {
    if (!handsDialog) return;
    const { el } = handsDialog;
    handsDialog = null;
    el.close();
    el.remove();
    if (restoreFocus) handsButton?.focus({ preventScroll: true });
  }

  function openHands() {
    if (handsDialog || !session.signedIn) return;
    const player = session.id;
    const status = h('p', { class: 'profile-hands-status muted', role: 'status' });
    const content = h('div');
    const results = h('div', { class: 'profile-hands-results', tabindex: '-1', role: 'region', 'aria-label': 'Hand history results' }, status, content);
    const cursors = [null];
    const newest = h('button', { type: 'button', class: 'btn btn-ghost', onclick: () => load(null, 1) }, 'Newest');
    const newer = h('button', { type: 'button', class: 'btn btn-ghost', disabled: true }, 'Newer');
    const older = h('button', { type: 'button', class: 'btn btn-ghost', disabled: true }, 'Older');
    const footer = h('footer', null, newest, newer, older);
    const dialog = h(
      'dialog',
      {
        class: 'profile-hands-dialog',
        'aria-labelledby': 'profile-hands-title',
        oncancel: (event) => {
          event.preventDefault();
          closeHands();
        },
      },
      h('header', null,
        h('h2', { id: 'profile-hands-title' }, 'My hands'),
        h('button', { type: 'button', class: 'icon-btn', 'aria-label': 'Close My hands', autofocus: true, onclick: () => closeHands() }, icon('close')),
      ),
      results,
      footer,
    );
    const opened = { el: dialog, player };
    handsDialog = opened;
    root.append(dialog);
    dialog.showModal();
    load(null, 1, false);

    async function load(before, number, moveFocus = true) {
      if (moveFocus) results.focus({ preventScroll: true });
      results.scrollTop = 0;
      cursors[number - 1] = before;
      newest.disabled = newer.disabled = older.disabled = true;
      newer.onclick = null;
      older.onclick = null;
      status.textContent = 'Loading hands...';
      render(content, h('div', { class: 'hand-list', 'aria-hidden': 'true' }, Array.from({ length: 3 }, () =>
        h('div', { class: 'hand-row sk-hand' }, h('span', { class: 'hr-main' }, sk('line', 'w-50'), sk('line', 'w-70')), sk('box')),
      )));
      try {
        const { hands, next } = await api.fetchHands({ player, before });
        if (handsDialog !== opened) return;
        status.classList.toggle('sr-only', !hands.length);
        // Paging means nothing until there is a page to leave.
        footer.hidden = number === 1 && !hands.length;
        if (hands.length) {
          render(content, h('ul', { class: 'hand-list', role: 'list' }, hands.map((hand) => h('li', null, handRow(hand, player)))));
          status.textContent = `Page ${number}. ${hands.length} ${hands.length === 1 ? 'hand' : 'hands'}.`;
        } else {
          // The placeholder goes in every outcome: an empty page says so in its place.
          status.textContent = before ? 'No older hands.' : 'You have not played any hands yet.';
          render(content, emptyState({ iconName: 'history', title: before ? 'No older hands' : 'No hands yet', text: before ? 'That was the first hand you played.' : 'Every hand you play shows up here, with its replay.' }));
        }
        if (next) {
          older.onclick = () => load(next, number + 1);
          older.disabled = false;
        }
      } catch (error) {
        if (handsDialog !== opened) return;
        status.textContent = `Could not load hands. ${errorText(error)}`;
        render(content, h('button', { type: 'button', class: 'btn btn-ghost', onclick: () => load(before, number) }, 'Try again'));
      }
      newest.disabled = newer.disabled = number === 1;
      if (number > 1) newer.onclick = () => load(cursors[number - 2], number - 1);
    }
  }

  function notesCard() {
    const notes = allNotes();
    if (!notes.length) return null;
    return h(
      'section',
      { class: 'card' },
      h('h2', null, icon('info'), 'Player notes'),
      h(
        'ul',
        { class: 'note-list' },
        notes.map((n) =>
          h('li', null, h('a', { href: href('player', n.player) }, h('i', { class: 'note-dot', dataset: { label: n.label ?? 'none' }, 'aria-hidden': 'true' }), h('span', { class: 'nl-text' }, h('strong', null, n.name), n.text ? h('small', null, n.text) : null), icon('chevron'))),
        ),
      ),
    );
  }

  function keyCard() {
    const rotate = confirmButton({
      label: 'Issue a new key',
      confirmLabel: 'Tap again to replace',
      iconName: 'key',
      className: 'btn-ghost',
      onConfirm: (b) =>
        busy(b, async () => {
          const { token } = await api.post('/v1/me/token');
          session.replaceToken(token);
          revealed = token;
          paint();
        }),
    });
    const signOut = confirmButton({ label: 'Sign out', confirmLabel: 'Tap again: you need your key to come back', iconName: 'logout', className: 'btn-ghost btn-block danger', onConfirm: () => session.signOut() });
    return h(
      'section',
      { class: 'card' },
      h('h2', null, icon('key'), 'Account key'),
      h('p', null, 'Your key is your login on any device. Keep it private. If someone else may have it, issue a new key to disable the old one immediately.'),
      revealed ? h('div', { class: 'key-reveal compact' }, h('code', { class: 'key-value' }, revealed), copyButton(revealed, 'Copy new key', 'btn-block')) : null,
      h('div', { class: 'row-actions' }, copyButton(() => session.token, 'Copy my key'), rotate),
      signOut,
    );
  }

  function payoutCard(me) {
    const address = h('input', { class: 'input mono', type: 'text', placeholder: '0x... (optional)', value: me?.payout_address ?? '', 'aria-label': 'Payout address', autocomplete: 'off', spellcheck: 'false' });
    let auto = Boolean(me?.auto_withdraw);
    const save = h('button', { type: 'submit', class: 'btn btn-primary btn-block' }, icon('check'), 'Save payout settings');
    const form = h(
      'form',
      { class: 'card', novalidate: true },
      h('h2', null, icon('up_arrow'), 'Payouts'),
      h('div', { class: 'field' }, h('label', null, 'Payout address'), address, h('small', null, 'Used by default for withdrawals on every network.')),
      toggle({ label: 'Auto-withdraw', hint: 'Send cash-outs and prizes on chain automatically', checked: auto, onChange: (v) => (auto = v) }),
      save,
    );
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      busy(save, async () => {
        const value = address.value.trim();
        await api.put('/v1/me/payout', { address: value || null, auto_withdraw: auto });
        notify('Payout settings saved.');
        refreshAccount();
      });
    });
    return form;
  }

  function preferences() {
    const feltSwatches = h(
      'div',
      { class: 'swatches', role: 'radiogroup', 'aria-label': 'Felt colour' },
      felts().map((f) => h('button', { type: 'button', role: 'radio', class: `swatch felt-${f}`, 'aria-checked': String(prefs.felt === f), 'aria-label': f === 'room' ? `${roomName()} felt` : f, vars: f === 'room' ? roomSwatch() : null, onclick: () => setPref('felt', f) })),
    );
    return h(
      'section',
      { class: 'card prefs' },
      h('h2', null, icon('spark'), 'Look and feel'),
      prefRow('Theme', segmented({ label: 'Theme', value: prefs.theme, items: [{ key: 'system', label: 'Auto', icon: 'monitor' }, { key: 'dark', label: 'Dark', icon: 'moon' }, { key: 'light', label: 'Light', icon: 'sun' }], onChange: (v) => setPref('theme', v) })),
      prefRow('Deck', h('div', { class: 'deck-pick' }, segmented({ label: 'Deck colours', value: prefs.deck, items: [{ key: 'two', label: 'Two colours' }, { key: 'four', label: 'Four colours' }], onChange: (v) => setPref('deck', v) }), h('span', { class: 'deck-preview' }, card(12), card(25), card(38), card(51)))),
      prefRow('Felt', feltSwatches),
      prefRow('Amounts', segmented({ label: 'Show amounts in', value: prefs.amounts, items: [{ key: 'chips', label: 'Chips' }, { key: 'coin', label: 'Token' }, { key: 'bb', label: 'Big blinds' }], onChange: (v) => setPref('amounts', v) })),
      toggle({ label: 'Sound on your turn', checked: prefs.sound, onChange: (v) => setPref('sound', v) }),
      toggle({ label: 'Vibrate on your turn', hint: 'On phones that support it', checked: prefs.haptics, onChange: (v) => setPref('haptics', v) }),
      toggle({ label: 'Name my hand', hint: 'Show your best hand (such as "Pair of Kings") under your cards', checked: prefs.handHints, onChange: (v) => setPref('handHints', v) }),
    );
  }

  function roomSwatch() {
    const t = { ...room.theme.light, ...room.theme.dark };
    return { 'sw-hi': t.felt_hi ?? t.felt_mid, 'sw-lo': t.felt_lo ?? t.felt_mid };
  }

  function prefRow(label, control) {
    return h('div', { class: 'pref-row' }, h('span', { class: 'pref-label' }, label), control);
  }

  function fairPlay() {
    return h('section', { class: 'card' }, h('h2', null, icon('shield'), 'Fair play'), h('ul', { class: 'fair' }, FAIR_PLAY.map(([i, title, text]) => h('li', null, icon(i), h('div', null, h('strong', null, title), h('p', null, text))))));
  }

  function about() {
    const links = room.links.filter((l) => /^(https:\/\/|\/(?!\/))/.test(l.url));
    return [
      links.length ? h('section', { class: 'card' }, h('h2', null, icon('info'), `About ${roomName()}`), h('ul', { class: 'room-links' }, links.map((l) => h('li', null, h('a', { href: l.url, target: l.url.startsWith('/') ? null : '_blank', rel: 'noopener noreferrer' }, h('span', null, l.label), icon('external')))))) : null,
      h('p', { class: 'page-foot' }, `${roomName()} runs on NLH | ${API_ORIGIN}`),
    ];
  }

  paint();
  const releases = [notesChanged.on(() => !page.contains(document.activeElement) && paint()), sessionChanged.on(() => ((revealed = null), (agents = null), paint())), account.changed.on(() => !page.contains(document.activeElement) && paint()), prefsChanged.on((key) => key !== 'sound' && key !== 'haptics' && paint())];
  return {
    destroy() {
      closeHands(false);
      for (const release of releases) release();
    },
  };
}
