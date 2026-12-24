// One WebView, IPC channel and poll loop. Each tab owns its mailbox UI and
// state. Only the active panel is mounted, so form IDs remain unambiguous.
const isNative = !!window.ipc?.postMessage;
const pending = new Map();
let requestId = 0;
window.receive = (response) => {
  const task = pending.get(response.id);
  if (!task) return;
  pending.delete(response.id);
  if (response.error) task.reject(new Error(response.error));
  else task.resolve(response.data);
};
function postNative(value) {
  if (isNative) window.ipc.postMessage(value);
}

const mailTabs = [];
const tabStrip = document.querySelector('#mail-tabs');
const tabList = tabStrip.querySelector('[role=tablist]');
const emptyPanel = document.querySelector('.mail-panel').cloneNode(true);
let activeTab,
  nextTabId = 0,
  quitting = false;

function selectMailTab(tab, focusTab = false) {
  if (!tab || tab.closed || quitting || activeTab?.state.modal) return;
  if (activeTab !== tab) {
    const old = activeTab;
    old.suspend();
    activeTab = tab;
    old.panel.replaceWith(tab.panel);
    renderTabStrip();
    tab.resume();
  }
  if (focusTab) tab.button.focus({ preventScroll: true });
}

function renderTabStrip() {
  tabStrip.hidden = mailTabs.length < 2;
  for (const tab of mailTabs) {
    const current = tab === activeTab;
    tab.button.setAttribute('aria-selected', String(current));
    tab.button.tabIndex = current ? 0 : -1;
    if (current) tab.button.setAttribute('aria-controls', tab.panel.id);
    else tab.button.removeAttribute('aria-controls');
  }
  if (!tabStrip.hidden) activeTab.item.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}

function newMailTab() {
  if (quitting || activeTab?.state.modal || (activeTab && !activeTab.state.account?.email)) return;
  const initial = !activeTab;
  const panel = initial ? document.querySelector('.mail-panel') : emptyPanel.cloneNode(true);
  const item = document.createElement('div');
  item.className = 'mail-tab';
  item.innerHTML = `<button role="tab"><span>Inbox</span></button>
    <button class="tab-close" tabindex="-1">${icon('close')}</button>`;
  const button = item.firstElementChild;
  const close = item.lastElementChild;
  const tab = { initial, panel, item, button, close };
  panel.id = 'mail-panel-' + ++nextTabId;
  button.id = 'mail-tab-' + nextTabId;
  panel.setAttribute('role', 'tabpanel');
  panel.setAttribute('aria-labelledby', button.id);
  close.title = 'Close tab (⌘W)';
  close.setAttribute('aria-label', 'Close tab');
  button.addEventListener('click', () => selectMailTab(tab));
  close.addEventListener('click', () => closeMailTab(tab));
  item.addEventListener('auxclick', (e) => {
    if (e.button === 1) closeMailTab(tab);
  });
  tabList.append(item);
  mailTabs.push(tab);
  if (initial) activeTab = tab;
  createMailbox(tab);
  if (initial) renderTabStrip();
  else selectMailTab(tab);
  return tab;
}

// A saved draft can only have one writer, even if its row is opened twice.
function focusDraftTab(id) {
  const owner = mailTabs.find((t) => t.state.composer?.d.id === id || t.openingDraft === id);
  if (!owner) return false;
  selectMailTab(owner);
  return true;
}

async function saveBeforeClose(tab) {
  try {
    if (await tab.leaveEditor()) return true;
    tab.toast('Please wait for the current action to finish.');
  } catch (error) {
    tab.report(error);
  }
  return false;
}

async function closeMailTab(tab = activeTab) {
  if (quitting || !tab || tab.closed || tab.closing) return;
  if (activeTab.state.modal) return activeTab.closeModal();
  if (mailTabs.length === 1) return window.requestClose();
  tab.closing = true;
  const saved = await saveBeforeClose(tab);
  tab.closing = false;
  if (!saved) return selectMailTab(tab);
  if (tab.closed || quitting || mailTabs.length < 2) return;
  const index = mailTabs.indexOf(tab);
  const adjacent = mailTabs[index + 1] || mailTabs[index - 1];
  if (activeTab === tab) selectMailTab(adjacent);
  if (activeTab === tab) return;
  mailTabs.splice(index, 1);
  tab.dispose();
  tab.item.remove();
  renderTabStrip();
}

async function closeOtherMailTabs(keep) {
  // Account changes invalidate every tab's IPC key.
  for (const tab of mailTabs.slice()) {
    if (tab === keep) continue;
    if (!(await saveBeforeClose(tab))) return false;
    mailTabs.splice(mailTabs.indexOf(tab), 1);
    tab.dispose();
    tab.item.remove();
  }
  renderTabStrip();
  return true;
}

window.requestClose = async () => {
  if (quitting) return;
  quitting = true;
  for (const tab of mailTabs) {
    if (!(await saveBeforeClose(tab))) {
      quitting = false;
      selectMailTab(tab);
      return;
    }
  }
  postNative('_quit');
};

function switchBy(delta, focusTab = false) {
  const index = (mailTabs.indexOf(activeTab) + delta + mailTabs.length) % mailTabs.length;
  selectMailTab(mailTabs[index], focusTab);
}
window.menuAction = (name) => {
  if (name === 'new-tab') return newMailTab();
  if (name === 'close-tab') return closeMailTab();
  activeTab.menu(name);
};
document.addEventListener('keydown', (event) => {
  if (event.isComposing || event.defaultPrevented || !activeTab) return;
  const mod = event.metaKey || event.ctrlKey;
  const key = event.key.toLowerCase();
  let action;
  if (mod && !event.altKey && !event.shiftKey && key === 't') action = newMailTab;
  else if (mod && !event.altKey && !event.shiftKey && key === 'w' && (isNative || mailTabs.length > 1))
    action = () => closeMailTab();
  else if (mailTabs.length > 1 && !activeTab.state.modal && !event.altKey) {
    if (event.ctrlKey && key === 'tab') action = () => switchBy(event.shiftKey ? -1 : 1);
    else if (event.metaKey && !event.shiftKey && /^[1-9]$/.test(key))
      action = () => selectMailTab(key === '9' ? mailTabs.at(-1) : mailTabs[Number(key) - 1]);
    else if (tabList.contains(event.target)) {
      if (key === 'arrowright' || key === 'arrowleft')
        action = () => switchBy(key === 'arrowright' ? 1 : -1, true);
      if (key === 'delete' || key === 'backspace') action = () => closeMailTab();
    }
  }
  if (!action) return activeTab.hotkey(event);
  event.preventDefault();
  event.stopPropagation();
  if (!event.repeat) action();
});
const plus = document.querySelector('#new-tab');
plus.innerHTML = icon('plus');
plus.addEventListener('click', newMailTab);
tabStrip.addEventListener('mousedown', (e) => e.preventDefault());

window.addEventListener('focus', () => activeTab.checkNow());
window.addEventListener('online', () => activeTab.checkNow());
document.addEventListener('visibilitychange', () => activeTab.checkNow());
window.addEventListener('pagehide', () => mailTabs.forEach((t) => t.flush()));
setInterval(() => activeTab.tick(), 900);
setInterval(() => activeTab.pollDemo(), 15000);
