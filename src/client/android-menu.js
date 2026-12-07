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

function render() {
  document.documentElement.lang = language.value;
  for (const item of document.querySelectorAll("[data-i18n]")) {
    item.textContent = text(item.dataset.i18n);
  }
  message.textContent = describe(messageKey ? { key: messageKey, detail: messageDetail }
    : startFeedback || view?.start);
  status.dataset.state = disconnected ? "failed" : view?.state || "";
  if (disconnected) {
    status.textContent = text(expired ? "menu_disconnected" : "menu_reconnecting");
  } else if (view) {
    const display = text("status_" + view.state) || view.description;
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
  for (const button of buttons) button.disabled = !view || disconnected || busy || startPending;
  document.querySelector("#refresh").disabled = expired;
  save.disabled ||= config.hidden || editor.value === savedConfig;
  editor.readOnly = busy || startPending;
  const peer = view?.trust;
  trust.hidden = !peer;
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
    editor.focus();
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
  let accepted = false;
  render();
  try {
    const response = await fetch("/trust/" + (approve ? "approve" : "reject"), {
      method: "POST",
      headers: { ...headers, "Content-Type": "application/json" },
      body: JSON.stringify({ challenge: peer.challenge, authority: peer.authority, fingerprint: peer.fingerprint }),
    });
    accepted = response.ok;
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
  if (accepted && approve) await startPublisher();
}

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
