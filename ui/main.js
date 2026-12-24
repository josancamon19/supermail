async function refreshMail() {
  if (S.modal) closeModal();
  if (S.view === 'calendar') return loadCalendar(true);
  if (isPreview()) {
    showConnect();
    return;
  }
  if (S.status.syncing) {
    toast('Checking Gmail…', { ms: 1500 });
    return;
  }
  if (live()) {
    S.alert = 'refresh';
    await api('sync');
    S.status.syncing = true;
    syncTool();
    if (!['inbox', 'outbox', 'drafts', 'snoozed', 'reminders', 'search'].includes(S.folder))
      run(() => loadRemote());
  } else {
    await api('sync');
    await refreshList();
    toast('Demo mailbox is up to date', { ms: 1700 });
  }
}
async function openExternal(href) {
  const u = new URL(href);
  if (u.protocol === 'mailto:') {
    if (!S.composer) {
      await compose(decodeURIComponent(u.pathname));
    }
    return;
  }
  if (!['http:', 'https:'].includes(u.protocol)) return;
  if (S.desktop) await api('openLink', { url: u.href });
  else if (!isNative) window.open(u.href, '_blank', 'noopener,noreferrer');
}
async function setFilter(filter) {
  closeModal();
  S.filter = filter;
  S.selected.clear();
  S.anchor = -1;
  await refreshList({ reset: true });
}
async function setSplit(split) {
  if (split === 'calendar')
    return S.folder === 'event-mail' && S.view === 'list' ? undefined : folder('calendar');
  if (inCalendarTab()) return folder('inbox', split);
  if (S.folder !== 'inbox') return folder('inbox', split);
  S.split = split;
  S.selected.clear();
  S.anchor = -1;
  await refreshList({ reset: true });
}
const openIndex = (i) => openThread(i);
async function action(name, el = null, event = null) {
  const data = el?.dataset || {};
  const row = el?.closest('.mail-row');
  const index = row ? Number(row.dataset.index) : S.index;
  if (row && !S.rows[index]) return;
  const msg = el?.closest('.message');
  if (name.startsWith('cal-')) return calendarAction(name, data);
  if (labelOps.includes(name)) return change(name, {}, row ? S.rows[index].id : null);
  switch (name) {
    case 'retry':
      return boot();
    case 'open':
      return openIndex(index);
    case 'pick':
      return selectRow(index, event?.shiftKey);
    case 'clear-select':
      return clearSelection();
    case 'select-all':
      return selectAll();
    case 'open-calendar':
      return folder('calendar');
    case 'folder':
      return folder(data.folder);
    case 'split':
      return setSplit(data.split);
    case 'next':
      return navigate(1);
    case 'prev':
      return navigate(-1);
    case 'more':
      return loadMore();
    case 'previous-page':
      return jumpPage(-1);
    case 'back':
      if (await leaveEditor()) {
        backToList();
        await refreshList();
      }
      return;
    case 'compose':
      return compose();
    case 'search':
      return focusSearch();
    case 'clear-search':
      return folder('inbox');
    case 'remote-search':
      return searchAll();
    case 'filter':
      return showFilter();
    case 'apply-filter':
      return setFilter(data.value);
    case 'reset-filter':
      return setFilter('all');
    case 'refresh':
      return refreshMail();
    case 'show-nav':
      document.body.classList.add('nav-open');
      return;
    case 'hide-nav':
      return hideNav();
    case 'accounts':
      return showAccounts();
    case 'account-action':
      return live() ? showStatus() : showConnect();
    case 'settings':
      return showSettings();
    case 'save-settings':
      return saveSettings();
    case 'connect':
      return showConnect();
    case 'start-login':
      return connect();
    case 'remove-account':
      return confirmBox(
        'Remove account from this Mac?',
        'This erases the local cache and any drafts saved only on this Mac. Your Gmail mailbox will be unchanged.',
        'Remove account',
        async () => {
          if (!(await leaveEditor()) || !(await closeOtherMailTabs(tab))) return;
          install(await api('removeAccount', { confirm: true }));
          toast('Account removed');
        },
        true,
      );
    case 'commands':
      return palette();
    case 'command':
      return performCommand(+data.option);
    case 'help':
      return showHelp();
    case 'close-modal':
      return closeModal();
    case 'confirm': {
      const callback = S.modal.onConfirm;
      closeModal();
      return callback();
    }
    case 'remind':
      return showTime(S.composer ? 'followup' : 'reminder');
    case 'remove-reminder':
      return applyReminder(0, false);
    case 'manage-labels':
      return labelEditor ? closeLabelEditor() : manageLabels();
    case 'rename-label':
      return manageLabels(data.id);
    case 'delete-label':
      return scheduleLabelDelete(data.id);
    case 'undo-label-delete':
      return undoLabelDelete(data.id);
    case 'save-label':
      return saveLabel();
    case 'snooze':
      return showTime('snooze');
    case 'activity':
      return showActivity(row ? S.rows[index].id : S.current?.id, data.mid);
    case 'track': {
      const c = S.composer;
      if (!c || c.busy || (!S.trackingReady && !c.d.track)) return;
      c.d.track = !c.d.track;
      el.setAttribute('aria-pressed', String(c.d.track));
      $('span', el).textContent = c.d.track ? 'Tracking' : 'Track';
      if (!S.trackingReady) el.hidden = true;
      markDirty(c);
      return;
    }
    case 'send-later':
      return showTime('schedule');
    case 'pick-time':
      return pickTime(data.time);
    case 'new-label':
      return manageLabels('', false);
    case 'label-menu':
      return labelMenu(false, row ? S.rows[index].id : null);
    case 'apply-label':
      return applyLabel(el);
    case 'unlabel':
      return change('unlabel', { label: data.label }, row ? S.rows[index].id : null);
    case 'toggle-format':
      return toggleMessageFormat(msg);
    case 'expand-message': {
      const hidden = msg.classList.toggle('collapsed');
      if (!hidden) expandBody(msg);
      el.setAttribute('aria-expanded', String(!hidden));
      return;
    }
    case 'details': {
      const detail = $('.addresses', msg);
      detail.hidden = !detail.hidden;
      el.setAttribute('aria-expanded', String(!detail.hidden));
      return;
    }
    case 'message-reply':
      return reply('reply', +msg.dataset.msg);
    case 'resume-draft':
      return resumeDraft(msg ? S.current.messages[+msg.dataset.msg] : S.current.messages.at(-1));
    case 'reply':
    case 'reply-all':
    case 'forward':
      return reply(name);
    case 'close-compose':
      return closeEditor();
    case 'discard':
      return discardEditor();
    case 'discard-row':
      return discardRow(S.rows[index]);
    case 'publish':
      return publishDraft();
    case 'cc':
    case 'bcc': {
      el.hidden = true;
      const field = $('#field-' + name);
      field.parentElement.hidden = false;
      field.focus();
      return;
    }
    case 'suggest':
      return chooseContact(el);
    case 'send':
      return send();
    case 'attach':
      $('#file-input')?.click();
      return;
    case 'detach':
      return detach(+data.file);
    case 'download':
      return download(el);
    case 'toast-action': {
      const fn = S.toastAction;
      clearToast();
      if (fn) return fn();
      return;
    }
    case 'dismiss':
      return clearToast();
  }
}

tab.panel.addEventListener('click', (e) => {
  const link = e.target.closest('.body a[href]');
  if (link) {
    e.preventDefault();
    run(() => openExternal(link.getAttribute('href')));
    return;
  }
  if (e.target === dialog) {
    const b = dialog.getBoundingClientRect();
    if (e.clientX < b.left || e.clientX > b.right || e.clientY < b.top || e.clientY > b.bottom)
      closeModal();
    return;
  }
  const el = e.target.closest('[data-act]');
  if (el) {
    e.preventDefault();
    const name = el.dataset.act;
    if (S.composer?.inline && el.closest('.thread-tools,.subject-line,.tags')) {
      run(async () => {
        if (await leaveEditor()) await action(name, el, e);
      });
      return;
    }
    action(name, el, e).catch((err) => (S.modal ? dialogError(err) : report(err)));
    return;
  }
  const row = e.target.closest('.mail-row');
  if (row) {
    const index = +row.dataset.index;
    if (e.metaKey || e.ctrlKey || e.shiftKey) selectRow(index, e.shiftKey);
    else run(() => openIndex(index));
  }
});
tab.panel.addEventListener('mousedown', (e) => {
  if (e.target.closest('.suggest, .hint, .thread-tools')) e.preventDefault();
});
dialog.addEventListener('cancel', (e) => {
  e.preventDefault();
  closeModal();
});
dialog.addEventListener('submit', (e) => e.preventDefault());
dialog.addEventListener('mousemove', (e) => {
  const b = e.target.closest('[data-option]');
  if (b && S.modal?.style === 'palette' && S.modal.index !== +b.dataset.option)
    selectCommand(+b.dataset.option);
});
search.addEventListener('input', (event) => {
  $('.clear').hidden = !search.value;
  $('.search-shell kbd').hidden = !!search.value;
  clearTimeout(prefetchTimer);
  if (!event.isComposing) run(localSearch);
});
search.addEventListener('compositionend', () => run(localSearch));
list.addEventListener(
  'scroll',
  () => {
    if (S.view !== 'list') return;
    scrollRows();
    if (
      S.more &&
      S.rows.length < WINDOW_SIZE &&
      !S.loading &&
      list.scrollHeight - list.scrollTop - list.clientHeight < 200
    )
      run(loadMore);
  },
  { passive: true },
);

let goAt = 0;
function hotkey(e) {
  if (!S.account || e.isComposing || e.defaultPrevented) return;
  const k = e.key,
    key = k.toLowerCase(),
    mod = e.metaKey || e.ctrlKey;
  const take = (fn) => {
    e.preventDefault();
    e.stopPropagation();
    run(fn);
  };
  if (S.modal) {
    if (k === 'Escape') return take(closeModal);
    if (S.modal.style === 'palette') {
      if (k === 'ArrowDown' || k === 'ArrowUp')
        return take(() => selectCommand(S.modal.index + (k === 'ArrowDown' ? 1 : -1)));
      if (k === 'Enter') return take(() => performCommand(S.modal.index));
    }
    if (S.modal.choices && e.target.id === 'label-query') {
      if (k === 'ArrowDown' || k === 'ArrowUp')
        return take(() => selectLabelChoice(S.modal.index + (k === 'ArrowDown' ? 1 : -1)));
      if (k === 'Enter')
        return take(() => applyLabel(S.modal.choices[S.modal.index]).catch(dialogError));
    }
    if (k === 'Enter' && ['custom-time', 'time-phrase'].includes(e.target.id))
      return take(() => {
        if (!e.repeat) return pickTime().catch(dialogError);
      });
    if ((k === 'ArrowDown' || k === 'ArrowUp') && e.target.closest('.option')) {
      const options = $$('.option', dialog);
      const i = options.indexOf(e.target);
      return take(() =>
        options[(i + (k === 'ArrowDown' ? 1 : -1) + options.length) % options.length]?.focus(),
      );
    }
    return;
  }
  if (!S.account.email) return;
  if (e.target.id === 'label-name') {
    if (k === 'Enter') return take(saveLabel);
    if (k === 'Escape') return take(closeLabelEditor);
    return;
  }
  if (document.body.classList.contains('nav-open') && k === 'Escape') return take(hideNav);
  if (mod && key === 'k') return take(palette);
  if (mod && key === ',') return take(showSettings);
  if (S.composer) {
    if (mod && e.shiftKey && !e.altKey && key === 'd' && !e.repeat) return take(discardEditor);
    if (mod && k === 'Enter' && !e.repeat)
      return take(() => (e.shiftKey ? showTime('schedule') : send()));
    if (!mod && !e.altKey && key === 'h' && !e.target.closest('input,textarea,[contenteditable]'))
      return take(() => showTime('schedule'));
    if (mod && e.shiftKey && key === 'h') return take(() => showTime('followup'));
    if (mod && e.shiftKey && key === 'a') return take(() => action('attach'));
    if (k === 'Escape') return take(closeEditor);
    return;
  }
  if (e.target === search) {
    if (e.isComposing) return;
    if (k === 'Escape') {
      return take(() => folder('inbox'));
    }
    if (k === 'Enter') return take(searchAll);
    if (k === 'ArrowDown')
      return take(() => {
        search.blur();
        list.focus();
        updateSelection(0);
      });
    return;
  }
  if (e.target.closest?.('input,textarea,select,[contenteditable]')) return;
  if (
    S.folder === 'drafts' &&
    S.view === 'list' &&
    !e.altKey &&
    (mod ? e.shiftKey && key === 'd' : k === 'Delete' || k === 'Backspace' || k === '#')
  )
    return take(() => {
      if (!e.repeat) return discardRow();
    });
  if (mod) {
    if (key === 'a' && S.view === 'list') return take(selectAll);
    if (key === 'r') return take(refreshMail);
    if (key === 'f') return take(focusSearch);
    if (key === 'n') return take(() => compose());
    if (key === 'z' && S.undo) return take(doUndo);
    return;
  }
  if (e.altKey) return;
  if (k === 'Escape') {
    if (S.view === 'calendar') return take(() => calendarAction('cal-back'));
    if (S.view === 'thread') return take(backToList);
    if (S.selected.size) return take(clearSelection);
    if (S.folder === 'search') return take(() => folder('inbox'));
    if (S.filter !== 'all') return take(() => setFilter('all'));
    if (S.folder === 'event-mail') return take(() => folder('inbox'));
    if (S.undo) return take(clearToast);
  }
  if (k === '?' || key === 'f1') return take(showHelp);
  if (k === '/') return take(focusSearch);
  if (Date.now() - goAt < 1200) {
    goAt = 0;
    const f = {
      i: 'inbox',
      s: 'starred',
      t: 'sent',
      d: 'drafts',
      e: 'archive',
      a: 'all',
      h: 'snoozed',
      o: 'outbox',
      c: 'calendar',
      m: 'reminders',
    }[key];
    if (f) return take(() => folder(f));
  }
  if (key === 'g') {
    goAt = Date.now();
    return;
  }
  if (key === 'c') return take(() => compose());
  if (
    k === 'Tab' &&
    (S.view === 'list' || S.view === 'calendar') &&
    (S.folder === 'inbox' || inCalendarTab()) &&
    !e.target.closest('button')
  ) {
    const i = inboxSplits.indexOf(inCalendarTab() ? 'calendar' : S.split);
    return take(() =>
      setSplit(inboxSplits[(i + (e.shiftKey ? -1 : 1) + inboxSplits.length) % inboxSplits.length]),
    );
  }
  if (S.view === 'calendar') {
    if (k === 'ArrowDown' || key === 'j') return take(() => moveEvent(1));
    if (k === 'ArrowUp' || key === 'k') return take(() => moveEvent(-1));
    if (k === 'Enter' && !e.repeat && !e.target.closest('button'))
      return take(() => calendarAction('cal-open'));
    if (key === 't') return take(() => calendarAction('cal-today'));
    return;
  }
  if (key === 'z' && S.undo) return take(doUndo);
  if (key === 'j' || (S.view === 'list' && k === 'ArrowDown')) return take(() => navigate(1));
  if (key === 'k' || (S.view === 'list' && k === 'ArrowUp')) return take(() => navigate(-1));
  if (S.view === 'list') {
    if (k === 'Home') return take(() => updateSelection(0));
    if (k === 'End') return take(() => updateSelection(S.rows.length - 1));
    if ((k === 'Enter' && !e.repeat && !e.target.closest('button')) || key === 'o')
      return take(() => openIndex(S.index));
    if (key === 'x')
      return take(() => {
        selectRow(S.index, e.shiftKey);
        if (!e.shiftKey) updateSelection(S.index + 1);
      });
  }
  if (key === 'h' && S.folder === 'drafts' && currentRow() && !e.repeat)
    return take(async () => {
      const id = currentRow().id;
      await openDraft(id);
      if (S.composer?.d.id === id && !S.modal) showTime('schedule');
    });
  if (draftFolder() || (!S.current && !currentRow())) return;
  if (
    key === 'r' ||
    (S.view === 'thread' &&
      k === 'Enter' &&
      !e.shiftKey &&
      !e.repeat &&
      !e.target.closest('button,a,summary,[role="button"]'))
  )
    return take(() => reply());
  if (key === 'm') return take(() => showTime('reminder'));
  if (key === 'a') return take(() => reply('reply-all'));
  if (key === 'f') return take(() => reply('forward'));
  if (key === 'e') {
    if (e.repeat) return;
    // Resolve the rendered row at keydown so scrolling and list virtualization
    // can't leave a stale pointer target. Keep the reader and bulk paths intact.
    const hovered = S.view === 'list' ? $('.mail-row:hover', list) : null;
    const id = hovered ? S.rows[Number(hovered.dataset.index)]?.id : null;
    if (hovered && !id) return;
    return take(() => change('archive', {}, id));
  }
  if (key === 's')
    return take(() => change(selectedRows().some((r) => !has(r, 'STARRED')) ? 'star' : 'unstar'));
  if (key === 'u')
    return take(() => change(selectedRows().some((r) => has(r, 'UNREAD')) ? 'read' : 'unread'));
  if (k === '#' || k === 'Delete' || k === 'Backspace') return take(() => change('trash'));
  if (key === 'h') return take(() => showTime('snooze'));
  if (key === 'l' || key === 'v') return take(() => labelMenu(key === 'v'));
}
function menu(name) {
  if (!S.account?.email) return showConnect();
  if (!S.modal) run(() => action(name));
}
function checkNow() {
  if (document.hidden || !S.account?.email) return;
  if (live()) run(() => api('checkMail'));
  run(poll);
  if (S.view === 'calendar') run(() => loadCalendar(false));
}
function flush() {
  if (S.composer?.dirty) run(() => saveEditor(S.composer));
}
function tick() {
  if (!S.account?.email || document.hidden) return;
  if (
    S.status.syncing ||
    S.alert ||
    S.counts.outbox ||
    live() ||
    S.counts.pending ||
    S.counts.reminders ||
    S.counts.nextReminder
  )
    run(poll);
  if (S.view === 'calendar') {
    if (live() && S.calendarConnected && Date.now() - calendar.loadedAt >= 60000 && !calendar.loading)
      run(() => loadCalendar(true));
    if (Date.now() - calendar.renderedAt >= 60000) renderCalendar();
  }
}
function pollDemo() {
  if (S.account?.email && !live()) run(poll);
}

// Removing a panel clears the document selection and can reset scroll positions.
// Keep node references so even a selection across linked words survives switching.
let lastFocus, caret, scrollPositions;
function suspend() {
  lastFocus = tab.panel.contains(document.activeElement) ? document.activeElement : null;
  const selection = window.getSelection();
  const body = S.composer?.body;
  if (body?.contains(selection.anchorNode) && body.contains(selection.focusNode)) {
    caret = [selection.anchorNode, selection.anchorOffset, selection.focusNode, selection.focusOffset];
  }
  scrollPositions = $$(
    '#list,.rail-scroll,.read-scroll,#writer,#body,.event-scroll,.compose-content',
  ).map((el) => [el, el.scrollTop]);
  goAt = 0;
  hideNav();
  clearTimeout(prefetchTimer);
  flush();
}
function resume() {
  if (!S.account?.email) return;
  if (tab.draftsChanged) {
    tab.draftsChanged = false;
    draftSaved(S.counts.drafts);
  }
  if (tab.preferencesChanged) {
    tab.preferencesChanged = false;
    applyPreferences();
    renderRows();
    if (S.current && !S.composer) renderThread(S.current, true);
  }
  const fallback =
    S.composer?.body ||
    (S.view === 'thread' ? $('.read-scroll') : S.view === 'calendar' ? $('#calendar') : list);
  (lastFocus?.isConnected ? lastFocus : fallback)?.focus({ preventScroll: true });
  if (caret && S.composer?.body.contains(caret[0]) && S.composer.body.contains(caret[2])) {
    window.getSelection().setBaseAndExtent(...caret);
  }
  for (const [el, top] of scrollPositions || []) el.scrollTop = top;
  lastFocus = caret = scrollPositions = null;
  if (S.modal) presentModal();
  run(poll);
  if (S.view === 'list') prefetch();
  if (S.current && !S.composer) refreshFormatting(S.current);
}
function dispose() {
  tab.closed = true;
  closeModal();
  clearTimeout(prefetchTimer);
  clearTimeout(toastTimer);
  clearTimeout(formatTimer);
  clearTimeout(S.downloadTimer);
  opening++;
  S.version++;
  S.generation++;
  queuedSearch = null;
  threadCache.clear();
  rowObserver.disconnect();
}
async function boot() {
  $('.small-nav').innerHTML = btn('show-nav', 'menu', 'Open sidebar');
  $('.search-symbol').innerHTML = icon('search');
  $('.clear').innerHTML = icon('close');
  $('#mobile-compose').innerHTML = icon('compose');
  const data = await api('boot');
  if (tab.closed) return;
  install(data);
  if (tab.initial) {
    postNative('_ready');
    document.body.dataset.ready = 'true';
  } else if (tab === activeTab) list.focus({ preventScroll: true });
}
Object.assign(tab, {
  state: S,
  hotkey,
  menu,
  draftSaved,
  leaveEditor,
  toast,
  report,
  closeModal,
  checkNow,
  flush,
  tick,
  pollDemo,
  suspend,
  resume,
  dispose,
});
boot().catch((e) => {
  if (tab.initial) postNative('_ready');
  report(e);
});
