# Supermail Google review notes

This draft describes the desktop client for a publisher preparing Google's OAuth review. It is not a public privacy policy or a submitted application.

## Registration

Use the **Supermail Desktop** project and a **Desktop app** client named **Supermail for macOS**. Choose **External** and keep **Testing** enabled for the authorized accounts during development. The support address is visible to users. The publisher chooses it and reviews [Google’s user data policy](https://developers.google.com/terms/api-services-user-data-policy) as part of [consent setup](https://developers.google.com/workspace/guides/configure-oauth-consent).

The app discovers only the public client ID from the publisher. Run `python3 tracker/deploy.py google` with `SUPERMAIL_GOOGLE_CLIENT_ID` set to that ID. The deployment checks the project number and verifies the HTTPS response. A distribution built on the publisher’s Mac independently checks the project number when connecting. Keep the JSON file, client secret, account credentials, and Keychain items out of the release.

## Scope justifications

**Gmail** · `https://www.googleapis.com/auth/gmail.modify`

Supermail is a macOS email client. It syncs threads and attachments for reading and local search, saves drafts, sends new messages and replies, and updates labels for actions such as archiving, starring and marking mail read. Read-only access would prevent those changes. Send-only access would prevent inbox sync. Supermail does not request permanent deletion of mail.

**Optional Calendar** · `https://www.googleapis.com/auth/calendar.events.readonly`

When a user connects Calendar, Supermail retrieves events for the selected time window from the primary calendar and caches them on the Mac. This scope allows reading events across calendars. Supermail only calls the primary calendar events endpoint and does not request permission to edit events. Finding invitation emails in the inbox uses Gmail alone.

## Data handling to disclose

- The desktop app sends authentication requests directly to Google through the system browser, a loopback callback and PKCE. It stores the refresh grant in macOS Keychain. The hosted service receives no Google authorization code, access token or refresh token.
- Messages, attachments, draft content, contact suggestions from mail, event details, the search index, pending actions and activity history are in the Mac’s local profile. File permissions restrict access. The SQLite database has no separate encryption.
- **Settings → Remove account from this Mac** removes the local account grant and mailbox cache after pending work is resolved. Files saved separately, such as downloaded attachments, remain. Users can also revoke Google access in their [Google Account connections](https://myaccount.google.com/connections).
- Tracking is initially on for new hosted profiles. A user can disable it during sign-in, in Settings or on an individual draft. Tracked HTML includes a notice, a remote image, and signed links. A request may come from a proxy or scanner. It cannot prove a person read a message.
- The hosted receiver gets random route keys, link destination digests and event requests. The event feed includes time, event type, coarse browser or device hints, and automation flags. Route-to-message mappings stay on the Mac. Hosted events are selected for deletion after 90 days. Removing an account locally does not immediately delete those events. Cloud infrastructure logs may separately include request paths, IP addresses and user agents. The [receiver notes](../tracker/README.md) explain the data flow.

## Public release checks

1. Use a clean test profile and an approved test account with synthetic mail. Demonstrate sign-in through the system browser, a successful token refresh, and inbox sync. Record the consent screen and each requested scope's use, including the separate Calendar prompt. Keep private mail and tokens out of the recording.
2. Review the privacy disclosures, support contact, data deletion contact and tracking details. Publish the [homepage and privacy policy](https://developers.google.com/identity/protocols/oauth2/production-readiness/brand-verification) on a verified domain. Link the policy from both the homepage and consent screen.
3. Submit the [restricted-scope review](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification) with accurate scope justifications, data flows, and demonstration video. Confirm the review outcome and any required assessment before offering unrestricted sign-in. [Testing](https://support.google.com/cloud/answer/15549945) limits who may sign in and how long their grants last.
