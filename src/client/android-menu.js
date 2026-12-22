"use strict";

const locales = SSMCP_LOCALES;
const token = location.hash.slice(1);
history.replaceState(null, "", "/");
const language = document.querySelector("#language");
const status = document.querySelector("#status");
const logs = document.querySelector("#logs");
const log = document.querySelector("#log");
const message = document.querySelector("#message");
const app = document.querySelector("#app");
const verifierMessage = document.querySelector("#verifier-message");
const appMessage = document.querySelector("#app-message");
const config = document.querySelector("#config");
const editor = document.querySelector("#config-text");
const save = document.querySelector("#save");
const trust = document.querySelector("#trust");
const start = document.querySelector("#start");
const stop = document.querySelector("#stop");
const relays = document.querySelector("#relays");
const relayList = document.querySelector("#relay-list");
const retrying = new Set();
const edit = document.querySelector("#edit");
const editShell = document.querySelector("#edit-shell");
const configHelp = document.querySelector("#config-help");
const shellHelp = document.querySelector("#shell-help");
const shellTitle = document.querySelector("#shell-title");
const cancel = document.querySelector("#cancel");
const reset = document.querySelector("#reset");
const reload = document.querySelector("#refresh");
const approve = document.querySelector("#trust-approve");
const reject = document.querySelector("#trust-reject");
const plugins = document.querySelector("#plugins");
const pluginsRefresh = document.querySelector("#plugins-refresh");
const pluginsRows = document.querySelector("#plugins-rows");
const pluginsMessage = document.querySelector("#plugins-message");
const pluginReview = document.querySelector("#plugin-review");
const presetIds = new Set(["p2mcp", "desktop-commander"]);
let pluginCatalog;
let pluginBusy = false;
let pluginFeedback = "";
const headers = { Authorization: "Bearer " + token };
const preferred = (navigator.languages || [navigator.language])
  .find(tag => /^(zh|en)([-_]|$)/i.test(tag));
language.value = /^zh/i.test(preferred || "") ? "zh-CN" : "en";

let view;
let messageKey;
let messageDetail;
let startFeedback;
let verifier = null;
let appFeedback = { key: "app_hint" };
let savedConfig;
let editing;
let disconnected = false;
let expired = false;
let refreshTask;
let requestedLog = false;
let poll;
let retryDelay = 1500;
let busy = false;

function text(key) {
  return locales[language.value][key];
}

// Avoid replacing live regions or reapplying reflected attributes on every poll.
function sync(node, property, value) {
  if (node[property] !== value) node[property] = value;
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
  sync(relays, "hidden", !rows.size);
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

function updateSave() {
  sync(save, "disabled", !view || disconnected || busy || config.hidden || editor.value === savedConfig);
}

function translate() {
  document.documentElement.lang = language.value;
  for (const item of document.querySelectorAll("[data-i18n]")) {
    item.textContent = text(item.dataset.i18n);
  }
  render();
}

function readVerifier(response) {
  if (appFeedback.key === "app_feed_old") appFeedback = { key: "app_hint" };
  const state = response.headers?.get("x-ssmcp-verifier");
  verifier = ["missing", "old", "unknown", "ready"].includes(state) ? state : null;
}

function renderApp() {
  const { key, version } = appFeedback;
  const warn = verifier && verifier !== "ready" && !["app_pending", "app_feed_old"].includes(key);
  sync(verifierMessage, "hidden", !warn);
  sync(verifierMessage, "textContent", warn ? text("verifier_" + verifier) : "");
  sync(app, "disabled", !view || disconnected || expired || key === "app_pending");
  sync(appMessage, "textContent", text(key).replace("{version}", () => version ? " " + version : ""));
}

function render() {
  renderApp();
  renderPlugins();
  const count = renderRelays();
  const feedback = view?.start;
  const redundant = count && ["start_pending", "start_success", "trust_required"].includes(feedback?.key);
  sync(message, "textContent", describe(messageKey ? { key: messageKey, detail: messageDetail }
    : startFeedback || (redundant ? null : feedback)));
  sync(status.dataset, "state", disconnected ? "failed" : view?.state || "");
  const display = disconnected ? text(expired ? "menu_disconnected" : "menu_reconnecting")
    : !view ? text("loading")
    : count || text("menu_" + view.state) || text("status_" + view.state) || view.description;
  sync(status, "textContent", display.replace("{server}", () => view?.server || ""));

  if (logs.open && requestedLog) {
    const content = view?.log || text(view?.logError ? "log_unreadable" : "no_log");
    if (log.textContent !== content) {
      const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 32;
      log.textContent = content;
      if (atEnd) log.scrollTop = log.scrollHeight;
    }
  }

  const disabled = !view || disconnected || busy;
  const startPending = feedback?.key === "start_pending";
  sync(start, "disabled", disabled || startPending);
  sync(stop, "disabled", disabled);
  for (const button of [edit, editShell]) {
    sync(button, "disabled", disabled);
    sync(button, "hidden", !config.hidden);
  }
  sync(cancel, "disabled", busy);
  sync(stop, "hidden", view?.state === "stopped" && !startPending);
  sync(start, "hidden", !!count && (startPending || view?.state === "connected"));
  sync(start, "textContent", text(startPending ? "checking" : !view || stop.hidden ? "start" : "check_login"));
  sync(reset, "disabled", disabled || startPending);
  sync(reload, "disabled", expired);
  updateSave();
  sync(editor, "readOnly", busy);
  const peer = view?.trust;
  sync(trust, "hidden", !peer);
  const target = document.querySelector("#trust-target");
  sync(target, "textContent", peer?.target || "");
  sync(target, "hidden", !peer?.target);
  sync(document.querySelector("#trust-server"), "textContent", peer ? "https://" + peer.authority : "");
  sync(document.querySelector("#trust-fingerprint"), "textContent", peer?.fingerprint || "");
  sync(document.querySelector("#trust-purpose"), "textContent", peer?.purpose || "");
  sync(approve, "disabled", disabled || !peer);
  sync(reject, "disabled", disabled || !peer);
}

function renderPlugins() {
  const unavailable = !view || disconnected || busy || pluginBusy || view?.start?.key === "start_pending";
  sync(pluginsRefresh, "disabled", unavailable);
  sync(pluginsMessage, "textContent", pluginFeedback ? text(pluginFeedback) : "");
  // Avoid rebuilding the selected buttons on every status poll.
  const key = JSON.stringify([language.value, unavailable, pluginCatalog, pluginBusy]);
  if (pluginsRows.renderKey === key) return;
  pluginsRows.renderKey = key;
  pluginsRows.replaceChildren();
  if (!pluginCatalog) return;
  const installed = new Map((pluginCatalog.installed || []).map(item => [item.id, item]));
  const registry = new Map((pluginCatalog.registry || []).map(item => [item.id, item]));
  for (const id of new Set([...registry.keys(), ...installed.keys()])) {
    const item = installed.get(id), preset = registry.get(id);
    const row = element(pluginsRows, "div", "relay");
    element(row, "h2", "", (item || preset).name + " · " + id);
    element(row, "p", "detail", text(item ? item.enabled ? "plugin_enabled" : "plugin_disabled" : "plugin_available"));
    if (preset?.description) element(row, "p", "detail", preset.description);
    if (!presetIds.has(id) || !preset) {
      element(row, "p", "detail", text("plugin_cli_only"));
      continue;
    }
    const actions = element(row, "div", "choices");
    for (const action of item ? ["inspect", "inspect_registry", item.enabled ? "disable" : "enable", "update", "remove"]
      : ["inspect_registry", "install"]) {
      const button = element(actions, "button", "secondary", text("plugin_" + action));
      button.disabled = unavailable;
      button.onclick = () => managePlugin(id, action);
    }
  }
}

async function readPluginCatalog() {
  const response = await fetch("/plugins", { headers, cache: "no-store" });
  if (!response.ok) throw new Error("plugin_failure");
  pluginCatalog = await response.json();
}

async function loadPlugins() {
  if (pluginBusy || busy || disconnected || !view) return;
  pluginBusy = true;
  pluginFeedback = "";
  renderPlugins();
  try { await readPluginCatalog(); }
  catch { pluginFeedback = "plugin_failure"; }
  finally { pluginBusy = false; renderPlugins(); }
}

async function pluginRequest(id, action, reviewed) {
  const response = await fetch("/plugins", {
    method: "POST", headers: { ...headers, "Content-Type": "application/json" },
    body: JSON.stringify({ id, action, reviewed }),
  });
  const value = await response.json().catch(() => null);
  if (!response.ok || !value) throw new Error(value?.key || "plugin_failure");
  return value;
}

async function managePlugin(id, action) {
  if (!presetIds.has(id) || pluginBusy || busy || disconnected || !view) return;
  if (!config.hidden && editor.value !== savedConfig) {
    pluginFeedback = "start_save_required";
    renderPlugins();
    return;
  }
  pluginBusy = true;
  pluginFeedback = "";
  pluginReview.hidden = true;
  renderPlugins();
  try {
    const inspection = ["inspect", "inspect_registry"].includes(action);
    const reviewAction = action === "enable" || action === "inspect" ? "inspect" : "inspect_registry";
    let reviewed;
    if (inspection || ["install", "enable", "update"].includes(action)) {
      reviewed = await pluginRequest(id, reviewAction);
      if (reviewed.id !== id || typeof reviewed.config !== "string") throw new Error("plugin_failure");
      pluginReview.textContent = reviewed.name + " · " + reviewed.version + "\n\n" + reviewed.config;
      pluginReview.hidden = false;
    }
    if (!inspection) {
      const reviewText = reviewed ? "\n\n" + pluginReview.textContent : "";
      if (!window.confirm(text("plugin_" + action) + " " + id + "?\n" + text("plugins_warning") + reviewText)) return;
      await pluginRequest(id, action, reviewed);
      pluginFeedback = "plugin_config_changed";
      await readPluginCatalog();
    }
  } catch (error) {
    pluginFeedback = ["plugin_review_stale", "config_busy"].includes(error.message) ? error.message : "plugin_failure";
  } finally {
    pluginBusy = false;
    renderPlugins();
  }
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
  requestedLog = logs.open;
  refreshTask = (async () => {
    const controller = new AbortController();
    const deadline = setTimeout(() => controller.abort(), 5000);
    try {
      const path = requestedLog ? "/status" : "/status?log=0";
      const response = await fetch(path, { headers, cache: "no-store", signal: controller.signal });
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
    if (!expired && !document.hidden) poll = setTimeout(refresh, retryDelay);
  });
  return refreshTask;
}

// Keep app installation independent from publisher controls and status polling.
async function installOrCheckApp() {
  if (app.disabled) return;
  appFeedback = { key: "app_pending" };
  renderApp();
  try {
    const response = await fetch("/app", { method: "POST", headers });
    const { key, version, installed } = await response.json();
    const failure = ["app_check_failed", "app_install_failed", "app_feed_old", "app_busy"].includes(key);
    const success = response.ok && ["app_current", "app_available", "app_installed"].includes(key);
    if (success && verifier && Number.isInteger(installed)) {
      verifier = installed < 19 ? "old" : key === "app_installed" ? "setup" : "ready";
    }
    appFeedback = failure || success ? { key, version } : { key: "app_unknown" };
  } catch {
    appFeedback = { key: "app_unknown" };
  } finally {
    renderApp();
  }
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

async function editConfig(file) {
  if (!config.hidden || busy || disconnected) return;
  busy = true;
  messageKey = null;
  messageDetail = "";
  render();
  try {
    const response = await fetch("/" + file, { headers, cache: "no-store" });
    if (!response.ok) throw new Error();
    editor.value = savedConfig = await response.text();
    if (file === "shell") readVerifier(response);
    editing = file;
    configHelp.hidden = file !== "config";
    shellHelp.hidden = file !== "shell";
    config.hidden = false;
  } catch {
    messageKey = file + "_open_failure";
  } finally {
    busy = false;
    render();
    if (!config.hidden) {
      const focus = file === "shell" ? (verifierMessage.hidden ? shellTitle : app) : editor;
      focus.focus();
    }
  }
}

async function saveConfig() {
  if (save.disabled) return;
  busy = true;
  messageDetail = "";
  render();
  try {
    const response = await fetch("/" + editing, {
      method: "PUT", headers: { ...headers, "Content-Type": "text/plain; charset=utf-8" }, body: editor.value,
    });
    messageKey = response.ok ? editing + "_saved" : response.status === 409 ? "config_busy" : "config_save_failure";
    if (response.ok) {
      editor.value = savedConfig = await response.text();
      if (editing === "shell") readVerifier(response);
      startFeedback = null;
      config.hidden = true;
      await refresh();
      if (editing === "shell" && !verifierMessage.hidden) app.focus();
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
  if (document.hidden) clearTimeout(poll);
  else return refresh();
};
logs.ontoggle = async () => {
  if (!logs.open || document.hidden) return;
  // A pending compact response cannot populate newly expanded logs.
  if (refreshTask && !requestedLog) await refreshTask;
  if (logs.open && !document.hidden) await refresh();
};
plugins.ontoggle = () => plugins.open && loadPlugins();
pluginsRefresh.onclick = loadPlugins;
language.onchange = translate;
editor.oninput = updateSave;
cancel.onclick = () => {
  if (editor.value !== savedConfig && !window.confirm(text("discard_confirm"))) return;
  editor.value = savedConfig;
  config.hidden = true;
  messageKey = null;
  startFeedback = null;
  render();
  (editing === "shell" ? editShell : edit).focus();
};
save.onclick = saveConfig;
edit.onclick = () => editConfig("config");
editShell.onclick = () => editConfig("shell");
app.onclick = installOrCheckApp;
start.onclick = startPublisher;
stop.onclick = () => control("stop");
reload.onclick = refresh;
approve.onclick = () => decideTrust(true);
reject.onclick = () => decideTrust(false);
reset.onclick = () => {
  if (window.confirm(text("reset_confirm"))) return control("reset");
};
translate();
if (!document.hidden) refresh();
