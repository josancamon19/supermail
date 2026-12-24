# Supermail activity receiver

The receiver is a small HTTP service for explicitly tracked messages. The Rust client generates one random image key per message and a different key for each eligible link. It signs the keys and destination digests locally. The recipient’s browser validates the original URL in the fragment before following it. The browser sends the receiver a digest and route key. The URL is still readable in the email.

Cloud Run runs the service in `us-west1` and scales from zero to one configured instance. Cloud Storage holds the signing key and event records in a dedicated private bucket. A lifecycle rule selects `events/` for deletion after 90 days. Local history remains in the Supermail cache. The event feed contains timestamps, random keys, event types, coarse client and platform hints and possible proxy or automation flags. Google Cloud infrastructure logs may separately contain request information including IP addresses, user agents and signed paths. Treat both logs and the profile directory as private. Enable tracking only where appropriate.

## Shared downloads

The publisher pays for the hosted receiver. Downloaders need no cloud account, API key or configuration file for tracking. The app requests a separate, anonymous feed when the first tracked message leaves the undo queue. Each account on each Mac gets its own random feed ID and separate signing and reading credentials stored in that account’s private SQLite cache. Removing that cache also removes the mapping needed to read historical activity. A new installation starts fresh.

Only the public receiver origin goes into the packaged app. The service derives separate credentials per random feed using a private root in `config/shared-v2`. The original personal feed and its signing key continue to work separately. Storage listings are bounded to one prefix. Publicly provisioned links show their destination for confirmation before leaving Supermail. A request alone does not count as a confirmed visit.

Registration is public and accepts no account identifiers. Per-instance limits include 60 registrations, 1,200 shared feed lookups and 3,000 shared event writes per minute. Each shared feed is limited to 125 lookups and 300 writes per minute. Excess activity may be dropped while links continue to work. These limits reset on restarts and cannot guarantee a maximum bill. If enrollment fails, Supermail keeps the draft and lets the sender retry or turn off tracking.

## Publisher setup and checks

Use the same active account for the gcloud CLI and the Supermail profile. Choose a Google Cloud project with billing, source deployments, Cloud Run, Cloud Storage, IAM, Cloud Build and Artifact Registry available. Hosting, logging, building images, storing data and serving requests can incur charges. Scaling limits are not a spending cap.

From the repository root, run these commands once for the host in order. Only `Dockerfile` and `server.mjs` enter the source deployment. Use only `verify` to check an existing installation.

```sh
python3 tracker/deploy.py init
python3 tracker/deploy.py publish
python3 tracker/deploy.py activate
python3 tracker/deploy.py verify
```

**Init** creates the service identity and bucket with public access prevention. **Publish** deploys the service. Signed image and link requests are public. Feed reads require authentication. **Activate** verifies the feed and writes the private local configuration. Restart Supermail after activation. **Verify** checks the account, local configuration, anonymous rejection and private feed access.

- Keep `activity-host.json` and `activity.json` private under the application support directory, including backups. The first holds deployment identifiers and the signing key. The second enables the client for the matching account. Avoid rotating the key or removing the service while tracked links are in use.
- To update the same service, run `publish` and `verify` again. To stop tracking new messages, disable the default in Settings and turn off Track on any existing draft before sending. Removing an account from the Mac does not delete the Cloud Run deployment or its data.
- To decommission the deployment, first decide whether previously sent links may stop working. Use the service and bucket identifiers in the private deployment file to identify the dedicated Cloud Run service, storage bucket and associated service account. Review build artifacts and logs separately in the Cloud console. Keep shared project resources intact.

## Packaging and Google sign-in

Run `./scripts/package.sh` on the publisher’s Mac. For other build machines, export `SUPERMAIL_ACTIVITY_ORIGIN` with the public HTTPS Cloud Run origin. Distribute the ZIP from `dist` after signing and notarizing it for your intended audience. Keep the host profile and storage keys private.

Google sign-in has its own publisher registration. Once per host, `python3 tracker/deploy.py prepare-google` creates an independent **Supermail Desktop** project without a billing account, enables Gmail and Calendar, and records its project number in the private host file. Repeating this command reuses the project. Open `tracker/finish-google.command` on the publisher’s Mac for the project-specific Google Console links and the activation prompt. This is a publisher task only.

Use the [Google Desktop app registration flow](https://developers.google.com/workspace/guides/create-credentials), enable Gmail and Calendar, and configure your audience and [Google verification](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification). Use the public Desktop client ID for Supermail only. Never put the OAuth secret, refresh tokens or another app’s configuration on this service. For noninteractive activation, set `SUPERMAIL_GOOGLE_CLIENT_ID` in your shell and run `python3 tracker/deploy.py google`. The public ID is then available on `/v2/desktop` for existing downloads, without rebuilding the app. Test the complete Google grant and refresh flow with an approved clean test account before public distribution. If the registration requires a client secret for desktop token exchange, the public ID by itself is insufficient.

## Testing

```sh
node --test tracker/server.test.mjs tests/time.cjs
cargo test --locked --release
# Optional live test with synthetic keys. Sends no email.
cargo test --locked --release --lib hosted_roundtrip -- --ignored
SUPERMAIL_ACTIVITY_ORIGIN="$(python3 scripts/hosted-origin.py)" cargo test --locked --release --lib shared_service_roundtrip -- --ignored
```
