# How Supermail keeps the inbox responsive

We measured both Mac apps on disk and at launch. We measured inbox actions in Supermail alone. We haven't tested how quickly the two apps open, search or archive the same mail.

## Mac comparison

[View the charts](https://getsupermail.web.app/#benchmarks) · [All 20 timed launches](benchmarks/signed-out-mac.json) · [Five Supermail inbox tests](benchmarks/supermail-smoke.txt)

On December 23, 2026 (Pacific time), we tested two Apple Silicon builds on the same M1 Max running macOS 15.7.3. We built [Supermail 0.1.0 from the public source](https://github.com/josancamon19/supermail/tree/1436005ff1307953be7c03ad7e83cbfcedd05391) in release mode with an ad hoc signature. We used the notarized Apple Silicon build from [Superhuman Mail's download page](https://superhuman.com/mail/download).

| Measurement | Supermail 0.1.0 | Superhuman 1045.0.13 |
| --- | ---: | ---: |
| App bundle on disk | 8.812 MiB | 309.535 MiB |
| Process start to macOS launch signal, p50 | 152.13 ms | 286.29 ms |
| Fastest to slowest timed launch | 131.24–171.71 ms | 280.58–316.03 ms |

**Disk usage.** We ran `du -sk` on each complete `.app` bundle on the same volume and divided by 1,024. The chart uses the resulting `allocatedMiB` field. Supermail took about 97% less space. It uses the system's WebKit, while Superhuman ships Electron. The apps offer different features. The totals exclude system libraries, mailbox caches and installers.

**Launch timing.** The [runner](../scripts/compare-mac.py) starts the clock just before spawning the executable. The [probe](../scripts/window-probe.m) checks [AppKit's finished-launching signal](https://developer.apple.com/documentation/appkit/nsrunningapplication/isfinishedlaunching) about every 2 ms. This signal can precede the first visible window. Neither app had a signed-in account. The timer says nothing about when an inbox is usable.

Each launch used a fresh temporary home and profile. We discarded one warm-up per app, then alternated which app started first over ten pairs. We left the operating system's file cache in place between launches. The runner uses nearest-rank percentiles, so p50 is the fifth sorted value of ten. With ten samples, p95 and p99 both equal the maximum. The JSON also includes main-process counters taken 1.5 seconds after the signal. Those omit helper processes, so we don't use them to compare total memory or CPU usage.

**Supermail inbox timings.** The same Supermail build ran the [offscreen WebKit test](../ui/smoke.js) five times with 16 fictional conversations. The site shows the range of the five per-run p95 values. Each run timed 40 cursor movements (1 ms), 28 opens or closes (5–6 ms), 24 archives or undos (7–8 ms) and 20 local searches (2–3 ms). Each timer includes layout and excludes network requests and physical display time.

### Repeat the comparison

Use the linked source revision and the two stated versions to match the test. Quit both apps first. The runner opens and closes the test copies repeatedly. Pass a path to an unpacked Superhuman bundle on the same volume as Supermail.

```sh
test_home="$(mktemp -d)"
SUPERMAIL_HOME="$test_home" SUPERMAIL_SIGN_IDENTITY=- SUPERMAIL_ACTIVITY_ORIGIN='' ./scripts/package.sh
rmdir "$test_home"
python3 scripts/compare-mac.py --superhuman /path/to/Superhuman.app --runs 10 --output mac-results.json
for run in 1 2 3 4 5; do
  dist/Supermail.app/Contents/MacOS/Supermail --smoke
done
```

The Superhuman Apple Silicon disk image we tested had SHA-256 `c58feea18b5ed78ae4f1ba628f3e94c841d33abd40c50dce2b9a7444f5921a0f`. The vendor may update the download over time.

## Observations from the installed Mac client

I inspected the application bundle, Electron archive directory, desktop shell behavior in the bundled files and aggregate process metadata for Superhuman 1045.0.13. I left the installed client and its user data unchanged. I used no Superhuman session, private APIs, source code or assets in this implementation.

| Observation | Design choice for Supermail |
| --- | --- |
| The bundle contains Electron Framework, a roughly 36 MiB `app.asar`, a native main-process script, and a React window shell. | The compiled Rust executable embeds the view. macOS supplies WebKit. There is one app window and no bundled Chromium runtime. |
| The shell uses `BrowserView` instances, distinct foreground and background preloads, a background page and message ports. | One view receives typed mailbox results through local IPC. A mailbox worker handles quick operations. Background threads own network and delivery work. |
| The shell has switches to keep background renderers and timers active. | Rust workers wait on bounded channels and timeouts. Scheduled work runs independently of the view's JavaScript timers. |
| The main process has attachment preview caching and samples working set size. | The list query never reads bodies or attachment blobs. Native downloads are requested explicitly. Only a small set of nearby threads is prefetched. |

The desktop shell points to remotely loaded content. Its archive does not establish the schema, sync strategy or performance of Superhuman's hosted mail client. A process snapshot showed nine Superhuman processes including five renderers. Counts depend on open views. Adding their RSS values double-counts shared pages, and system WebKit runs helper processes outside Supermail's executable, so no memory ratio is inferred.

An earlier `du -sh` check reported 310 MiB for Superhuman and 8.3 MiB for an older Supermail build. The [Mac comparison](#mac-comparison) above uses a fresh build from the published source.

## Rust implementation

- [Storage](../src/store/mod.rs) uses SQLite WAL, prepared statements, and separate tables for headers, bodies, file data, label membership and pending work. The folder index covers label plus reverse chronological order. An inbox request normally loads 80 summaries.
- [Search](../src/store/search.rs) uses [FTS5](https://www.sqlite.org/fts5.html) with Unicode tokenization and prefix indexes. The index document ID encodes the newest message's millisecond timestamp plus a collision slot. A term query can stream recent hits in order and stop when the page is full. An arriving reply moves the document and its old posting is deleted in the same transaction.
- [Typing](../ui/mail.js) starts the local query immediately. At most one request runs at a time and the newest pending text replaces earlier edits. The search response contains the first page of rows. Folder counts refresh separately. Press Enter for Gmail search on connected accounts.
- [Index upgrades](../src/store/fulltext.rs) build a second FTS index in short batches while the original serves reads. A temporary queue tracks new, changed and deleted threads. SQLite swaps the tables in one transaction. Quitting early leaves the original usable and restarts the build on the next connected launch.
- [Presentation](../ui/mail.js) keeps a limited number of rows mounted around the viewport. It prefetches the selected and adjacent conversations after navigation settles. Older message bodies in a conversation are mounted on expansion. Small viewports use a drawer and a stacked sender, subject and preview.
- [Sync](../src/gmail/sync.rs) captures a profile history cursor before fetching the most recent inbox page. Four workers at most fetch full threads for a given sync. Subsequent requests coalesce changed IDs across history pages. New messages and returns to Inbox take priority. Label changes on uncached archived threads skip full downloads. Opening a newly affected label fetches its latest page on demand. Large batches of cached metadata changes move into a persistent repair queue. The cursor advances after successful processing. On an expired cursor, Supermail refreshes the inbox and reconciles previously cached rows, excluding the first page from that second pass. A lightweight history check normally starts three seconds after the previous check completes. A shared rolling minute limits full reads. Old-row maintenance and draft downloads stop at 2,880 units, interactive folder and search reads at 3,840, and incoming mail at 4,800. This reserves eight full conversations for arrivals. Local pacing returns a retry time from the oldest reservations, independently of HTTP 429 errors. Pages retry automatically when still relevant, and the draft worker releases its lock while waiting. These values leave room for edits and sending under Google's [Gmail per-user quota](https://developers.google.com/workspace/gmail/api/reference/quota). Other clients sharing the quota can still cause throttling. This follows Google's [Gmail sync guidance](https://developers.google.com/workspace/gmail/api/guides/sync) within the locally cached subset.
- [Actions](../src/store/edits.rs) update local membership and enqueue the corresponding changes in one transaction. A refresh reapplies pending changes. Independent conversations can continue after a failed change and per-thread order is preserved. Automatic mark-as-read and scheduled wake operations are due immediately. Other changes normally have an eight-second undo period.
- [Delivery](../src/engine.rs) claims a job before making the request. A crash during delivery or an ambiguous response puts the message in a review state. The app checks the Gmail draft's message ID before replacing, sending or deleting it. See Google's [draft lifecycle](https://developers.google.com/workspace/gmail/api/guides/drafts), [threading requirements](https://developers.google.com/workspace/gmail/api/guides/threads) and [MIME sending format](https://developers.google.com/workspace/gmail/api/guides/sending).

## Measurements on Apple M1 Max, macOS 15.7.3

All values are milliseconds from release builds. Percentiles use the nearest rank. The measurements below are local. Requests to Gmail, user typing speed and network latency are excluded.

### Native application

Run `dist/Supermail.app/Contents/MacOS/Supermail --smoke` to test the Rust IPC bridge with 16 synthetic conversations in an offscreen WebKit view. The script dispatches keyboard events for navigation, reading, reply and triage. It also verifies focus, drafts, undo send, reminders, the Calendar inbox split, invitation navigation, past and upcoming Google events, and label management. Search dispatches input events, checks that rapid edits keep the latest results and verifies that a delayed response cannot overwrite a folder change.

The installed Mac build reached the inbox DOM in **394 ms** in one run. The p95 DOM times for cursor movement, opening or closing a conversation, archive or undo, and search were **1, 5, 7 and 2 ms** respectively. These measurements include layout and exclude physical display time.

#### Earlier visible-window measurements

The ranges below cover three earlier runs of the signed release with a visible test window, including two runs from the installed copy. The current self-test uses an offscreen WebKit view and reports DOM timing only when animation frames are suspended. A zero means the timer rounded a sub-millisecond measurement.

| Action | Samples per run | DOM p50 | DOM p95 | Next frame p95 |
| --- | ---: | ---: | ---: | ---: |
| Move cursor | 40 | 0 | 1 | 6–7 |
| Open or close conversation | 28 | 4–5 | 6 | 13–27 |
| Archive or undo | 24 | 6 | 6–11 | 7–11 |
| Local search | 20 | 2 | 2–5 | 6–7 |

The separate launch timer measured **302–318 ms** from entry to the inbox DOM-ready signal. This includes WebKit startup. Cache temperature was uncontrolled. The scripted operations measure a warm view. The test also checks reply addressing, draft recovery, Undo Send and command focus.

### Browser harness with 100,000 additional conversations

Headless Chromium at 1280 × 840 drove the Rust in-memory demo over loopback. Each run included four warm-up searches and 36 timed searches, alternating `subject:review from:writer` with `subject:launch`. The timer started with setting the input and dispatching the input event. We verified the first result, forced layout, then waited for the next animation frame. This measures the frame callback, which can precede physical display. The table shows the range of p95s from three runs of each Supermail build.

| Search measurement | Previous build | Updated build |
| --- | ---: | ---: |
| Input to matching result and layout | 54.7–56.0 ms | 7.7–8.8 ms |
| Input to next animation frame after matching result | 66.7–67.0 ms | 17.2–17.5 ms |

The earlier build waited 22 ms after input. The updated build removes that delay, skips recounting folders for each keystroke and indexes prefixes of lengths one through six. Label queries can start with the smallest required label. Date bounds can seek directly to the corresponding document IDs. Across 129 queries against matching synthetic inboxes, the ordered first-page IDs and continuation flags agreed.

The local HTTP measurement includes JSON and loopback overhead. Each value below is the median of ten requests after two warm-ups. The earlier build requested a full list refresh and the updated build requested a search page.

| Query | Previous build | Updated build |
| --- | ---: | ---: |
| `from:writer` | 16.69 ms | 0.45 ms |
| `subject:review from:writer` | 19.47 ms | 0.48 ms |
| `is:starred` | 51.10 ms | 0.16 ms |
| `label:Personal` | 51.07 ms | 0.15 ms |

These numbers depend on query selectivity, machine load and frame scheduling. Exclusion-only queries can still scan many messages. For example, `-in:inbox` took about 57 ms in one local request with almost every thread in the inbox.

### On-disk store, 100,000 synthetic conversations

The mixed fixture puts about a fifth of the conversations in Inbox. Every tenth conversation has several earlier messages. Every ninth has attachment metadata. The harness performs five unmeasured warm-ups per operation. Reopening the database and serializing its first page took **1.24 ms** with the operating system file cache warm.

| Operation | Samples | p50 | p95 | p99 |
| --- | ---: | ---: | ---: | ---: |
| 80 inbox headers to JSON | 300 | 0.112 | 0.115 | 0.121 |
| List, counts and paging data to JSON | 150 | 0.348 | 0.363 | 0.567 |
| Open rotating thread IDs to JSON | 500 | 0.026 | 0.037 | 0.049 |
| Single-letter search `s` | 75 | 0.134 | 0.142 | 0.154 |
| `from:sender` | 75 | 0.148 | 0.158 | 0.158 |
| `from:sender12 subject:launch` | 75 | 0.480 | 0.502 | 0.516 |
| `subject:launch` | 75 | 0.160 | 0.165 | 0.185 |
| `studio`, a term in every thread | 75 | 0.150 | 0.156 | 0.160 |
| `studio before:2000/01/01` | 75 | 0.208 | 0.215 | 0.220 |
| `is:unread has:attachment` | 75 | 0.218 | 0.283 | 0.418 |
| Search with no matches | 75 | 0.082 | 0.086 | 0.088 |
| Archive and undo, two commits | 200 | 0.105 | 0.156 | 0.837 |
| Archive 50 and undo | 35 | 1.703 | 3.722 | 4.869 |

On this mixed fixture, `studio` fell from **3.444 to 0.156 ms** at p95. The wider index increased the database file from 703 MB to 815 MB (16%) and fresh fixture creation from 12.90 to 19.38 seconds. A background upgrade temporarily needs space for both indexes. The fixture creation time includes all thread inserts and does not predict upgrade duration for an existing account.

### Reproduce

```sh
cargo run --locked --release --bin bench -- 100000
SUPERMAIL_PERF_GATE=1 SUPERMAIL_BENCH_MIXED=1 cargo run --locked --release --bin bench -- 100000
cargo run --locked --release --bin supermail -- --smoke
```

For the optional browser measurement, use an environment with the Playwright Node package and its Chromium browser. Start the sample server with `cargo run --locked --release --bin supermail -- --serve-demo 4180 100000`. Once it reports readiness, run `node scripts/bench-search.cjs 4180` three times in another terminal. Stop the sample server with Ctrl+C. This script isolates the search portion of the browser run.

The on-disk benchmark creates a private temporary directory and removes it on exit. The performance gate fails if any measured local store operation reaches 100 ms at p95. The native check reports frame times separately because display refresh and foreground state vary. A head-to-head inbox test would require the same mailbox, message sizes, cache state, display, starting view and input sequence on both clients.
