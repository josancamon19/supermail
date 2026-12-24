// --cache-smoke runs in an invisible WKWebView with a preview-only Rust
// mailbox. No email content, identifiers or addresses go into test output.
(async () => {
  for (let i = 0; i < 60 && !S.account; i++) await new Promise((r) => setTimeout(r, 100));
  if (!isPreview() || S.desktop) throw Error();
  if (S.labels.some((l) => l.name.toLowerCase().includes('[superhuman]'))) throw Error();
  const before = await api('list', { folder: 'inbox' });
  let total = 0,
    opened = 0;
  for (let i = 0; i < Math.min(S.rows.length, 40); i++) {
    const row = S.rows[i];
    await openThread(i);
    $$('.message', reader).forEach(expandBody);
    const count = $$('.message', reader).length;
    if (S.current?.id !== row.id || !count || count !== row.count) throw Error();
    if ($('script,form,iframe,object,style,link,video,audio,embed,base,meta', reader)) throw Error();
    if ($$('img', reader).some((img) => !/^data:image\/(png|gif|jpeg|webp);base64,/.test(img.src)))
      throw Error();
    total += count;
    opened++;
    backToList();
  }
  const cached = await api('cachedCalendar');
  if (cached) {
    await showCalendar();
    if (
      !document.querySelector('.event-scroll') ||
      calendar.events.length !== cached.events.length ||
      $$('.event-row').length !== calendar.visible.length
    )
      throw Error();
    if (S.folder !== 'event-mail' || !document.querySelector('[data-split="calendar"].active'))
      throw Error();
    if (S.rows.some((r) => !r.labels.includes('INBOX'))) throw Error();
    backToList();
  }
  const after = await api('list', { folder: 'inbox' });
  if (JSON.stringify(after) !== JSON.stringify(before)) throw Error();
  postNative(
    '_test:PASS ' +
      opened +
      ' cached conversations and ' +
      total +
      ' messages rendered. Inbox state unchanged.',
  );
})().catch(() => postNative('_test:FAIL Private cache check failed.'));
