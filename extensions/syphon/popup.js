import {openPageLinks} from './page-actions.js';
import {orbitalIcons} from './orbital-icons.js';
import { probeDesktop } from './connection.js';
import { handoff, supportedLink } from "./handoff.js";
import { VIDEO_PERMISSION } from "./detection.js";
import { SIGNIN_PERMISSION } from "./request-context.js";

const status = document.getElementById("status");
const retry = document.getElementById("retry");
const check = document.getElementById("check");
const clear = document.getElementById("clear");
const title = document.getElementById("handoff-title");
const card = document.getElementById("handoff-card");
const connection = document.getElementById("connection");
const connectionLabel = document.getElementById("connection-label");
const connectionDescription = document.getElementById("connection-description");
const connectionMeter = document.getElementById("connection-meter");
const connectionResult = document.getElementById("connection-result");
document.getElementById("extension-id").textContent = `Extension ID: ${chrome.runtime.id}`;
document.getElementById("extension-version").textContent = chrome.runtime.getManifest().version;
const probeButton = document.getElementById('check-connection');
const tabButtons = [...document.querySelectorAll('.tabs [role=tab]')];
function selectTab(tab) {
  for (const t of tabButtons) {
    const on = t === tab;
    t.setAttribute('aria-selected', String(on)); t.tabIndex = on ? 0 : -1;
    document.getElementById(t.getAttribute('aria-controls')).hidden = !on;
  }
}
for (const t of tabButtons) {
  t.addEventListener('click', () => selectTab(t));
  t.addEventListener('keydown', e => {
    const i = tabButtons.indexOf(t), next = e.key === 'ArrowRight' ? i + 1 : e.key === 'ArrowLeft' ? i - 1 : -1;
    if (next < 0) return;
    const target = tabButtons[(next + tabButtons.length) % tabButtons.length];
    selectTab(target); target.focus(); e.preventDefault();
  });
}
let last, busy = false, checkingConnection = false;

function showConnection(state, label, description) {
  if (checkingConnection && state !== "checking") return;
  connection.dataset.state = connectionMeter.dataset.state = state;
  connectionLabel.textContent = connectionResult.textContent = label;
  connectionDescription.textContent = description;
}

async function showCurrentSite() {
  try {
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    if (!tab || tab.incognito || !supportedLink(tab.url)) return;
    document.getElementById("current-site").textContent = new URL(tab.url).host;
  } catch { /* The active tab can be unavailable on browser-owned pages. */ }
}
void showCurrentSite();

function renderHandoffIcon(attention,received){
 const name=attention?'alert-triangle':received?'circle-check':'download',svg=card.querySelector('.handoff-icon svg');
 const source=new DOMParser().parseFromString(orbitalIcons[name],'image/svg+xml').documentElement;
 svg.setAttribute('viewBox',source.getAttribute('viewBox'));svg.setAttribute('data-icon-family','phosphor');svg.replaceChildren(...[...source.childNodes].map(n=>document.importNode(n,true)));
}

async function refresh() {
  ({ lastHandoff: last } = await chrome.storage.local.get("lastHandoff"));
  const outcome = last?.response?.status;
  const attention = ["unavailable", "not_found", "rejected"].includes(outcome);
  const titles = { accepted: "Added to Syphon", ready: "Download status", removed: "Removed from Syphon", cancelled: "Download cancelled", not_found: "Request not found", rejected: "Needs attention", unavailable: "Could not confirm handoff" };
  title.textContent = !last ? "No recent handoff" : titles[outcome] ?? "Download status";
  const rawMessage = last?.response?.message ?? "Your next download will appear here. Connect the desktop app once to get started.";
  const message = /\b(?:encrypted|drm|protected (?:hls|dash|playback|media|video))\b/i.test(rawMessage) ? "Yeah... I can't download this! Must be encrypted." : rawMessage;
  const repeatedTitle = title.textContent + ". ";
  status.textContent = message.startsWith(repeatedTitle) ? message.slice(repeatedTitle.length) : message;
  const context = document.getElementById("handoff-context");
  let source = last?.sourceHost;
  if (!source && last?.request?.url) { try { source = new URL(last.request.url).hostname; } catch {} }
  const timestamp = last?.sentAt ?? last?.time;
  const when = Number.isFinite(timestamp) && timestamp > 0 ? new Date(timestamp).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }) : "Time unavailable";
  context.textContent = last ? `${source || "Source unavailable for this older request"} · ${when}` : "";
  context.hidden = !last;
  card.dataset.state = !last ? "empty" : attention ? "attention" : "received";
  renderHandoffIcon(attention,!!last);
  // A saved acknowledgment proves a past reply, not that the app is still running.
  const replied = ["accepted", "ready", "removed", "not_found", "rejected", "cancelled"].includes(outcome);
  const { desktopConnection: probe } = await chrome.storage.local.get('desktopConnection');
  if (['ready', 'unavailable'].includes(probe?.status) && Number.isFinite(probe.checkedAt) && probe.checkedAt <= Date.now() + 1000 && probe.checkedAt >= (last?.time || 0)) {
    const when = new Date(probe.checkedAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    if (probe.status === 'ready')
      showConnection("replied", "App replied", `Syphon answered the connection check at ${when}. Check again to contact the app now.`);
    else
      showConnection("unavailable", "Check setup", `Connection check at ${when} did not reach Syphon. Run Setup with Browser integration enabled, then try again.`);
  } else if (replied) {
    showConnection("replied", "App replied", "Syphon replied to the last request. Refresh status to contact the app again.");
  } else if (outcome === "unavailable") {
    showConnection("unavailable", "Check setup", "The last handoff could not be confirmed. Open Syphon or check the setup instructions below.");
  } else {
    showConnection("unknown", "Not checked", "Check the connection to contact Syphon.");
  }
  retry.hidden = !["download", "clip", "gif"].includes(last?.request?.action);
  check.hidden = !last?.request?.requestId;
  clear.hidden = !last;
}

async function runAction(action) {
  if (busy) return;
  busy = true;
  retry.disabled = check.disabled = clear.disabled = probeButton.disabled = true;
  card.setAttribute("aria-busy", "true");
  try { await action(); await refresh(); }
  catch { status.textContent = "Could not update the handoff. Reopen this menu and try again."; }
  finally {
    busy = false;
    retry.disabled = check.disabled = clear.disabled = probeButton.disabled = false;
    card.setAttribute("aria-busy", "false");
  }
}
probeButton.addEventListener('click', () => runAction(async () => {
  checkingConnection = true;
  showConnection("checking", "Checking…", "Contacting the desktop app. Syphon may open to complete this check.");
  try {
    await probeDesktop(chrome);
  } catch {
    checkingConnection = false;
    showConnection("unavailable", "Check setup", "Could not complete the connection check. Reopen this menu and try again.");
    throw new Error("Connection check failed");
  } finally {
    checkingConnection = false;
  }
}));
retry.addEventListener("click", () => {
  if (["download", "clip", "gif"].includes(last?.request?.action)) runAction(() => handoff(chrome, last.request));
});
check.addEventListener("click", () => runAction(async () => {
  if (!last?.request?.requestId) return;
  const original = last;
  const response = await handoff(chrome, { version: 1, action: "status", requestId: last.request.requestId });
  // A status miss must not erase the link needed to retry an uncertain original request.
  if (["not_found", "unavailable"].includes(response.status) && ["download", "clip", "gif"].includes(original.request.action)) {
    const { lastHandoff: current } = await chrome.storage.local.get("lastHandoff");
    if (current?.request?.requestId === original.request.requestId)
      await chrome.storage.local.set({ lastHandoff: { ...original, response } });
  }
}));
clear.addEventListener("click", () => runAction(async () => {
  await chrome.storage.local.remove("lastHandoff");
  await chrome.action.setBadgeText({ text: "" });
}));
try { await refresh(); }
catch {
  title.textContent = "History unavailable";
  status.textContent = "Could not read your handoff history. Reopen this menu to try again.";
}

const captureToggle = document.getElementById("capture-downloads");
const videoToggle = document.getElementById("detect-videos");
const signinToggle = document.getElementById("browser-signin");
const featureStatus = document.getElementById("feature-status");
try {
  const settings = await chrome.storage.local.get(["captureDownloads", "detectVideos", "captureStatus", "useBrowserSignin"]);
  captureToggle.checked = Boolean(settings.captureDownloads) && await chrome.permissions.contains({ permissions: ["downloads"] });
  videoToggle.checked = Boolean(settings.detectVideos) && await chrome.permissions.contains(VIDEO_PERMISSION);
  signinToggle.checked = Boolean(settings.useBrowserSignin) && await chrome.permissions.contains(SIGNIN_PERMISSION);
  document.getElementById("capture-status").textContent = settings.captureStatus ?? "";
  document.getElementById("capture-details").hidden = !settings.captureStatus;
  captureToggle.disabled = videoToggle.disabled = signinToggle.disabled = false;
} catch { featureStatus.textContent = "Could not load your feature settings. Reopen this menu to try again."; }

for (const [toggle, key, permission] of [[captureToggle, "captureDownloads", { permissions: ["downloads"] }], [videoToggle, "detectVideos", VIDEO_PERMISSION], [signinToggle, "useBrowserSignin", SIGNIN_PERMISSION]]) {
  toggle.addEventListener("change", async () => {
    const enabled = toggle.checked;
    toggle.disabled = true;
    try {
      // Request inside the checkbox's user gesture, before any other awaited work.
      if (enabled && !await chrome.permissions.request(permission)) {
        toggle.checked = false;
        featureStatus.textContent = "Permission was declined. This feature remains off.";
        return;
      }
      await chrome.storage.local.set({ [key]: enabled });
      const result = await chrome.runtime.sendMessage({ type: "syphon-settings" });
      if (!result?.ok) throw new Error("Settings could not be applied");
      featureStatus.textContent = !enabled ? "Switched off." : key === "detectVideos" ? "Video button enabled. Reload the video page if its button does not appear." : key === "captureDownloads" ? "Browser download capture enabled." : "Browser sign-in enabled for supported file links.";
    } catch {
      toggle.checked = false;
      featureStatus.textContent = "Could not apply this feature. Reload the extension and try again.";
      try { await chrome.storage.local.set({ [key]: false }); } catch { /* Keep the failure visible if storage is unavailable. */ }
    } finally { toggle.disabled = false; }
  });
}

chrome.storage.onChanged?.addListener((changes, area) => { if (area === 'local' && changes.desktopConnection) refresh().catch(() => {}); });

const findMedia = document.getElementById('find-media');
const mediaStatus = document.getElementById('page-media-status');
const mediaResults = document.getElementById('page-media-results');
let findingMedia = false;
const mediaTabs = document.getElementById('page-media-tabs');
function showResults(playerRows, sourceRows) {
  const groups = [['Players', playerRows], ['Sources', sourceRows]];
  let current = playerRows.length || !sourceRows.length ? 0 : 1;
  const draw = () => {
    mediaTabs.replaceChildren(...groups.map(([name, rows], i) => {
      const b = document.createElement('button');
      b.type = 'button'; b.setAttribute('role', 'tab'); b.setAttribute('aria-selected', String(i === current));
      b.textContent = `${name} · ${rows.length}`;
      b.addEventListener('click', () => { current = i; draw(); });
      return b;
    }));
    mediaResults.replaceChildren(...groups[current][1]);
  };
  mediaTabs.hidden = playerRows.length + sourceRows.length === 0;
  draw();
}
findMedia.addEventListener('click', async () => {
  if (findingMedia) return;
  findingMedia = true; findMedia.disabled = true;
  mediaResults.replaceChildren(); mediaTabs.hidden = true;
  mediaStatus.textContent = 'Looking for observed media sources…';
  try {
    const { detectVideos } = await chrome.storage.local.get('detectVideos');
    if (!detectVideos || !await chrome.permissions.contains(VIDEO_PERMISSION)) throw new Error('Enable video detection and its permissions below to find media.');
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    if (!tab || tab.incognito || !Number.isInteger(tab.id)) throw new Error('Media discovery is unavailable on this page or in private browsing.');
    const expectedPageUrl = tab.url;
    const reply = await chrome.runtime.sendMessage({ type: 'syphon-page-media-sources', tabId: tab.id, expectedPageUrl });
    const [currentTab] = await chrome.tabs.query({ active: true, currentWindow: true });
    const currentSettings = await chrome.storage.local.get('detectVideos');
    if (currentTab?.id !== tab.id || currentTab.url !== expectedPageUrl || currentTab.incognito || !currentSettings.detectVideos || !await chrome.permissions.contains(VIDEO_PERMISSION)) throw new Error('The page or permissions changed. Find media again.');
    if (!Array.isArray(reply?.sources)) throw new Error(reply?.message || 'Could not find media on this page.');
    const players = Array.isArray(reply.players) ? reply.players : [];
    const seen = new Set(players.flatMap(player => player.sourceUrls || []));
    const sources = reply.sources.filter(source => supportedLink(source?.url) && !seen.has(source.url) && seen.add(source.url));
    mediaStatus.textContent = players.length ? 'Choose a detected player or source.' : sources.length ? 'Observed sources may include previews or duplicate qualities.' : 'No media found. Play a video, then try again.';
    const playerRows = players.map(player => {
      const row = document.createElement('div');
      row.className = 'rescard';
      const title = document.createElement('div');
      title.className = 'rtitle';
      title.textContent = player.title || 'Video';
      const actions = document.createElement('div');
      actions.className = 'btns';
      const show = document.createElement('button');
      show.type = 'button'; show.className = 'pill';
      show.textContent = 'Show video';
      show.onclick = async () => {
        try {
          const result = await chrome.runtime.sendMessage({type: 'syphon-page-player-focus', tabId: tab.id, expectedPageUrl, playerId: player.id});
          if (result?.ok) window.close();
          else mediaStatus.textContent = result?.message || 'This player changed. Find media again.';
        } catch { mediaStatus.textContent = 'Could not show this player. Find media again.'; }
      };
      actions.append(show);
      const url = player.sourceUrls?.find(supportedLink);
      if (url) {
        const review = document.createElement('button');
        review.type = 'button'; review.className = 'pill pri';
        review.textContent = 'Review download';
        review.onclick = async () => {
          review.disabled = true;
          try {
            const result = await chrome.runtime.sendMessage({type: 'syphon-page-media-download', tabId: tab.id, expectedPageUrl, playerId: player.id, url});
            mediaStatus.textContent = result?.message || 'Could not open download options.';
          } catch { mediaStatus.textContent = 'Could not open download options.'; }
          finally { review.disabled = false; }
        };
        actions.append(review);
      }
      row.append(title, actions);
      return row;
    });
    const sourceRows = sources.map(source => {
      const row = document.createElement('div'); row.className = 'rescard';
      const label = document.createElement('div'); label.className = 'rtitle';
      const duration = Number.isFinite(source.duration) && source.duration > 0 ? ` · ${Math.floor(source.duration / 60)}:${String(Math.floor(source.duration % 60)).padStart(2, '0')}` : '';
      label.textContent = `${typeof source.title === 'string' && source.title.trim() ? source.title : 'Unnamed media'} · ${new URL(source.url).hostname}${duration}`;
      const address = document.createElement('div'); address.className = 'rmeta'; address.textContent = source.url;
      const actions = document.createElement('div'); actions.className = 'btns';
      const choose = document.createElement('button'); choose.type = 'button'; choose.className = 'pill pri'; choose.textContent = 'Choose source in Syphon';
      choose.addEventListener('click', async () => {
        if (choose.disabled) return;
        choose.disabled = true;
        try {
          const result = await chrome.runtime.sendMessage({ type: 'syphon-page-media-download', tabId: tab.id, expectedPageUrl, url: source.url });
          mediaStatus.textContent = result?.message || 'Could not open source options in Syphon.';
          await refresh();
        } catch { mediaStatus.textContent = 'Could not open source options in Syphon. Try again.'; }
        finally { choose.disabled = false; }
      });
      actions.append(choose); row.append(label, address, actions);
      return row;
    });
    showResults(playerRows, sourceRows);
  } catch (error) { mediaStatus.textContent = error.message || 'Could not find media on this page.'; }
  finally { findingMedia = false; findMedia.disabled = false; }
});

const pageLinks=document.getElementById('page-links');
pageLinks.addEventListener('click',async()=>{
 if(pageLinks.disabled)return;pageLinks.disabled=true;
 try{const [tab]=await chrome.tabs.query({active:true,currentWindow:true});await openPageLinks(chrome,tab);}
 catch(error){mediaStatus.textContent=error.message||'Could not read links on this page.';}
 finally{pageLinks.disabled=false;}
});
