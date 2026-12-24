const threadCache = new Map();
let prefetchTimer,
  opening = 0,
  polling = false;
const labelOps = [
  'archive',
  'inbox',
  'restore',
  'trash',
  'spam',
  'read',
  'unread',
  'star',
  'unstar',
  'important',
  'other',
  'wake',
];
const actionsText = {
  archive: 'Archived',
  inbox: 'Moved to inbox',
  restore: 'Restored',
  trash: 'Moved to trash',
  spam: 'Moved to spam',
  read: 'Marked as read',
  unread: 'Marked as unread',
  star: 'Starred',
  unstar: 'Star removed',
  important: 'Marked important',
  other: 'Removed importance',
  snooze: 'Snoozed',
  wake: 'Returned to inbox',
  label: 'Label added',
  unlabel: 'Label removed',
  move: 'Moved to label',
};
function actionButtons(rows) {
  const archived = rows.length && rows.every((r) => !has(r, 'INBOX') || has(r, 'TRASH'));
  const read = rows.some((r) => has(r, 'UNREAD'));
  const snoozed = rows.some((r) => r.snoozed);
  return (
    (archived ? btn('inbox', 'inbox', 'Move to inbox') : btn('archive', 'archive', 'Archive (E)')) +
    (snoozed ? btn('wake', 'clock', 'Return to inbox') : btn('snooze', 'clock', 'Snooze (H)')) +
    (read ? btn('read', 'read', 'Mark as read (U)') : btn('unread', 'mail', 'Mark as unread (U)')) +
    btn('remind', 'bell', 'Remind me (M)', '', rows.some((r) => r.remindAt) ? 'accent' : '') +
    btn('label-menu', 'label', 'Apply labels (L)') +
    (rows.every((r) => has(r, 'TRASH')) ? '' : btn('trash', 'trash', 'Move to trash (#)'))
  );
}
function dateFor(row) {
  if (S.folder === 'reminders') return row.remindAt;
  if (S.folder === 'snoozed') return row.snoozed;
  if (S.folder === 'outbox') return row.due || row.date;
  return row.date;
}
function rowHTML(row, i) {
  const isDraft = draftFolder(),
    unread = has(row, 'UNREAD'),
    selected = S.selected.has(row.id);
  const starred = has(row, 'STARRED'),
    date = dateFor(row);
  const time = Number.isFinite(date) && date > 0 ? formatTime.format(date) : '';
  const title = row.subject || '(no subject)';
  const brief = row.error || row.snippet || '';
  const labels = isDraft
    ? []
    : S.labels.filter((l) => has(row, l.id) && !removingLabels.has(l.id)).slice(0, 2);
  const status =
    {
      failed: 'Failed',
      uncertain: 'Check Sent',
      queued: 'Queued',
      sending: 'Sending',
      conflict: 'Conflict',
    }[row.status] || '';
  return `<div id="row-${i}" role="option" aria-selected="${selected}" class="mail-row ${
    unread ? 'unread' : ''
  } ${i === S.index ? 'cursor' : ''} ${selected ? 'checked' : ''}" data-index="${i}">
    ${
      isDraft
        ? '<span></span>'
        : `<button type="button" tabindex="-1" class="pick" data-act="pick" aria-label="${
            selected ? 'Deselect' : 'Select'
          } ${esc(title)}">
      ${unread ? '<i class="unread-dot"></i>' : ''}${icon(
        selected ? 'check' : 'box',
        'checkmark',
      )}</button>`
    }
    <span class="row-gap"></span>
    <div class="sender"><span>${esc(row.sender || row.email || 'Unknown sender')}</span>${
      row.count > 1 ? `<span class="count">${row.count}</span>` : ''
    }</div>
    <div class="message-line"><span class="subject">${
      row.remindAt && row.remindAt <= Date.now() ? '<span class="accent">Due · </span>' : ''
    }${has(row, 'DRAFT') ? '<span class="red">Draft · </span>' : ''}${esc(title)}</span>${
      brief ? `<span class="brief ${row.error ? 'red' : ''}"> — ${esc(brief)}</span>` : ''
    }</div>
    ${
      !isDraft
        ? `<div class="row-labels">
    ${labels
      .map(
        (l) =>
          `<button tabindex="-1" data-act="unlabel" ${attr('label', l.id)} title="Remove ${esc(
            l.name,
          )} from this conversation"><span>${esc(l.name)}</span>${icon('close')}</button>`,
      )
      .join('')}
    ${
      S.folder === 'sent'
        ? `<button class="activity-button" data-act="activity" tabindex="-1">${icon(
            'activity',
          )}Activity</button>`
        : ''
    }
    ${btn('label-menu', 'label', 'Add or remove labels', 'tabindex="-1"')}</div>`
        : ''
    }
    <span class="clip">${row.remindAt ? icon('bell', 'accent') : row.attached ? icon('clip') : ''}</span>
    <time title="${date ? esc(formatFull.format(date)) : ''}">${esc(time)}</time>
    ${
      S.folder === 'drafts' && row.status === 'draft'
        ? btn(
            'discard-row',
            'trash',
            'Discard draft (Delete)',
            'tabindex="-1" aria-keyshortcuts="Delete Backspace"',
            'row-status discard-draft',
          )
        : isDraft
          ? `<span class="row-status ${row.error ? 'red' : ''}">${status}</span>`
          : btn(
              starred ? 'unstar' : 'star',
              'star',
              starred ? 'Remove star (S)' : 'Star (S)',
              'tabindex="-1"',
              starred ? 'starred star' : 'star',
            )
    }
  </div>`;
}
// Keep only the viewport and a little overscan in the DOM. Heights are derived
// from the same CSS variables as compact mode and the small-screen layout.
const WINDOW_SIZE = 1000,
  PAGE_SIZE = 80,
  OVERSCAN = 14;
let layout = null;
function rowLayout() {
  const style = getComputedStyle(document.documentElement);
  const em = parseFloat(style.fontSize);
  const rem = (name) => parseFloat(style.getPropertyValue(name)) * em;
  const row = rem('--row'),
    group = rem('--group'),
    first = rem('--first-group');
  const top = S.base ? 2.6 * em : 0;
  const offsets = [top],
    headings = [];
  let lastDay = -1,
    height = top;
  for (let i = 0; i < S.rows.length; i++) {
    const stamp = dateFor(S.rows[i]);
    const day = new Date(stamp).setHours(0, 0, 0, 0);
    if (day !== lastDay || !i) {
      headings[i] = dayName(stamp);
      height += i ? group : first;
      lastDay = day;
    }
    height += row;
    offsets.push(height);
  }
  return { offsets, headings, height, top, start: -1, end: -1 };
}
function indexAt(pixel) {
  let lo = 0,
    hi = S.rows.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (layout.offsets[mid + 1] <= pixel) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}
function scrollRows() {
  if (!layout || S.rows.length <= 50) return;
  const pos = list.scrollTop;
  const { start, end, offsets } = layout;
  const lower = pos + list.clientHeight;
  if ((start === 0 || pos > offsets[start + 4]) && (end === S.rows.length || lower < offsets[end - 4]))
    return;
  drawRows(pos);
}
function renderRows() {
  const pos = list.scrollTop;
  S.index = Math.min(Math.max(S.index, 0), Math.max(0, S.rows.length - 1));
  layout = rowLayout();
  drawRows(pos);
  prefetch();
}
function drawRows(pos) {
  const html = [];
  const { headings, offsets, height, top } = layout;
  const windowed = S.rows.length > 50;
  const start = windowed ? Math.max(0, indexAt(pos) - OVERSCAN) : 0;
  const end = windowed
    ? Math.min(S.rows.length, indexAt(pos + (list.clientHeight || 850)) + OVERSCAN)
    : S.rows.length;
  layout.start = start;
  layout.end = end;
  const spacer = (n) =>
    `<div role="presentation" aria-hidden="true" style="height:${Math.max(0, n)}px"></div>`;
  if (S.base) html.push('<button class="earlier" data-act="previous-page">Newer conversations</button>');
  if (start > 0) html.push(spacer(offsets[start] - top));
  for (let i = start; i < end; i++) {
    if (headings[i])
      html.push(
        `<div class="date-label ${i ? '' : 'first'}" role="presentation">${esc(headings[i])}</div>`,
      );
    html.push(rowHTML(S.rows[i], i));
  }
  if (end < S.rows.length) html.push(spacer(height - offsets[end]));

  if (!S.rows.length) {
    const title = S.downloadTimer
      ? 'More mail will load automatically'
      : S.loading
        ? 'Loading mail…'
        : S.folder === 'search'
          ? 'No matching conversations'
          : S.filter !== 'all'
            ? 'No mail matches this filter'
            : S.folder === 'inbox'
              ? 'You’re all caught up'
              : S.folder === 'event-mail'
                ? 'No event emails'
                : S.folder === 'reminders'
                  ? 'No reminders'
                  : `No mail in ${titleFor(S.folder)}`;
    const help =
      S.loading || S.downloadTimer
        ? ''
        : S.folder === 'search'
          ? live()
            ? 'Try a different search or press Enter to search Gmail.'
            : 'Try another sender or subject.'
          : S.folder === 'event-mail'
            ? 'New invitations, changes and responses in your inbox appear here.'
            : S.folder === 'reminders'
              ? 'Press M on a conversation or use the bell when writing.'
              : S.folder === 'snoozed'
                ? 'Press H on a conversation to bring it back later.'
                : S.folder === 'drafts'
                  ? 'Messages you start writing are saved here.'
                  : '';
    html.push(`<div class="blank">${icon(
      S.loading ? 'refresh' : S.folder === 'search' ? 'search' : 'inbox',
      S.loading ? 'spinning' : '',
    )}<h2>${esc(title)}</h2>${help ? `<p>${esc(help)}</p>` : ''}
      ${
        S.filter !== 'all'
          ? '<button data-act="reset-filter" class="text-action">Clear filter</button>'
          : ''
      }</div>`);
  }
  if (S.more || S.next)
    html.push(
      `<button data-act="more" class="load-more" ${S.loading ? 'disabled' : ''}>${
        S.downloadTimer
          ? 'Loading more automatically…'
          : S.loading
            ? 'Loading…'
            : S.more
              ? 'Load more'
              : 'Load more from Gmail'
      }</button>`,
    );
  list.classList.toggle('draft-list', draftFolder());
  list.innerHTML = html.join('');
  list.scrollTop = pos;
  list.setAttribute('aria-activedescendant', start <= S.index && S.index < end ? 'row-' + S.index : '');
}

const rowObserver = new ResizeObserver(() => {
  if (S.account && list.clientWidth && S.rows.length > 50) renderRows();
});
rowObserver.observe(list);
function updateSelection(index, scroll = true) {
  if (!S.rows.length) return;
  S.index = Math.min(S.rows.length - 1, Math.max(0, index));
  $('.mail-row.cursor', list)?.classList.remove('cursor');
  let row = $('#row-' + S.index, list);
  if (!row && scroll && layout) {
    drawRows(Math.max(0, layout.offsets[S.index] - list.clientHeight / 2));
    row = $('#row-' + S.index, list);
  }
  if (!row) return;
  row.classList.add('cursor');
  list.setAttribute('aria-activedescendant', row.id);
  if (scroll) {
    const a = row.getBoundingClientRect(),
      b = list.getBoundingClientRect();
    if (a.bottom > b.bottom - 3) list.scrollTop += a.bottom - b.bottom + 3;
    else if (a.top < b.top + 3) list.scrollTop -= b.top - a.top + 3;
    if (!S.index) list.scrollTop = 0;
  }
  prefetch();
  if (S.index >= S.rows.length - 4 && S.more && S.rows.length < WINDOW_SIZE && !S.loading) run(loadMore);
}
function selectRow(index, shift = false) {
  if (draftFolder() || !S.rows[index]) return;
  const anchor = shift && S.anchor >= 0 ? S.anchor : index;
  const remove = !shift && S.selected.has(S.rows[index].id);
  for (let i = Math.min(index, anchor); i <= Math.max(index, anchor); i++) {
    const id = S.rows[i].id;
    if (remove) S.selected.delete(id);
    else if (S.selected.size < 1000) S.selected.add(id);
  }
  S.index = index;
  S.anchor = anchor;
  renderTop();
  renderRows();
  updateSelection(index);
}
function selectAll() {
  if (!S.rows.length || draftFolder()) return;
  S.selected =
    S.selected.size === S.rows.length ? new Set() : new Set(S.rows.slice(0, 1000).map((r) => r.id));
  renderTop();
  renderRows();
}
function clearSelection() {
  S.selected.clear();
  S.anchor = -1;
  renderTop();
  renderRows();
}
function queryArgs(offset = 0) {
  return {
    folder: S.folder,
    split: S.split,
    filter: S.filter,
    text: S.text,
    remote: S.remote,
    limit: PAGE_SIZE,
    offset: S.base + offset,
  };
}
function visibleQuery() {
  return { ...queryArgs(), limit: Math.min(WINDOW_SIZE, Math.max(PAGE_SIZE, S.rows.length)) };
}
async function refreshList({
  view = null,
  keep = true,
  reset = false,
  append = false,
  grow = false,
  full = false,
} = {}) {
  if (reset) S.base = 0;
  const rev = ++S.version,
    id = keep ? currentRow()?.id : null;
  const offset = append ? S.rows.length : 0;
  const args = queryArgs(offset);
  if (append) args.limit = Math.min(PAGE_SIZE, WINDOW_SIZE - offset);
  else if (!reset)
    args.limit = full
      ? WINDOW_SIZE
      : Math.min(WINDOW_SIZE, Math.max(PAGE_SIZE, S.rows.length + (grow ? PAGE_SIZE : 0)));
  const data = view || (await api('list', args));
  if (rev !== S.version) return false;
  let rows = data.page.rows;
  if (!rows.length && S.base && !append) return jumpPage(-1);
  if (append) {
    const exists = new Set(S.rows.map((r) => r.id));
    rows = S.rows.concat(rows.filter((r) => !exists.has(r.id)));
  }
  S.rows = rows;
  S.more = data.page.more;
  if (!S.remote) S.next = S.text ? null : data.next;
  S.counts = data.counts;
  S.total = data.total;
  if (id) {
    const index = S.rows.findIndex((r) => r.id === id);
    if (index >= 0) S.index = index;
  }
  if (reset) {
    S.index = 0;
    list.scrollTop = 0;
  }
  for (const id of S.selected) if (!byId(id)) S.selected.delete(id);
  sidebar();
  renderTop();
  renderRows();
  return true;
}

async function loadRemote(next = false, fullSearch = false) {
  const generation = S.generation;
  if (!live() || S.loading) return;
  clearTimeout(S.downloadTimer);
  S.downloadTimer = null;
  S.loading = true;
  if (!S.rows.length || next) renderRows();
  $('#tools [data-act="refresh"] svg')?.classList.add('spinning');
  try {
    const drafts = S.folder === 'drafts';
    const data = drafts
      ? await api('syncDrafts')
      : await api('remote', {
          folder: S.folder,
          text: fullSearch ? S.text : '',
          searchId: next ? S.remote : null,
          cursor: next ? S.next : null,
        });
    if (generation !== S.generation) return;
    if (data?.retryMs) {
      // Keep the UI and the mailbox poll free while this page waits its turn.
      // resetPage cancels the retry on navigation or account changes.
      S.downloadTimer = setTimeout(() => {
        if (generation !== S.generation) return;
        S.downloadTimer = null;
        run(() => loadRemote(next, fullSearch));
      }, data.retryMs);
      await refreshList();
      return;
    }
    if (!drafts) {
      if (fullSearch) S.remote = data.searchId;
      S.next = data.next;
    }
    if (generation === S.generation) {
      S.loading = false;
      if (next && S.rows.length >= WINDOW_SIZE) await jumpPage(1);
      else await refreshList({ reset: fullSearch && !next, grow: next });
    }
  } finally {
    if (generation === S.generation) {
      S.loading = false;
      syncTool();
      renderRows();
    }
  }
}
async function jumpPage(direction) {
  if (S.selected.size) {
    toast('Clear the selection before changing pages.');
    return false;
  }
  const old = S.base;
  S.base = Math.max(0, S.base + direction * WINDOW_SIZE);
  if (S.base === old) return false;
  const generation = S.generation;
  try {
    if (!(await refreshList({ keep: false, full: direction < 0 }))) return false;
    if (old === S.base) return false;
    updateSelection(direction < 0 ? S.rows.length - 1 : 0);
    return true;
  } catch (e) {
    if (generation === S.generation) S.base = old;
    throw e;
  }
}
async function loadMore() {
  if (S.loading) return;
  if (S.more) {
    if (S.rows.length >= WINDOW_SIZE) return jumpPage(1);
    S.loading = true;
    try {
      await refreshList({ append: true });
    } finally {
      S.loading = false;
      const b = $('.load-more');
      if (b) {
        b.disabled = false;
        b.textContent = S.more ? 'Load more' : 'Load more from Gmail';
      }
    }
  } else if (S.next) await loadRemote(true, !!S.remote);
}
async function folder(f, split = 'all', filter = 'all', keepSearchFocus = false) {
  if (f === 'calendar') f = 'event-mail';
  if (S.composer && !(await leaveEditor())) return;
  closeModal();
  opening++;
  resetPage();
  S.folder = f;
  switchView('list');
  S.text = '';
  S.filter = filter;
  S.split = split;
  search.value = '';
  if (!keepSearchFocus) {
    search.blur();
    list.focus({ preventScroll: true });
  }
  renderTop();
  sidebar();
  // Polling may supersede this local paint. Only leaving this folder should
  // cancel its first Gmail page, even when a revision arrives mid-navigation.
  const generation = S.generation;
  await refreshList({ reset: true });
  if (generation !== S.generation || S.folder !== f) return;
  if (live() && !['inbox', 'outbox', 'snoozed', 'reminders'].includes(f) && !S.text && !S.next)
    run(() => loadRemote());
}
// Start on the input event. While Rust is answering, keep one replaceable
// request for the newest text instead of queuing every intermediate prefix.
let searchTask = null;
let queuedSearch = null;
async function drainSearch() {
  try {
    while (queuedSearch) {
      const { text, version } = queuedSearch;
      queuedSearch = null;
      if (version !== S.version) continue;
      try {
        const page = await api('searchPage', { text });
        if (version !== S.version) continue;
        S.rows = page.rows;
        S.more = page.more;
        renderRows();
      } catch (error) {
        if (version !== S.version) continue;
        // A partial date while typing shouldn't leave old rows actionable
        // or keep showing an error toast once the query is complete.
        list.innerHTML = `<div class="blank" role="status"><p>${esc(error.message)}</p></div>`;
        list.removeAttribute('aria-activedescendant');
      }
    }
  } finally {
    searchTask = null;
  }
}
async function localSearch() {
  const value = search.value.trim();
  if (S.view === 'calendar') switchView('list');
  if (!value) return folder('inbox', 'all', 'all', true);
  if (value === S.text && S.folder === 'search' && !S.remote) return searchTask;
  const refreshHeader = S.folder !== 'search' || S.remote || S.filter !== 'all' || S.selected.size;
  resetPage();
  S.folder = 'search';
  S.split = 'all';
  S.filter = 'all';
  S.text = value;
  queuedSearch = { text: value, version: S.version };
  if (!searchTask) searchTask = drainSearch();
  if (refreshHeader) {
    sidebar();
    renderTop();
  } else updateTabTitle();
  return searchTask;
}
async function searchAll() {
  const text = search.value.trim();
  const pending = text === S.text ? searchTask : localSearch();
  const generation = S.generation;
  if (pending) await pending;
  if (generation !== S.generation || text !== S.text) return;
  if (live() && text) await loadRemote(false, true);
  if (generation !== S.generation) return;
  search.blur();
  list.focus({ preventScroll: true });
}
async function focusSearch() {
  if (!(await leaveEditor())) return;
  closeModal();
  backToList();
  hideNav();
  search.focus();
  search.select();
}
function backToList() {
  opening++;
  switchView('list');
  sidebar();
  renderTop();
  updateSelection(S.index);
  list.focus({ preventScroll: true });
}
function selectedRows(id) {
  if (Array.isArray(id))
    return id.map((key) => (S.current?.id === key ? S.current : byId(key))).filter(Boolean);
  return id
    ? [byId(id)].filter(Boolean)
    : S.selected.size
      ? [...S.selected].map(byId).filter(Boolean)
      : [S.current || currentRow()].filter(Boolean);
}
function requireWrite() {
  if (!isPreview()) return true;
  showConnect();
  return false;
}
async function change(kind, options = {}, id = null) {
  if (!requireWrite() || draftFolder()) return;
  const rows = selectedRows(id);
  if (!rows.length) return;
  const generation = S.generation;
  const ids = rows.map((r) => r.id);
  const wasOpen = S.view === 'thread' && ids.includes(S.current?.id);
  const selected = rows.some((r) => r.id === currentRow()?.id);
  const position = S.index;
  const nextId = wasOpen && !byId(ids[0]) ? S.current.nextId : S.rows[position + 1]?.id;
  const version = S.version;
  const receipt = await api('change', { kind, ids, ...options, view: visibleQuery() });
  if (S.generation !== generation) return;
  if (!receipt.changed) {
    toast('No changes needed.', { ms: 1400 });
    return;
  }
  for (const key of ids) threadCache.delete(key);
  if (id) {
    for (const target of ids) S.selected.delete(target);
  } else S.selected.clear();
  S.anchor = -1;
  const undo = async () => {
    const version = S.version;
    const data = await api('undo', { batch: receipt.batch, view: visibleQuery() });
    threadCache.clear();
    if (S.generation === generation) {
      await refreshList({ view: version === S.version ? data : null });
      const index = S.rows.findIndex((r) => r.id === ids[0]);
      if (index !== -1) {
        updateSelection(index);
        if (wasOpen && !S.composer) await openThread(index);
      }
    } else {
      await refreshList();
    }
    toast('Undone', { ms: 1400 });
  };
  toast(
    `${actionsText[kind]}${ids.length > 1 ? ' · ' + ids.length + ' conversations' : ''}${
      kind === 'snooze' ? ' until ' + formatFull.format(options.until) : ''
    }`,
    { action: undo, ms: Math.max(500, receipt.due - Date.now() - 80) },
  );
  if (!(await refreshList({ keep: !selected, view: version === S.version ? receipt.view : null })))
    return;
  if (wasOpen && !S.composer) {
    const keepVisible = byId(ids[0]);
    if (
      !keepVisible ||
      ['unread', 'archive', 'trash', 'spam', 'move', 'snooze', 'wake', 'restore', 'inbox'].includes(kind)
    ) {
      const nextIndex = S.rows.findIndex((r) => r.id === nextId);
      if (nextIndex >= 0 && S.preferences.autoAdvance !== false && kind !== 'unread')
        await openThread(nextIndex);
      else backToList();
    } else {
      S.current.labels = keepVisible.labels;
      S.current.snoozed = keepVisible.snoozed;
      renderThread(S.current, true);
    }
  }
  if (S.view === 'list') updateSelection(S.index, !id);
}

async function getThread(id) {
  if (threadCache.has(id)) return threadCache.get(id);
  const key = S.key;
  const p = api('thread', { id });
  threadCache.set(id, p);
  while (threadCache.size > 6) threadCache.delete(threadCache.keys().next().value);
  try {
    const thread = await p;
    if (
      key !== S.key ||
      thread.messages.length > 30 ||
      thread.messages.some((m) => m.html.length + m.text.length > 300000)
    )
      threadCache.delete(id);
    return thread;
  } catch (e) {
    threadCache.delete(id);
    throw e;
  }
}
function prefetch() {
  clearTimeout(prefetchTimer);
  if (tab !== activeTab || draftFolder() || document.activeElement === search) return;
  prefetchTimer = setTimeout(() => {
    for (const i of [S.index, S.index + 1, S.index - 1]) {
      const r = S.rows[i];
      if (r) getThread(r.id).catch(() => {});
    }
  }, 65);
}
async function openThread(index = S.index, after = '') {
  if (!S.rows[index]) return;
  if (!(await leaveEditor())) return;
  if (draftFolder()) return openDraft(S.rows[index].id);
  S.selected.clear();
  S.anchor = -1;
  const token = ++opening,
    row = S.rows[index];
  S.index = index;
  prefetch();
  const t = await getThread(row.id);
  if (token !== opening || !byId(t.id)) return;
  t.labels = [...row.labels];
  t.snoozed = row.snoozed;
  t.remindAt = row.remindAt;
  t.ifNoReply = row.ifNoReply;
  if (has(row, 'UNREAD') && !isPreview()) {
    row.labels = row.labels.filter((l) => l !== 'UNREAD');
    t.labels = [...row.labels];
    run(async () => {
      const version = S.version;
      const receipt = await api('change', { kind: 'seen', ids: [row.id], view: visibleQuery() });
      if (version === S.version) await refreshList({ view: receipt.view });
    });
  }
  t.nextId = S.rows[index + 1]?.id;
  t.prevId = S.rows[index - 1]?.id;
  S.current = t;
  S.view = 'thread';
  switchView('thread');
  renderThread(t);
  if (!after) refreshFormatting(t);
  if (after) await reply(after);
}
async function navigate(delta) {
  if (S.composer || !S.rows.length) return;
  let index = S.index + delta;
  if (S.current && !byId(S.current.id)) {
    const target = delta > 0 ? S.current.nextId : S.current.prevId;
    const pos = S.rows.findIndex((r) => r.id === target);
    if (pos !== -1) index = pos;
    else if (delta > 0 && !target) index = S.rows.length;
  }
  const base = S.base;
  if (index < 0 && S.base) await jumpPage(-1);
  if (index >= S.rows.length && (S.more || S.next)) await loadMore();
  if (S.base !== base) index = S.index;
  if (index < 0 || index >= S.rows.length) return;
  if (S.view === 'thread') await openThread(index);
  else updateSelection(index);
}

function linkedText(text) {
  // Never interpret plaintext as HTML. Only links with explicit web protocols
  // become interactive and desktop navigation is separately validated in Rust.
  const lines = String(text || '').split(/(https?:\/\/[^\s<>"']+)/gi);
  return lines
    .map((line, i) => {
      if (i % 2 === 0) return esc(line);
      const url = line.replace(/[.!,;:)\]]+$/, '');
      return `<a rel="noopener noreferrer" href="${esc(url)}">${esc(url)}</a>${esc(
        line.slice(url.length),
      )}`;
    })
    .join('');
}
function messageBody(m) {
  if (m.html && !usesPlain(m)) {
    const rich = richBody(m);
    if (rich) return rich;
  }
  const body = m.text || m.snippet;
  if (!body && !m.attachments.length) return '<div class="muted">This message has no text.</div>';
  const cut = body.search(/\n(?:On [^\n]{1,250} wrote:|> .*|\s*-----Original Message-----)/);
  return `<div class="literal">${(cut > 0 ? body.slice(0, cut) : body)
    .split(/\n\n/)
    .map((p) => '<p>' + linkedText(p) + '</p>')
    .join('')}</div>${
    cut > 0
      ? `<details class="quoted"><summary>Quoted text</summary><div class="literal">${linkedText(
          body.slice(cut),
        )}</div></details>`
      : ''
  }`;
}
function detailedBody(m, i) {
  const attachments = m.attachments
    .map(
      (
        a,
        n,
      ) => `<button class="attachment" type="button" data-act="download" data-msg="${i}" data-file="${n}" title="Download ${esc(
        a.name,
      )}">
    ${icon('file')}<span><strong>${esc(a.name)}</strong><small>${formatSize(
      a.size,
    )}</small></span>${icon('download')}</button>`,
    )
    .join('');
  return (
    (m.partial ? '<p class="muted">Partial message. Open in Gmail to see the original.</p>' : '') +
    messageBody(m) +
    (attachments ? `<div class="attachments">${attachments}</div>` : '')
  );
}
function expandBody(article) {
  const body = $('.body', article);
  if (!body.hasChildNodes()) {
    const i = Number(article.dataset.msg);
    renderMessageBody(article, S.current.messages[i], i);
  } else inlineImages(article, S.current.messages[Number(article.dataset.msg)]);
}
function messageItem(m, i, last) {
  const draft = has(m, 'DRAFT');
  const self = m.from.toLowerCase() === S.account.email.toLowerCase();
  const recipient =
    m.to.toLowerCase() === S.account.email.toLowerCase() ? 'me' : m.to || 'undisclosed recipients';
  const details = [
    ['From', m.from],
    ['To', m.to],
    ['Cc', m.cc],
    ['Bcc', m.bcc],
    ['Reply to', m.replyTo],
    ['Date', formatFull.format(m.date)],
  ]
    .filter(([, s]) => s)
    .map(([k, v]) => `<dt>${k}</dt><dd>${esc(v)}</dd>`)
    .join('');
  return `<article class="message ${last ? '' : 'collapsed'}" data-msg="${i}">
    <div class="envelope">
      <button class="who" data-act="expand-message" aria-expanded="${last}">
        ${avatar(m.name || m.from, 'large')}
        <span><strong>${
          draft
            ? '<span class="red">Unsent draft</span>'
            : esc(self ? 'Me' : m.name || m.from || 'Unknown sender')
        }</strong>
        <small class="summary-line">${esc(m.snippet)}</small></span>
      </button>
      <button type="button" class="details-toggle" data-act="details" aria-expanded="false">to ${esc(
        recipient,
      )} ${icon('down')}</button>
      ${
        !draft && has(m, 'SENT')
          ? `<button class="activity-button" data-act="activity" ${attr(
              'mid',
              m.id,
            )} title="Message activity" aria-label="Message activity">${icon(
              'activity',
            )}<span>Activity</span></button>`
          : ''
      }
      <time title="${esc(formatFull.format(m.date))}">${
        dayName(m.date) === 'Today' ? formatTime.format(m.date) : formatFull.format(m.date)
      }</time>
      ${
        m.html && m.text
          ? `<button class="format-toggle" data-act="toggle-format" aria-pressed="${usesPlain(
              m,
            )}" title="${usesPlain(m) ? 'Show formatted email' : 'Show plain text'}" aria-label="${
              usesPlain(m) ? 'Show formatted email' : 'Show plain text'
            }">Aa</button>`
          : ''
      }
      ${
        draft
          ? btn('resume-draft', 'compose', 'Resume this draft')
          : btn('message-reply', 'reply', 'Reply to this message')
      }
    </div>
    <dl class="addresses" hidden>${details}</dl>
    <div class="body">${last ? detailedBody(m, i) : ''}</div>
  </article>`;
}
function renderThread(t, preserve = false) {
  const lastIsDraft = has(t.messages.at(-1), 'DRAFT');
  const pos = preserve ? $('.read-scroll', reader)?.scrollTop || 0 : 0;
  const star = has(t, 'STARRED'),
    title = t.messages[0]?.subject || '(no subject)';
  const labels = availableLabels().filter((l) => t.labels.includes(l.id));
  reader.innerHTML = `
    <header class="thread-top">
      <button data-act="back" class="back">${icon('back')}<span>${esc(
        titleFor(S.folder),
      )}</span></button>
      <div class="tools thread-tools">${actionButtons([t])}<i class="separator"></i>
        ${btn('prev', 'up', 'Previous conversation (K)', S.index === 0 && !S.base ? 'disabled' : '')}
        ${btn(
          'next',
          'down',
          'Next conversation (J)',
          S.index === S.rows.length - 1 && !S.more && !S.next ? 'disabled' : '',
        )}
      </div>
    </header>
    <div class="read-scroll" tabindex="0"><div class="reading">
      <div class="subject-line"><h1>${esc(title)}</h1>${btn(
        star ? 'unstar' : 'star',
        'star',
        star ? 'Remove star (S)' : 'Star (S)',
        '',
        star ? 'starred' : '',
      )}</div>
      ${
        labels.length || t.snoozed || t.remindAt
          ? `<div class="tags">${reminderChip(t)}${
              t.snoozed
                ? `<button data-act="wake">${icon('clock')}${esc(formatFull.format(t.snoozed))}${icon(
                    'close',
                  )}</button>`
                : ''
            }${labels
              .map(
                (l) =>
                  `<button data-act="unlabel"${attr('label', l.id)}>${dot(l, 0)}${esc(l.name)}${icon(
                    'close',
                  )}</button>`,
              )
              .join('')}</div>`
          : ''
      }
      ${t.messages.map((m, i) => messageItem(m, i, i === t.messages.length - 1)).join('')}
      <div id="inline-editor"></div>
      <div class="reply-actions">
        ${
          lastIsDraft
            ? `<button data-act="reply" class="secondary">${icon(
                'reply',
              )}Reply</button><button data-act="resume-draft" class="secondary">${icon('compose')}${
                isPreview() ? 'Sign in to edit draft' : 'Resume draft'
              }</button>`
            : `<button data-act="reply" class="secondary">${icon('reply')}Reply</button>
        <button data-act="reply-all" class="secondary">${icon('replyAll')}Reply all</button>
        <button data-act="forward" class="secondary">${icon('forward')}Forward</button>`
        }
        ${btn('commands', 'more', 'More actions (⌘ K)')}
      </div>
    </div></div>`;
  inlineImages($('.message:last-of-type', reader), t.messages.at(-1));
  $('.read-scroll', reader).scrollTop = pos;
  $('.read-scroll', reader).focus({ preventScroll: true });
  if (!preserve && t.messages.length > 3)
    $('.message:last-of-type', reader).scrollIntoView({ block: 'start' });
}

async function download(el) {
  const m = S.current.messages[+el.dataset.msg],
    a = m.attachments[+el.dataset.file];
  el.disabled = true;
  try {
    const result = await api('download', { thread: S.current.id, message: m.id, file: a.id });
    if (result.saved) {
      toast('Saved ' + result.saved + ' to Downloads');
      return;
    }
    const link = document.createElement('a');
    link.download = result.name;
    const bytes = Uint8Array.from(atob(result.data), (c) => c.charCodeAt(0));
    link.href = URL.createObjectURL(new Blob([bytes], { type: 'application/octet-stream' }));
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1500);
  } finally {
    el.disabled = false;
  }
}

async function poll() {
  if (tab !== activeTab || !S.key || polling || document.hidden || !S.account.email) return;
  polling = true;
  const key = S.key;
  try {
    const status = await api('status');
    if (S.key !== key || tab !== activeTab) return;
    const previous = S.status;
    S.status = status;
    syncTool();
    if (status.failed > previous.failed) {
      toast('Delivery needs attention.', {
        bad: true,
        ms: 8000,
        label: 'Open outbox',
        action: () => folder('outbox'),
      });
    } else if (status.sent > previous.sent && !S.undo) {
      toast(isDemo() ? 'Delivered to demo Sent' : 'Message sent');
    }
    if (
      status.error !== previous.error ||
      status.delivery !== previous.delivery ||
      status.draftsError !== previous.draftsError
    )
      sidebar();
    if (S.alert === 'refresh' && !status.syncing && status.error) {
      S.alert = null;
      toast(status.error, { bad: true, ms: 6000 });
    }
    if (previous.syncing && !status.syncing && !status.error && S.alert === 'refresh') {
      toast(
        status.retryAt > Date.now() ? 'More mail will download automatically' : 'Mail is up to date',
      );
      S.alert = null;
    }
    if (S.loading) return;
    const timerDue = S.counts.nextReminder && S.counts.nextReminder <= Date.now();
    if (status.revision !== S.lastRevision || timerDue) {
      const listGeneration = S.generation;
      threadCache.clear();
      S.labels = await api('labels');
      if (key !== S.key || tab !== activeTab) return;
      const before = byId(S.current?.id);
      if (!(await refreshList()) || listGeneration !== S.generation) return;
      S.lastRevision = status.revision;
      if (
        S.current &&
        !S.composer &&
        before &&
        byId(before.id)?.count !== S.current.messages.length &&
        byId(before.id)
      ) {
        await openThread(S.rows.findIndex((r) => r.id === before.id));
      } else if (S.current && !S.composer && before && byId(before.id)) {
        const row = byId(before.id);
        if (
          JSON.stringify(S.current.labels) !== JSON.stringify(row.labels) ||
          S.current.remindAt !== row.remindAt
        ) {
          Object.assign(S.current, {
            labels: [...row.labels],
            remindAt: row.remindAt,
            ifNoReply: row.ifNoReply,
            snoozed: row.snoozed,
          });
          renderThread(S.current, true);
        }
      }
    }
    alertReminder();
  } finally {
    polling = false;
  }
}
