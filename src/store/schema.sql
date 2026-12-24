PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA temp_store = MEMORY;
PRAGMA busy_timeout = 4000;
PRAGMA cache_size = -8192;

CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS labels (id TEXT PRIMARY KEY, name TEXT NOT NULL, color TEXT NOT NULL) WITHOUT ROWID;
-- No bodies or blobs on the list path. The FTS document id encodes recency.
CREATE TABLE IF NOT EXISTS threads (
    id TEXT NOT NULL UNIQUE,
    doc INTEGER NOT NULL,
    sender TEXT NOT NULL, email TEXT NOT NULL, subject TEXT NOT NULL, snippet TEXT NOT NULL,
    stamp INTEGER NOT NULL, amount INTEGER NOT NULL, attached INTEGER NOT NULL,
    tags TEXT NOT NULL, snoozed INTEGER NOT NULL DEFAULT 0, history INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS by_stamp ON threads(stamp DESC, id);
CREATE UNIQUE INDEX IF NOT EXISTS by_doc ON threads(doc);
CREATE INDEX IF NOT EXISTS has_files ON threads(stamp DESC, id) WHERE attached=1;
CREATE INDEX IF NOT EXISTS by_wake ON threads(snoozed) WHERE snoozed > 0;
CREATE TABLE IF NOT EXISTS bodies (
    tid TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE, messages TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS tags (
    tid TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    label TEXT NOT NULL, stamp INTEGER NOT NULL, PRIMARY KEY(tid,label)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS by_folder ON tags(label,stamp DESC,tid);

CREATE TABLE IF NOT EXISTS files (
    id TEXT PRIMARY KEY, owner TEXT NOT NULL, size INTEGER NOT NULL, content BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS by_owner ON files(owner);
-- A file chosen while an older autosave is in flight must not be pruned by
-- that save. Promote it only with a draft that references it.
CREATE TEMP TABLE IF NOT EXISTS uploads (
    id TEXT PRIMARY KEY, owner TEXT NOT NULL, size INTEGER NOT NULL, content BLOB NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS edits (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, batch TEXT NOT NULL,
    tid TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    patch TEXT NOT NULL, inverse TEXT NOT NULL, due INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued', attempts INTEGER NOT NULL DEFAULT 0, error TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS by_edit_batch ON edits(batch);
CREATE INDEX IF NOT EXISTS by_edit_tid ON edits(tid,seq);

CREATE TABLE IF NOT EXISTS drafts (
    id TEXT PRIMARY KEY, content TEXT NOT NULL, stamp INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'draft', due INTEGER NOT NULL DEFAULT 0, error TEXT NOT NULL DEFAULT '',
    remote_id TEXT NOT NULL DEFAULT '', remote_message TEXT NOT NULL DEFAULT '',
    dirty INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS by_draft_state ON drafts(state, stamp DESC);
-- Drain obsolete snapshot and expired-cursor rows in the background. A large
-- cache must not consume the whole Gmail quota before the first history check.
CREATE TABLE IF NOT EXISTS recheck (
    tid TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE, after_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS reminders (
    tid TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
    due INTEGER NOT NULL, if_no_reply INTEGER NOT NULL, baseline INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS by_reminder ON reminders(due,tid);
CREATE TABLE IF NOT EXISTS contacts (
    email TEXT PRIMARY KEY COLLATE NOCASE, name TEXT NOT NULL, stamp INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TEMP TABLE IF NOT EXISTS results (query TEXT, tid TEXT, PRIMARY KEY(query,tid)) WITHOUT ROWID;
CREATE TEMP TABLE IF NOT EXISTS editing (id TEXT PRIMARY KEY) WITHOUT ROWID;
-- A previous process could have stopped between posting a message and receiving
-- the reply. Require a person to resolve that uncertainty before retrying.
UPDATE drafts SET state='uncertain',error='Delivery interrupted. Check Sent before trying again.' WHERE state='sending';
UPDATE edits SET state='queued' WHERE state='working';
PRAGMA user_version = 3;
