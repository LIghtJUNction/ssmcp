"use strict";

const locales = SSMCP_LOCALES;
const token = location.hash.slice(1);
history.replaceState(null, "", "/");
const language = document.querySelector("#language");
const status = document.querySelector("#status");
const log = document.querySelector("#log");
const message = document.querySelector("#message");
const config = document.querySelector("#config");
const editor = document.querySelector("#config-text");
const save = document.querySelector("#save");
const trust = document.querySelector("#trust");
const start = document.querySelector("#start");
const stop = document.querySelector("#stop");
const relays = document.querySelector("#relays");
const relayList = document.querySelector("#relay-list");
const retrying = new Set();
const buttons = Array.from(document.querySelectorAll("button"));
const headers = { Authorization: "Bearer " + token };
const preferred = (navigator.languages || [navigator.language])
  .find(tag => /^(zh|en)([-_]|$)/i.test(tag));
language.value = /^zh/i.test(preferred || "") ? "zh-CN" : "en";

let view;
let messageKey;
let messageDetail;
let startFeedback;
let savedConfig;
let disconnected = false;
let expired = false;
let refreshTask;
let poll;
let retryDelay = 1500;
let busy = false;

function text(key) {
  return locales[language.value][key];
}

function element(parent, tag, name, content) {
  const node = document.createElement(tag);
  node.className = name;
  if (content) node.textContent = content;
  parent.append(node);
  return node;
}

function loginUrl(url) {
  try {
    const uri = new URL(url);
    if (uri.protocol === "https:" && !uri.username && !uri.password) return uri;
  } catch { /* A malformed login link must not interrupt status polling. */ }
}

function retryButton(row, target, label, pending) {
  const retry = element(row, "button", "flat", text(label));
  retry.disabled = pending || busy;
  retry.onclick = () => retryRelay(target);
}

function showPrompt(row, target, prompt, uri) {
  const until = new Date(prompt.expires_at * 1000).toLocaleTimeString(language.value, { hour: "2-digit", minute: "2-digit" });
  const key = prompt.code ? "device_code" : "browser_login";
  const hint = element(row, "div", "line hint");
  element(hint, "span", "", text(key).replace("{time}", until));
  retryButton(hint, target, prompt.code ? "new_code" : "new_login", false);
  if (prompt.code) {
    const line = element(row, "div", "line");
    element(line, "code", "device-code", prompt.code);
    const copy = element(line, "button", "flat copy", text("copy_code"));
    copy.onclick = async () => {
      try {
        await navigator.clipboard.writeText(prompt.code);
        copy.textContent = text("copied");
      } catch {
        copy.textContent = text("copy_manually");
      }
    };
  }
  const actions = element(row, "div", "choices");
  const link = element(actions, "a", "sign-in", text("open_login").replace("{host}", () => uri.host));
  link.href = uri.href;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
}

// Keep tunnel health distinct from the menu's sign-in state. Opening Action
// again gives connection counts even when this menu has no active logins.
function renderRelays() {
  const connections = view?.connections || [];
  const online = new Set(connections.filter(item => item.connected).map(item => item.target));
  const rows = new Map((view?.relays || []).map(item => [item.target, item]));
  for (const item of connections) {
    if (!rows.has(item.target)) rows.set(item.target, { target: item.target, state: "connecting" });
  }
  if (disconnected) rows.clear();
  relays.hidden = !rows.size;
  let index = 0;
  for (const [target, item] of rows) {
    const state = online.has(target) ? "connected" : item.state;
    const prompt = state === "authorizing" && item.prompt;
    const pending = retrying.has(target);
    const expiredPrompt = prompt && !(prompt.expires_at > Date.now() / 1000);
    // Preserve selection and keyboard focus across the regular status poll.
    const key = JSON.stringify([language.value, item, state, expiredPrompt, pending, busy]);
    let row = relayList.children[index++];
    if (row && row.renderKey === key) continue;
    if (!row) row = element(relayList, "div", "relay");
    row.renderKey = key;
    row.replaceChildren();
    const line = element(row, "div", "line");
    const name = element(line, "span", "relay-name");
    for (const label of target.match(/[^.@]+[.@]?|[.@]/g) || []) element(name, "bdi", "", label);
    element(line, "span", "relay-state", text("relay_" + state)).dataset.state = state;
    if (state === "failed" && item.detail) element(row, "p", "detail", item.detail);
    if (prompt && !pending) {
      const uri = loginUrl(prompt.url);
      if (!expiredPrompt && uri) {
        showPrompt(row, target, prompt, uri);
        continue;
      }
      element(row, "p", "detail", text(expiredPrompt ? "login_expired" : "invalid_login"));
    }
    if (state === "failed" || prompt) retryButton(row, target, "retry", pending);
  }
  while (relayList.children.length > index) relayList.lastElementChild.remove();
  return rows.size ? text("online_count").replace("{online}", online.size).replace("{total}", rows.size) : "";
}

function render() {
  document.documentElement.lang = language.value;
  for (const item of document.querySelectorAll("[data-i18n]")) {
    item.textContent = text(item.dataset.i18n);
  }
  const count = renderRelays();
  const feedback = view?.start;
  const redundant = count && ["start_pending", "start_success", "trust_required"].includes(feedback?.key);
  message.textContent = describe(messageKey ? { key: messageKey, detail: messageDetail }
    : startFeedback || (redundant ? null : feedback));
  status.dataset.state = disconnected ? "failed" : view?.state || "";
  if (disconnected) {
    status.textContent = text(expired ? "menu_disconnected" : "menu_reconnecting");
  } else if (view) {
    const display = count || text("menu_" + view.state) || text("status_" + view.state) || view.description;
    status.textContent = display.replace("{server}", () => view.server || "");
  } else {
    status.textContent = text("loading");
  }

  const content = view?.log || text(view?.logError ? "log_unreadable" : "no_log");
  if (log.textContent !== content) {
    const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 32;
    log.textContent = content;
    if (atEnd) log.scrollTop = log.scrollHeight;
  }
  const startPending = view?.start?.key === "start_pending";
  for (const button of buttons) button.disabled = !view || disconnected || busy;
  start.disabled ||= startPending;
  stop.hidden = view?.state === "stopped" && !startPending;
  start.hidden = !!count && (startPending || view?.state === "connected");
  start.textContent = text(startPending ? "checking" : !view || stop.hidden ? "start" : "check_login");
  document.querySelector("#reset").disabled ||= startPending;
  document.querySelector("#refresh").disabled = expired;
  save.disabled ||= config.hidden || editor.value === savedConfig;
  editor.readOnly = busy;
  const peer = view?.trust;
  trust.hidden = !peer;
  document.querySelector("#trust-target").textContent = peer?.target || "";
  document.querySelector("#trust-target").hidden = !peer?.target;
  document.querySelector("#trust-server").textContent = peer ? "https://" + peer.authority : "";
  document.querySelector("#trust-fingerprint").textContent = peer?.fingerprint || "";
  document.querySelector("#trust-purpose").textContent = peer?.purpose || "";
  document.querySelector("#trust-approve").disabled ||= !peer;
  document.querySelector("#trust-reject").disabled ||= !peer;
}

function describe(feedback) {
  if (!feedback?.key) return "";
  const label = text(feedback.key);
  return feedback.detail ? label + "\n" + feedback.detail : label;
}

function refresh() {
  if (expired) return Promise.resolve();
  if (refreshTask) return refreshTask;
  clearTimeout(poll);
  refreshTask = (async () => {
    const controller = new AbortController();
    const deadline = setTimeout(() => controller.abort(), 5000);
    try {
      const response = await fetch("/status", { headers, cache: "no-store", signal: controller.signal });
      if (response.status === 401 || response.status === 403) expired = true;
      if (!response.ok) throw new Error();
      view = await response.json();
      disconnected = false;
      retryDelay = 1500;
    } catch {
      disconnected = true;
      retryDelay = Math.min(retryDelay * 2, 15000);
    } finally {
      clearTimeout(deadline);
    }
  })().finally(() => {
    refreshTask = null;
    render();
    if (!expired) poll = setTimeout(refresh, retryDelay);
  });
  return refreshTask;
}

async function control(action) {
  if (busy || disconnected) return;
  busy = true;
  messageDetail = "";
  messageKey = action + "_pending";
  render();
  try {
    const response = await fetch("/" + action, { method: "POST", headers });
    messageKey = action + (response.ok ? "_success" : "_failure");
    if (action === "reset" && response.ok) {
      config.hidden = true;
      savedConfig = undefined;
      startFeedback = null;
    }
  } catch {
    messageKey = "module_disconnected";
  } finally {
    busy = false;
    await refresh();
  }
}

async function editConfig() {
  if (!config.hidden) {
    if (editor.value === savedConfig) config.hidden = true;
    else editor.focus();
    return;
  }
  busy = true;
  messageKey = null;
  messageDetail = "";
  render();
  try {
    const response = await fetch("/config", { headers, cache: "no-store" });
    if (!response.ok) throw new Error();
    editor.value = savedConfig = await response.text();
    config.hidden = false;
    editor.focus();
  } catch {
    messageKey = "config_open_failure";
  } finally {
    busy = false;
    render();
  }
}

async function saveConfig() {
  busy = true;
  messageDetail = "";
  render();
  try {
    const response = await fetch("/config", {
      method: "PUT", headers: { ...headers, "Content-Type": "text/plain; charset=utf-8" }, body: editor.value,
    });
    messageKey = response.ok ? "config_saved" : response.status === 409 ? "config_busy" : "config_save_failure";
    if (response.ok) {
      editor.value = savedConfig = await response.text();
      startFeedback = null;
      config.hidden = true;
      await refresh();
    } else {
      messageDetail = (await response.json().catch(() => null))?.detail;
    }
  } catch {
    messageKey = "module_disconnected";
  } finally {
    busy = false;
    render();
  }
}

async function startPublisher() {
  messageKey = null;
  if (!config.hidden && editor.value !== savedConfig) {
    startFeedback = { key: "start_save_required" };
    render();
    return;
  }
  busy = true;
  startFeedback = null;
  render();
  try {
    const response = await fetch("/start", { method: "POST", headers });
    if (!response.ok) {
      startFeedback = await response.json().catch(() => ({ key: "start_failure" }));
    }
  } catch {
    startFeedback = { key: "module_disconnected" };
  } finally {
    await refresh();
    busy = false;
    render();
  }
}

async function retryRelay(target) {
  if (busy || disconnected || retrying.has(target)) return;
  if (!config.hidden && editor.value !== savedConfig) {
    messageKey = "start_save_required";
    messageDetail = "";
    render();
    return;
  }
  retrying.add(target);
  messageKey = null;
  messageDetail = "";
  render();
  try {
    const response = await fetch("/retry", {
      method: "POST", headers: { ...headers, "Content-Type": "application/json" },
      body: JSON.stringify({ target }),
    });
    if (!response.ok) {
      const feedback = await response.json().catch(() => ({ key: "start_failure" }));
      messageKey = feedback.key;
      messageDetail = feedback.detail;
    }
  } catch {
    messageKey = "module_disconnected";
  } finally {
    await refresh();
    retrying.delete(target);
    render();
  }
}

async function decideTrust(approve) {
  const peer = view?.trust;
  if (!peer || busy || disconnected) return;
  if (!config.hidden && editor.value !== savedConfig) {
    messageKey = "start_save_required";
    messageDetail = "";
    render();
    return;
  }
  if (approve && !window.confirm(text("trust_confirm")
    .replace("{server}", () => peer.authority)
    .replace("{fingerprint}", () => peer.fingerprint))) return;
  busy = true;
  messageKey = null;
  messageDetail = "";
  render();
  try {
    const response = await fetch("/trust/" + (approve ? "approve" : "reject"), {
      method: "POST",
      headers: { ...headers, "Content-Type": "application/json" },
      body: JSON.stringify({ challenge: peer.challenge, authority: peer.authority, fingerprint: peer.fingerprint }),
    });
    if (!response.ok) {
      const feedback = await response.json().catch(() => ({ key: "trust_failure" }));
      messageKey = feedback.key;
      messageDetail = feedback.detail;
    }
  } catch {
    messageKey = "module_disconnected";
  } finally {
    busy = false;
    await refresh();
  }
}

document.onvisibilitychange = () => {
  if (!document.hidden) refresh();
};
language.onchange = render;
editor.oninput = render;
save.onclick = saveConfig;
document.querySelector("#edit").onclick = editConfig;
document.querySelector("#start").onclick = startPublisher;
document.querySelector("#stop").onclick = () => control("stop");
document.querySelector("#refresh").onclick = refresh;
document.querySelector("#trust-approve").onclick = () => decideTrust(true);
document.querySelector("#trust-reject").onclick = () => decideTrust(false);
document.querySelector("#reset").onclick = () => {
  if (window.confirm(text("reset_confirm"))) return control("reset");
};
render();
refresh();
