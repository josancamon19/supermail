// Dates are local civil days. Advance by calendar days across DST boundaries.
const calendar = {};
const calDate = (year, month, day) => new Date(year, month, day);
const midnight = (d) => calDate(d.getFullYear(), d.getMonth(), d.getDate());
const shiftDay = (d, n) => calDate(d.getFullYear(), d.getMonth(), d.getDate() + n);
function clearCalendar() {
  Object.assign(calendar, {
    batch: null,
    events: [],
    visible: [],
    selected: 0,
    limit: 80,
    loadedAt: 0,
    renderedAt: 0,
    readCache: false,
    loading: false,
    error: '',
    past: false,
    offset: 0,
    version: (calendar.version || 0) + 1,
  });
  $('#calendar').replaceChildren();
}
function eventDate(t) {
  if (t?.dateTime) return Date.parse(t.dateTime);
  if (!t?.date) return NaN;
  const [y, m, d] = t.date.split('-').map(Number);
  return +calDate(y, m - 1, d);
}
function eventLink(url) {
  try {
    const u = new URL(url);
    if (
      u.protocol === 'https:' &&
      ['calendar.google.com', 'www.google.com', 'meet.google.com'].includes(u.hostname)
    )
      return u.href;
  } catch {}
  return '';
}
async function showCalendar() {
  if (!(await leaveEditor())) return;
  if (S.folder !== 'event-mail') await folder('event-mail');
  closeModal();
  clearTimeout(prefetchTimer);
  S.selected.clear();
  opening++;
  switchView('calendar');
  renderTop();
  sidebar();
  renderCalendar();
  $('#calendar').focus({ preventScroll: true });
  await loadCalendar();
}
function setCalendarBatch(batch) {
  const previous = calendar.visible[calendar.selected];
  calendar.batch = batch;
  calendar.events = (batch?.events || [])
    .filter((e) => e.status !== 'cancelled')
    .map((e) => ({ ...e, at: eventDate(e.start), until: eventDate(e.end), allDay: !!e.start?.date }))
    .filter((e) => Number.isFinite(e.at) && Number.isFinite(e.until) && e.until >= e.at)
    .sort((a, b) => a.at - b.at || b.until - a.until)
    .map((e, index) => ({ ...e, index }));
  calendar.restore = previous;
}
async function loadCalendar(force = false) {
  if (S.view !== 'calendar') return;
  const today = midnight(new Date());
  const start = shiftDay(today, calendar.offset * 42 - 14),
    end = shiftDay(start, 42);
  if (calendar.loading || (!force && Date.now() - calendar.loadedAt < 60000)) return;
  const version = calendar.version;
  calendar.loading = true;
  try {
    if (!calendar.readCache) {
      const cache = await api('cachedCalendar');
      if (version !== calendar.version) return;
      calendar.readCache = true;
      if (cache) setCalendarBatch(cache);
      if (S.view === 'calendar') renderCalendar();
    }
    if (live() && S.calendarConnected) {
      const batch = await api('calendar', { start: +start, end: +end });
      if (version !== calendar.version) return;
      setCalendarBatch(batch);
      calendar.error = '';
    }
  } catch (error) {
    if (version === calendar.version) calendar.error = error.message;
  } finally {
    if (version === calendar.version) {
      calendar.loadedAt = Date.now();
      calendar.loading = false;
      if (S.view === 'calendar') renderCalendar();
    }
  }
}

// This tab is a chronological event list, separate from Gmail threads.
function eventWhen(e) {
  const first = midnight(new Date(e.at));
  const last = midnight(new Date(Math.max(e.until - 1, e.at)));
  const through = +first !== +last ? ' · ' + formatDay.format(last) : '';
  if (e.allDay) return 'All day' + through;
  return formatTime.format(e.at) + ' – ' + formatTime.format(e.until) + through;
}
function eventRows(events, now) {
  const today = +midnight(new Date(now)),
    tomorrow = +shiftDay(new Date(now), 1);
  let lastDay;
  return events
    .map((e, i) => {
      const day = +midnight(new Date(e.at));
      const header =
        day === lastDay
          ? ''
          : `<div class="date-label ${i ? '' : 'first'}">${
              day === today
                ? 'Today · ' + formatDay.format(day)
                : day === tomorrow
                  ? 'Tomorrow · ' + formatDay.format(day)
                  : dayName(day)
            }</div>`;
      lastDay = day;
      const name = e.summary || '(untitled)';
      const location =
        e.location && !e.location.startsWith('https://meet.google.com/') ? e.location : '';
      const time = eventWhen(e),
        meeting = eventLink(e.hangoutLink),
        url = eventLink(e.htmlLink);
      const active = e.at <= now && e.until > now && !e.allDay;
      return (
        header +
        `<div class="event-row ${
          i === calendar.selected ? 'cursor' : ''
        }" id="event-${i}" data-event="${i}">
      <button class="event-main" data-act="cal-open" data-event="${i}" ` +
        (url ? '' : 'disabled') +
        ` title="${esc([name, time, location].filter(Boolean).join(' · '))}">
      <i class="color-dot ${active ? 'ongoing' : ''}"></i>
      <time>${esc(time)}</time>
      <span class="event-name">${esc(name)}</span>
      ${location ? `<span class="event-location">${esc(location)}</span>` : ''}
      </button>
      ${
        meeting
          ? `<button data-act="cal-join" data-event="${i}" class="text-action" title="Join meeting">Join ${icon(
              'external',
            )}</button>`
          : ''
      }
    </div>`
      );
    })
    .join('');
}
function renderCalendar() {
  if (S.view !== 'calendar') return;
  const now = Date.now();
  calendar.renderedAt = now;
  const previous = calendar.restore || calendar.visible[calendar.selected];
  calendar.restore = null;
  const all = calendar.events.filter((e) => (calendar.past ? e.until <= now : e.until > now));
  if (calendar.past) all.reverse();
  calendar.visible = all.slice(0, calendar.limit);
  const i = previous
    ? calendar.visible.findIndex(
        (e) =>
          e.at === previous.at && e.htmlLink === previous.htmlLink && e.summary === previous.summary,
      )
    : -1;
  calendar.selected = Math.max(0, i);
  const batch = calendar.batch;
  const source = batch?.updated ? 'Updated ' + formatFull.format(batch.updated) : '';
  const status = calendar.loading
    ? 'Checking events…'
    : calendar.error
      ? 'Couldn’t load events'
      : !batch
        ? 'Connect Google Calendar to see your events'
        : calendar.past
          ? 'No earlier events in this range'
          : 'No upcoming events in this range';
  const scroll = $('.event-scroll')?.scrollTop || 0;
  const more = calendar.visible.length < all.length;
  const connected = live() && S.calendarConnected;
  const list = eventRows(calendar.visible, now);
  $('#calendar').innerHTML = `
    <div class="event-bar">
      <button data-act="cal-today" aria-pressed="${!calendar.past}">Upcoming</button>
      <button data-act="cal-past" aria-pressed="${calendar.past}">Past</button>
      <span title="${esc(source)}">${!connected ? esc(source) : ''}</span>
      ${
        live() && (!connected || calendar.error)
          ? `<button class="text-action cal-connect" data-act="cal-connect">${
              calendar.error ? 'Reconnect' : batch ? 'Enable live updates' : 'Connect Google Calendar'
            }</button>`
          : ''
      }
    </div>
    ${calendar.error ? `<p class="red fine">${esc(calendar.error)}</p>` : ''}
    <div class="event-scroll">${
      list || `<div class="blank">${icon('calendar')}<h2>${esc(status)}</h2></div>`
    }
    ${
      more || connected
        ? `<button class="load-more" data-act="cal-more" ${calendar.loading ? 'disabled' : ''}>${
            more ? 'Show more events' : calendar.past ? 'Earlier events' : 'Later events'
          }</button>`
        : ''
    }</div>`;
  $('.event-scroll').scrollTop = scroll;
}
function moveEvent(n) {
  if (!calendar.visible.length) return;
  const next = calendar.selected + n;
  if (next === calendar.limit) {
    calendar.limit += 80;
    renderCalendar();
  }
  $('#event-' + calendar.selected)?.classList.remove('cursor');
  calendar.selected = Math.min(calendar.visible.length - 1, Math.max(0, next));
  const row = $('#event-' + calendar.selected);
  row?.classList.add('cursor');
  row?.scrollIntoView({ block: 'nearest' });
}
async function calendarAction(name, data = {}) {
  switch (name) {
    case 'cal-emails':
    case 'cal-back':
      if (S.folder === 'event-mail') return backToList();
      return folder('calendar');
    case 'cal-events':
      return showCalendar();
    case 'cal-connect':
      return showConnect(true);
    case 'cal-refresh':
      return loadCalendar(true);
    case 'cal-next':
      return moveEvent(1);
    case 'cal-open':
    case 'cal-join': {
      const e = calendar.visible[Number(data.event ?? calendar.selected)];
      const url = eventLink(name === 'cal-open' ? e?.htmlLink : e?.hangoutLink);
      if (url) return openExternal(url);
      return;
    }
    case 'cal-google':
      return openExternal(
        'https://calendar.google.com/calendar/u/0/r/agenda?authuser=' +
          encodeURIComponent(S.account.email),
      );
    case 'cal-more': {
      const more =
        calendar.events.filter((e) => (calendar.past ? e.until <= Date.now() : e.until > Date.now()))
          .length > calendar.limit;
      if (more) {
        calendar.limit += 80;
        renderCalendar();
        return;
      }
      if (!S.calendarConnected) return;
      return eventRange(calendar.past, calendar.offset + (calendar.past ? -1 : 1));
    }
    case 'cal-today':
    case 'cal-past':
      return eventRange(name === 'cal-past', 0);
  }
}
async function eventRange(past, offset) {
  const load = offset !== calendar.offset;
  Object.assign(calendar, { past, offset, limit: 80, visible: [], selected: 0, restore: null });
  if (load) {
    calendar.version++;
    Object.assign(calendar, { loading: false, loadedAt: 0, events: [], error: '' });
  }
  $('.event-scroll').scrollTop = 0;
  $('#calendar').focus({ preventScroll: true });
  if (load) return loadCalendar(true);
  renderCalendar();
}
