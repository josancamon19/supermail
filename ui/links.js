// Never store clipboard HTML. The editor can only contribute text and web links.
function webLink(value) {
  const text = value.trim();
  if (!/^(https?:\/\/|www\.)/i.test(text) || /[\s\\<>\u0000-\u001f\u007f]/.test(text)) return '';
  try {
    const url = new URL(/^www\./i.test(text) ? 'https://' + text : text);
    if (!url.hostname || url.username || url.password || url.href.length > 8192) return '';
    return url.href;
  } catch {
    return '';
  }
}

function populateBody(body, d) {
  if (!d.links?.length) {
    body.textContent = d.text;
    return;
  }
  // Draft offsets are byte positions in Rust's UTF-8 string.
  const bytes = new TextEncoder().encode(d.text);
  const decoder = new TextDecoder('utf-8', { ignoreBOM: true });
  let cursor = 0;
  for (const { start, end, url } of d.links) {
    const href = webLink(url);
    if (!href || start < cursor || end <= start || end > bytes.length) continue;
    const a = document.createElement('a');
    a.href = href;
    a.title = href;
    a.textContent = decoder.decode(bytes.subarray(start, end));
    body.append(decoder.decode(bytes.subarray(cursor, start)), a);
    cursor = end;
  }
  body.append(decoder.decode(bytes.subarray(cursor)));
}

function readBody(body) {
  let text = '';
  const links = [];
  // WebKit uses divs for Return and a final placeholder BR for empty lines.
  function walk(parent) {
    let previousBlock = false;
    for (const node of parent.childNodes) {
      const block = node.nodeName === 'DIV' || node.nodeName === 'P';
      if (node.previousSibling && (block || previousBlock)) text += '\n';
      previousBlock = block;
      if (node.nodeType === Node.TEXT_NODE) text += node.data;
      else if (node.nodeName === 'BR') {
        if (node.nextSibling || parent.nodeName === 'A') text += '\n';
      } else {
        const start = text.length;
        walk(node);
        if (node.nodeName !== 'A' || start === text.length) continue;
        const url = webLink(node.getAttribute('href') || '');
        if (!url) continue;
        if (node.title !== url) node.title = url;
        links.push({ start, end: text.length, url });
      }
    }
  }
  walk(body);
  if (links.length) {
    const encoder = new TextEncoder();
    let last = 0,
      bytes = 0;
    for (const link of links) {
      bytes += encoder.encode(text.slice(last, link.start)).length;
      const size = encoder.encode(text.slice(link.start, link.end)).length;
      last = link.end;
      link.start = bytes;
      bytes += size;
      link.end = bytes;
    }
  }
  return { text, links };
}

function setupBody(editor) {
  const { body, d } = editor;
  populateBody(body, d);
  body.classList.toggle('empty', !d.text);
  body.addEventListener('input', () => {
    Object.assign(d, readBody(body));
    body.classList.toggle('empty', !d.text);
    markDirty(editor);
  });
  // Native editing commands keep the selection and the browser's undo stack.
  body.addEventListener('paste', (event) => {
    const data = event.clipboardData;
    if (!data) return;
    event.preventDefault();
    if (editor.busy) return;
    const text = data.getData('text/plain') || data.getData('text/uri-list');
    const selection = window.getSelection();
    const url = webLink(text);
    if (
      url &&
      selection?.rangeCount &&
      !selection.isCollapsed &&
      body.contains(selection.getRangeAt(0).commonAncestorContainer) &&
      selection.toString().trim()
    ) {
      if (document.execCommand('createLink', false, url)) {
        selection.collapseToEnd();
        return;
      }
      return toast('Couldn’t link the selection.', { bad: true });
    }
    if (data.files.length) return run(() => attachFiles(editor, [...data.files]));
    if (text) document.execCommand('insertText', false, text);
  });
  body.addEventListener('click', (event) => {
    const link = event.target.closest('a');
    if (!link) return;
    event.preventDefault();
    const url = webLink(link.getAttribute('href') || '');
    if (url && (event.metaKey || event.ctrlKey)) run(() => openExternal(url));
  });
  body.addEventListener('beforeinput', (event) => {
    if (event.inputType?.startsWith('format')) event.preventDefault();
  });
}
