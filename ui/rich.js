// Rust allowlists sender markup first. Work in an inert fragment until all
// image references are replaced. The document itself accepts only data images.
const usesPlain = (m) => !!(m.text && (m.showPlain ?? S.preferences.plain));
function richBody(m) {
  const template = document.createElement('template');
  template.innerHTML = m.html;
  const root = template.content;
  const images = $$('img', root);
  let inlineCount = 0;
  for (const img of images) {
    const src = img.getAttribute('src') || '';
    let cid = '';
    if (src.startsWith('cid:')) {
      try {
        cid = decodeURIComponent(src.slice(4));
      } catch {}
    }
    const file = cid
      ? m.attachments.findIndex(
          (a) =>
            a.contentId === cid &&
            a.size <= 2097152 &&
            ['image/jpeg', 'image/png', 'image/webp', 'image/gif'].includes(a.mime),
        )
      : -1;
    const placeholder = document.createElement('span');
    placeholder.className = 'image-alt';
    if (file >= 0 && inlineCount++ < 8) placeholder.dataset.inlineFile = String(file);
    const alt = img.alt.trim();
    if (alt && !/^(image\d*|logo|spacer|pixel|tracking|blank|[^\s]+\.(png|gif|jpe?g))$/i.test(alt))
      placeholder.textContent = alt;
    if (placeholder.textContent || placeholder.dataset.inlineFile != null) img.replaceWith(placeholder);
    else img.remove();
  }
  for (const node of $$('[hidden],.mail-preview,[style*="display:none"]', root)) node.remove();
  // Strip inbox preview padding even in older copies that lost CSS.
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (/[\u034f\u200b\u200c\u2060\ufeff\u00ad\xa0]/.test(n.data))
      n.data = n.data.replace(/(?:[\u034f\u200b\u200c\u2060\ufeff\u00ad\xa0]\s*){4,}/g, ' ');
  }
  for (const table of $$('table', root).reverse()) {
    if (!table.textContent.trim() && !table.querySelector('[data-inline-file],hr')) {
      table.remove();
      continue;
    }
    if (
      table.getAttribute('role') === 'presentation' ||
      table.querySelector('table') ||
      !table.querySelector('th')
    )
      table.classList.add('layout-table');
    else table.classList.add('data-table');
  }
  for (const quote of $$('.mail-quote', root)) {
    if (quote.parentElement?.closest('.mail-quote') || !quote.textContent.trim()) continue;
    const range = document.createRange();
    range.setStart(root, 0);
    range.setEndBefore(quote);
    if (!range.toString().trim()) continue;
    const details = document.createElement('details');
    details.className = 'quoted';
    const summary = document.createElement('summary');
    summary.textContent = 'Quoted text';
    quote.replaceWith(details);
    details.append(summary, quote);
  }
  if (!root.textContent.trim() && !root.querySelector('[data-inline-file]')) return '';
  const styled = root.querySelector('[bgcolor],[style*="background-color:"],[color],[style*="color:"]');
  return `<div class="rich${styled ? ' rich-color' : ''}" dir="auto">${template.innerHTML}</div>`;
}
function inlineImages(article, m) {
  const t = S.current;
  if (!t || article.classList.contains('collapsed')) return;
  for (const span of $$('.image-alt[data-inline-file]', article)) {
    const a = m.attachments[Number(span.dataset.inlineFile)];
    if (!a?.contentId || span.dataset.loading) continue;
    span.dataset.loading = 'true';
    api('inlineImage', { thread: t.id, message: m.id, cid: a.contentId })
      .then((src) => {
        if (
          t !== S.current ||
          !span.isConnected ||
          !/^data:image\/(png|gif|jpeg|webp);base64,/.test(src)
        )
          return;
        const img = document.createElement('img');
        img.src = src;
        img.alt = span.textContent || a.name;
        img.decoding = 'async';
        img.onerror = () => img.replaceWith(span);
        span.replaceWith(img);
      })
      .catch(() => {
        /* Keep the alt text and normal attachment download. */
      });
  }
}
function renderMessageBody(article, m, i) {
  const body = $('.body', article);
  body.innerHTML = detailedBody(m, i);
  const toggle = $('[data-act=toggle-format]', article);
  if (toggle) {
    toggle.title = usesPlain(m) ? 'Show formatted email' : 'Show plain text';
    toggle.setAttribute('aria-label', toggle.title);
    toggle.setAttribute('aria-pressed', String(usesPlain(m)));
  }
  inlineImages(article, m);
}
function toggleMessageFormat(article) {
  const i = Number(article.dataset.msg),
    m = S.current.messages[i];
  m.showPlain = !usesPlain(m);
  renderMessageBody(article, m, i);
  if (!usesPlain(m)) refreshFormatting(S.current);
}
// Upgrade the body of a legacy cache entry on demand. No read-ahead request
// should trigger network traffic, or overwrite an optimistic archive or reply.
let formatTimer;
function refreshFormatting(t, wait = 400) {
  clearTimeout(formatTimer);
  if (!live() || t.refreshing || !t.messages.some((m) => m.html && !m.formatted && !usesPlain(m)))
    return;
  formatTimer = setTimeout(async () => {
    if (tab !== activeTab || S.current !== t || S.view !== 'thread' || S.composer || document.hidden)
      return;
    t.refreshing = true;
    try {
      const result = await api('refreshHtml', { id: t.id });
      if (S.current !== t) return;
      if (result.retryMs) {
        t.refreshing = false;
        refreshFormatting(t, result.retryMs);
        return;
      }
      for (const [i, m] of t.messages.entries()) {
        if (!m.html || m.formatted) continue;
        const fresh = result.messages.find((other) => other.id === m.id && other.formatted);
        if (!fresh) continue;
        m.formatted = true;
        m.html = fresh.html;
        m.attachments = fresh.attachments;
        const article = $(`.message[data-msg="${i}"]`, reader);
        if (!article || usesPlain(m) || S.composer) continue;
        if (article.classList.contains('collapsed')) {
          $('.body', article).replaceChildren();
          continue;
        }
        if (!window.getSelection()?.isCollapsed || $('.quoted[open]', article)) continue;
        const scroll = $('.read-scroll', reader);
        if (scroll.scrollTop > article.offsetTop + 120) continue;
        renderMessageBody(article, m, i);
      }
    } catch {
      /* Cached content remains usable offline. */
    } finally {
      t.refreshing = false;
    }
  }, wait);
}
