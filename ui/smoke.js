// Only included in the native --smoke build path. Its Store is always :memory:.
(async () => {
  let step = 'boot';
  // The isolated harness stays offscreen. A hidden WKWebView suspends
  // animation frames, so only measure DOM timings there.
  const frame = () =>
    document.hidden
      ? Promise.resolve()
      : new Promise((resolve) => {
          const timeout = setTimeout(resolve, 80);
          requestAnimationFrame(() => {
            clearTimeout(timeout);
            resolve();
          });
        });
  const check = (condition, msg) => {
    if (!condition) throw new Error(msg);
  };
  const wait = (condition) =>
    new Promise((resolve, reject) => {
      if (condition()) {
        resolve();
        return;
      }
      const observer = new MutationObserver(() => {
        if (!condition()) return;
        clearTimeout(timer);
        observer.disconnect();
        resolve();
      });
      const timer = setTimeout(() => {
        observer.disconnect();
        reject(new Error('Timeout at ' + step));
      }, 5500);
      observer.observe(document.body, { attributes: true, childList: true, subtree: true });
    });
  const key = (k, extra = {}) =>
    (document.activeElement || document.body).dispatchEvent(
      new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true, ...extra }),
    );
  const values = {};
  const round = async (label, n, fn) => {
    const samples = [];
    const paint = [];
    for (let i = 0; i < n; i++) {
      await frame();
      const t = performance.now();
      await fn(i);
      document.body.getBoundingClientRect();
      samples.push(performance.now() - t);
      await frame();
      paint.push(performance.now() - t);
    }
    const stats = (a) => {
      a.sort((x, y) => x - y);
      return [a[Math.floor(n * 0.5)], a[Math.ceil(n * 0.95) - 1]].map((v) => Number(v.toFixed(2)));
    };
    values[label] = {
      dom_ms_p50_p95: stats(samples),
      ...(document.hidden ? {} : { next_frame_ms_p50_p95: stats(paint) }),
    };
  };
  await wait(() => document.body.dataset.ready === 'true');
  check(S.account.mode === 'demo' && S.rows.length === 16, 'Incorrect demo data');
  await frame();
  step = 'formatted email';
  const newsletter = document.createElement('div');
  newsletter.innerHTML = richBody({
    html: '<span class="mail-preview">Invisible preview</span><table role="presentation" width="600"><tr><td><a href="https://example.test/" style="padding:12px;color:#324099;">Event</a></td></tr></table><div class="mail-quote">Earlier reply</div><img alt="Accessible caption">',
    attachments: [],
  });
  check(
    !!$('.layout-table', newsletter) &&
      !!$('.quoted', newsletter) &&
      !newsletter.textContent.includes('Invisible') &&
      newsletter.textContent.includes('Accessible caption') &&
      !$('img', newsletter),
    'Formatted content',
  );
  check(
    $$('.split')
      .map((e) => e.textContent)
      .join(',') === 'All mail,Important,Calendar',
    'Three inbox tabs',
  );
  step = 'navigation';
  await round('navigate', 40, (i) => {
    key(i % 2 ? 'k' : 'j');
    check(S.index === (i % 2 ? 0 : 1), 'Wrong selected row');
  });
  step = 'open and close';
  await round('thread', 28, async (i) => {
    if (i % 2) key('Escape');
    else key('Enter');
    await wait(() => (i % 2 ? S.view === 'list' : !!$('#reader .message')));
  });
  step = 'archive and undo';
  await round('archiveUndo', 24, async (i) => {
    key(i % 2 ? 'z' : 'e');
    await wait(() => S.rows.length === (i % 2 ? 16 : 15));
  });
  step = 'local search';
  const typeQuery = (value) => {
    search.value = value;
    search.dispatchEvent(new Event('input', { bubbles: true }));
  };
  search.focus();
  await round('search', 20, async (i) => {
    typeQuery(i % 2 ? 'from:maya' : 'subject:floor');
    await searchTask;
    check(S.rows.length === 1, 'Wrong search results');
  });
  step = 'rapid search';
  typeQuery('subject:floor');
  typeQuery('is:starred');
  typeQuery('');
  typeQuery('from:maya');
  await searchTask;
  check(S.rows.length === 1 && S.rows[0].id === 'sample-0', 'Stale search results');
  check(document.activeElement === search, 'Typing lost focus');
  check(tab.button.title === 'from:maya', 'Search tab title did not keep up with typing');
  step = 'open and close a tab while searching';
  const homeTab = activeTab;
  window.menuAction('new-tab');
  await wait(() => activeTab !== homeTab && activeTab.state.rows.length === 16);
  check(
    mailTabs.length === 2 && !tabStrip.hidden && activeTab.state.folder === 'inbox',
    'New inbox tab',
  );
  check(!document.querySelector('#search').value, 'New tab inherited the previous search');
  key('w', { metaKey: true });
  await wait(() => mailTabs.length === 1);
  check(
    activeTab === homeTab &&
      tabStrip.hidden &&
      document.activeElement === search &&
      search.value === 'from:maya' &&
      S.rows.length === 1,
    'Search tab was lost',
  );
  typeQuery('subject:floor');
  await Promise.all([searchTask, folder('inbox')]);
  check(S.rows.length === 16 && !search.value, 'Late search replaced the inbox');
  step = 'Natural scheduling';
  key('h');
  await wait(() => !!$('#time-phrase'));
  const phrase = $('#time-phrase');
  check(document.activeElement === phrase, 'Focus scheduling input');
  for (const input of ['january 4th 10am', 'Jan 4th', 'next week', 'in 20 days', 'Feb 31']) {
    phrase.value = input;
    phrase.dispatchEvent(new Event('input', { bubbles: true }));
    check(!!$('#custom-time').value === (input !== 'Feb 31'), 'Validate natural time');
  }
  key('Escape');
  step = 'Message activity';
  await folder('sent');
  await showActivity(S.rows[0].id);
  check(!!$('.activity-timeline .event-sent') && !$('.activity-metrics'), 'Untracked sent activity');
  key('Escape');
  await folder('inbox');
  step = 'Enter in the reader';
  key('Enter');
  await wait(() => S.view === 'thread');
  key('Enter');
  await wait(() => !!S.composer);
  check(S.composer.body === document.activeElement, 'Reply body should be focused');
  check(key('Enter'), 'Return in the editor must insert a line break');
  check(S.composer.d.to === 'maya.chen@example.test', 'Wrong recipient');
  step = 'paste a link over selected words in a reply';
  const edit = S.composer.body;
  const originalReply = 'Here is a sample reply.';
  edit.textContent = originalReply;
  edit.dispatchEvent(new Event('input', { bubbles: true }));
  const selection = window.getSelection();
  selection.setBaseAndExtent(edit.firstChild, 10, edit.firstChild, 16);
  const paste = new DataTransfer();
  const url = 'https://example.test/notes?a=1&b=2';
  paste.setData('text/plain', url);
  edit.dispatchEvent(
    new ClipboardEvent('paste', { clipboardData: paste, bubbles: true, cancelable: true }),
  );
  check(
    $('a', edit)?.textContent === 'sample' && S.composer.d.links?.[0]?.url === url,
    'Paste link failed',
  );
  check(S.composer.d.text === originalReply, 'Paste replaced the selected words');
  step = 'switch tabs inside an inline reply';
  const word = $('a', edit).firstChild;
  selection.setBaseAndExtent(word, 1, word, 4);
  key('t', { metaKey: true });
  await wait(() => activeTab !== homeTab && !!activeTab.state.account?.email);
  check(
    mailTabs.length === 2 && !activeTab.state.composer && !document.querySelector('#body'),
    'Reply leaked into new tab',
  );
  key('Tab', { ctrlKey: true, shiftKey: true });
  check(
    activeTab === homeTab &&
      document.activeElement === edit &&
      $('#body a')?.href === url &&
      selection.toString() === 'amp',
    'Reply selection lost',
  );
  key('Tab', { ctrlKey: true });
  check(activeTab !== homeTab, 'Next tab shortcut');
  window.menuAction('close-tab');
  await wait(() => mailTabs.length === 1);
  check(activeTab === homeTab && S.composer.d.text === originalReply, 'Reply text lost');
  step = 'reminder on a reply';
  key('h', { metaKey: true, shiftKey: true });
  await wait(() => !!$('#if-no-reply'));
  await pickTime(Date.now() + 3600000);
  check(S.composer.d.remindAt > Date.now() && S.composer.d.ifNoReply, 'Reply reminder missing');
  step = 'draft';
  await closeEditor();
  check(S.counts.drafts === 3, 'Missing reply draft');
  await folder('drafts');
  await openThread(0);
  check(S.composer.d.text === originalReply && $('#body a')?.href === url, 'Draft not restored');
  step = 'undo send';
  check(S.composer.d.remindAt > Date.now(), 'Saved reminder missing');
  key('Enter', { metaKey: true });
  await wait(() => !!S.undo && !S.composer);
  await doUndo();
  check(
    S.composer?.d.text === originalReply && $('#body a')?.href === url,
    'Undo did not restore message',
  );
  step = 'discard shortcut';
  check(key('Backspace'), 'Backspace should edit the message');
  const discardedId = S.composer.d.id;
  S.composer.body.textContent = 'Last edit before discard';
  S.composer.body.dispatchEvent(new Event('input', { bubbles: true }));
  key('D', { metaKey: true, shiftKey: true });
  await wait(() => !S.composer && !!S.undo && S.counts.drafts === 2);
  await doUndo();
  check(
    S.rows.find((r) => r.id === discardedId)?.snippet === 'Last edit before discard',
    'Undo lost edits',
  );
  updateSelection(S.rows.findIndex((r) => r.id === discardedId));
  check(!!$('#keys [data-act="discard-row"]') && !!$('.discard-draft'), 'No discard control');
  check(
    commands().some((c) => c.label === 'Discard draft'),
    'Missing discard command',
  );
  key('Backspace', { repeat: true });
  check(!discardingDraft, 'Held key discarded another draft');
  key('Backspace');
  await wait(() => S.rows.length === 2 && !!S.undo);
  check(!S.rows.some((r) => r.id === discardedId), 'Wrong draft discarded');
  await folder('inbox');
  step = 'reminders and calendar';
  key('m');
  await wait(() => !!$('#if-no-reply'));
  await pickTime(Date.now() + 3600000);
  await folder('reminders');
  check(S.rows.length === 1 && S.rows[0].remindAt > Date.now(), 'Reminder list');
  await folder('calendar');
  check(
    S.view === 'list' &&
      S.rows.length === 1 &&
      S.rows[0].id === 'sample-1' &&
      !!$('[data-split="calendar"].active'),
    'Calendar split should contain only invitations',
  );
  key('Enter');
  await wait(() => S.view === 'thread');
  key('Escape');
  check(S.folder === 'event-mail' && S.view === 'list', 'Return to invitation list');
  await showCalendar();
  check(
    !calendar.events.length && !$('.event-row') && !$('.week-grid'),
    'Events never include reminders or a date grid',
  );
  const now = Date.now();
  setCalendarBatch({
    start: now - 86400000,
    end: now + 86400000,
    updated: now,
    events: [-2, 1, 2].map((i) => ({
      summary: 'Planning ' + i,
      start: { dateTime: new Date(now + i * 3600000).toISOString() },
      end: { dateTime: new Date(now + 1800000 + i * 3600000).toISOString() },
    })),
  });
  renderCalendar();
  check($$('.event-row').length === 2 && !$('#calendar').hidden && list.hidden, 'Upcoming events only');
  key('j');
  check(calendar.selected === 1, 'Next event');
  await calendarAction('cal-past');
  check($$('.event-row').length === 1, 'Past event');
  key('Escape');
  check(S.view === 'list' && S.folder === 'event-mail', 'Leave google events');
  await folder('reminders');
  await applyReminder(0, false);
  check(S.rows.length === 0, 'Remove reminder');
  await folder('inbox');
  step = 'label management';
  manageLabels();
  $('#label-name').value = 'New label';
  await saveLabel();
  const label = S.labels.find((l) => l.name === 'New label');
  check(label, 'Missing label');
  manageLabels(label.id);
  $('#label-name').value = 'Changed label';
  await saveLabel();
  check(S.labels.find((l) => l.id === label.id)?.name === 'Changed label', 'Rename failed');
  closeLabelEditor();
  key('l');
  const input = $('#label-query');
  check(input && document.activeElement === input, 'Type to find labels');
  input.value = 'changed';
  input.dispatchEvent(new Event('input', { bubbles: true }));
  key('Enter');
  await wait(() => has(S.rows[0], label.id));
  check(!dialog.open, 'Close after applying');
  key('l');
  input.blur();
  const chosen = $(
    '[data-act="apply-label"][aria-pressed="true"][data-label="' + label.id + '"]',
    dialog,
  );
  check(chosen, 'Show matching labels');
  await applyLabel(chosen);
  check(!has(S.rows[0], label.id), 'Remove label');
  const job = scheduleLabelDelete(label.id);
  check(!availableLabels().some((l) => l.id === label.id), 'Pending label still available');
  undoLabelDelete(label.id);
  await commitLabelDelete(job);
  check(
    availableLabels().some((l) => l.id === label.id),
    'Undo lost label',
  );
  await commitLabelDelete(scheduleLabelDelete(label.id));
  check(!S.labels.some((l) => l.id === label.id), 'Delete failed');
  step = 'command menu';
  key('k', { metaKey: true });
  await wait(() => dialog.open);
  check($('#find-command') === document.activeElement, 'Palette has no focus');
  key('Escape');
  check(!dialog.open, 'Could not close dialog');
  step = 'save a draft from a second tab';
  await folder('drafts');
  const editorTab = newMailTab();
  await wait(() => !!editorTab.state.account?.email);
  key('c');
  await wait(() => !!editorTab.state.composer);
  const freshDraft = editorTab.state.composer;
  const subjectField = editorTab.panel.querySelector('#field-subject');
  subjectField.value = 'Testing tabs <draft>';
  subjectField.dispatchEvent(new Event('input', { bubbles: true }));
  check(editorTab.button.textContent === subjectField.value, 'Wrong draft title');
  freshDraft.body.textContent = 'Keep this text';
  freshDraft.body.dispatchEvent(new Event('input', { bubbles: true }));
  key('1', { metaKey: true });
  await wait(() => !!byId(freshDraft.d.id));
  await openDraft(freshDraft.d.id);
  check(
    activeTab === editorTab && editorTab.state.composer === freshDraft,
    'Opened a second draft editor',
  );
  await closeMailTab(editorTab);
  check(activeTab === homeTab && mailTabs.length === 1, 'Closing a draft tab');
  await openDraft(freshDraft.d.id);
  check(S.composer?.d.text === 'Keep this text', 'Tab closed without saving draft');
  await closeEditor();
  postNative('_test:PASS ' + JSON.stringify(values));
})().catch((e) => postNative('_test:FAIL ' + e.message + ' ' + (e.stack || '').slice(0, 280)));
