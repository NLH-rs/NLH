// Profile: identity and key, payout settings, display preferences and the
// room's fair-play rules.

import { API_ORIGIN } from '../../config.js';
import * as api from '../core/api.js';
import { h, render } from '../core/dom.js';
import { fmtDateTime, isOnchain } from '../core/format.js';
import { t } from '../core/i18n.js';
import { playMoney, setPlayMoney, hasPlay } from '../core/mode.js';
import { felts, prefs, prefsChanged, setPref } from '../core/prefs.js';
import { allNotes, notesChanged } from '../core/players.js';
import { href } from '../core/router.js';
import { room } from '../core/room.js';
import { session, sessionChanged } from '../core/session.js';
import { account, allAssets, refreshAccount } from '../core/store.js';
import { card } from '../poker/cards.js';
import { brandMark, roomName } from '../ui/brand.js';
import { accentPicker } from '../ui/accent.js';
import { button } from '../ui/button.js';
import { avatar, busy, cardTitle, confirmButton, copyButton, emptyState, errorText, field, notify, segmented, sk, skeleton, toggle } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { languagePicker } from '../ui/language.js';
import { infoTip } from '../ui/tooltip.js';
import { joinPanel } from '../ui/join.js';
import { invitePanel } from '../ui/invite.js';
import { openDeposit } from './cashier.js';
import { handRow } from '../ui/hands.js';
import { agentGuestCard, agentsCard } from '../ui/agents.js';

/** The room's fair-play rules: an icon and the key of the rule (`fair.<rule>.title` and `.text`). */
const FAIR_PLAY = [
  ['shield', 'seat'],
  ['spark', 'random'],
  ['cards', 'shuffle'],
  ['topup', 'rathole'],
  ['clock', 'clock'],
  ['users', 'network'],
];

export function mountProfile(root) {
  const page = h('div', { class: 'page profile' });
  render(root, page);
  let revealed = null;
  let handsDialog = null;
  let handsButton = null;
  let agents = null; // the AI agents card: kept across repaints (it shows a new key once)
  let updateAccount = null;

  const columns = (...groups) => h('div', { class: 'profile-columns' }, groups.map((group) => h('div', { class: 'profile-stack' }, group)));

  function paint() {
    updateAccount = null;
    if (handsDialog && handsDialog.player !== session.id) closeHands(false);
    if (!session.signedIn) {
      handsButton = null;
      render(
        page,
        columns([
          h('section', { class: 'welcome' }, brandMark(), h('h1', null, t('profile.welcome', { room: roomName() })), h('p', null, room.description || t('meta.default')), joinPanel({ autofocus: false })),
          agentGuestCard(),
        ], [preferences(), fairPlay()]),
        about(),
      );
      return;
    }
    const me = account.value?.me;
    const restoreHandsFocus = handsButton && document.activeElement === handsButton;
    handsButton = button({ label: t('profile.hands'), icon: 'history', class: 'profile-hands-open', collapse: false, 'aria-haspopup': 'dialog', onclick: openHands });
    handsButton.append(icon('chevron'));
    agents ??= agentsCard();
    const memberSince = me ? since(me) : sk('line', 'w-60');
    const payout = me ? payoutCard(me) : payoutSkeleton();
    // Only fill the placeholders once. Account polling must not reset a
    // pending sign-out, a payout edit or an invitation being copied.
    if (!me) updateAccount = (data) => {
      if (!data?.me) return;
      updateAccount = null;
      memberSince.replaceWith(since(data.me));
      const invitation = invitePanel();
      if (invitation) payout.before(invitation);
      payout.replaceWith(payoutCard(data.me));
    };
    render(page, identity(memberSince), columns(
      [handsButton, keyCard(), me ? invitePanel() : null, payout, notesCard()],
      [preferences(), agents, fairPlay()],
    ), about());
    if (restoreHandsFocus) handsButton.focus({ preventScroll: true });
  }

  function payoutSkeleton() {
    return h('section', { class: 'card' }, cardTitle('withdraw', t('profile.payout.title')), skeleton(t('profile.payout.loading'), [sk('btn'), h('div', { class: 'msg-sk' }), sk('btn'), sk('btn', 'lg')]));
  }

  function since(me) {
    return h('p', { class: 'muted' }, t('profile.since', { date: fmtDateTime(me.created_at) }));
  }

  function identity(memberSince) {
    return h(
      'section',
      { class: 'card identity' },
      avatar(session.name, session.id, 'xl'),
      h('div', null, h('h1', null, session.name), memberSince, h('code', { class: 'muted small' }, session.id)),
      allAssets().some(isOnchain) ? button({ label: t('cashier.tab.deposit'), icon: 'deposit', variant: 'primary', 'aria-haspopup': 'dialog', onclick: () => openDeposit() }) : null,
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
    const status = h('p', { class: 'sr-only', role: 'status' });
    const content = h('div');
    const results = h('div', { class: 'profile-hands-results', tabindex: '-1', role: 'region', 'aria-label': t('profile.handsResults') }, status, content);
    const cursors = [null];
    const newest = button({ label: t('hands.newest'), icon: 'first', variant: 'ghost', onclick: () => load(null, 1) });
    const newer = button({ label: t('hands.newer'), icon: 'arrow_left', variant: 'ghost', disabled: true });
    const older = button({ label: t('hands.older'), icon: 'arrow_right', variant: 'ghost', disabled: true });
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
        h('h2', { id: 'profile-hands-title' }, t('profile.hands')),
        button({ label: t('profile.handsClose'), icon: 'close', iconOnly: true, variant: 'ghost', autofocus: true, onclick: () => closeHands() }),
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
      status.textContent = t('hands.loading');
      render(content, h('div', { class: 'hand-list', 'aria-hidden': 'true' }, Array.from({ length: 3 }, () =>
        h('div', { class: 'hand-row sk-hand' }, h('span', { class: 'hr-main' }, sk('line', 'w-50'), sk('line', 'w-70')), sk('box')),
      )));
      try {
        const { hands, next } = await api.fetchHands({ player, before });
        if (handsDialog !== opened) return;
        // Paging means nothing until there is a page to leave.
        footer.hidden = number === 1 && !hands.length;
        if (hands.length) {
          render(content, h('ul', { class: 'hand-list', role: 'list' }, hands.map((hand) => h('li', null, handRow(hand, player)))));
          status.textContent = t('hands.page', { page: number, count: hands.length });
        } else {
          // The placeholder goes in every outcome: an empty page says so in its place.
          status.textContent = t(before ? 'hands.noOlder' : 'hands.none');
          render(content, emptyState({ iconName: 'history', title: t(before ? 'hands.noOlderTitle' : 'hands.noneTitle') }));
        }
        if (next) {
          older.onclick = () => load(next, number + 1);
          older.disabled = false;
        }
      } catch (error) {
        if (handsDialog !== opened) return;
        status.textContent = t('hands.loadFailedStatus', { error: errorText(error) });
        render(content, emptyState({ iconName: 'warning', title: t('hands.loadFailed'), text: errorText(error), action: button({ label: t('common.tryAgain'), icon: 'refresh', variant: 'primary', collapse: false, onclick: () => load(before, number) }) }));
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
      cardTitle('note', t('profile.notes')),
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
      label: t('profile.key.new'),
      confirmLabel: t('profile.key.newConfirm'),
      icon: 'refresh',
      variant: 'secondary',
      onConfirm: (b) =>
        busy(b, async () => {
          const previous = session.token;
          const { token } = await api.post('/v1/me/token');
          if (session.token !== previous) return;
          session.replaceToken(token);
          revealed = token;
          paint();
        }),
    });
    const signOut = confirmButton({ label: t('profile.key.signOut'), confirmLabel: t('profile.key.signOutConfirm'), icon: 'logout', variant: 'danger', collapse: false, block: true, class: 'profile-signout', onConfirm: () => session.signOut() });
    return h(
      'section',
      { class: 'card' },
      cardTitle('key', t('profile.key.title'), t('profile.key.info')),
      revealed ? h('div', { class: 'key-reveal compact' }, h('code', { class: 'key-value' }, revealed), copyButton(revealed, t('profile.key.copyNew'), { variant: 'secondary', block: true })) : null,
      h('div', { class: 'row-actions' }, copyButton(() => session.token, t('profile.key.copy'), { variant: 'secondary' }), rotate),
      signOut,
    );
  }

  function payoutCard(me) {
    const address = h('input', { class: 'input mono', type: 'text', placeholder: t('profile.payout.placeholder'), value: me?.payout_address ?? '', 'aria-label': t('profile.payout.address'), autocomplete: 'off', spellcheck: 'false' });
    let auto = Boolean(me?.auto_withdraw);
    const save = button({ type: 'submit', label: t('profile.payout.save'), icon: 'check', variant: 'primary', block: true });
    const addressField = field({ label: t('profile.payout.address'), control: address, info: t('profile.payout.addressInfo') });
    const form = h(
      'form',
      { class: 'card', novalidate: true },
      cardTitle('withdraw', t('profile.payout.title')),
      addressField.el,
      toggle({ label: t('profile.payout.auto'), hint: t('profile.payout.autoHint'), checked: auto, onChange: (v) => (auto = v) }),
      save,
    );
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      busy(save, async () => {
        const value = address.value.trim();
        await api.put('/v1/me/payout', { address: value || null, auto_withdraw: auto });
        notify(t('profile.payout.saved'));
        refreshAccount();
      });
    });
    return form;
  }

  function preferences() {
    const feltSwatches = h(
      'div',
      { class: 'swatches', role: 'radiogroup', 'aria-label': t('pref.felt.label') },
      felts().map((f) => h('button', { type: 'button', role: 'radio', class: `swatch felt-${f}`, 'aria-checked': String(prefs.felt === f), 'aria-label': f === 'room' ? t('pref.felt.room', { room: roomName() }) : t(`pref.felt.${f}`), vars: f === 'room' ? roomSwatch() : null, onclick: () => setPref('felt', f) })),
    );
    return h(
      'section',
      { class: 'card prefs' },
      cardTitle('palette', t('pref.title')),
      hasPlay() ? toggle({ label: t('network.play'), hint: t('pref.playHint'), checked: playMoney(), onChange: setPlayMoney }) : null,
      prefRow(t('pref.language'), languagePicker()),
      prefRow(t('pref.theme'), segmented({ label: t('pref.theme'), value: prefs.theme, items: [{ key: 'system', label: t('pref.theme.system'), icon: 'monitor' }, { key: 'dark', label: t('pref.theme.dark'), icon: 'moon' }, { key: 'light', label: t('pref.theme.light'), icon: 'sun' }], onChange: (v) => setPref('theme', v) })),
      prefRow(t('pref.accent'), accentPicker()),
      prefRow(t('pref.deck'), h('div', { class: 'deck-pick' }, segmented({ label: t('pref.deck.label'), value: prefs.deck, items: [{ key: 'two', label: t('pref.deck.two') }, { key: 'four', label: t('pref.deck.four') }], onChange: (v) => setPref('deck', v) }), h('span', { class: 'deck-preview' }, card(12), card(25), card(38), card(51)))),
      prefRow(t('pref.felt'), feltSwatches),
      prefRow(t('pref.amounts'), segmented({ label: t('pref.amounts.label'), value: prefs.amounts, items: [{ key: 'chips', label: t('pref.amounts.chips') }, { key: 'coin', label: t('pref.amounts.coin') }, { key: 'bb', label: t('pref.amounts.bb') }], onChange: (v) => setPref('amounts', v) })),
      toggle({ label: t('pref.sound'), checked: prefs.sound, onChange: (v) => setPref('sound', v) }),
      toggle({ label: t('pref.haptics'), hint: t('pref.hapticsHint'), checked: prefs.haptics, onChange: (v) => setPref('haptics', v) }),
      toggle({ label: t('pref.handHints'), hint: t('pref.handHintsHint'), checked: prefs.handHints, onChange: (v) => setPref('handHints', v) }),
    );
  }

  function roomSwatch() {
    const colours = { ...room.theme.light, ...room.theme.dark };
    return { 'sw-hi': colours.felt_hi ?? colours.felt_mid, 'sw-lo': colours.felt_lo ?? colours.felt_mid };
  }

  function prefRow(label, control) {
    return h('div', { class: 'pref-row' }, h('span', { class: 'pref-label' }, label), control);
  }

  function fairPlay() {
    return h('section', { class: 'card' }, cardTitle('shield', t('fair.title')), h('ul', { class: 'fair' }, FAIR_PLAY.map(([i, rule]) => h('li', null, icon(i), h('strong', null, t(`fair.${rule}.title`)), infoTip({ text: t(`fair.${rule}.text`), label: t('common.about', { topic: t(`fair.${rule}.title`) }) })))));
  }

  function about() {
    const links = room.links.filter((l) => /^(https:\/\/|\/(?!\/))/.test(l.url));
    return [
      links.length ? h('section', { class: 'card' }, cardTitle('info', t('about.title', { room: roomName() })), h('ul', { class: 'room-links' }, links.map((l) => h('li', null, h('a', { href: l.url, target: l.url.startsWith('/') ? null : '_blank', rel: 'noopener noreferrer' }, h('span', null, l.label), icon('external')))))) : null,
      h('p', { class: 'page-foot' }, t('about.foot', { room: roomName(), api: API_ORIGIN })),
    ];
  }

  paint();
  const releases = [notesChanged.on(() => !page.contains(document.activeElement) && paint()), sessionChanged.on(() => ((revealed = null), (agents = null), paint())), account.changed.on((data) => updateAccount?.(data)), prefsChanged.on((key) => key !== 'sound' && key !== 'haptics' && key !== 'accent' && paint())];
  return {
    destroy() {
      closeHands(false);
      for (const release of releases) release();
    },
  };
}
