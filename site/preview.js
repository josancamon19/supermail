// Fictional conversations from src/demo.rs. The preview never contacts a mail service.
const samples = [
  {
    "name": "Maya Chen",
    "subject": "Launch notes for Friday",
    "time": "10:42",
    "unread": true,
    "excerpt": "The final copy is ready for a look. I worked in your edits from yesterday and moved the short version up top.",
    "body": "Hi Alex,\n\nThe final copy is ready for a look. I worked in your edits from yesterday and moved the short version up top.\n\nCan you give it one last read before I send it to the team on Friday?\n\nThanks,\nMaya"
  },
  {
    "name": "Jon Bell",
    "subject": "Studio visit",
    "time": "10:19",
    "unread": true,
    "excerpt": "Can we move this to 3?",
    "body": "Hi Alex,\n\nCan we move this to 3? The photographer is running a little late and I'd love for you to see the prints together. The side door will be open.\n\nJon"
  },
  {
    "name": "Nina Patel",
    "subject": "Updated floor plans",
    "time": "09:47",
    "unread": true,
    "excerpt": "Here are the latest revisions, with the larger table in the back room.",
    "body": "Alex,\n\nHere are the latest revisions, with the larger table in the back room. There's space for two extra desks by the south windows.\n\nI've attached the room schedule with dimensions.\n\nNina"
  },
  {
    "name": "Theo Reed",
    "subject": "A few good reads",
    "time": "08:55",
    "unread": false,
    "excerpt": "A short list of articles that are worth a look this weekend.",
    "body": "A short list of articles that are worth a look this weekend. Start with the piece on hand-painted signs. The interviews with the shop owners are fantastic.\n\nhttps://example.org/reading-list\n\nTheo"
  },
  {
    "name": "Ada Torres",
    "subject": "Dinner next week?",
    "time": "08:24",
    "unread": false,
    "excerpt": "Are you free on Thursday or Friday evening?",
    "body": "Are you free on Thursday or Friday evening? We could try the little spot by the park. I can get a table for four around 7.\n\nAda"
  },
  {
    "name": "Sam Rivera",
    "subject": "Brand guidelines",
    "time": "08:07",
    "unread": true,
    "excerpt": "I’ve added the updated assets and usage notes to the folder.",
    "body": "Hi Alex,\n\nI’ve added the updated assets and usage notes to the folder. The new section on typography starts on page 12.\n\nWill you share this with the rest of the team?\n\nSam"
  },
  {
    "name": "Frank Wu",
    "subject": "Re: Photo selects",
    "time": "07:41",
    "unread": false,
    "excerpt": "Great picks — I’ve left a few comments on the last two.",
    "body": "Great picks — I’ve left a few comments on the last two. I think the second image is the strongest option for the cover.\n\nFrank"
  },
  {
    "name": "Elena Shaw",
    "subject": "Q2 roadmap",
    "time": "Yesterday",
    "unread": false,
    "excerpt": "Here’s a first pass at the timeline and key milestones for Q2.",
    "body": "Here’s a first pass at the timeline and key milestones for Q2. April is mostly interviews, and we should have a prototype by the first week of May.\n\nElena"
  }
];

const byId = id => document.getElementById(id);
const search = byId('search');
const list = byId('list');
const reader = byId('reader');
const initial = byId('status').textContent;
let messages, archived, visible, cursor, opened, lastMove;

function status(text) {
  byId('status').textContent = text;
  byId('undo').hidden = !lastMove;
}

function reset() {
  messages = samples.map(message => ({ ...message, archived: false }));
  lastMove = null;
  status(initial);
  folder(false);
}

function folder(showArchive) {
  archived = showArchive;
  byId('inbox').setAttribute('aria-pressed', String(!archived));
  byId('archive').setAttribute('aria-pressed', String(archived));
  search.value = '';
  cursor = 0;
  render();
}

function select(index, focus = false) {
  cursor = Math.max(0, Math.min(index, visible.length - 1));
  for (const [i, row] of Array.from(list.children).entries()) {
    row.classList.toggle('selected', i === cursor && visible.length > 0);
  }
  if (focus && visible.length) list.children[cursor].focus();
}

function render(focus = false) {
  opened = null;
  reader.hidden = true;
  list.hidden = false;
  list.replaceChildren();
  byId('count').textContent = messages.filter(m => !m.archived && m.unread).length || '';
  const query = search.value.toLowerCase().trim();
  visible = messages.filter(m => m.archived === archived &&
    [m.name, m.subject, m.body].join(' ').toLowerCase().includes(query));
  if (!visible.length) {
    const note = document.createElement('p');
    note.className = 'empty';
    note.textContent = query ? 'No matches in this folder.' :
      archived ? 'Press E on an inbox message to archive it.' : 'Inbox empty. Reset the demo to start again.';
    list.append(note);
  }
  visible.forEach((message, i) => {
    const row = document.createElement('button');
    row.className = 'message' + (message.unread ? ' unread' : '');
    row.innerHTML = '<span class="name"></span><span class="subject"></span><span class="time"></span>';
    row.children[0].textContent = message.name;
    row.children[1].textContent = message.subject;
    const excerpt = document.createElement('small');
    excerpt.textContent = ' — ' + message.excerpt;
    row.children[1].append(excerpt);
    row.children[2].textContent = message.time;
    row.addEventListener('focus', () => select(i));
    row.addEventListener('click', () => openMail(i));
    list.append(row);
  });
  select(cursor, focus);
}

function openMail(index) {
  if (!visible[index]) return;
  cursor = index;
  opened = visible[index];
  opened.unread = false;
  byId('count').textContent = messages.filter(m => !m.archived && m.unread).length || '';
  list.hidden = true;
  reader.hidden = false;
  const heading = reader.querySelector('h2');
  heading.textContent = opened.subject;
  byId('sender').textContent = opened.name;
  byId('body').textContent = opened.body;
  byId('move').textContent = archived ? 'Move to inbox' : 'Archive';
  heading.focus({ preventScroll: true });
}

function move() {
  const message = opened || visible[cursor];
  if (!message) return;
  lastMove = { message, cursor, query: search.value };
  message.archived = !message.archived;
  status(message.archived ? 'Message archived.' : 'Message moved to inbox.');
  render(true);
}

function undo() {
  if (!lastMove) return;
  const previous = lastMove;
  lastMove = null;
  previous.message.archived = !previous.message.archived;
  folder(previous.message.archived);
  search.value = previous.query;
  cursor = previous.cursor;
  status('Move undone.');
  render(true);
}

byId('reset').onclick = reset;
byId('inbox').onclick = () => folder(false);
byId('archive').onclick = () => folder(true);
byId('back').onclick = () => render(true);
byId('move').onclick = move;
byId('undo').onclick = undo;
search.oninput = () => { cursor = 0; render(); };
document.addEventListener('keydown', event => {
  if (event.metaKey || event.ctrlKey || event.altKey || event.isComposing) return;
  if (event.target.closest('a, #benchmarks')) return;
  const key = event.key.toLowerCase();
  if (key === 'escape') {
    if (!opened) search.value = '';
    search.blur();
    render(true);
  } else if (event.target === search) {
    if (key === 'enter') openMail(0);
    else if (key === 'arrowdown') select(0, true);
    else return;
  } else if (key === '/') {
    search.focus();
    search.select();
  } else if (key === 'e' && !event.repeat) move();
  else if (key === 'z') undo();
  else if (['j', 'k', 'arrowdown', 'arrowup'].includes(key)) {
    const next = cursor + (key === 'j' || key === 'arrowdown' ? 1 : -1);
    if (opened) openMail(next);
    else select(next, true);
  } else if (key === 'enter' && !opened && event.target === document.body) openMail(cursor);
  else return;
  event.preventDefault();
});
reset();
