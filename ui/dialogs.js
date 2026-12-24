let restoreFocus = null;
function closeModal() {
  if (!S.modal) return;
  if (S.modal.signing) run(() => api('cancelConnect'));
  clearTimeout(S.modal.activityTimer);
  S.modal = null;
  dialog.close();
  dialog.replaceChildren();
  if (restoreFocus?.isConnected) restoreFocus.focus({ preventScroll: true });
  restoreFocus = null;
}
function modal(title, body, style = '', extra = {}) {
  if (!S.modal && tab === activeTab) restoreFocus = document.activeElement;
  const state = { title, style, ...extra };
  S.modal = state;
  dialog.className = style;
  dialog.innerHTML = `<div class="dialog-top"><h2 id="dialog-title">${esc(title)}</h2>${btn(
    'close-modal',
    'close',
    'Close (Esc)',
  )}</div><div class="dialog-body">${body}</div><div class="dialog-error" role="alert" hidden></div>`;
  if (tab === activeTab) presentModal();
  return state;
}
function presentModal() {
  if (!dialog.open) dialog.showModal();
  const focus = $('[autofocus]', dialog) || $('.option', dialog) || $('button', dialog);
  focus?.focus({ preventScroll: true });
}
function dialogError(e) {
  const err = $('.dialog-error', dialog);
  if (err) {
    err.textContent = e.message || 'Action failed';
    err.hidden = false;
  } else report(e);
}
function confirmBox(title, message, submit, onConfirm, danger = false) {
  modal(
    title,
    `<p>${esc(
      message,
    )}</p><div class="dialog-actions"><button class="secondary" data-act="close-modal">Cancel</button>
    <button data-act="confirm" class="primary ${danger ? 'danger' : ''}">${esc(submit)}</button></div>`,
    '',
    { onConfirm },
  );
}
function menuOption(action, symbol, label, key = '', extra = '', secondary = '') {
  return `<button class="option" data-act="${action}" ${extra}>${icon(symbol)}<span>${esc(label)}${
    secondary ? `<small>${esc(secondary)}</small>` : ''
  }</span>${key ? keycaps(key) : ''}</button>`;
}
function showFilter() {
  const choices = [
    ['all', 'inbox', 'All conversations'],
    ['unread', 'mail', 'Unread'],
    ['starred', 'star', 'Starred'],
    ['attached', 'clip', 'Has attachments'],
    ...(S.folder === 'event-mail' ? [] : [['events', 'calendar', 'Event emails']]),
  ];
  modal(
    'Filter conversations',
    choices
      .map(([id, i, title]) =>
        menuOption('apply-filter', S.filter === id ? 'check' : i, title, '', attr('value', id)),
      )
      .join(''),
    'narrow',
  );
}
function showAccounts() {
  const saved = S.saved;
  const mailbox = saved
    ? menuOption('account-action', 'check', saved.name, '', '', saved.email) + '<hr>'
    : '';
  modal(
    'Account',
    mailbox +
      (saved?.mode !== 'gmail'
        ? menuOption('connect', 'plus', saved ? 'Finish sign-in' : 'Connect Gmail')
        : '') +
      menuOption('settings', 'gear', 'Settings', '⌘ ,') +
      menuOption('help', 'keyboard', 'Keyboard shortcuts', '?'),
    'accounts',
  );
}
function showSettings() {
  const p = S.preferences;
  const check = (key, copy, checked) =>
    `<label class="setting"><span>${copy}</span><input type="checkbox" name="${key}" ${
      checked ? 'checked' : ''
    }></label>`;
  const select = (key, label, choices) =>
    `<label class="setting"><span>${label}</span><select name="${key}">${choices
      .map(([v, t]) => `<option value="${v}" ${p[key] === v ? 'selected' : ''}>${t}</option>`)
      .join('')}</select></label>`;
  modal(
    'Settings',
    `<form id="preferences">
    ${select('theme', 'Appearance', [
      ['light', 'Light'],
      ['dark', 'Dark'],
      ['system', 'System'],
    ])}
    ${select('density', 'Inbox spacing', [
      ['normal', 'Comfortable'],
      ['compact', 'Compact'],
    ])}
    ${check('autoAdvance', 'Open the next conversation after archiving', p.autoAdvance !== false)}
    ${check('plain', 'Prefer plain text', p.plain)}
    ${
      S.trackingReady
        ? check('track', 'Track opens and links in new mail and replies', p.track ?? S.hostedActivity)
        : ''
    }
    ${
      S.trackingReady
        ? check('requestReceipt', 'Ask for a read receipt on tracked mail', p.requestReceipt)
        : ''
    }
    <label class="signature">Signature<textarea name="signature" rows="3" maxlength="4000" placeholder="Optional">${esc(
      p.signature || '',
    )}</textarea></label>
    <div class="settings-summary">${
      isDemo()
        ? 'Demo messages stay on this device.'
        : isPreview()
          ? 'Read-only cache. Sign in to sync changes.'
          : 'Gmail sync is on.'
    } Remote images are blocked.</div>
    <div class="dialog-actions"><button type="button" class="text-action" data-act="accounts">Account</button>
      <button type="button" class="primary" data-act="save-settings">Save</button></div>
    </form>
    ${
      isDemo()
        ? ''
        : '<hr><button class="subtle-danger" data-act="remove-account">Remove account from this Mac…</button>'
    }`,
    'settings',
  );
}
async function saveSettings() {
  const form = $('#preferences');
  const data = new FormData(form);
  S.preferences = {
    theme: data.get('theme'),
    density: data.get('density'),
    autoAdvance: data.has('autoAdvance'),
    plain: data.has('plain'),
    track: data.has('track'),
    requestReceipt: data.has('requestReceipt'),
    signature: data.get('signature'),
  };
  await api('preferences', S.preferences);
  for (const other of mailTabs) {
    if (other === tab) continue;
    other.state.preferences = S.preferences;
    other.preferencesChanged = true;
  }
  applyPreferences();
  closeModal();
  renderRows();
  if (S.current && !S.composer) renderThread(S.current, true);
  toast('Settings saved', { ms: 1500 });
}
function showStatus() {
  const s = S.status;
  const account = S.account;
  const body = `<div class="account-detail">${avatar(account.name, 'large')}<span><strong>${esc(
    account.name,
  )}</strong><small>${esc(account.email)}</small></span></div>
    <p>${
      s.syncing
        ? 'Checking Gmail…'
        : s.last
          ? 'Last sync ' + esc(formatFull.format(s.last))
          : 'Waiting for Gmail'
    }<br>${S.total.toLocaleString()} cached conversations</p>
    <p>Checks for changes every 3 seconds while Supermail is open.</p>
    ${[s.error, s.delivery, s.draftsError]
      .filter(Boolean)
      .map((e) => `<p class="red">${esc(e)}</p>`)
      .join('')}
    ${
      s.retryAt > Date.now() ? `<p>Retrying at ${esc(new Date(s.retryAt).toLocaleTimeString())}</p>` : ''
    }
    ${
      S.counts.pending
        ? `<p>${S.counts.pending} changes waiting to sync. Supermail will retry automatically.</p>`
        : ''
    }
    <p class="fine">Snoozed mail returns and scheduled mail sends while Supermail is running. Overdue items run when you reopen the app.</p>
    <div class="dialog-actions"><button class="secondary" data-act="connect">Sign in again</button><button class="primary" data-act="refresh">Sync now</button></div>`;
  modal('Gmail sync', body);
}
function showConnect(calendar = false) {
  if (!S.desktop) {
    modal(
      'Connect Gmail',
      `<p>This isolated demo can only use sample mail. Open Supermail.app to connect your Google account.</p><p class="fine">You can try the full workflow here. Sending adds a message to the demo Sent folder.</p><div class="dialog-actions"><button class="primary" data-act="close-modal">Got it</button></div>`,
    );
    return;
  }
  const account = S.saved;
  const preview = account?.mode === 'preview';
  modal(
    calendar ? 'Connect Google Calendar' : preview ? 'Finish Gmail sign-in' : 'Connect Gmail',
    `
    ${
      account
        ? `<div class="account-detail">${avatar(account.name, 'large')}<span><strong>${esc(
            account.name,
          )}</strong><small>${esc(account.email)}</small></span></div>`
        : ''
    }
    ${
      preview
        ? `<p>The saved mail on this Mac is read-only. Sign in to refresh, send, or change your inbox.</p>`
        : ''
    }
    ${
      calendar
        ? '<p>Grant read-only access to Calendar to see events from your primary calendar. Your existing Gmail permissions are requested again. No events will be changed.</p>'
        : ''
    }
    <p>Google will ask for permission to read, send, and organize email. Your grant stays in Keychain. Supermail caches messages locally on this Mac.</p>
    ${
      S.hostedActivity && !calendar && !live()
        ? `<label class="setting"><span>Track opens and link visits</span><input type="checkbox" id="first-track" ${
            S.preferences.track !== false ? 'checked' : ''
          }></label>
    <p class="fine">Tracked messages include a notice. The activity service stores event details for 90 days. You can turn tracking off for any message.</p>`
        : ''
    }
    <details class="client-config" ${S.configured || S.hostedActivity ? '' : 'open'}>
      <summary>${
        S.hostedActivity
          ? 'Advanced sign-in options'
          : S.configured
            ? 'Using a local Google desktop client'
            : 'Choose a Google desktop client'
      }</summary>
      <p class="fine">To use your own Google sign-in setup, choose a Desktop app OAuth JSON file with the Gmail API enabled.</p>
      <input type="file" aria-label="OAuth client JSON" id="oauth-file" accept=".json,application/json">
    </details>
    <div class="dialog-actions"><button class="secondary" data-act="close-modal">Cancel</button><button type="button" class="primary" data-act="start-login">Continue with Google</button></div>`,
  );
  S.modal.calendar = calendar;
}
async function connect() {
  const state = S.modal;
  const file = $('#oauth-file').files[0];
  if (!state.calendar && !S.configured && !S.hostedActivity && !file)
    throw new Error('Choose your OAuth client JSON to continue.');
  if (file && file.size > 65536) throw new Error('Choose a Desktop app OAuth client JSON file.');
  const client = file ? await file.text() : undefined;
  if (!(await leaveEditor()) || !(await closeOtherMailTabs(tab))) return;
  state.signing = true;
  const button = $('[data-act="start-login"]');
  button.disabled = true;
  button.textContent = 'Waiting for Google…';
  try {
    const data = await api('connect', {
      client,
      calendar: state.calendar || S.calendarConnected,
      track: $('#first-track')?.checked,
    });
    state.signing = false;
    if (S.modal === state) {
      install(data);
      if (state.calendar) await showCalendar();
      toast(state.calendar ? 'Calendar connected' : 'Connected to Gmail');
    }
  } catch (e) {
    if (S.modal === state) {
      button.disabled = false;
      button.textContent = 'Try again';
      throw e;
    }
  } finally {
    state.signing = false;
  }
}
function showTime(mode) {
  if (mode === 'snooze' && !requireWrite()) return;
  const isReminder = ['reminder', 'followup'].includes(mode);
  const target = S.composer?.d || selectedRows()[0];
  if (isReminder && !target) return;
  const now = new Date();
  const later = new Date(now.getTime() + 3 * 3600000);
  later.setMinutes(0, 0, 0);
  const tomorrow = new Date(now);
  tomorrow.setDate(now.getDate() + 1);
  tomorrow.setHours(9, 0, 0, 0);
  const monday = new Date(now);
  monday.setDate(now.getDate() + ((8 - now.getDay()) % 7 || 7));
  monday.setHours(9, 0, 0, 0);
  const week = new Date(tomorrow);
  week.setDate(tomorrow.getDate() + 6);
  const iso = (d) => new Date(d - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
  const choices = [
    [later.getDate() === now.getDate() ? 'Later today' : 'In a few hours', later],
    ['Tomorrow morning', tomorrow],
    ...(monday.getTime() === tomorrow.getTime() ? [] : [['Monday morning', monday]]),
    ['In a week', week],
  ];
  modal(
    isReminder
      ? mode === 'followup'
        ? 'Remind me after sending'
        : 'Remind me'
      : mode === 'snooze'
        ? 'Snooze until'
        : 'Schedule send',
    `
    <input type="text" id="time-phrase" aria-label="When" aria-describedby="time-echo" autocomplete="off" spellcheck="false" autofocus placeholder="Jan 4th 10am, in 20 days, next week…">
    <div id="time-echo" role="status"></div>
    ${
      isReminder
        ? `<label class="setting reminder-condition"><span>Only if no one replies</span><input type="checkbox" id="if-no-reply" ${
            (target?.remindAt ? target.ifNoReply : mode === 'followup') ? 'checked' : ''
          }></label>`
        : ''
    }
    ${choices
      .map(
        ([label, d]) =>
          `<button class="option" data-act="pick-time" data-time="${d.getTime()}">${icon(
            'clock',
          )}<span>${label}</span><small>${formatDay.format(d)}, ${formatTime.format(
            d,
          )}</small></button>`,
      )
      .join('')}
    <hr><label class="input-label">Choose a date and time<input type="datetime-local" id="custom-time" min="${iso(
      now,
    )}" value="${iso(tomorrow)}"></label>
    <p class="fine">Supermail must be open. If your Mac is asleep, this runs when the app resumes.</p>
    <div class="dialog-actions">${
      isReminder && target?.remindAt
        ? '<button data-act="remove-reminder" class="subtle-danger">Remove</button>'
        : ''
    }<button data-act="close-modal" class="secondary">Cancel</button>
    <button class="primary" data-act="pick-time">${
      isReminder ? 'Set reminder' : mode === 'snooze' ? 'Snooze' : 'Schedule send'
    }</button></div>`,
    '',
    { mode, ids: selectedRows().map((r) => r.id) },
  );
  wireTimeInput(iso);
}
async function pickTime(time) {
  const t = time ? Number(time) : new Date($('#custom-time').value).getTime();
  if (!Number.isFinite(t) || t <= Date.now()) throw new Error('Choose a future time.');
  const { mode, ids } = S.modal;
  if (mode === 'reminder' || mode === 'followup') return applyReminder(t, $('#if-no-reply').checked);
  closeModal();
  if (mode === 'snooze') await change('snooze', { until: t }, ids);
  else await send(t);
}
const shortcutGroups = [
  [
    'Move around',
    [
      ['Next / previous', 'J K'],
      ['Open conversation', 'Enter'],
      ['Back or close', 'Esc'],
      ['Next split', 'Tab'],
      ['New tab', '⌘ T'],
      ['Close tab', '⌘ W'],
      ['Next tab', '⌃ Tab'],
      ['Previous tab', '⌃ ⇧ Tab'],
      ['Search mail', '/'],
      ['Commands', '⌘ K'],
    ],
  ],
  [
    'Organize',
    [
      ['Archive', 'E'],
      ['Toggle read', 'U'],
      ['Star', 'S'],
      ['Snooze or schedule a draft', 'H'],
      ['Remind me', 'M'],
      ['Labels', 'L'],
      ['Move to label', 'V'],
      ['Trash', '#'],
      ['Discard selected draft', 'Delete'],
      ['Select', 'X'],
      ['Undo', 'Z'],
    ],
  ],
  [
    'Write',
    [
      ['Compose', 'C'],
      ['Reply in conversation', 'Enter'],
      ['Reply', 'R'],
      ['Remind after sending', '⌘ ⇧ H'],
      ['Reply all', 'A'],
      ['Forward', 'F'],
      ['Attach files', '⌘ ⇧ A'],
      ['Schedule send', '⌘ ⇧ Enter'],
      ['Send', '⌘ Enter'],
      ['Save & close', 'Esc'],
      ['Discard open draft', '⌘ ⇧ D'],
    ],
  ],
  [
    'Go to',
    [
      ['Inbox', 'G I'],
      ['Calendar', 'G C'],
      ['Reminders', 'G M'],
      ['Starred', 'G S'],
      ['Snoozed', 'G H'],
      ['Sent', 'G T'],
      ['Drafts', 'G D'],
      ['Archive', 'G E'],
      ['All mail', 'G A'],
      ['Shortcuts', '?'],
    ],
  ],
];
function showHelp() {
  modal(
    'Keyboard shortcuts',
    `<div class="shortcuts">${shortcutGroups
      .map(
        ([title, rows]) =>
          `<section><h3>${title}</h3>${rows
            .map(([text, k]) => `<div><span>${text}</span>${keycaps(k)}</div>`)
            .join('')}</section>`,
      )
      .join('')}</div>`,
    'help',
  );
}

function commands() {
  const r = S.current || currentRow();
  const items = [];
  const add = (label, symbol, key, action) => items.push({ label, symbol, key, action });
  add('New tab', 'plus', '⌘ T', newMailTab);
  if (mailTabs.length > 1) add('Close tab', 'close', '⌘ W', () => closeMailTab(tab));
  if (S.composer) {
    add('Send message', 'send', '⌘ Enter', () => send());
    add('Remind me after sending', 'bell', '⌘ ⇧ H', () => showTime('followup'));
    add('Schedule send', 'clock', '', () => showTime('schedule'));
    add('Attach files', 'clip', '⌘ ⇧ A', () => $('#file-input').click());
    add('Save and close', 'file', 'Esc', closeEditor);
    if (live()) add('Save draft to Gmail', 'outbox', '', publishDraft);
    add('Discard draft', 'trash', '⌘ ⇧ D', discardEditor);
  } else {
    add('Compose message', 'compose', 'C', () => compose());
    add('Search mail', 'search', '/', focusSearch);
    if (S.view === 'list' && S.folder === 'drafts' && r?.status === 'draft')
      add('Discard draft', 'trash', 'Delete', () => discardRow(r));
    if (r && !draftFolder() && S.view !== 'calendar') {
      add('Remind me', 'bell', 'M', () => showTime('reminder'));
      const read = has(r, 'UNREAD'),
        starred = has(r, 'STARRED'),
        important = has(r, 'IMPORTANT');
      if (has(r, 'INBOX')) add('Archive conversation', 'archive', 'E', () => change('archive'));
      else add('Move to inbox', 'inbox', '', () => change('inbox'));
      add('Reply', 'reply', 'R', () => reply());
      add('Reply all', 'replyAll', 'A', () => reply('reply-all'));
      add('Forward', 'forward', 'F', () => reply('forward'));
      add(read ? 'Mark as read' : 'Mark as unread', read ? 'read' : 'mail', 'U', () =>
        change(read ? 'read' : 'unread'),
      );
      add(starred ? 'Remove star' : 'Star conversation', 'star', 'S', () =>
        change(starred ? 'unstar' : 'star'),
      );
      add(important ? 'Remove importance' : 'Mark important', 'inbox', '', () =>
        change(important ? 'other' : 'important'),
      );
      if (r.snoozed) add('Return to inbox now', 'clock', '', () => change('wake'));
      else add('Snooze conversation', 'clock', 'H', () => showTime('snooze'));
      add('Apply or remove label', 'label', 'L', () => labelMenu());
      add('Move to label', 'label', 'V', () => labelMenu(true));
      if (!has(r, 'TRASH')) add('Move to trash', 'trash', '#', () => change('trash'));
      if (!has(r, 'SPAM')) add('Mark as spam', 'warning', '', () => change('spam'));
      if (S.view === 'list') add('Select all loaded conversations', 'box', '⌘ A', selectAll);
      if (live() || isPreview())
        add('Open conversation in Gmail', 'external', '', () =>
          openExternal(
            'https://mail.google.com/mail/u/?authuser=' +
              encodeURIComponent(S.account.email) +
              '#all/' +
              encodeURIComponent(r.id),
          ),
        );
    }
    if (S.undo) add('Undo last action', 'reply', 'Z', doUndo);
    for (const [f, sym] of [
      ...folders,
      ['calendar', 'calendar'],
      ['all', 'mail'],
      ['spam', 'warning'],
      ['outbox', 'outbox'],
    ]) {
      const key = {
        inbox: 'I',
        calendar: 'C',
        reminders: 'M',
        starred: 'S',
        snoozed: 'H',
        sent: 'T',
        drafts: 'D',
        archive: 'E',
        all: 'A',
      }[f];
      add('Go to ' + titleFor(f), sym, key ? 'G ' + key : '', () => folder(f));
    }
    for (const l of availableLabels())
      add('Go to ' + l.name, 'label', '', () => folder('label:' + l.id));
    add('Refresh mail', 'refresh', '⌘ R', refreshMail);
    add('Account', 'user', '', showAccounts);
    add('Manage labels', 'label', '', () => manageLabels());
    add('Settings', 'gear', '⌘ ,', showSettings);
  }
  add('Keyboard shortcuts', 'keyboard', '?', showHelp);
  return items;
}
function palette() {
  if (S.modal) closeModal();
  const items = commands();
  const state = modal(
    'Commands',
    `<div class="command-input">${icon(
      'search',
    )}<input type="text" aria-label="Find a command" id="find-command" placeholder="Find a command…" autocomplete="off" autofocus><kbd>Esc</kbd></div><div id="commands" role="listbox"></div>`,
    'palette',
    { index: 0, items },
  );
  const input = $('#find-command');
  const filter = () => {
    const words = input.value.toLowerCase().trim().split(/\s+/);
    state.matches = items.filter((i) => words.every((w) => i.label.toLowerCase().includes(w)));
    state.index = 0;
    $('#commands').innerHTML =
      state.matches
        .map((item, i) =>
          menuOption('command', item.symbol, item.label, item.key, `role="option" data-option="${i}"`),
        )
        .join('') || '<p class="muted">No matching commands</p>';
    selectCommand(0);
  };
  input.addEventListener('input', filter);
  filter();
}
function selectCommand(index) {
  const choices = $$('#commands .option');
  if (!choices.length) return;
  index = (index + choices.length) % choices.length;
  S.modal.index = index;
  choices.forEach((el, i) => {
    el.classList.toggle('current', i === index);
    el.setAttribute('aria-selected', i === index ? 'true' : 'false');
  });
  choices[index].scrollIntoView({ block: 'nearest' });
}
async function performCommand(i) {
  const cmd = S.modal?.matches?.[i];
  if (cmd) {
    closeModal();
    await cmd.action();
  }
}
