-- Message and link associations stay in this account's private local cache.
CREATE TABLE IF NOT EXISTS activity_keys (
    key TEXT PRIMARY KEY, draft TEXT NOT NULL, link TEXT NOT NULL, position INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS keys_by_draft ON activity_keys(draft,position);
CREATE TABLE IF NOT EXISTS tracked_messages (
    mid TEXT PRIMARY KEY, draft TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS activity_hits (
    uid TEXT PRIMARY KEY, key TEXT NOT NULL REFERENCES activity_keys(key) ON DELETE CASCADE,
    stamp INTEGER NOT NULL, kind TEXT NOT NULL, source TEXT NOT NULL, client TEXT NOT NULL, platform TEXT NOT NULL
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS hits_by_key ON activity_hits(key,stamp);
CREATE TABLE IF NOT EXISTS activity_reports (
    tid TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE, mid TEXT NOT NULL, origin TEXT NOT NULL,
    stamp INTEGER NOT NULL, kind TEXT NOT NULL, recipient TEXT NOT NULL, code TEXT NOT NULL,
    PRIMARY KEY(tid,mid,origin,recipient,kind)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS reports_by_origin ON activity_reports(origin);
