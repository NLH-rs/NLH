// Profile: identity, agent access, invitations and preferences.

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
import { account, allAssets } from '../core/store.js';
import { card } from '../poker/cards.js';
import { brandMark, roomName } from '../ui/brand.js';
import { accentPicker } from '../ui/accent.js';
import { button, iconButton } from '../ui/button.js';
import { avatar, busy, cardTitle, confirmButton, copyButton, emptyState, errorText, segmented, sk, toggle } from '../ui/components.js';
import { icon } from '../ui/icons.js';
import { languagePicker } from '../ui/language.js';
import { joinPanel } from '../ui/join.js';
import { invitePanel } from '../ui/invite.js';
import { openDeposit } from './cashier.js';
import { handRow, handSkeletons } from '../ui/hands.js';
import { agentGuestCard, agentsCard } from '../ui/agents.js';

// The shell synchronously remounts the screen on a language change. Restore
// the visible panel before it looks up the focused language chip.
let resumePanel = 0;

export function mountProfile(root) {
  const club = document.documentElement.hasAttribute('data-club');
  let panel = club ? resumePanel : 0;
  const page = h('div', { class: 'page profile' });
  render(root, page);
  let revealed = null;
  let handsDialog = null;
  let handsButton = null;
  let keyDialog = null;
  let keyButton = null;
  let agents = null; // the AI agents card: kept across repaints (it shows a new key once)
  let updateAccount = null;

  const columns = (...groups) => h('div', { class: 'profile-columns' }, groups.map((group) => h('div', { class: 'profile-stack' }, group)));

  function clubPage(header, main) {
    const [links, foot] = about();
    const sections = [
      ['profile', session.signedIn ? 'nav.profile' : 'nav.join', main],
      ['palette', 'pref.title', preferences()],
    ];
    const tabs = h('div', { class: 'segmented profile-tabs', role: 'tablist', 'aria-label': t('title.profile') });
    const panels = sections.map(([name, label, content], i) => {
      const id = `profile-${name}`;
      tabs.append(h('button', {
        type: 'button', role: 'tab', id: `${id}-tab`, 'aria-controls': id,
        onclick: () => select(i),
      }, icon(name), h('span', null, t(label))));
      return h('div', { role: 'tabpanel', id, 'aria-labelledby': `${id}-tab` }, content);
    });
    // Keep the live forms, including partially edited goals and keys.
    function select(index) {
      panel = index;
      panels.forEach((el, i) => {
        el.hidden = i !== panel;
        tabs.children[i].tabIndex = i === panel ? 0 : -1;
        tabs.children[i].setAttribute('aria-selected', String(i === panel));
      });
    }
    tabs.addEventListener('keydown', (event) => {
      const step = document.documentElement.dir === 'rtl' ? -1 : 1;
      const next = { ArrowRight: panel + step, ArrowLeft: panel - step, Home: 0, End: panels.length - 1 }[event.key];
      if (next === undefined) return;
      event.preventDefault();
      select((next + panels.length) % panels.length);
      tabs.children[panel].focus();
    });
    select(panel);
    render(page, header, tabs, panels, links, h('footer', { class: 'profile-foot' }, foot, session.signedIn ? signOutButton() : null));
  }

  function paint() {
    updateAccount = null;
    if (handsDialog && handsDialog.player !== session.id) closeHands(false);
    if (!session.signedIn) {
      handsButton = null;
      const welcome = h('section', { class: 'welcome' }, brandMark(), h('h1', null, t('profile.welcome', { room: roomName() })), h('p', null, room.description || t('meta.default')), joinPanel({ autofocus: false }));
      if (club) clubPage(null, columns([welcome], [agentGuestCard()]));
      else render(page, columns([welcome, agentGuestCard()], [preferences()]), about());
      return;
    }
    const me = account.value?.me;
    const restoreHandsFocus = handsButton && document.activeElement === handsButton;
    handsButton = button({ label: t('profile.hands'), icon: 'history', class: 'profile-hands-open', collapse: false, 'aria-haspopup': 'dialog', onclick: openHands });
    handsButton.append(icon('chevron'));
    agents ??= agentsCard();
    const memberSince = me ? since(me) : sk('line', club ? 'profile-since-sk' : 'w-60');
    const invitation = me ? invitePanel() : h('div', { hidden: true });
    // Do not remount live forms when account polling fills the placeholders.
    if (!me) updateAccount = (data) => {
      if (!data?.me) return;
      updateAccount = null;
      memberSince.replaceWith(since(data.me));
      const panel = invitePanel();
      if (panel) invitation.replaceWith(panel);
      else invitation.remove();
    };
    if (club) clubPage(identity(memberSince), columns([agents.el], [invitation, notesCard()]));
    else render(page, identity(memberSince), columns(
      [handsButton, keyCard(), invitation, notesCard()],
      [preferences(), agents.el],
    ), about());
    if (restoreHandsFocus) handsButton.focus({ preventScroll: true });
  }

  function since(me) {
    return h('p', { class: 'muted' }, t('profile.since', { date: fmtDateTime(me.created_at) }));
  }

  function identity(memberSince) {
    const deposit = allAssets().some(isOnchain) ? button({ label: t('cashier.tab.deposit'), icon: 'deposit', variant: 'primary', class: 'identity-deposit', 'aria-haspopup': 'dialog', onclick: () => openDeposit() }) : null;
    keyButton = club ? button({ label: t('profile.key.title'), icon: 'key', class: 'key-open', 'aria-haspopup': 'dialog', collapse: false, onclick: openKey }) : null;
    return h(
      'section',
      { class: 'card identity' },
      avatar(session.name, session.id, club ? 'lg' : 'xl'),
      h('div', null,
        h('div', { class: 'identity-head' },
          h('h1', { dir: 'auto' }, session.name),
          club ? iconButton({ href: href('player', session.id), label: t('player.stats.title'), icon: 'external', class: 'identity-stats' }) : null),
        memberSince,
        h('code', { class: 'muted small', dir: 'ltr' }, session.id), club ? null : keyCard()),
      club ? h('div', { class: 'profile-actions', role: 'group', 'aria-label': t('nav.profile') },
        keyButton, handsButton, deposit) : deposit,
    );
  }

  function closeKey(restoreFocus = true) {
    if (!keyDialog) return;
    const { el } = keyDialog;
    keyDialog = null;
    el.close();
    el.remove();
    if (restoreFocus) keyButton?.focus({ preventScroll: true });
  }

  function openKey() {
    if (keyDialog || !session.signedIn) return;
    const body = h('div', { class: 'key-dialog-body' });
    const dialog = h('dialog', {
      class: 'key-dialog',
      'aria-labelledby': 'account-key-title',
      oncancel: (event) => {
        event.preventDefault();
        closeKey();
      },
    },
      h('header', null,
        h('h2', { id: 'account-key-title' }, icon('key'), t('profile.key.title')),
        button({ label: t('common.cancel'), icon: 'close', iconOnly: true, variant: 'ghost', autofocus: true, onclick: () => closeKey() })),
      body,
    );
    keyDialog = { el: dialog, paint: () => render(body, keyCard()) };
    root.append(dialog);
    dialog.showModal();
    keyDialog.paint();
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
      render(content, h('div', { class: 'hand-list', 'aria-hidden': 'true' }, club ? handSkeletons() : Array.from({ length: 3 }, () =>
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

  function signOutButton() {
    return confirmButton({ label: t('profile.key.signOut'), confirmLabel: t('profile.key.signOutConfirm'), icon: 'logout', variant: 'danger', collapse: false, block: !club, class: 'profile-signout', onConfirm: () => session.signOut() });
  }

  function keyCard() {
    const rotate = confirmButton({
      label: t('profile.key.new'),
      confirmLabel: t('profile.key.newConfirm'),
      icon: 'refresh',
      variant: 'secondary',
      collapse: !club,
      block: club,
      onConfirm: (b) =>
        busy(b, async () => {
          const previous = session.token;
          const { token } = await api.post('/v1/me/token');
          if (session.token !== previous) return;
          session.replaceToken(token);
          if (!page.isConnected) return;
          revealed = token;
          agents.refreshDefault();
          paint();
          keyDialog?.paint();
          page.querySelector('.key-copy')?.focus({ preventScroll: true });
        }),
    });
    const copy = copyButton(() => session.token, t(revealed ? 'profile.key.copyNew' : 'profile.key.copy'), {
      class: 'key-copy', variant: revealed ? 'primary' : 'secondary', collapse: !club && !revealed,
      block: club, 'aria-describedby': club ? 'account-key-info' : null,
    });
    const actions = h('div', { class: club ? 'key-actions' : 'row-actions' }, copy, rotate);
    const shown = revealed ? h('div', { class: 'key-reveal compact' }, h('code', { class: 'key-value', dir: 'ltr', tabindex: '0' }, revealed)) : null;
    if (club) return h('div', { class: 'key-card' }, h('p', { class: 'muted', id: 'account-key-info' }, t('profile.key.info')), shown, actions);
    return h('section', { class: 'card' },
      cardTitle('key', t('profile.key.title'), t('profile.key.info')),
      shown, actions, signOutButton());
  }

  function preferences() {
    const feltSwatches = h(
      'div',
      { class: 'swatches', role: 'radiogroup', 'aria-label': t('pref.felt.label') },
      felts().map((f) => h('button', { type: 'button', role: 'radio', class: `swatch felt-${f}`, 'aria-checked': String(prefs.felt === f), 'aria-label': f === 'room' ? t('pref.felt.room', { room: roomName() }) : t(`pref.felt.${f}`), vars: f === 'room' ? roomSwatch() : null, onclick: () => setPref('felt', f) })),
    );
    const display = [
      hasPlay() ? toggle({ label: t('network.play'), hint: t('pref.playHint'), checked: playMoney(), onChange: (value) => {
        setPlayMoney(value);
        refreshPrompts();
      } }) : null,
      prefRow(t('pref.language'), languagePicker()),
      prefRow(t('pref.theme'), segmented({ label: t('pref.theme'), value: prefs.theme, items: [{ key: 'system', label: t('pref.theme.system'), icon: 'monitor' }, { key: 'dark', label: t('pref.theme.dark'), icon: 'moon' }, { key: 'light', label: t('pref.theme.light'), icon: 'sun' }], onChange: (v) => setPref('theme', v) })),
      prefRow(t('pref.accent'), accentPicker()),
    ];
    const table = [
      prefRow(t('pref.deck'), h('div', { class: 'deck-pick' }, segmented({ label: t('pref.deck.label'), value: prefs.deck, items: [{ key: 'two', label: t('pref.deck.two') }, { key: 'four', label: t('pref.deck.four') }], onChange: (v) => setPref('deck', v) }), h('span', { class: 'deck-preview' }, card(12), card(25), card(38), card(51)))),
      prefRow(t('pref.felt'), feltSwatches),
      prefRow(t('pref.amounts'), segmented({ label: t('pref.amounts.label'), value: prefs.amounts, items: [{ key: 'chips', label: t('pref.amounts.chips') }, { key: 'coin', label: t('pref.amounts.coin') }, { key: 'bb', label: t('pref.amounts.bb') }], onChange: (v) => setPref('amounts', v) })),
      toggle({ label: t('pref.sound'), checked: prefs.sound, onChange: (v) => setPref('sound', v) }),
      toggle({ label: t('pref.haptics'), hint: t('pref.hapticsHint'), checked: prefs.haptics, onChange: (v) => setPref('haptics', v) }),
      toggle({ label: t('pref.handHints'), hint: t('pref.handHintsHint'), checked: prefs.handHints, onChange: (v) => setPref('handHints', v) }),
    ];
    if (club) return h('div', { class: 'profile-columns prefs' }, [display, table].map((rows) => h('div', { class: 'card' }, rows)));
    return h('section', { class: 'card prefs' }, cardTitle('palette', t('pref.title')), display, table);
  }

  function roomSwatch() {
    const colours = { ...room.theme.light, ...room.theme.dark };
    return { 'sw-hi': colours.felt_hi ?? colours.felt_mid, 'sw-lo': colours.felt_lo ?? colours.felt_mid };
  }

  // Both prompts list the active mode's assets and its default goal.
  function refreshPrompts() {
    agents?.refreshPrompt();
    const panel = page.querySelector('.invitation');
    if (!panel) return;
    const next = invitePanel();
    if (next) panel.replaceWith(next);
    else panel.remove();
  }

  function prefRow(label, control) {
    return h('div', { class: 'pref-row' }, h('span', { class: 'pref-label' }, label), control);
  }

  function about() {
    const links = room.links.filter((l) => /^(https:\/\/|\/(?!\/))/.test(l.url));
    return [
      links.length ? h('section', { class: 'card' }, cardTitle('info', t('about.title', { room: roomName() })), h('ul', { class: 'room-links' }, links.map((l) => h('li', null, h('a', { href: l.url, target: l.url.startsWith('/') ? null : '_blank', rel: 'noopener noreferrer' }, h('span', null, l.label), icon('external')))))) : null,
      h('p', { class: 'page-foot' }, t('about.foot', { room: roomName(), api: API_ORIGIN })),
    ];
  }

  paint();
  const releases = [notesChanged.on(() => !page.contains(document.activeElement) && paint()), sessionChanged.on(() => ((revealed = null), closeKey(false), (agents = null), (panel = 0), paint())), account.changed.on((data) => updateAccount?.(data)), prefsChanged.on((key) => {
    if (key === 'sound' || key === 'haptics' || key === 'accent') return;
    if (club) page.querySelector('.prefs').replaceWith(preferences());
    else paint();
  })];
  return {
    destroy() {
      if (club) {
        resumePanel = panel;
        queueMicrotask(() => { resumePanel = 0; });
      }
      closeHands(false);
      closeKey(false);
      for (const release of releases) release();
    },
  };
}
