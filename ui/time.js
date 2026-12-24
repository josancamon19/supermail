// Parse a complete phrase in local civil time. No network, partial matches,
// locale-dependent Date.parse guesses, or silently rolled invalid dates.
const monthWords =
  'january february march april may june july august september october november december'.split(' ');
const weekdayWords = 'sunday monday tuesday wednesday thursday friday saturday'.split(' ');
const whenFormat = new Intl.DateTimeFormat('en-US', {
  weekday: 'short',
  month: 'short',
  day: 'numeric',
  year: 'numeric',
  hour: 'numeric',
  minute: '2-digit',
  timeZoneName: 'short',
});
function parseTimePhrase(raw, now = new Date()) {
  let phrase = raw
    .trim()
    .toLowerCase()
    .replaceAll(',', ' ')
    .replace(/\b(a|p)\.m\.?/g, '$1m')
    .replace(/\b(jan|feb|mar|apr|jun|jul|aug|sept?|oct|nov|dec)\./g, '$1')
    .replace(/\s+/g, ' ')
    .trim();
  if (!phrase || phrase.length > 100) return null;
  const date = new Date(now);
  date.setSeconds(0, 0);
  const future = (d) => (Number.isFinite(+d) && +d > +now ? d : null);
  const relative =
    /^(?:in )?(\d{1,5}|an?|one) *(minutes?|mins?|m|hours?|hrs?|h|days?|d|weeks?|w|months?|mo)(?: from now)?$/.exec(
      phrase,
    );
  const count = (s) => (/^[a-z]/.test(s) ? 1 : Number(s));
  if (relative && /^(min|m$|h)/.test(relative[2])) {
    const n = count(relative[1]);
    if (!n) return null;
    return future(new Date(+date + n * (relative[2][0] === 'h' ? 60 : 1) * 60000));
  }
  let hour = 9,
    minute = 0,
    explicit = false;
  const named = /(?:^| )(?:at )?(?:in the )?(noon|midnight|morning|afternoon|evening|tonight)$/.exec(
    phrase,
  );
  const t = /(?:^| )(?:at |@ *)?(\d{1,2})(?::(\d{2}))? *(am|pm)?$/.exec(phrase);
  const dateOnly =
    /^(?:[a-z]+ (?:the )?\d{1,2}(?:st|nd|rd|th)?(?: \d{4})?|\d{1,2} (?:[a-z]+)(?: \d{4})?)$/.test(
      phrase,
    ) &&
    monthWords.some((m) =>
      phrase.split(' ').some((w) => w === m || w === m.slice(0, 3) || w === 'sept'),
    );
  if (named) {
    hour = { noon: 12, midnight: 0, morning: 9, afternoon: 14, evening: 18, tonight: 20 }[named[1]];
    phrase = phrase.slice(0, named.index).trim();
    if (named[1] === 'tonight' && !phrase) phrase = 'today';
    explicit = true;
  } else if (t && !dateOnly) {
    hour = Number(t[1]);
    minute = Number(t[2] || 0);
    if (minute > 59 || hour > 23 || (t[3] && (hour < 1 || hour > 12))) return null;
    if (t[3]) hour = (hour % 12) + (t[3] === 'pm' ? 12 : 0);
    phrase = phrase.slice(0, t.index).trim();
    explicit = true;
  }
  const make = (year, month, day) => {
    const d = new Date(year, month, day, hour, minute, 0, 0);
    if (
      d.getFullYear() !== year ||
      d.getMonth() !== month ||
      d.getDate() !== day ||
      d.getHours() !== hour ||
      d.getMinutes() !== minute
    )
      return null;
    return d;
  };
  const on = (d) => make(d.getFullYear(), d.getMonth(), d.getDate());
  const add = (n) => date.setDate(date.getDate() + n);
  if (phrase === '' && explicit) {
    const d = on(date);
    if (!d) return null;
    if (d <= now) add(1);
  } else if (phrase === 'today') {
    if (!explicit) return null;
  } else if (/^(tomorrow|tmr|tmrw|tom)$/.test(phrase)) add(1);
  else if (phrase === 'day after tomorrow') add(2);
  else if (phrase === 'next week') add(8 - (date.getDay() || 7));
  else if (phrase === 'next month') date.setMonth(date.getMonth() + 1, 1);
  else if (phrase === 'this weekend' || phrase === 'weekend') add((6 - date.getDay() + 7) % 7 || 7);
  else {
    const rel = /^(?:in )?(\d{1,4}|an?|one) *(days?|d|weeks?|w|months?|mo)(?: from now)?$/.exec(phrase);
    const wd = /^(?:(next|this) )?([a-z]+)$/.exec(phrase);
    const dayIndex = wd
      ? weekdayWords.findIndex(
          (d) =>
            wd[2] === d ||
            wd[2] === d.slice(0, 3) ||
            (d === 'tuesday' && wd[2] === 'tues') ||
            (d === 'thursday' && ['thur', 'thurs'].includes(wd[2])),
        )
      : -1;
    if (rel) {
      const n = count(rel[1]);
      if (!n) return null;
      if (!explicit) {
        hour = now.getHours();
        minute = now.getMinutes();
      }
      if (rel[2][0] === 'm') {
        const day = date.getDate();
        date.setMonth(date.getMonth() + n, 1);
        date.setDate(Math.min(day, new Date(date.getFullYear(), date.getMonth() + 1, 0).getDate()));
      } else add(n * (rel[2][0] === 'w' ? 7 : 1));
    } else if (dayIndex >= 0) {
      const diff = (dayIndex - date.getDay() + 7) % 7;
      if (wd[1] === 'next') add(8 - (date.getDay() || 7) + (dayIndex || 7) - 1);
      else add(diff || (+on(date) > +now ? 0 : 7));
    } else {
      const simple = phrase.replace(/(\d)(st|nd|rd|th)\b/g, '$1').replace(' the ', ' ');
      const us = /^([a-z]+) (\d{1,2})(?: (\d{4}))?$/.exec(simple);
      const eu = /^(\d{1,2}) ([a-z]+)(?: (\d{4}))?$/.exec(simple);
      const iso = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(simple);
      const numeric = /^(\d{1,2})\/(\d{1,2})(?:\/(\d{4}))?$/.exec(simple);
      if (!us && !eu && !iso && !numeric) return null;
      const word = us?.[1] || eu?.[2];
      const month = word
        ? monthWords.findIndex(
            (m) => word === m || word === m.slice(0, 3) || (word === 'sept' && m === 'september'),
          )
        : Number(iso?.[2] || numeric?.[1]) - 1;
      const day = Number(us?.[2] || eu?.[1] || iso?.[3] || numeric?.[2]);
      const year = Number(us?.[3] || eu?.[3] || iso?.[1] || numeric?.[3]);
      if (month < 0 || month > 11 || day < 1 || day > 31) return null;
      if (year) return future(make(year, month, day));
      for (let y = now.getFullYear(); y <= now.getFullYear() + 4; y++) {
        const expected = new Date(y, month, day);
        if (expected.getMonth() !== month) continue;
        const d = make(y, month, day);
        if (!d && expected >= new Date(now.getFullYear(), now.getMonth(), now.getDate())) return null;
        if (future(d)) return d;
      }
      return null;
    }
  }
  return future(on(date));
}
function wireTimeInput(iso) {
  const input = $('#time-phrase'),
    custom = $('#custom-time'),
    preview = $('#time-echo'),
    submit = $('.dialog-actions .primary', dialog);
  const fallback = custom.value;
  function display(d) {
    const good = Number.isFinite(+d) && +d > Date.now();
    preview.textContent = good ? whenFormat.format(d) : 'Enter a valid future date and time';
    preview.classList.toggle('invalid', !good);
    submit.disabled = !good;
    $('.dialog-error', dialog).hidden = true;
  }
  input.addEventListener('input', () => {
    const d = input.value.trim() ? parseTimePhrase(input.value) : new Date(fallback);
    custom.value = d ? iso(d) : '';
    display(d);
  });
  custom.addEventListener('input', () => {
    input.value = '';
    display(new Date(custom.value));
  });
  input.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      $('.option', dialog)?.focus();
    }
  });
  display(new Date(fallback));
  input.focus();
}
