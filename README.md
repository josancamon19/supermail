# Supermail

[Try the sample inbox](https://getsupermail.web.app/) · [Compare with Superhuman](https://getsupermail.web.app/#benchmarks) · [MIT license](LICENSE)

A keyboard-first Gmail client for macOS. Rust owns the mailbox, search, MIME, sync, drafts, outbox, and menu bar. A single system WebKit view draws the interface from files built into the executable. Normal mail works without an application server. The optional HTTPS activity service collects events for tracked mail.

## Run

For a fresh build on macOS 13 or newer, install Rust 1.86+ and Xcode Command Line Tools, then run the following commands from this directory.

```sh
./scripts/package.sh
open dist/Supermail.app
```

The script builds for the current architecture, signs the app locally and writes a ZIP in `dist`. Set `SUPERMAIL_ACTIVITY_ORIGIN` to the public receiver origin to include hosted activity, or build on the publisher’s Mac to use the deployment configuration automatically.

**Local signing and Keychain.** Run `./scripts/package.sh --development` once to select the only valid Apple Development certificate on the Mac. If several exist, set `SUPERMAIL_SIGN_IDENTITY` to the exact certificate name or fingerprint for that command. The script remembers the public certificate fingerprint in `~/Library/Application Support/Supermail/build-signing-identity`. Later local builds reuse it and stop if it becomes unavailable. The installed app and future updates should then satisfy the same [macOS signing requirement](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements). For a prompt from your trusted Supermail installation for `app.supermail.desktop.google`, choose [Always Allow](https://support.apple.com/guide/mac-help/allow-apps-to-access-your-keychain-kychn002/mac) to remember the decision for that item. Without a saved fingerprint or an explicit signing identity, local builds use ad hoc signing, which can prompt again after a rebuild. Set `SUPERMAIL_SIGN_IDENTITY=-` to request an ad hoc build. Keep development-signed builds local.

For a public Mac download, set `SUPERMAIL_SIGN_IDENTITY` to the exact Developer ID Application identity name or fingerprint from `security find-identity -v -p codesigning`. The signing certificate and private key must both be present. Save your notary credentials using `xcrun notarytool store-credentials` and set `SUPERMAIL_NOTARY_PROFILE` to the saved Keychain profile name. Run `./scripts/package.sh --notarize` to sign with the hardened runtime and a secure timestamp, submit to Apple, wait for acceptance, staple the ticket, and verify the result with Gatekeeper before packaging the final ZIP. A normal build never submits to Apple. See [Apple's notarization guide](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution).

The installed app shows only your own account. If you're signed out it opens on **Connect Gmail**. Developers can run the isolated in-memory mailbox on loopback with `cargo run --locked --release -- --serve-demo 4180`. It uses sample data and has no Gmail access.

## Connect Gmail

1. Choose **Connect Gmail** at startup or **Finish sign-in** in the account menu. A read-only preview is a point-in-time cache. You can read, search and save drafts locally in that mode.
2. Choose **Continue with Google**. Use the account already shown if you have a preview. Grant access in the system browser and return to Supermail. Supermail requests the [Gmail modify scope](https://developers.google.com/workspace/gmail/api/auth/scopes) for reading, organizing, drafting and sending.
3. The bottom-left sync indicator shows when mail was last checked. Click it for pending changes and errors. Press **⌘R** for a refresh. When connected, opening a conversation marks it read in Gmail.

A hosted release can discover the publisher’s public Google Desktop client ID when you click **Continue with Google**. A publisher must first [register Supermail with Google](https://developers.google.com/workspace/guides/create-credentials) and authorize its audience. A testing registration limits who can sign in. Public access to the Gmail scope normally requires [Google verification](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification). The Google grant remains local. Supermail uses an external browser, PKCE and a loopback redirect. The activity host never receives OAuth codes or Google tokens.

A hosted download uses Supermail’s own registration by default. The publisher’s build checks the public client ID against the dedicated Google project number. For a separate build machine, set `SUPERMAIL_GOOGLE_PROJECT_NUMBER` alongside `SUPERMAIL_ACTIVITY_ORIGIN`. An existing mailbox keeps using the client registered with its Keychain grant when reconnecting or adding Calendar.

To override the registration, choose a Google Desktop OAuth JSON file under **Advanced sign-in options**. New connections also honor `SUPERMAIL_GOOGLE_CLIENT` (a path) and `client.json` in the Supermail data directory. Only builds without a shared service automatically look for `gogcli/credentials.json` in Application Support. Supermail always requests its own grant and stores it in macOS Keychain.

If you need a client, enable the Gmail API in your Google Cloud project, configure the audience and test users for the OAuth consent screen, then follow Google's [Desktop app instructions](https://developers.google.com/identity/protocols/oauth2/native-app). Keep client files out of this repository. A Workspace administrator may need to allow access.

## Work through mail

| Task | Keys |
| --- | --- |
| New inbox tab, close current tab | **⌘T**, **⌘W** |
| Next or previous tab | **Control Tab**, **Control Shift Tab** |
| Jump to a tab, jump to the last tab | **⌘1** through **⌘8**, **⌘9** |
| Next or previous conversation | **J** or **K** |
| Open, start a reply, go back | **Enter** on a row, **Enter** again in the conversation, **Esc** |
| Toggle selection, extend a range | **X**, **Shift X** |
| All mail, Important and Calendar in the inbox | **Tab** or **Shift Tab** |
| Search, show commands, show shortcuts | **/**, **⌘K**, **?** |
| Compose, reply, reply all, forward | **C**, **R**, **A**, **F** |
| Link selected words, undo an edit | **⌘V** with a copied web address, **⌘Z** |
| Send, attach files, save and close | **⌘Enter**, **⌘Shift A**, **Esc** |
| Discard the highlighted draft or an open draft | **Delete** in Drafts, **⌘Shift D** in Drafts or while writing |
| Schedule a draft or send later | **H** on a draft, **⌘Shift Enter** while writing |
| Archive, star, toggle read, trash | **E**, **S**, **U**, **#** |
| Add a reminder, follow up after sending | **M** on mail, **⌘Shift H** while writing |
| Go to Calendar, Reminders | **G C**, **G M** |
| Snooze, label, move to label, undo | **H**, **L**, **V**, **Z** |
| Go to Inbox, Starred, Snoozed, Sent | **G I**, **G S**, **G H**, **G T** |
| Go to Drafts, Archive, All mail, Outbox | **G D**, **G E**, **G A**, **G O** |

- **Tabs** share one mailbox and sync connection. Each tab keeps its own search, conversation, scroll position and draft. Closing a tab saves its draft locally. Closing the last tab quits Supermail.
- **Discarding drafts** removes a local draft immediately. Press **Z** or click **Undo** within eight seconds to restore it, including attachments. For drafts synced to Gmail, confirm deletion from both Gmail and this Mac.
- **Search** starts in the local cache as you type. Press **/** to focus search and **↓** to move to the results. Try `from:maya subject:launch`, `"floor plans"`, `is:unread has:attachment`, `label:project -from:me` or `after:2026/01/01`. Press Enter while connected to run the query across Gmail. Local search uses word prefixes and conversation-level matches, so Google's results can differ. Existing connected accounts upgrade the local search index in the background on launch. You can keep searching during the upgrade.
- **Sync** checks [Gmail history](https://developers.google.com/workspace/gmail/api/guides/sync) about every three seconds while running, with an extra check when the window regains focus or the network returns. Gmail throttling, offline periods and large downloads can increase the delay. New mail takes priority. Full conversation downloads are paced automatically, and large folder or search requests resume while you stay in that view. Bulk label changes on uncached archived mail no longer trigger full downloads. Folder browsing, search and **Load more from Gmail** fetch older mail on demand. The unread badge counts cached inbox conversations. Important uses Gmail's importance label.
- **Drafts** autosave locally. In a live mailbox the upload button saves to Gmail explicitly. Cloud drafts update on a separate worker at startup and about every 90 seconds. Opening Drafts also refreshes them. In a conflict, **Keep both** preserves local edits as a separate draft.
- **Links** work in new messages, replies and forwards. Select words and paste a single web address starting with `https://`, `http://` or `www.` to link them. Select the words again and paste a new address to change the destination. Hover to see the address or ⌘-click to open it. Recipients get an HTML link and a plain-text alternative with the destination beside the words.
- **Reading mail** uses the **Aa** button to switch between formatted and plain text. Supermail keeps supported inline styles, table layouts and small embedded image attachments while removing active content, external styles and remote images. Older cached messages regain their formatting on demand when you open them online.
- **Undo** is available for eight seconds after sending or organizing. A scheduled message can be cancelled from Outbox before handoff. If delivery is uncertain, check Gmail Sent before sending again. Supermail never deliberately repeats an ambiguous send.
- **Reminders** stay on this Mac and keep mail in its original folder. Use the bell in a conversation, on a selection, or while composing. Choose **Only if no one replies** to cancel when a new incoming reply arrives. For outgoing messages reminders start after successful delivery. The Reminders view lists upcoming and overdue items. Its badge counts overdue items, and the app shows a banner when active. Click the reminder to reschedule or use its × to remove it.
- **Calendar** sits next to Important in the Inbox tabs. Press **G C** to open it. **Event emails** lists invitations, cancellations, changes and RSVP threads that are still in your inbox. Archived mail stays in Archive. Choose **Filter → Event emails** there to find previous invitations. The local index recognizes iCalendar content, Google Calendar notifications and common invitation formats. Invitations without those signals may be missed. Gmail access is sufficient to use this tab.
- **Google events** shows a chronological list from the primary calendar. Choose Upcoming or Past, navigate with **J** and **K**, open the selected event with **Enter** or use **Join** to open Google Meet. **T** returns to Upcoming. Mail reminders, snoozes, scheduled messages and declined or cancelled events are excluded.
- **Calendar sync**. Choose **Connect Google Calendar** or **Enable live updates** for [read-only event access](https://developers.google.com/workspace/calendar/api/auth). The OAuth client needs the Calendar API enabled. Supermail caches the last six-week window and refreshes it about once a minute while the event list is visible. A disconnected calendar shows the snapshot update time.
- **Hover and archive.** Press **E** over a row to archive that conversation alone. Move the pointer off the list to archive the keyboard selection. **Z** undoes the action.
- **Label a conversation.** Press **L** or click the label icon on a hovered row. Type to find a label, then use **Enter** to toggle it. A new name creates and applies the label in one step. Click **×** beside a label on a row or in a conversation to remove just that assignment.
- **Manage labels.** Click **+** in the sidebar and type a name, then press **Enter**. **Edit** shows search and rename controls. Hover a label and click the trash icon to delete it from all mail. **Undo** stays on the same row for eight seconds before the Gmail request. Closing the app during this window cancels the deletion. Messages are kept. Supermail hides labels containing `[Superhuman]`, including nested labels, without changing them in Gmail.
- **Type a time** after pressing **H** on mail to snooze, **H** on a draft to schedule it, **⌘Shift Enter** in the editor to send later, or **M** for a reminder. Try `january 4th 10am`, `Jan 4th`, `in 20 days` or `next week`. The exact date, time and zone update as you type. **Enter** confirms. A date without a time defaults to 9 AM local time. **Next week** means Monday at 9 AM. Relative days preserve the local hour and minute.
- **Snooze and scheduling** run on this Mac. Keep Supermail running for on-time actions. Overdue actions resume when the app next runs. Snooze archives on Gmail and restores the inbox label at the locally stored time.
- **Attachments** save under Downloads with collision-safe names. Sending supports up to 20 files with 24 MiB combined before encoding, subject to the encoded message limit. Large downloads and original layouts can be accessed using **⌘K → Open conversation in Gmail**.

The interface uses [Inter](https://fontsource.org/fonts/inter) bundled locally under the [SIL Open Font License](resources/fonts/Inter-LICENSE.txt).

## Message activity

In a hosted release, open and link tracking starts enabled for new mail, replies and forwards. The Google connection screen offers an opt-out. You can also use **Track** on one draft or **Settings → Track opens and links in new mail and replies** for future drafts. Existing choices and drafts are preserved. Explicit read-receipt requests default to off. The first tracked send automatically sets up a private activity feed for this mailbox on this Mac. No recipient or sign-in information is needed to create a feed. From **Sent**, hover a conversation and choose **Activity**, or open a conversation and click **Activity** on a sent message. Switch among sent messages using the date picker. The panel uses the cache immediately, then refreshes every 15 seconds while visible.

- The panel shows the Gmail send time, replies, elapsed times and matching delivery reports. Direct replies use message references. Other responses in the same conversation appear as conversation replies. Failure, delay and delivery statuses need a report with a matching original message ID. Gmail accepting a submission does not establish delivery to the recipient.
- **Ask for a read receipt on tracked mail** adds the [standard receipt request](https://www.rfc-editor.org/rfc/rfc8098.html#section-2.1). Some clients prompt the recipient or ignore it. [Personal Gmail lacks native read receipts](https://support.google.com/mail/answer/9413651?hl=en). A returned report is shown separately.
- **Track** adds a short disclosure, a remote image and signed links to the HTML part only at send time. The app tracks up to 100 HTTP(S) links of up to 1,200 bytes each, including both linked words and standalone addresses. Tracked links need the hosted service and JavaScript to open. For shared installs, the recipient sees the destination website and clicks **Continue to site** to open it. The HTML preserves link labels and the plain-text copy contains direct links.
- Image loads estimate opens. Caching, privacy features and scanners can add or suppress events. A link visit means a browser signaled that it was following the link. It cannot confirm that the destination loaded. The timeline separates raw requests and likely automated fetches. Device and client hints are approximate. A single message shares counts across recipients and forwarded copies. Past mail has no retrospective open or click data.
- Activity collection can continue when the Mac is closed. The local cache maps random keys to messages and destinations. No mailbox access is granted to the receiver. The optional [deployment guide](tracker/README.md) covers storage, costs, privacy and maintenance.

## Data and safety

Supermail supports one Gmail account plus an isolated demo. Its default private directory is `~/Library/Application Support/Supermail`. Set `SUPERMAIL_HOME` to a different private directory for development. The SQLite database contains messages, contact suggestions from cached mail, attachment data, drafts, the latest Calendar window, indexing data and pending work. It uses local file permissions and **has no separate database encryption**. The Google refresh grant is stored separately in Keychain. No mail contents are logged by the test commands.

External images and active content are blocked. Inline images are resource-limited raster attachments from the same message. Web links are opened in the system browser on request. The desktop view talks to Rust by IPC. The HTTP demo has no native account or file access.

**Settings → Remove account from this Mac** removes Supermail's local grant and cache after confirmation. Save any local-only drafts first. Pending delivery or pending label changes must be resolved before removal. This leaves your Gmail mailbox in place.

## Verify or develop

Close the native app before running commands against its real data directory. Use the same signed executable that created the Keychain item for live checks.

```sh
APP="$HOME/Applications/Supermail.app/Contents/MacOS/Supermail"
"$APP" --verify-cache
"$APP" --cache-smoke
# After Google sign-in, read Gmail and reconcile the local cache
"$APP" --sync-readonly
```

`--verify-cache` checks SQLite, FTS and conversation metadata. `--cache-smoke` loads up to 40 cached inbox threads in an invisible, preview-only WebKit view and checks for changes. `--sync-readonly` refreshes the Google access token if needed and uses only GET requests to Gmail. No outbox or edit worker runs in these diagnostics. `--connect` starts the same sign-in flow from a terminal.

`--calendar` opens the desktop app on the Calendar inbox tab with Event emails selected. `--import-calendar` accepts a read-only primary Google Calendar snapshot on standard input while the app is closed. Pass a JSON object with the matching account’s `email`, `start` and `end` in epoch milliseconds and an array of Google Calendar event resources in `events`. Importing a snapshot does not grant access to Google or start mail delivery.

For an authorized local import, `--import-readonly` takes a JSON object from standard input with `profile` (email and name), `labels` and `threads`. The latter two are Gmail API resources in full format. The importer accepts an empty profile directory or the same preview account and refuses to replace a connected profile. Mail input is private and belongs outside the project.

```sh
./scripts/check.sh                  # Format, lint, tests, mixed benchmark, native demo check
./scripts/check.sh 100000           # Larger workload
cargo run --locked --release -- --serve-demo 4180 2300
```

The optional second argument after the browser port adds synthetic conversations for scrolling tests. The native self-test uses an in-memory demo and never opens your profile. See [implementation and measurements](docs/performance.md) for the installed-app observations, test setup and speed limits.

## Web preview

The [sample inbox](https://getsupermail.web.app/) runs in the browser with eight fictional conversations. Search, archive and undo work in memory. Reload to reset the demo. The preview has no account connection or access to Gmail.

The Firebase Hosting target serves only the files in `site/`. To deploy the preview independently, run the following command with access to the project.

```sh
firebase deploy --project rusty-apps --only hosting:supermail
```

## License

Supermail and its preview are available under the [MIT license](LICENSE). Inter is distributed under the [SIL Open Font License](resources/fonts/Inter-LICENSE.txt).
