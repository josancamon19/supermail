const $ = (q, el = tab.panel) => el.querySelector(q);
const $$ = (q, el = tab.panel) => Array.from(el.querySelectorAll(q));
const list = $('#list'),
  reader = $('#reader'),
  writer = $('#writer'),
  search = $('#search'),
  dialog = $('#dialog');
const S = {
  key: '',
  account: null,
  saved: null,
  configured: false,
  desktop: false,
  labels: [],
  counts: {},
  total: 0,
  status: {},
  preferences: {},
  folder: 'inbox',
  split: 'all',
  filter: 'all',
  text: '',
  remote: null,
  next: null,
  rows: [],
  more: false,
  index: 0,
  base: 0,
  selected: new Set(),
  anchor: -1,
  version: 0,
  view: 'list',
  current: null,
  loading: false,
  downloadTimer: null,
  composer: null,
  modal: null,
  alert: null,
  undo: null,
  lastRevision: 0,
  generation: 0,
};
const titleFor = (f) =>
  ({
    inbox: 'Inbox',
    calendar: 'Calendar',
    'event-mail': 'Event emails',
    reminders: 'Reminders',
    starred: 'Starred',
    snoozed: 'Snoozed',
    sent: 'Sent',
    drafts: 'Drafts',
    outbox: 'Outbox',
    archive: 'Archive',
    trash: 'Trash',
    spam: 'Spam',
    all: 'All mail',
    search: 'Search',
  })[f] ||
  S.labels.find((l) => f === 'label:' + l.id)?.name ||
  'Mail';
const folders = [
  ['inbox', 'inbox'],
  ['starred', 'star'],
  ['reminders', 'bell'],
  ['snoozed', 'clock'],
  ['sent', 'send'],
  ['drafts', 'file'],
  ['archive', 'archive'],
  ['trash', 'trash'],
];
const esc = (value) =>
  String(value ?? '').replace(
    /[&<>"']/g,
    (ch) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[ch],
  );
const keycaps = (keys) =>
  keys
    .split(' ')
    .map((k) => `<kbd>${esc(k)}</kbd>`)
    .join('');
const btn = (action, name, title, extra = '', cls = '') =>
  `<button type="button" title="${esc(title)}" aria-label="${esc(
    title,
  )}" data-act="${action}" class="icon-button ${cls}" ${extra}>${icon(name)}</button>`;
const attr = (key, val) => ` data-${key}="${esc(val)}"`;
const labelColor = (label, i) =>
  /^#[a-f\d]{6}$/i.test(label.color)
    ? label.color
    : ['#8865eb', '#4ec96d', '#e99f10', '#5b99e9', '#d5809b'][i % 5];
const dot = (label, i) => `<i class="color-dot" style="background:${labelColor(label, i)}"></i>`;
const formatTime = new Intl.DateTimeFormat('en-US', { hour: 'numeric', minute: '2-digit' });
const formatDay = new Intl.DateTimeFormat('en-US', { month: 'short', day: 'numeric' });
const headingFormat = new Intl.DateTimeFormat('en-US', {
  weekday: 'long',
  month: 'short',
  day: 'numeric',
});
const pastHeadingFormat = new Intl.DateTimeFormat('en-US', {
  weekday: 'long',
  month: 'short',
  day: 'numeric',
  year: 'numeric',
});
const formatFull = new Intl.DateTimeFormat('en-US', { dateStyle: 'medium', timeStyle: 'short' });
function dayName(ms) {
  const d = new Date(ms),
    today = new Date();
  if (d.toDateString() === today.toDateString()) return 'Today';
  today.setDate(today.getDate() - 1);
  if (d.toDateString() === today.toDateString()) return 'Yesterday';
  return (d.getFullYear() === new Date().getFullYear() ? headingFormat : pastHeadingFormat).format(d);
}
function avatar(name, cls = '') {
  const clean = (name || '?').replace(/^To: /, '').split('@')[0].replace(/[._-]/g, ' ').trim();
  const pieces = clean.split(/\s+/);
  const initials = ((pieces[0]?.[0] || '?') + (pieces.length > 1 ? pieces.at(-1)[0] : '')).toUpperCase();
  const fixed = { MC: 0, JB: 1, NP: 2, TR: 3, AT: 4, SR: 5, FW: 6, ES: 7, CD: 1, ML: 3, DP: 8, KV: 2 };
  const color = fixed[initials] ?? (initials.charCodeAt(0) * 5 + (initials.charCodeAt(1) || 0)) % 9;
  return `<span aria-hidden="true" class="avatar tone${color} ${cls}">${esc(initials)}</span>`;
}
function formatSize(n) {
  if (n < 1024) return n + ' B';
  if (n < 1024 * 1024) return Math.max(1, Math.round(n / 1024)) + ' KB';
  return (n / 1048576).toFixed(1) + ' MB';
}
const isDemo = () => S.account?.mode === 'demo';
const isPreview = () => S.account?.mode === 'preview';
const live = () => S.account?.mode === 'gmail';
const currentRow = () => S.rows[S.index];
const byId = (id) => S.rows.find((row) => row.id === id);
const has = (r, tag) => r?.labels?.includes(tag);
const activeId = () => S.current?.id || currentRow()?.id;
const draftFolder = () => ['outbox', 'drafts'].includes(S.folder);

function api(op, args = {}) {
  const id = ++requestId;
  const body = JSON.stringify({ id, op, args, key: S.key });
  if (isNative)
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      try {
        window.ipc.postMessage(body);
      } catch (e) {
        pending.delete(id);
        reject(e);
      }
    });
  return fetch('/api', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Supermail': '1' },
    body,
  }).then(async (res) => {
    if (!res.ok) throw new Error('The demo mailbox is unavailable.');
    const message = await res.json();
    if (message.error) throw new Error(message.error);
    return message.data;
  });
}
function report(error) {
  const detail = error?.message || 'This action could not be completed.';
  toast(detail, { bad: true, ms: 7000 });
  if (!S.account)
    list.innerHTML = `<div class="blank"><h2>Couldn’t open mail</h2><p>${esc(
      detail,
    )}</p><button data-act="retry" class="primary">Retry</button></div>`;
}
function run(fn) {
  try {
    Promise.resolve(fn()).catch(report);
  } catch (e) {
    report(e);
  }
}
function announce(s) {
  $('#announcer').textContent = s;
}
let toastTimer;
function clearToast() {
  const t = $('#toast');
  t.hidden = true;
  t.replaceChildren();
  S.undo = null;
  S.toastAction = null;
  clearTimeout(toastTimer);
}
function toast(message, { action = '', label = 'Undo', ms = 3400, bad = false } = {}) {
  clearToast();
  const el = $('#toast');
  el.className = bad ? 'bad' : '';
  el.innerHTML = `${bad ? icon('warning') : ''}<span>${esc(message)}</span>${
    action ? `<button class="toast-action" data-act="toast-action">${esc(label)}</button>` : ''
  }${btn('dismiss', 'close', 'Dismiss')}`;
  S.toastAction = action || null;
  S.undo = label === 'Undo' ? S.toastAction : null;
  el.hidden = false;
  toastTimer = setTimeout(clearToast, ms);
}
async function doUndo() {
  const fn = S.undo;
  clearToast();
  if (fn) await fn();
}

function applyPreferences() {
  document.documentElement.dataset.theme = S.preferences.theme || 'light';
  document.documentElement.dataset.density = S.preferences.density || 'normal';
}
let sidebarKey = '';
function sidebar() {
  const signature = JSON.stringify([
    S.key,
    S.counts,
    S.folder,
    S.view === 'calendar',
    S.labels,
    S.status.draftsError,
    !!S.saved,
    S.status.delivery,
    S.status.error,
  ]);
  if (signature === sidebarKey) return;
  sidebarKey = signature;
  const account = S.account;
  const state = isDemo() ? 'Demo mailbox' : (isPreview() ? 'Read-only · ' : '') + account.email;
  const navigation = folders.slice();
  if (S.counts.outbox) navigation.splice(6, 0, ['outbox', 'outbox']);
  if (['spam', 'all'].includes(S.folder))
    navigation.push([S.folder, S.folder === 'spam' ? 'warning' : 'mail']);
  const status = S.status.delivery || S.status.error || S.status.draftsError;
  const connect = isPreview() ? 'Finish sign-in' : live() ? 'Sync status' : 'Connect Gmail';
  const selected = inCalendarTab() ? 'inbox' : S.folder;
  const scroll = $('.rail-scroll')?.scrollTop || 0;
  const editingLabel = rememberLabelFocus();
  $('#sidebar').innerHTML = `
    <button class="profile" data-act="accounts" title="${esc(account.email)}">
      ${avatar(account.name || account.email, 'profile-avatar')}
      <span class="profile-text"><strong>${esc(account.name || account.email)}</strong><span>${esc(
        state,
      )}</span></span>${icon('down')}
    </button>
    <button type="button" class="compose" data-act="compose">${icon(
      'compose',
    )}<span>Compose</span><kbd>C</kbd></button>
    <div class="rail-scroll">
      <nav aria-label="Folders">${navigation
        .map(([folder, symbol]) => {
          const count = S.counts[folder];
          return `<button class="nav-item ${
            folder === selected ? 'active' : ''
          }" data-act="folder" data-folder="${folder}" ${
            folder === selected ? 'aria-current="page"' : ''
          }>
          ${icon(symbol)}<span>${titleFor(folder)}</span>${
            count
              ? `<span class="counter ${folder === 'outbox' && S.counts.deliveryErrors ? 'red' : ''}" ${
                  folder === 'inbox' ? 'title="Unread in cached inbox"' : ''
                }>${count}</span>`
              : ''
          }
        </button>`;
        })
        .join('')}</nav>
      <section class="label-section" aria-label="Labels"></section>
    </div>
    <div class="rail-bottom">
      <button class="nav-item ${status ? 'red' : ''}" data-act="account-action" title="${esc(
        status || connect,
      )}">
        ${
          live() && !status ? '<i class="sync-dot"></i>' : icon(status ? 'warning' : 'plus')
        }<span id="sync-label">${status ? 'Sync needs attention' : connect}</span>
      </button>
      ${btn('settings', 'gear', 'Settings (⌘ ,)')}
    </div>`;
  renderLabelRail();
  $('.rail-scroll').scrollTop = scroll;
  restoreLabelFocus(editingLabel);
  syncTool();
}
function updateTabTitle() {
  const draft = S.composer?.d;
  let title = titleFor(S.folder);
  let kind = folders.find(([folder]) => folder === S.folder)?.[1] || 'mail';
  if (draft) {
    title = draft.subject?.trim() || (S.composer.inline ? 'Reply' : 'New message');
    kind = 'compose';
  } else if (S.view === 'thread') {
    title = S.current?.messages[0]?.subject || '(no subject)';
    kind = 'mail';
  } else if (inCalendarTab()) {
    title = S.view === 'calendar' ? 'Google events' : 'Event emails';
    kind = 'calendar';
  } else if (S.folder === 'search') {
    title = S.text.trim() || 'Search';
    kind = 'search';
  } else if (S.folder === 'inbox' && S.split === 'important') {
    title = 'Important';
  }
  if (tab.button.title === title && tab.kind === kind) return;
  tab.kind = kind;
  tab.button.title = title;
  tab.button.innerHTML = icon(kind) + '<span>' + esc(title) + '</span>';
  tab.close.setAttribute('aria-label', 'Close ' + title);
}
function hints() {
  updateTabTitle();
  const composing = !!S.composer;
  const actions = composing
    ? [
        ['⌘ Enter', 'Send', 'send'],
        ['Esc', 'Save & close', 'close-compose'],
        ['⌘ ⇧ A', 'Attach', 'attach'],
        ['⌘ ⇧ D', 'Discard', 'discard'],
      ]
    : S.view === 'calendar'
      ? [
          ['J K', 'Navigate', 'cal-next'],
          ['Enter', 'Open', 'cal-open'],
          ['T', 'Today', 'cal-today'],
          ['Esc', 'Event emails', 'cal-back'],
          ['⌘ K', 'Commands', 'commands'],
        ]
      : S.view === 'thread'
        ? [
            ['J K', 'Navigate', 'next'],
            ['Esc', 'Back', 'back'],
            ['E', 'Archive', 'archive'],
            ['Enter', 'Reply', 'reply'],
            ['⌘ K', 'Commands', 'commands'],
          ]
        : draftFolder()
          ? [
              ['J K', 'Navigate', 'next'],
              ['Enter', 'Open', 'open'],
              ...(S.folder === 'drafts' ? [['Delete', 'Discard', 'discard-row']] : []),
              ['C', 'Compose', 'compose'],
              ['⌘ K', 'Commands', 'commands'],
            ]
          : [
              ['J K', 'Navigate', 'next'],
              ['Enter', 'Open', 'open'],
              ['E', 'Archive', 'archive'],
              ['R', 'Reply', 'reply'],
              ['⌘ K', 'Commands', 'commands'],
            ];
  $('#keys').innerHTML =
    actions
      .map(
        ([keys, label, act]) =>
          `<button type="button" class="hint" data-act="${act}"><span>${keycaps(keys)}</span>${esc(
            label,
          )}</button>`,
      )
      .join('') + btn('help', 'keyboard', 'Keyboard shortcuts (?)');
}
function switchView(view) {
  S.view = view;
  $('#calendar').hidden = view !== 'calendar';
  $('#list-pane').hidden = view !== 'list' && view !== 'calendar';
  list.hidden = view !== 'list';
  reader.hidden = view !== 'thread';
  writer.hidden = view !== 'compose';
  if (view !== 'thread') {
    reader.replaceChildren();
    S.current = null;
  }
  if (view !== 'compose') writer.replaceChildren();
  hideNav();
  hints();
}
function hideNav() {
  if (tab === activeTab) document.body.classList.remove('nav-open');
}
function syncTool() {
  const spin = $('[data-act="refresh"] svg');
  if (spin)
    spin.classList.toggle('spinning', !!S.loading || (S.status.syncing && (S.alert || !S.status.last)));
  const label = $('#sync-label');
  if (!label || !live() || S.status.delivery || S.status.error || S.status.draftsError) return;
  const age = Math.max(0, Math.floor((Date.now() - S.status.last) / 1000));
  const caption =
    S.status.retryAt > Date.now() || S.downloadTimer
      ? 'Catching up…'
      : !S.status.last
        ? 'Syncing…'
        : age < 10
          ? 'Synced just now'
          : age < 60
            ? `Synced ${age}s ago`
            : `Synced ${Math.floor(age / 60)}m ago`;
  if (label.textContent !== caption) label.textContent = caption;
  label.parentElement.title = S.status.last
    ? 'Last sync ' + new Date(S.status.last).toLocaleTimeString()
    : 'Waiting for Gmail';
  label.parentElement.classList.toggle('stale', !S.status.last || age > 30);
}
const inCalendarTab = () => S.folder === 'event-mail' || S.view === 'calendar';
const inboxSplits = ['all', 'important', 'calendar'];
function renderTop() {
  updateTabTitle();
  const events = S.view === 'calendar';
  $('#folder-title').textContent = inCalendarTab() ? 'Inbox' : titleFor(S.folder);
  $('#tools').innerHTML = events
    ? (S.calendarConnected ? btn('cal-refresh', 'refresh', 'Refresh events (⌘ R)') : '') +
      btn('cal-google', 'external', 'Open Google Calendar')
    : btn('refresh', 'refresh', 'Refresh mail (⌘ R)') +
      btn('filter', 'filter', 'Filter conversations', '', S.filter !== 'all' ? 'chosen' : '');
  $('.search-shell kbd').hidden = !!search.value;
  $('.clear').hidden = !search.value;
  const count = S.selected.size;
  let content = '';
  if (count) {
    content = `<div class="bulk">${btn(
      'clear-select',
      'close',
      'Clear selection',
    )}<strong>${count} selected</strong>
      ${btn('select-all', 'box', 'Select all loaded conversations')}
      ${actionButtons([...S.selected].map(byId).filter(Boolean))}</div>`;
  } else if (S.folder === 'inbox' || inCalendarTab()) {
    const split = inCalendarTab() ? 'calendar' : S.split;
    content = inboxSplits
      .map(
        (k, i) =>
          `<button data-act="split" data-split="${k}" aria-pressed="${split === k}" class="split ${
            k === split ? 'active' : ''
          }">${['All mail', 'Important', 'Calendar'][i]}</button>`,
      )
      .join('');
    if (inCalendarTab())
      content += `<div class="event-switch" role="group" aria-label="Calendar source">
      <button data-act="cal-emails" aria-pressed="${!events}">Event emails</button>
      <button data-act="cal-events" aria-pressed="${events}">Google events</button>
    </div>`;
  } else if (S.folder === 'search') {
    content = `<span class="subheading">${S.remote ? 'Gmail results' : 'Cached mail'}</span>${
      live() && !S.remote
        ? '<button data-act="remote-search" class="text-action">Search all Gmail ↵</button>'
        : ''
    }`;
  }
  if (!events && !count && S.filter !== 'all' && !draftFolder())
    content += `<button class="applied-filter" data-act="reset-filter">${
      {
        unread: 'Unread',
        starred: 'Starred',
        attached: 'Has attachments',
        events: 'Event emails',
      }[S.filter]
    }${icon('close')}</button>`;
  const bar = $('#tabs');
  bar.innerHTML = content;
  bar.hidden = !content;
  if (!events) $('#tools [data-act="filter"]').disabled = draftFolder();
  syncTool();
}
function resetPage() {
  S.rows = [];
  S.more = false;
  S.next = null;
  S.remote = null;
  S.loading = false;
  clearTimeout(S.downloadTimer);
  S.downloadTimer = null;
  S.index = 0;
  S.base = 0;
  clearTimeout(prefetchTimer);
  opening++;
  S.selected.clear();
  S.anchor = -1;
  S.version++;
  S.generation++;
  list.scrollTop = 0;
}
function install(data) {
  clearToast();
  closeModal();
  resetPage();
  Object.assign(S, {
    account: data.account,
    key: data.key,
    saved: data.saved,
    calendarConnected: data.calendarConnected,
    alert: null,
    desktop: data.desktop,
    configured: data.configured,
    total: data.total,
    preferences: data.preferences || {},
    trackingReady: !!data.trackingReady,
    hostedActivity: !!data.hostedActivity,
    status: data.status,
    counts: data.counts,
    labels: data.labels,
    rows: data.page.rows,
    more: data.page.more,
    next: data.next,
    folder: 'inbox',
    split: 'all',
    filter: 'all',
    text: '',
    composer: null,
    lastRevision: data.status.revision,
  });
  search.value = '';
  threadCache.clear();
  clearCalendar();
  resetLabelTools();
  sidebarKey = '';
  $('#app').hidden = !S.account.email;
  $('#welcome').hidden = !!S.account.email;
  if (!S.account.email) {
    $('#sidebar').replaceChildren();
    reader.replaceChildren();
    writer.replaceChildren();
    list.replaceChildren();
    return;
  }
  applyPreferences();
  switchView('list');
  sidebar();
  renderTop();
  renderRows();
}
