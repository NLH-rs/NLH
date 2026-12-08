// The viewer's private note about a player: free text and a colour label,
// saved with PUT /v1/me/notes/{player} and removed with DELETE. Only the
// viewer ever sees it, in the editor and a preview on the player's seats.

import { h, render, vars } from '../core/dom.js';
import { deleteNote, LABELS, loadNotes, noteOf, notesChanged, saveNote } from '../core/players.js';
import { session, sessionChanged } from '../core/session.js';
import { fail, notify, sk } from './components.js';
import { icon } from './icons.js';

const labelName = (label) => (label ? label[0].toUpperCase() + label.slice(1) : 'No colour');

export function noteDot(note, fallback = false) {
  if (!note) return null;
  const title = fallback && !('showPopover' in HTMLElement.prototype)
    ? [`Private note · ${labelName(note.label)}`, note.text].filter(Boolean).join('\n')
    : null;
  return h('i', { class: 'note-dot', dataset: { label: note.label ?? 'none' }, title, 'aria-hidden': 'true' });
}

let tooltipId = 0;

/** Uses the top layer so the preview neither sizes the seat nor clips to the felt. */
export function seatNote(plate, note) {
  const tooltip = h(
    'div',
    { class: 'note-preview', id: `seat-note-${++tooltipId}`, role: 'tooltip', popover: 'auto' },
    h('strong', null, noteDot(note), `Private note · ${labelName(note.label)}`),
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

/** `{ player, name }` -> `{ el, destroy }`. Never offered for the viewer's own account. */
export function noteEditor({ player, name }) {
  const root = h('div', { class: 'note' });
  let label = null;
  let text = '';
  let editing = false; // the visitor has typed: an update from elsewhere must not overwrite it
  let ready = false; // the notes were read (or could not be)
  let pending = null;
  let read = null;

  function paint() {
    if (!session.signedIn) {
      render(root, h('p', { class: 'note-hint' }, icon('info'), h('span', null, h('a', { href: '/profile' }, 'Join the room'), ' to keep private notes about players.')));
      return;
    }
    if (!ready) {
      render(root, h('div', { class: 'sk-stack', role: 'status', 'aria-label': 'Loading your note' }, sk('line', 'w-30'), sk('box', 'note-sk'), sk('btn')));
      return;
    }
    const saved = noteOf(player);
    if (!editing) {
      text = saved?.text ?? '';
      label = saved?.label ?? null;
    }
    const area = h('textarea', { class: 'input note-text', rows: '3', placeholder: `What have you seen from ${name}?`, 'aria-label': `Private note about ${name}`, spellcheck: 'true' });
    area.value = text;
    area.addEventListener('input', () => {
      text = area.value;
      editing = true;
    });
    const swatches = h(
      'div',
      { class: 'note-labels', role: 'radiogroup', 'aria-label': 'Colour label' },
      [null, ...LABELS].map((l) =>
        h('button', {
          type: 'button',
          role: 'radio',
          class: `note-swatch${l ? '' : ' none'}`,
          dataset: { label: l ?? 'none' },
          'aria-checked': String(label === l),
          'aria-label': labelName(l),
          title: labelName(l),
          onclick: () => {
            label = l;
            editing = true;
            for (const b of swatches.children) b.setAttribute('aria-checked', String(b.dataset.label === (l ?? 'none')));
          },
        }),
      ),
    );
    const save = h('button', { type: 'submit', class: 'btn btn-primary' }, icon('check'), 'Save note');
    const remove = saved
      ? h('button', { type: 'button', class: 'btn btn-ghost danger', onclick: () => run(remove, () => deleteNote(player), 'Note removed.') }, 'Remove note')
      : null;
    const form = h('form', { class: 'note-form', novalidate: true }, h('label', { class: 'note-title' }, 'Private note', h('small', null, 'Only you can see it.')), area, swatches, h('div', { class: 'note-actions' }, save, remove));
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      run(save, () => saveNote(player, name, { text: text.trim(), label }), 'Note saved.');
    });
    render(root, form);

    async function run(button, task, message) {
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
        const restoreFocus = focused && (form.contains(document.activeElement) || document.activeElement === document.body);
        paint();
        if (restoreFocus) {
          // Return to Save after a save; after removal, go to the cleared
          // field unless doing so would bring up a touch keyboard.
          const target = button === remove && !matchMedia('(pointer: coarse)').matches ? '.note-text' : 'button[type="submit"]';
          root.querySelector(target)?.focus({ preventScroll: true });
        }
        notify(message);
      } catch (error) {
        if (pending === form) {
          fail(error);
          if (focused && document.activeElement === document.body) {
            button.disabled = false;
            button.focus({ preventScroll: true });
          }
        }
      } finally {
        if (pending === form) pending = null;
        area.readOnly = false;
        for (const b of buttons) b.disabled = false;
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
    destroy() {
      pending = read = null;
      offs.forEach((off) => off());
    },
  };
}
