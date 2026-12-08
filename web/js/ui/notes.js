// The viewer's private note about a player: free text and a colour label,
// saved with PUT /v1/me/notes/{player} and removed with DELETE. Only the
// viewer ever sees it; the label shows as a dot on the player's seats.

import { h, render } from '../core/dom.js';
import { deleteNote, LABELS, loadNotes, noteOf, notesChanged, saveNote } from '../core/players.js';
import { session, sessionChanged } from '../core/session.js';
import { fail, notify, sk } from './components.js';
import { icon } from './icons.js';

const labelName = (label) => (label ? label[0].toUpperCase() + label.slice(1) : 'No colour');

/** `{ player, name }` -> `{ el, destroy }`. Never offered for the viewer's own account. */
export function noteEditor({ player, name }) {
  const root = h('div', { class: 'note' });
  let label = null;
  let text = '';
  let editing = false; // the visitor has typed: an update from elsewhere must not overwrite it
  let ready = false; // the notes were read (or could not be)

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
      ? h('button', { type: 'button', class: 'btn btn-ghost danger', onclick: () => run(remove, () => deleteNote(player), 'Note removed.') }, 'Remove')
      : null;
    const form = h('form', { class: 'note-form', novalidate: true }, h('label', { class: 'note-title' }, 'Private note', h('small', null, 'Only you can see it.')), area, swatches, h('div', { class: 'note-actions' }, save, remove));
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      run(save, () => saveNote(player, name, { text: text.trim(), label }), 'Note saved.');
    });
    render(root, form);
  }

  async function run(button, task, message) {
    button.disabled = true;
    try {
      await task();
      editing = false;
      notify(message);
    } catch (error) {
      fail(error);
    } finally {
      button.disabled = false;
    }
  }

  paint();
  loadNotes().then(() => {
    ready = true;
    paint();
  });
  const offs = [
    notesChanged.on(() => !editing && paint()),
    sessionChanged.on(() => {
      editing = false;
      paint();
    }),
  ];
  return { el: root, destroy: () => offs.forEach((off) => off()) };
}
