// Each trash click gets an independent undo window. Gmail only receives
// the permanent delete after it expires. Leaving the account cancels timers.
const removingLabels = new Map();
let labelEditor = null;
const availableLabels = () => S.labels.filter((label) => !removingLabels.has(label.id));

function resetLabelTools() {
  for (const job of removingLabels.values()) clearTimeout(job.timer);
  removingLabels.clear();
  labelEditor = null;
}

function rememberLabelFocus() {
  const field = document.activeElement;
  return field?.id === 'label-name' ? [field.selectionStart, field.selectionEnd] : null;
}
function restoreLabelFocus(pos) {
  const field = $('#label-name');
  if (!pos || !field) return;
  field.focus({ preventScroll: true });
  field.setSelectionRange(...pos);
}
function renderLabelRail() {
  const section = $('.label-section');
  if (!section) return;
  const focus = rememberLabelFocus();
  const editor = labelEditor;
  const edit = editor?.edit;
  const title = editor?.id ? 'Rename label' : edit ? 'Find or add a label' : 'New label';
  section.classList.toggle('editing', !!edit);
  section.innerHTML = `<div class="label-title">
    <button type="button" data-act="manage-labels">Labels</button>
    <span><button class="manage-labels" data-act="manage-labels">${editor ? 'Done' : 'Edit'}</button>
    ${btn('new-label', 'plus', 'Create label')}</span></div>
    ${
      editor
        ? `<div class="label-entry">
      <input id="label-name" aria-label="${title}" placeholder="${title}" value="${esc(
        editor.name,
      )}" maxlength="225" autocomplete="off" autocorrect="off" spellcheck="false" ${
        editor.busy ? 'readonly' : ''
      }>
      ${btn('save-label', 'check', editor.id ? 'Save name' : 'Add label', editor.busy ? 'disabled' : '')}
      </div>`
        : ''
    }
    <div class="label-items">
    ${S.labels
      .map((l, i) => {
        const data = attr('id', l.id),
          job = removingLabels.get(l.id);
        const active = S.view !== 'calendar' && S.folder === 'label:' + l.id;
        if (job)
          return `<div class="label-row pending" ${attr('name', l.name)}>
        <s title="${esc(l.name)}">${esc(l.name)}</s>${
          job.busy
            ? '<small>Deleting…</small>'
            : `<button data-act="undo-label-delete" ${data} aria-label="Undo deletion of ${esc(
                l.name,
              )}">Undo</button>`
        }
      </div>`;
        return `<div class="label-row ${active ? 'active' : ''}" ${attr('name', l.name)}>
        <button class="nav-item label-nav ${active ? 'active' : ''}" data-act="folder" ${attr(
          'folder',
          'label:' + l.id,
        )} title="${esc(l.name)}">${dot(l, i)}<span>${esc(l.name)}</span></button>
        ${
          !isPreview()
            ? `<div class="label-actions">
        ${edit ? btn('rename-label', 'compose', 'Rename ' + l.name, data) : ''}
        ${btn('delete-label', 'trash', 'Delete ' + l.name + ' from all mail', data)}</div>`
            : ''
        }
      </div>`;
      })
      .join('')}
    </div>`;
  if (editor) {
    const input = $('#label-name');
    const filter = () => {
      editor.name = input.value;
      const q = editor.edit && !editor.id ? input.value.trim().toLocaleLowerCase() : '';
      for (const row of $$('.label-row', section))
        row.hidden = !row.dataset.name.toLocaleLowerCase().includes(q);
    };
    input.addEventListener('input', filter);
    filter();
  }
  restoreLabelFocus(focus);
}

function manageLabels(id = '', edit = true) {
  if (!requireWrite()) return;
  const label = S.labels.find((l) => l.id === id);
  labelEditor = { id: label?.id, name: label?.name || '', edit };
  if (matchMedia('(max-width:830px)').matches) document.body.classList.add('nav-open');
  renderLabelRail();
  const input = $('#label-name');
  input.focus({ preventScroll: true });
  input.select();
  input.scrollIntoView({ block: 'nearest' });
}
function closeLabelEditor() {
  labelEditor = null;
  renderLabelRail();
  list.focus({ preventScroll: true });
}

async function refreshLabels() {
  const key = S.key;
  const labels = await api('labels');
  if (key !== S.key) return;
  S.labels = labels;
  threadCache.clear();
  if (S.folder.startsWith('label:') && !labels.some((l) => 'label:' + l.id === S.folder)) {
    if (S.view === 'calendar' || S.composer) {
      S.folder = 'inbox';
      resetPage();
    } else await folder('inbox');
  }
  await refreshList();
  if (S.current && !S.composer) {
    const row = byId(S.current.id);
    if (row) S.current.labels = [...row.labels];
    renderThread(S.current, true);
  }
  renderLabelRail();
}

async function saveLabel() {
  const state = labelEditor;
  if (!state || state.busy) return;
  const field = $('#label-name');
  const name = field.value.trim();
  if (!name) {
    field.focus();
    return;
  }
  state.busy = true;
  state.name = name;
  field.readOnly = true;
  const key = S.key;
  try {
    await api(state.id ? 'renameLabel' : 'newLabel', { id: state.id, name });
    if (S.key !== key) return;
    await refreshLabels();
    if (state === labelEditor) {
      if (state.edit) manageLabels();
      else closeLabelEditor();
    }
    announce(state.id ? 'Label renamed' : 'Label created');
  } catch (e) {
    if (state === labelEditor) {
      state.busy = false;
      renderLabelRail();
      $('#label-name')?.focus();
    }
    throw e;
  }
}

function scheduleLabelDelete(id) {
  if (!requireWrite() || removingLabels.has(id)) return;
  const label = S.labels.find((l) => l.id === id);
  if (!label) return;
  const job = { label, key: S.key, busy: false };
  if (labelEditor?.id === id) labelEditor = { edit: true, name: '' };
  removingLabels.set(id, job);
  job.timer = setTimeout(() => run(() => commitLabelDelete(job)), 8000);
  renderLabelRail();
  announce('Deleting ' + label.name + ' from all mail. Undo available for eight seconds.');
  return job;
}
function undoLabelDelete(id) {
  const job = removingLabels.get(id);
  if (!job || job.busy) return;
  clearTimeout(job.timer);
  removingLabels.delete(id);
  renderLabelRail();
  announce('Label kept');
}
async function commitLabelDelete(job) {
  const { id, name } = job.label;
  if (job.key !== S.key || job.busy || removingLabels.get(id) !== job) return;
  clearTimeout(job.timer);
  job.busy = true;
  renderLabelRail();
  try {
    await api('deleteLabel', { id, name, confirm: true });
    if (job.key === S.key) await refreshLabels();
  } finally {
    if (removingLabels.get(id) === job) {
      removingLabels.delete(id);
      renderLabelRail();
    }
  }
}

function labelMenu(move = false, id = null) {
  if (!requireWrite() || draftFolder()) return;
  const rows = selectedRows(id);
  if (!rows.length) return;
  const state = modal(
    move ? 'Move to label' : 'Labels',
    `<div class="label-search">${icon(
      'search',
    )}<input id="label-query" autocomplete="off" aria-label="Find or create a label" autofocus placeholder="Find or create a label…" maxlength="225" spellcheck="false"></div>
     <div class="label-list" aria-label="Matching labels"></div>`,
    'narrow label-picker',
    { rows, move, generation: S.generation, index: 0 },
  );
  $('#label-query').addEventListener('input', () => filterLabels(state));
  filterLabels(state);
}
function filterLabels(state) {
  const query = $('#label-query').value.trim(),
    q = query.toLocaleLowerCase();
  const options = availableLabels()
    .map((l, i) => {
      const n = state.rows.filter((r) => has(r, l.id)).length;
      const op = state.move ? 'move' : n === state.rows.length ? 'unlabel' : 'label';
      const name = l.name.toLocaleLowerCase();
      const score = name === q ? 0 : q ? (name.startsWith(q) ? 1 : 2) : n ? 1 : 2;
      return { l, i, n, op, name, score };
    })
    .filter((o) => o.name.includes(q))
    .sort((a, b) => a.score - b.score);
  const create = query && !options.some((o) => o.name === q);
  const list = $('.label-list', dialog);
  list.innerHTML =
    options
      .map(
        ({ l, i, n, op }) => `<button data-act="apply-label" class="option" ${attr(
          'label',
          l.id,
        )} data-op="${op}" aria-pressed="${n === state.rows.length ? 'true' : n ? 'mixed' : 'false'}">
    ${dot(l, i)}<span>${esc(l.name)}</span>${
      n === state.rows.length ? icon('check') : n ? '<small>Some</small>' : ''
    }
    <small class="label-verb">${
      state.move ? 'Move' : op === 'unlabel' ? 'Remove' : 'Add'
    }</small></button>`,
      )
      .join('') +
    (create
      ? `<button class="option" data-act="apply-label" data-op="create">${icon(
          'plus',
        )}<span>Create and ${state.move ? 'move to' : 'apply'} “${esc(query)}”</span></button>`
      : '');
  state.choices = $$('.option', list);
  if (!state.choices.length)
    list.innerHTML = '<p class="fine">Type a name to create your first label.</p>';
  selectLabelChoice(0);
}
function selectLabelChoice(index) {
  const state = S.modal;
  const choices = state.choices;
  if (!choices.length) return;
  state.index = (index + choices.length) % choices.length;
  choices.forEach((button, i) => button.classList.toggle('current', i === state.index));
  choices[state.index].scrollIntoView({ block: 'nearest' });
}
async function applyLabel(button) {
  const state = S.modal;
  if (!state || state.busy || !button) return;
  state.busy = true;
  const ids = state.rows.map((row) => row.id);
  let { label, op } = button.dataset;
  const field = $('#label-query');
  field.readOnly = true;
  try {
    if (op === 'create') {
      const key = S.key;
      const created = await api('newLabel', { name: field.value.trim() });
      if (S.key !== key) return;
      label = created.id;
      op = state.move ? 'move' : 'label';
      if (!S.labels.some((l) => l.id === label)) S.labels.push(created);
      sidebar();
    }
    if (state !== S.modal || state.generation !== S.generation) return;
    closeModal();
    await change(op, { label }, ids);
  } finally {
    state.busy = false;
    field.readOnly = false;
  }
}

function reminderChip(target) {
  return target.remindAt
    ? `<button class="accent" data-act="remind">${icon('bell')}${
        target.remindAt <= Date.now() ? 'Due · ' : ''
      }${esc(formatFull.format(target.remindAt))}${target.ifNoReply ? ' if no reply' : ''}</button>${btn(
        'remove-reminder',
        'close',
        'Remove reminder',
      )}`
    : '';
}
async function applyReminder(due, ifNoReply) {
  const editor = S.composer;
  if (editor) {
    closeModal();
    editor.d.remindAt = due;
    editor.d.ifNoReply = ifNoReply;
    const chip = $('.followup', editor.root);
    chip.hidden = !due;
    chip.innerHTML = reminderChip(editor.d);
    markDirty(editor);
    editor.body.focus();
    return;
  }
  const ids = S.modal?.ids || selectedRows().map((r) => r.id);
  if (!ids.length) return;
  await api('remind', { ids, due, ifNoReply });
  closeModal();
  await refreshList();
  if (S.current && ids.includes(S.current.id)) {
    if (!due && S.folder === 'reminders') backToList();
    else {
      Object.assign(S.current, { remindAt: due, ifNoReply });
      renderThread(S.current, true);
    }
  }
  if (!S.counts.reminders) lastDue = '';
  toast(due ? 'Reminder set for ' + formatFull.format(due) : 'Reminder removed');
}
let lastDue = '';
function alertReminder() {
  const count = S.counts.reminders;
  if (!count) {
    lastDue = '';
    return;
  }
  if (S.modal || S.undo || S.composer || S.loading) return;
  const key = S.key + '-' + count;
  if (lastDue === key) return;
  lastDue = key;
  if (S.folder !== 'reminders' || S.view === 'calendar')
    toast(count === 1 ? 'One reminder is due' : count + ' reminders are due', {
      action: () => folder('reminders'),
      label: 'View',
      ms: 12000,
    });
}
