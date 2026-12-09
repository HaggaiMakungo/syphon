import { filterLinks, submitLinks } from './page-actions.js';
import { handoff } from './handoff.js';

const byId = id => document.getElementById(id);
const key = location.hash.slice(1);
const filter = byId('filter');
const list = byId('links');
const selected = new Set();
const finished = new Set(['accepted', 'ready', 'removed', 'cancelled']);
let rows = [];
let staged = false;
let hadLinks = false;
let busy = false;
let cancelled = false;

if (/^page-links-[a-f0-9-]{36}$/.test(key)) {
  try {
    const entry = await chrome.storage.session.get(key);
    staged = Array.isArray(entry[key]);
    if (staged) {
      rows = entry[key];
      hadLinks = rows.length > 0;
    }
    await chrome.storage.session.remove(key);
  } catch {
    byId('status').textContent = 'Could not read this review. Open Choose page links again.';
  }
}

function visibleRows() {
  return filterLinks(rows.filter(row => !finished.has(row.status)), filter.value);
}

function render() {
  const visible = visibleRows();
  const items = document.createDocumentFragment();
  for (const row of visible) {
    const address = new URL(row.url);
    let filename = address.pathname.split('/').filter(Boolean).at(-1) || address.hostname;
    try { filename = decodeURIComponent(filename); } catch { /* Keep the encoded filename. */ }
    const label = document.createElement('label');
    label.className = 'link';
    const check = document.createElement('input');
    check.type = 'checkbox';
    check.checked = selected.has(row.requestId);
    check.disabled = busy;
    check.onchange = () => {
      if (check.checked) selected.add(row.requestId);
      else selected.delete(row.requestId);
      updateControls(visible);
    };
    const text = document.createElement('span');
    const name = document.createElement('strong');
    name.textContent = filename;
    const url = document.createElement('small');
    url.textContent = row.url;
    text.append(name, url);
    label.append(check, text);
    const type = filename.includes('.') ? filename.split('.').at(-1).toLowerCase().slice(0, 5) : '';
    if (type) { const badge = document.createElement('em'); badge.className = 'ext'; badge.textContent = type; label.append(badge); }
    items.append(label);
  }
  list.replaceChildren(items);
  list.hidden = !visible.length;
  byId('empty-state').hidden = !!visible.length || busy;
  byId('reset-filter').hidden = !rows.length;
  byId('reset-filter').disabled = busy;
  if (!rows.length) {
    byId('empty-title').textContent = hadLinks ? 'Review complete' : staged ? 'No downloadable links found' : 'This review expired';
    byId('empty-description').textContent = hadLinks ? 'Check Syphon for download status.'
      : staged ? 'Try a page with direct download links.' : 'Open Choose page links again from the extension or page context menu.';
  } else {
    byId('empty-title').textContent = 'No matching links';
    byId('empty-description').textContent = 'Clear the filter or try a different extension or URL.';
  }
  updateControls(visible);
}

function updateControls(visible) {
  const hiddenCount = selected.size - visible.filter(row => selected.has(row.requestId)).length;
  byId('selection-count').textContent = selected.size + ' selected'
    + (hiddenCount ? ' · ' + hiddenCount + ' hidden by filter' : '');
  byId('submit').disabled = busy || !selected.size;
  byId('all').disabled = busy || !visible.length;
  byId('none').disabled = busy || !selected.size;
  filter.disabled = busy || !rows.length;
}

filter.oninput = render;
byId('reset-filter').onclick = () => {
  filter.value = '';
  render();
  filter.focus();
};
byId('all').onclick = () => {
  for (const row of visibleRows()) selected.add(row.requestId);
  render();
};
byId('none').onclick = () => {
  selected.clear();
  render();
};
byId('cancel').onclick = () => {
  cancelled = true;
  if (!busy) {
    rows = [];
    window.close();
  } else {
    byId('status').textContent = 'Stopping after the current desktop options close. Cancel the current download in Syphon if needed.';
  }
};
byId('submit').onclick = async () => {
  busy = true;
  cancelled = false;
  render();
  byId('status').textContent = 'Confirm each link in Syphon. Cancel stops the remaining links.';
  try {
    const result = await submitLinks(rows.filter(row => selected.has(row.requestId)), row => handoff(chrome, row), () => cancelled);
    rows = rows.filter(row => {
      if (!finished.has(row.status)) return true;
      selected.delete(row.requestId);
      return false;
    });
    byId('status').textContent = result.completed + ' link(s) confirmed. '
      + (result.stopped ? result.message || 'Remaining links were not sent.' : 'Review complete.');
  } catch {
    byId('status').textContent = 'Could not send these links. Retry the same selection, or use Retry in the extension popup.';
  } finally {
    busy = false;
    render();
  }
};
render();
