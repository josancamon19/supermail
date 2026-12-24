function blankDraft() {
  const id = Array.from(crypto.getRandomValues(new Uint8Array(18)), (b) =>
    b.toString(16).padStart(2, '0'),
  ).join('');
  const signature = S.preferences.signature;
  return {
    id,
    to: '',
    cc: '',
    bcc: '',
    subject: '',
    text: signature ? '\n\n' + signature : '',
    threadId: '',
    inReplyTo: '',
    references: [],
    track: S.trackingReady && !!(S.preferences.track ?? S.hostedActivity),
    attachments: [],
  };
}
function addresses(...lists) {
  return lists
    .flatMap((v) => String(v || '').split(/[,;]/))
    .map((s) => s.trim())
    .filter(Boolean);
}
function uniquePeers(list, without = []) {
  const skip = new Set(without.map((s) => s.toLowerCase()));
  return list
    .filter((v) => {
      const email = v.toLowerCase();
      if (skip.has(email)) return false;
      skip.add(email);
      return true;
    })
    .join(', ');
}

async function compose(to = '') {
  if (S.composer) return;
  closeModal();
  const d = blankDraft();
  d.to = to;
  showEditor(d, 'New message', false);
}
async function resumeDraft(message) {
  if (S.composer || !message || !has(message, 'DRAFT') || !requireWrite()) return;
  const thread = S.current;
  const find = () => api('draftForMessage', { message: message.id });
  let id = await find();
  if (!id && live()) {
    const result = await api('syncDrafts');
    id = await find();
    if (!id && result?.retryMs) {
      if (thread === S.current) toast('Drafts are still downloading. Check Drafts in a moment.');
      return;
    }
  }
  if (thread !== S.current || S.composer) return;
  if (!id) {
    toast('This draft changed. Open Drafts for the latest version.');
    return;
  }
  await openDraft(id);
}
async function reply(mode = 'reply', msgIndex = null) {
  if (S.composer) return;
  if (!S.current) {
    if (!draftFolder()) await openThread(S.index, mode);
    return;
  }
  const t = S.current;
  const m =
    msgIndex === null
      ? t.messages.findLast((m) => !has(m, 'DRAFT')) || t.messages.at(-1)
      : t.messages[msgIndex];
  if (has(m, 'DRAFT')) return resumeDraft(m);
  const d = blankDraft();
  const me = S.account.email.toLowerCase();
  if (mode === 'forward') {
    d.subject = /^(fwd|fw):/i.test(m.subject) ? m.subject : 'Fwd: ' + m.subject;
    d.attachments = m.attachments.map((a) => ({ ...a }));
    d.text += `\n\n---------- Forwarded message ---------\nFrom: ${m.name} <${
      m.from
    }>\nDate: ${formatFull.format(m.date)}\nSubject: ${m.subject}\nTo: ${m.to}\n\n${
      m.text || m.snippet
    }`;
  } else {
    d.threadId = t.id;
    d.inReplyTo = m.rfcId;
    d.references = [...new Set([...m.references, m.rfcId].filter(Boolean))].slice(-40);
    d.subject = /^re:/i.test(m.subject) ? m.subject : 'Re: ' + m.subject;
    d.to = m.from.toLowerCase() === me ? m.to : m.replyTo || m.from;
    if (mode === 'reply-all') d.cc = uniquePeers(addresses(m.to, m.cc), [me, ...addresses(d.to)]);
  }
  showEditor(d, mode === 'reply-all' ? 'Reply all' : mode === 'forward' ? 'Forward' : 'Reply', true);
}

async function openDraft(id) {
  if (discardingDraft === id || tab.openingDraft || focusDraftTab(id)) return;
  tab.openingDraft = id;
  let saved;
  try {
    saved = await api('draft', { id });
  } finally {
    tab.openingDraft = null;
  }
  if (tab.closed) {
    if (saved.state === 'draft') await api('releaseDraft', { id });
    return;
  }
  if (saved.state === 'conflict')
    return confirmBox('Draft changed in Gmail', saved.error, 'Keep both', async () => {
      await api('keepLocal', { id });
      await refreshList();
      if (live()) run(() => loadRemote());
      toast('Local version saved separately.');
    });
  if (saved.state !== 'draft') {
    const uncertain = saved.state === 'uncertain';
    const queued = saved.state === 'queued';
    if (saved.state === 'sending') return toast('Handing this message to Gmail…');
    const title = queued ? 'Cancel delivery?' : uncertain ? 'Check Sent first' : 'Delivery failed';
    const body = queued
      ? `Scheduled for ${formatFull.format(saved.due)}. Cancel to continue editing.`
      : saved.error;
    return confirmBox(title, body, queued ? 'Cancel and edit' : 'Return to drafts', () =>
      cancelSend(id),
    );
  }
  showEditor(saved.draft, saved.draft.threadId ? 'Reply draft' : 'Draft', false, saved);
}

function showEditor(d, title, inline, saved = null) {
  const forward = title === 'Forward';
  const editor = {
    d,
    inline,
    title,
    saved: !!saved,
    remoteId: saved?.remoteId || '',
    dirty: false,
    busy: false,
    uploading: false,
    lastSave: Promise.resolve(),
    saveTimer: 0,
    contactTimer: 0,
    contactVersion: 0,
    contactIndex: -1,
    uploadPromise: null,
  };
  S.composer = editor;
  if (inline) {
    $('.reply-actions').hidden = true;
    editor.root = $('#inline-editor');
  } else {
    switchView('compose');
    editor.root = writer;
  }
  const root = editor.root;
  const row = (key, prompt, hidden = false) => `<div class="field" ${
    hidden ? 'hidden' : ''
  } data-row="${key}">
    <label for="field-${key}">${prompt}</label>
    <input id="field-${key}" name="${key}" value="${esc(d[key])}" aria-label="${
      key.charAt(0).toUpperCase() + key.slice(1)
    }" autocomplete="off" spellcheck="false" autocorrect="off" autocapitalize="none">
    ${
      key === 'to'
        ? `<button data-act="cc" type="button" ${
            d.cc ? 'hidden' : ''
          }>Cc</button><button data-act="bcc" type="button" ${d.bcc ? 'hidden' : ''}>Bcc</button>`
        : ''
    }
    ${key !== 'subject' ? '<div class="suggest" role="listbox" hidden></div>' : ''}
  </div>`;
  root.innerHTML = `
    ${
      inline
        ? ''
        : `<header class="thread-top compose-header"><button data-act="close-compose" class="back">${icon(
            'back',
          )}<span>${esc(titleFor(S.folder))}</span></button>${btn(
            'close-compose',
            'close',
            'Save and close (Esc)',
          )}</header>`
    }
    <div class="compose-content ${inline ? 'inline' : ''}">
      ${
        inline
          ? ''
          : `<div class="writer-title"><h1>${title}</h1><span>${esc(S.account.email)}</span></div>`
      }
      <div class="editor">
        ${row(
          'to',
          inline ? icon(forward ? 'forward' : title === 'Reply all' ? 'replyAll' : 'reply') : 'To',
        )}
        ${row('cc', 'Cc', !d.cc)}
        ${row('bcc', 'Bcc', !d.bcc)}
        ${row('subject', 'Subject', inline && !forward)}
        <div id="body" contenteditable="true" role="textbox" aria-multiline="true" aria-label="Message body" spellcheck="true" aria-placeholder="Write a message…"></div>
        <div class="draft-files"></div>
        <div class="followup tags" ${d.remindAt ? '' : 'hidden'}>${reminderChip(d)}</div>
        <div class="compose-controls">
          <div class="send-group">
            <button type="button" data-act="send" class="primary" title="${
              isDemo() ? 'Deliver to demo Sent only' : 'Send (⌘ Enter)'
            }">Send</button>
            <span class="send-keys">⌘ Enter</span>
            <button type="button" data-act="send-later" class="schedule" title="Schedule send (⌘ ⇧ Enter)" aria-label="Schedule send">${icon(
              'down',
            )}</button>
          </div>
          <span class="save-state" role="status"></span>
          ${
            S.trackingReady || d.track
              ? `<button class="track-toggle" type="button" aria-pressed="${!!d.track}" data-act="track" title="Estimate opens with an image and count visits through signed links. Includes a notice in the email. Activity is shared across recipients.">${icon(
                  'activity',
                )}<span>${d.track ? 'Tracking' : 'Track'}</span></button>`
              : ''
          }
          ${live() ? btn('publish', 'outbox', 'Save draft to Gmail') : ''}
          ${btn('remind', 'bell', 'Remind me after sending (⌘ ⇧ H)')}
          ${btn('attach', 'clip', 'Attach files (⌘ ⇧ A)')}
          ${btn('discard', 'trash', 'Discard draft (⌘⇧D)', 'aria-keyshortcuts="Meta+Shift+D"')}
          <input type="file" id="file-input" multiple hidden>
        </div>
      </div>
    </div>`;
  const body = $('#body', root);
  editor.body = body;
  setupBody(editor);
  renderFiles(editor);
  editor.state = $('.save-state', root);
  editor.state.textContent = saved ? 'Saved' : isPreview() ? 'Local draft' : '';
  if (inline) root.scrollIntoView({ block: 'nearest' });
  for (const input of $$('input[name]', root)) {
    input.addEventListener('input', () => {
      d[input.name] = input.value;
      if (input.name === 'subject') updateTabTitle();
      markDirty(editor);
      if (['to', 'cc', 'bcc'].includes(input.name)) contactSuggestions(editor, input);
    });
    if (['to', 'cc', 'bcc'].includes(input.name)) {
      input.addEventListener('keydown', (ev) => contactKey(ev, editor, input));
      input.addEventListener('blur', () =>
        setTimeout(() => {
          if (S.composer === editor && document.activeElement !== input) closeSuggestions(editor, input);
        }, 100),
      );
    }
  }
  $('#file-input', root).addEventListener('change', (e) => {
    run(() => attachFiles(editor, [...e.target.files]));
    e.target.value = '';
  });
  $('.editor', root).addEventListener('dragover', (e) => e.preventDefault());
  $('.editor', root).addEventListener('drop', (e) => {
    if (e.dataTransfer.files.length) {
      e.preventDefault();
      run(() => attachFiles(editor, [...e.dataTransfer.files]));
    } else if (body.contains(e.target)) {
      e.preventDefault();
      const text = e.dataTransfer.getData('text/plain');
      const range = document.caretRangeFromPoint?.(e.clientX, e.clientY);
      if (!text || !range || !body.contains(range.startContainer) || editor.busy) return;
      body.focus();
      window.getSelection().collapse(range.startContainer, range.startOffset);
      document.execCommand('insertText', false, text);
    }
  });
  const focus = d.to ? body : $('#field-to', root);
  focus.focus({ preventScroll: true });
  if (focus === body && tab === activeTab)
    window.getSelection().collapse(body, saved ? body.childNodes.length : 0);
  hints();
}
function closeSuggestions(editor, input) {
  const menu = $('.suggest', input.parentElement);
  if (menu) menu.hidden = true;
  editor.contactVersion++;
  editor.contactIndex = -1;
}
function contactSuggestions(editor, input) {
  clearTimeout(editor.contactTimer);
  closeSuggestions(editor, input);
  const version = editor.contactVersion;
  const query = input.value.split(/[,;]/).at(-1).trim();
  if (!query) return;
  editor.contactTimer = setTimeout(
    () =>
      run(async () => {
        const contacts = await api('contacts', { query });
        if (
          version !== editor.contactVersion ||
          document.activeElement !== input ||
          S.composer !== editor
        )
          return;
        const menu = $('.suggest', input.parentElement);
        menu.innerHTML = contacts
          .map(
            (c) =>
              `<button type="button" data-act="suggest" tabindex="-1" role="option" ${attr(
                'value',
                c.email,
              )}>${avatar(c.name || c.email)}<span>${
                c.name ? `<strong>${esc(c.name)}</strong>` : ''
              }<small>${esc(c.email)}</small></span></button>`,
          )
          .join('');
        menu.hidden = !contacts.length;
      }),
    40,
  );
}
function chooseContact(button) {
  const input = $('input', button.closest('.field'));
  const parts = input.value.split(/[,;]/);
  parts.pop();
  input.value = [...parts.map((s) => s.trim()).filter(Boolean), button.dataset.value].join(', ') + ', ';
  input.focus();
  S.composer.d[input.name] = input.value;
  closeSuggestions(S.composer, input);
  markDirty(S.composer);
}
function contactKey(ev, editor, input) {
  const menu = $('.suggest', input.parentElement);
  if (!menu.hidden) {
    if (['ArrowDown', 'ArrowUp'].includes(ev.key)) {
      ev.preventDefault();
      ev.stopPropagation();
      const options = $$('button', menu);
      editor.contactIndex =
        (editor.contactIndex + (ev.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length;
      options.forEach((b, i) => b.classList.toggle('current', editor.contactIndex === i));
      options[editor.contactIndex].scrollIntoView({ block: 'nearest' });
      return;
    }
    if (ev.key === 'Escape') {
      ev.preventDefault();
      ev.stopPropagation();
      closeSuggestions(editor, input);
      return;
    }
    if (
      (ev.key === 'Enter' || ev.key === 'Tab') &&
      !ev.metaKey &&
      !ev.ctrlKey &&
      editor.contactIndex >= 0
    ) {
      ev.preventDefault();
      ev.stopPropagation();
      chooseContact($$('button', menu)[editor.contactIndex]);
      return;
    }
  }
  if (ev.key === 'Enter' && !ev.metaKey && !ev.ctrlKey) {
    ev.preventDefault();
    const visible = $$('.field:not([hidden]) input,#body', editor.root);
    visible[visible.indexOf(input) + 1]?.focus();
  }
}
function markDirty(editor) {
  editor.dirty = true;
  editor.state.textContent = 'Editing';
  clearTimeout(editor.saveTimer);
  editor.saveTimer = setTimeout(() => run(() => saveEditor(editor)), 260);
}
// Local autosaves don't wake the Gmail worker or change the sync revision.
// Refresh a sibling's Drafts list only when it is actually visible.
function draftSaved(count) {
  S.counts.drafts = count;
  if (tab === activeTab && S.account?.email) {
    sidebar();
    if (S.folder === 'drafts' && !S.composer) run(refreshList);
  } else tab.draftsChanged = true;
}
async function saveEditor(editor, force = false) {
  clearTimeout(editor.saveTimer);
  if (!editor.dirty && (!force || editor.saved)) return editor.lastSave;
  const draft = structuredClone(editor.d);
  editor.dirty = false;
  editor.state.textContent = 'Saving…';
  editor.lastSave = editor.lastSave
    .catch(() => {})
    .then(async () => {
      try {
        const counts = await api('saveDraft', draft);
        editor.saved = true;
        for (const other of mailTabs) {
          if (other !== tab && other.state.key === S.key) other.draftSaved(counts.drafts);
        }
        if (S.composer === editor) {
          if (!editor.dirty) editor.state.textContent = 'Saved locally';
          if (S.counts.drafts !== counts.drafts) {
            S.counts = counts;
            sidebar();
          }
        }
      } catch (e) {
        editor.dirty = true;
        editor.state.textContent = 'Couldn’t save';
        throw e;
      }
    });
  return editor.lastSave;
}
function renderFiles(editor) {
  const target = $('.draft-files', editor.root);
  target.innerHTML = editor.d.attachments
    .map(
      (a, i) =>
        `<div class="attached-file">${icon('file')}<span>${esc(a.name)}</span><small>${formatSize(
          a.size,
        )}</small>${btn('detach', 'close', 'Remove attachment', attr('file', i))}</div>`,
    )
    .join('');
  target.hidden = !editor.d.attachments.length;
}
function asBase64(file) {
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onerror = () => reject(new Error('Could not read ' + file.name));
    r.onload = () => resolve(r.result.slice(r.result.indexOf(',') + 1));
    r.readAsDataURL(file);
  });
}
async function attachFiles(editor, files) {
  if (editor.uploading || editor.busy || !files.length) return;
  if (editor.d.attachments.length + files.length > 20) throw new Error('Attach up to 20 files.');
  const total = [...editor.d.attachments, ...files].reduce((n, a) => n + a.size, 0);
  if (total > 24 * 1024 * 1024) throw new Error('Attachments must total 24 MB or less.');
  editor.uploading = true;
  editor.uploadPromise = (async () => {
    for (const file of files) {
      editor.state.textContent = 'Attaching…';
      const data = await asBase64(file);
      const a = await api('upload', {
        id: editor.d.id,
        name: file.name,
        mime: file.type || 'application/octet-stream',
        data,
      });
      editor.d.attachments.push(a);
      renderFiles(editor);
      markDirty(editor);
      await saveEditor(editor);
    }
  })();
  try {
    await editor.uploadPromise;
  } finally {
    editor.uploading = false;
    editor.uploadPromise = null;
  }
}
function detach(index) {
  const editor = S.composer;
  if (!editor || editor.busy || editor.uploading) return;
  editor.d.attachments.splice(index, 1);
  renderFiles(editor);
  markDirty(editor);
}
function removeEditor(editor) {
  clearTimeout(editor.saveTimer);
  clearTimeout(editor.contactTimer);
  if (S.composer !== editor) return;
  S.composer = null;
  editor.root.replaceChildren();
  if (editor.inline) {
    $('.reply-actions').hidden = false;
    S.lastRevision = -1;
    hints();
  } else {
    backToList();
  }
}
async function leaveEditor() {
  const c = S.composer;
  if (!c) return true;
  if (c.busy) return false;
  setBusy(c, true);
  try {
    if (c.uploadPromise) await c.uploadPromise;
    await saveEditor(c);
    if (c.saved) await api('releaseDraft', { id: c.d.id });
    removeEditor(c);
    return true;
  } finally {
    if (S.composer === c) setBusy(c, false);
  }
}
async function closeEditor() {
  const c = S.composer;
  if (!c || !(await leaveEditor())) return;
  await refreshList();
  if (c.saved) toast('Draft saved locally', { ms: 1600 });
}
function setBusy(editor, busy) {
  editor.busy = busy;
  editor.body.contentEditable = String(!busy);
  $$('input,button', editor.root).forEach((el) => (el.disabled = busy));
}
let discardingDraft = null;
function draftDiscarded(result) {
  const token = result?.undo;
  if (!token) return toast('Draft discarded');
  const key = S.key;
  const timer = setTimeout(() => {
    if (key === S.key) run(() => api('finishDiscard', { token }));
  }, 8000);
  toast('Draft discarded', {
    ms: 8000,
    action: async () => {
      if (key !== S.key) return;
      clearTimeout(timer);
      await api('finishDiscard', { token, restore: true });
      await refreshList();
      toast('Draft restored');
    },
  });
}
async function discardRow(row = currentRow(), confirmed = false) {
  if (S.view !== 'list' || S.folder !== 'drafts' || !row || S.composer || discardingDraft) return;
  if (focusDraftTab(row.id)) return;
  if (row.status !== 'draft') return toast('Open the draft to resolve the Gmail conflict first.');
  if (row.draftVersion != null && !confirmed)
    return confirmBox(
      'Discard Gmail draft?',
      '“' + (row.subject || row.sender) + '” will be deleted from Gmail and this Mac.',
      'Discard',
      () => discardRow(row, true),
      true,
    );
  const key = S.key;
  discardingDraft = row.id;
  try {
    const result = await api('discard', { id: row.id, version: row.draftVersion, confirm: confirmed });
    if (key !== S.key) return;
    await refreshList();
    if (key === S.key) draftDiscarded(result);
  } finally {
    discardingDraft = null;
  }
}
async function discardEditor(confirmed = false) {
  const editor = S.composer;
  if (!editor || editor.busy || editor.uploading) return;
  if (editor.remoteId && !confirmed)
    return confirmBox(
      'Discard Gmail draft?',
      'The draft will be deleted from Gmail and this Mac.',
      'Discard',
      () => discardEditor(true),
      true,
    );
  setBusy(editor, true);
  clearTimeout(editor.saveTimer);
  try {
    // Keep the latest keystrokes and attachments available to Undo.
    if (!editor.remoteId && editor.dirty) await saveEditor(editor);
    else await editor.lastSave.catch(() => {});
    const result = editor.saved ? await api('discard', { id: editor.d.id, confirm: confirmed }) : null;
    removeEditor(editor);
    await refreshList();
    draftDiscarded(result);
  } finally {
    setBusy(editor, false);
  }
}
async function publishDraft() {
  const editor = S.composer;
  if (!editor || editor.busy || editor.uploading) return;
  setBusy(editor, true);
  try {
    await saveEditor(editor, true);
    editor.state.textContent = 'Saving to Gmail…';
    const data = await api('publish', { id: editor.d.id });
    editor.remoteId = data.remoteId;
    editor.state.textContent = 'Saved to Gmail';
    toast('Gmail draft saved');
  } catch (e) {
    editor.state.textContent = 'Saved locally';
    throw e;
  } finally {
    setBusy(editor, false);
  }
}
async function send(when = 0, confirmed = false) {
  const c = S.composer;
  if (!c || c.busy || c.uploading || !requireWrite()) return;
  if (!addresses(c.d.to, c.d.cc, c.d.bcc).length) {
    $('#field-to', c.root).focus();
    return toast('Add a recipient.', { bad: true });
  }
  if (!confirmed && (!c.d.subject.trim() || (!c.d.text.trim() && !c.d.attachments.length))) {
    return confirmBox(
      'Send this message?',
      !c.d.subject.trim() ? 'The subject is empty.' : 'The message has no body or attachments.',
      'Send anyway',
      () => send(when, true),
    );
  }
  setBusy(c, true);
  try {
    await saveEditor(c, true);
    const draft = { ...c.d, requestReceipt: !!(c.d.track && S.preferences.requestReceipt) };
    const receipt = await api('queue', { draft, when });
    removeEditor(c);
    await refreshList();
    const message = when
      ? `Scheduled for ${formatFull.format(receipt.due)}`
      : isDemo()
        ? 'Sending to demo Sent…'
        : 'Sending…';
    toast(message, {
      action: () => cancelSend(receipt.id),
      ms: when ? 7500 : Math.max(500, receipt.due - Date.now() - 120),
    });
  } catch (e) {
    if (S.composer === c) {
      c.state.textContent = 'Not sent';
      c.body.focus();
    }
    throw e;
  } finally {
    setBusy(c, false);
  }
}
async function cancelSend(id) {
  if (!(await leaveEditor())) return;
  const saved = await api('cancelDelivery', { id });
  clearToast();
  await refreshList();
  showEditor(saved.draft, 'Draft', false, saved);
  toast('Delivery cancelled', { ms: 1800 });
}
