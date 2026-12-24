# Supermail preview

[Try the interactive sample inbox](https://getsupermail.web.app/). Search and read eight fictional conversations from Supermail’s desktop demo. Archive and undo work in memory. Refresh to reset the mailbox.

Only the public preview assets belong in `site/`. The preview runs without a backend, personal data or OAuth credentials. It has no access to Gmail.

Deploy this site independently with the Firebase CLI.

```sh
firebase deploy --project rusty-apps --only hosting:supermail
```
