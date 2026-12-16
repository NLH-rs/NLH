// The viewer's private note about a player: free text and a colour label,
// saved with PUT /v1/me/notes/{player} and removed with DELETE. Only the
// viewer ever sees it, in the editor and a preview on the player's seats.

import { h, render, vars } from '../core/dom.js';
import { t } from '../core/i18n.js';
import { deleteNote, LABELS, loadNotes, noteOf, notesChanged, saveNote } from '../core/players.js';
import { session, sessionChanged } from '../core/session.js';
import { button, iconButton } from './button.js';
import { fail, notify, sk } from './components.js';
import { icon } from './icons.js';
import { infoTip } from './tooltip.js';

const labelName = (label) => t(`note.label.${label ?? 'none'}`);

export function noteDot(note, fallback = false) {
  if (!note) return null;
  const title = fallback && !('showPopover' in HTMLElement.prototype)
    ? [t('note.privateLabel', { label: labelName(note.label) }), note.text].filter(Boolean).join('\n')
    : null;
  return h('i', { class: 'note-dot', dataset: { label: note.label ?? 'none' }, title, 'aria-hidden': 'true' });
}

let tooltipId = 0;

/** Uses the top layer so the preview neither sizes the seat nor clips to the felt. */
export function seatNote(plate, note) {
  const tooltip = h(
    'div',
    { class: 'note-preview', id: `seat-note-${++tooltipId}`, role: 'tooltip', popover: 'auto' },
    h('strong', null, noteDot(note), t('note.privateLabel', { label: labelName(note.label) })),
    note.text || null,
  );
  // Keep the accessible description even in browsers without the Popover API.
  plate.setAttribute('aria-describedby', tooltip.id);
  if (!tooltip.showPopover) {
    tooltip.hidden = true;
    return tooltip;
  }

  const open = () => tooltip.matches(':popover-open');
  const hide = () => {
    if (open()) tooltip.hidePopover();
  };
  function show() {
    if (open()) return;
    const { left, right, top, bottom } = plate.getBoundingClientRect();
    const { clientWidth: w, clientHeight: hh } = document.documentElement;
    const above = top - 8;
    const below = hh - bottom - 8;
    vars(tooltip, { 'note-height': `${Math.max(above, below)}px` });
    tooltip.showPopover();
    const width = tooltip.offsetWidth;
    const height = tooltip.offsetHeight;
    vars(tooltip, {
      'note-x': `${Math.max(8, Math.min((left + right - width) / 2, w - width - 8))}px`,
      // Keep it flush with the plate so the pointer can move onto the preview.
      'note-y': `${below >= height || below >= above ? bottom : top - height}px`,
    });
  }

  const keyboardFocus = () => plate.matches(':focus-visible');
  plate.addEventListener('pointerenter', (event) => {
    if (event.pointerType === 'mouse' || (event.pointerType === 'pen' && !event.buttons)) show();
  });
  plate.addEventListener('pointerleave', ({ relatedTarget }) => {
    if (!tooltip.contains(relatedTarget) && !keyboardFocus()) hide();
  });
  tooltip.addEventListener('pointerleave', ({ relatedTarget }) => {
    if (!plate.contains(relatedTarget) && !keyboardFocus()) hide();
  });
  plate.addEventListener('focus', () => keyboardFocus() && show());
  plate.addEventListener('blur', () => {
    if (!plate.matches(':hover') && !tooltip.matches(':hover')) hide();
  });
  plate.addEventListener('click', hide);
  return tooltip;
}

/**
 * `{ player, name }` -> `{ el, destroy }`. Never offered for the viewer's own
 * account. Compact: the text, then one row with the colour swatches and two
 * icon buttons (delete, save). The explanation is a tooltip, saving and
 * failing are toasts, and nothing in the form appears or disappears, so it
 * never changes size. In a dialog, `onCancel` switches to labelled Delete,
 * Cancel and Save buttons and `onDone` runs after a save or a deletion.
 */
export function noteEditor({ player, name, onDone = null, onCancel = null }) {
  const root = h('div', { class: 'note' });
  let label = null;
  let text = '';
  let editing = false; // the visitor has typed: an update from elsewhere must not overwrite it
  let ready = false; // the notes were read (or could not be)
  let pending = null;
  let read = null;

  function paint() {
    if (!session.signedIn) {
      render(root, button({ href: '/profile', label: t('note.join'), icon: 'note', block: true, collapse: false }));
      return;
    }
    if (!ready) {
      render(root, h('div', { class: 'note-sk', role: 'status', 'aria-label': t('note.loading') }, sk('box', 'note-sk-text'), sk('btn', 'note-sk-row')));
      return;
    }
    const saved = noteOf(player);
    if (!editing) {
      text = saved?.text ?? '';
      label = saved?.label ?? null;
    }
    const area = h('textarea', { class: 'input note-text', rows: '2', placeholder: t('note.about', { name }), 'aria-label': t('note.about', { name }), spellcheck: 'true' });
    area.value = text;
    const swatches = h(
      'div',
      { class: 'note-labels', role: 'radiogroup', 'aria-label': t('note.colour') },
      [null, ...LABELS].map((l) =>
        h('button', {
          type: 'button',
          role: 'radio',
          class: `note-swatch${l ? '' : ' none'}`,
          dataset: { label: l ?? 'none', tip: labelName(l) },
          'aria-checked': String(label === l),
          'aria-label': labelName(l),
          onclick: () => {
            label = l;
            changed();
            for (const b of swatches.children) b.setAttribute('aria-checked', String(b.dataset.label === (l ?? 'none')));
          },
        }),
      ),
    );
    const control = onCancel ? button : iconButton;
    const cancel = onCancel ? button({ label: t('common.cancel'), variant: 'ghost', size: 'sm', collapse: false, onclick: onCancel }) : null;
    const save = control({ type: 'submit', icon: 'check', label: t('note.save'), variant: 'primary', size: 'sm', collapse: false, disabled: true });
    const remove = control({ icon: 'trash', label: t('note.delete'), variant: 'danger', size: 'sm', collapse: false, disabled: !saved, onclick: () => run(remove, () => deleteNote(player), t('note.deleted')) });
    const form = h(
      'form',
      { class: 'note-form', novalidate: true },
      h('div', { class: 'note-box' }, area, infoTip({ text: t('note.info'), label: t('note.infoLabel'), className: 'note-info' })),
      h('div', { class: 'note-bar' }, swatches, h('div', { class: 'note-actions' }, remove, cancel, save)),
    );
    // Saving needs something to save: a changed text or colour.
    function changed() {
      editing = true;
      save.disabled = Boolean(pending) || (text.trim() === (saved?.text ?? '') && label === (saved?.label ?? null));
    }
    area.addEventListener('input', () => {
      text = area.value;
      changed();
    });
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      if (!save.disabled) run(save, () => saveNote(player, name, { text: text.trim(), label }), t('note.saved'));
    });
    render(root, form);
    changed();
    editing = editing && !save.disabled;

    async function run(trigger, task, message) {
      if (pending) return;
      pending = form;
      const focused = form.contains(document.activeElement);
      area.readOnly = true;
      const buttons = form.querySelectorAll('button');
      for (const b of buttons) b.disabled = true;
      try {
        await task();
        if (pending !== form) return;
        // notesChanged fires during the request. Now replace the draft with
        // the saved value, or an empty editor after deletion.
        editing = false;
        const restoreFocus = !onDone && focused && (form.contains(document.activeElement) || document.activeElement === document.body);
        pending = null;
        paint();
        // After deletion, focus the cleared field unless that opens a touch keyboard.
        if (restoreFocus) root.querySelector(trigger === remove && !matchMedia('(pointer: coarse)').matches ? '.note-text' : '.note-labels [aria-checked="true"]')?.focus({ preventScroll: true });
        notify(message);
        onDone?.();
      } catch (error) {
        if (pending === form) {
          fail(error);
          for (const b of buttons) b.disabled = false;
          changed();
          remove.disabled = !saved;
          if (focused && document.activeElement === document.body) trigger.focus({ preventScroll: true });
        }
      } finally {
        if (pending === form) pending = null;
        area.readOnly = false;
      }
    }
  }

  function refresh() {
    const request = loadNotes();
    read = request;
    ready = false;
    paint();
    request.then(() => {
      if (read !== request) return;
      ready = true;
      paint();
    });
  }

  refresh();
  const offs = [
    notesChanged.on(() => ready && !editing && !pending && paint()),
    sessionChanged.on(() => {
      pending = null;
      editing = false;
      refresh();
    }),
  ];
  return {
    el: root,
    /** Drops an unsaved draft and shows the saved note again. */
    reset() {
      if (pending) return;
      editing = false;
      paint();
    },
    destroy() {
      pending = read = null;
      offs.forEach((off) => off());
    },
  };
}

/**
 * `{ player, name }` -> `{ el, destroy }`. A pill that previews the viewer's
 * private note (colour dot and the start of the text) and opens the editor in
 * a modal dialog: the native element traps focus, closes on Escape and
 * returns focus to the pill. Signed-out visitors get a link to join instead.
 */
export function notePopup({ player, name }) {
  const slot = h('div', { class: 'note-slot' });
  const root = h('div', { class: 'note-popup' }, slot);
  let ready = false;
  let read = null;
  let dialog = null;
  let editor = null;
  let pill = null;

  function paint() {
    if (!session.signedIn) {
      pill = null;
      render(slot, button({ href: '/profile', label: t('note.join'), icon: 'note', size: 'sm', collapse: false }));
      return;
    }
    if (!ready) {
      pill = null;
      render(slot, h('span', { class: 'note-pill-sk', role: 'status', 'aria-label': t('note.loading') }, sk('btn', 'note-pill-bone')));
      return;
    }
    const saved = noteOf(player);
    const preview = saved?.text || (saved ? labelName(saved.label) : t('note.add'));
    pill = h('button', { type: 'button', class: `note-pill${saved ? ' has-note' : ''}`, 'aria-haspopup': 'dialog', title: saved?.text || null, onclick: open },
      saved?.label ? noteDot(saved) : icon('note'),
      h('span', { class: 'note-pill-text', dir: 'auto' }, preview),
      icon('edit'));
    render(slot, pill);
  }

  function close() {
    dialog?.close();
  }

  function open() {
    if (!dialog) {
      editor = noteEditor({ player, name, onCancel: close, onDone: close });
      dialog = h('dialog', {
        class: 'note-dialog',
        'aria-labelledby': `note-title-${player}`,
        // A click on the backdrop lands on the dialog itself, never on its children.
        onclick: (event) => event.target === dialog && close(),
        onclose: () => editor.reset(),
      },
      h('header', null,
        h('h2', { id: `note-title-${player}` }, icon('note'), t('player.page.noteTitle')),
        iconButton({ label: t('common.cancel'), icon: 'close', onclick: close })),
      h('div', { class: 'note-dialog-body' }, h('p', { class: 'muted' }, t('player.page.noteInfo')), editor.el));
      root.append(dialog);
    }
    if (dialog.open) return;
    dialog.showModal();
    if (!matchMedia('(pointer: coarse)').matches) dialog.querySelector('.note-text')?.focus({ preventScroll: true });
  }

  function refresh() {
    const request = loadNotes();
    read = request;
    ready = false;
    paint();
    request.then(() => {
      if (read !== request) return;
      ready = true;
      paint();
    });
  }

  refresh();
  const offs = [notesChanged.on(() => ready && paint()), sessionChanged.on(() => {
    close();
    refresh();
  })];
  return {
    el: root,
    destroy() {
      read = null;
      offs.forEach((off) => off());
      editor?.destroy();
      dialog?.close();
      dialog?.remove();
    },
  };
}
