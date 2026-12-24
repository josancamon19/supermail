// All timestamps are local. Keep browser events separate from mail reports.
const activityClock = new Intl.DateTimeFormat('en-US', {
  month: 'short',
  day: 'numeric',
  hour: 'numeric',
  minute: '2-digit',
  second: '2-digit',
});
const activityTitles = {
  sent: 'Gmail accepted the message',
  reply: 'Direct reply',
  threadReply: 'Conversation reply',
  automatic: 'Automated response',
  bounce: 'Delivery failed',
  delayed: 'Delivery delayed',
  delivered: 'Delivery reported',
  relayed: 'Relayed to another server',
  expanded: 'Address expanded',
  receipt: 'Read receipt returned',
  deleted: 'Deletion reported by mail client',
  image: 'Image loaded',
  request: 'Link requested',
  follow: 'Link followed',
};

function elapsedActivity(ms) {
  const s = Math.floor(ms / 1000);
  if (s < 0) return '';
  if (s < 60) return s + 's';
  if (s < 3600) return Math.floor(s / 60) + 'm ' + (s % 60) + 's';
  if (s < 86400) return Math.floor(s / 3600) + 'h ' + Math.floor((s % 3600) / 60) + 'm';
  return Math.floor(s / 86400) + 'd ' + Math.floor((s % 86400) / 3600) + 'h';
}

function activityDetail(e, m) {
  const link = m.links[e.position - 1];
  const automated = e.source === 'automated';
  const fields = [
    e.who,
    e.code,
    automated ? 'Likely automated' : e.source === 'proxy' ? 'Image proxy' : '',
    e.client,
    e.platform,
  ].filter((v) => v && v !== 'Unknown');
  const delay = e.kind !== 'sent' ? elapsedActivity(e.at - m.sentAt) : '';
  const label = e.kind === 'sent' && isDemo() ? 'Saved to demo Sent' : activityTitles[e.kind];
  return `<li class="event-${esc(e.kind)} ${automated ? 'automated' : ''}">
    <div><strong>${esc(label)}${link ? ' · ' + Number(e.position) : ''}</strong>
    ${fields.length ? `<small>${esc(fields.join(' · '))}</small>` : ''}
    </div><time title="${esc(new Date(e.at).toLocaleString())}">${esc(activityClock.format(e.at))}${
      delay ? `<small>+${delay}</small>` : ''
    }</time>
 </li>`;
}

function activityMarkup(m) {
  const events = m.events.slice().sort((a, b) => a.at - b.at);
  const visible = events.filter((e) => e.source !== 'automated' && e.kind !== 'request');
  const background = events.filter((e) => e.source === 'automated' || e.kind === 'request');
  const opens = visible.filter((e) => e.kind === 'image');
  const visits = visible.filter((e) => e.kind === 'follow');
  const replies = visible.filter((e) => ['reply', 'threadReply'].includes(e.kind));
  const stats = [
    ['Est. opens', opens.length],
    ['Link visits', visits.length],
    ['Replies', replies.length],
  ];
  const peers = addresses(m.to, m.cc, m.bcc);
  const parts = [m.to, m.cc && 'Cc ' + m.cc, m.bcc && 'Bcc ' + m.bcc].filter(Boolean).join(' · ');
  const timeline = (rows) =>
    `<ol class="activity-timeline">${rows.map((e) => activityDetail(e, m)).join('')}</ol>`;
  return `<div class="activity-address">To ${esc(parts || 'undisclosed recipients')}</div>
  ${
    m.tracked
      ? `<div class="activity-metrics">${stats
          .map(([key, n]) => `<div><b>${n}</b><small>${key}</small></div>`)
          .join('')}</div>`
      : ''
  }
  ${
    m.links.length
      ? `<div class="activity-links">${m.links
          .map((l, i) => {
            const n = visits.filter((e) => e.position === i + 1).length;
            return `<div><small>${i + 1}</small><span title="${esc(l)}">${esc(
              l.replace(/^https?:\/\//, ''),
            )}</span><small>${n} ${n === 1 ? 'visit' : 'visits'}</small></div>`;
          })
          .join('')}</div>`
      : ''
  }
  ${timeline([{ kind: 'sent', at: m.sentAt }, ...visible])}
  ${
    background.length
      ? `<details class="activity-other"><summary>Requests and likely automation (${
          background.length
        })</summary>${timeline(background)}</details>`
      : ''
  }
  <p class="fine">${
    m.tracked
      ? `Images can be blocked, cached or preloaded. Browser visits can include bots. ${
          peers.length > 1 ? 'All recipients share these counts. ' : ''
        }`
      : 'Open and link tracking was off for this message. '
  }${isDemo() ? '' : 'Gmail acceptance alone doesn’t confirm delivery.'}</p>`;
}

async function showActivity(id, mid) {
  if (!id) return;
  const state = modal(
    'Message activity',
    '<div class="activity-content">Loading activity…</div><div class="activity-sync" role="status"></div>',
    'activity',
  );
  // A subsequent Enter should resume normal conversation navigation.
  restoreFocus = S.composer?.body || (S.view === 'thread' ? reader : list);
  const root = $('.activity-content', dialog),
    status = $('.activity-sync', dialog);
  let selected = mid,
    last = '';
  function draw(data) {
    if (S.modal !== state) return null;
    const messages = data.messages;
    const m = messages.find((x) => x.id === selected) || messages[0];
    if (!m) {
      root.textContent = 'No sent messages in this conversation.';
      return null;
    }
    selected = m.id;
    const version = JSON.stringify([m, messages.length]);
    if (version === last) return m;
    last = version;
    const expanded = $('details', root)?.open;
    const subject = esc(m.subject || '(no subject)');
    root.innerHTML = `<div class="activity-subject" title="${subject}">${subject}</div>
       ${
         messages.length > 1
           ? `<select aria-label="Sent message">${messages
               .map(
                 (msg, i) =>
                   `<option value="${esc(msg.id)}" ${msg.id === m.id ? 'selected' : ''}>${
                     messages.length - i
                   } · ${esc(formatFull.format(msg.sentAt))} · ${esc(msg.to)}</option>`,
               )
               .join('')}</select>`
           : ''
       }
       ${activityMarkup(m)}`;
    if (expanded && $('details', root)) $('details', root).open = true;
    $('select', root)?.addEventListener('change', (e) => {
      selected = e.target.value;
      last = '';
      draw(data);
    });
    return m;
  }
  const cached = await api('activity', { id });
  if (!draw(cached)) return;
  const tracked = cached.messages.some((m) => m.tracked);
  if (tracked && !S.trackingReady)
    status.textContent = 'Showing saved activity. Tracking is unavailable.';
  async function refresh() {
    if (S.modal !== state) return;
    try {
      const remote = tracked && S.trackingReady;
      if (!document.hidden) {
        const data = await api(remote ? 'refreshActivity' : 'activity', { id });
        if (!draw(data)) return;
        if (remote) status.textContent = 'Updated ' + activityClock.format(Date.now());
      }
    } catch {
      if (S.modal === state) status.textContent = 'Couldn’t refresh. Showing saved activity.';
    }
    if (S.modal === state) state.activityTimer = setTimeout(refresh, 15000);
  }
  if (tracked && S.trackingReady) {
    status.textContent = 'Checking activity…';
    await refresh();
  } else state.activityTimer = setTimeout(refresh, 15000);
}
