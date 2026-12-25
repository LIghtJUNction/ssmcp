"use strict";

const locales = SSMCP_LOCALES;
const token = location.hash.slice(1);
history.replaceState(null, "", "/");
const language = document.querySelector("#language");
const theme = document.querySelector("#theme");
const preferencesMessage = document.querySelector("#preferences-message");
const status = document.querySelector("#status");
const logs = document.querySelector("#logs");
const log = document.querySelector("#log");
const logFilter = document.querySelector("#log-filter");
const logCopy = document.querySelector("#log-copy");
const message = document.querySelector("#message");
const app = document.querySelector("#app");
const verifierMessage = document.querySelector("#verifier-message");
const appMessage = document.querySelector("#app-message");
const config = document.querySelector("#config");
const configHome = document.querySelector("#config-home");
const runtimeControls = document.querySelector("#runtime-controls");
const runtimeEditorHome = document.querySelector("#runtime-editor-home");
const shellResult = document.querySelector("#shell-result");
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
const pluginsSearch = document.querySelector("#plugins-search");
const pluginsSearchEmpty = document.querySelector("#plugins-search-empty");
const pluginsMessage = document.querySelector("#plugins-message");
const pluginReview = document.querySelector("#plugin-review");
const pluginReviewWrap = document.querySelector("#plugin-review-wrap");
const pluginReviewClose = document.querySelector("#plugin-review-close");
const pluginsSummary = document.querySelector("#plugins-summary");
const pluginsFilters = document.querySelector("#plugins-filters");
const homePlugins = document.querySelector("#home-plugins");
const configFilename = document.querySelector("#config-filename");
const configDirtyBadge = document.querySelector("#config-dirty-badge");
const configStats = document.querySelector("#config-stats");
const configRevert = document.querySelector("#config-revert");
const pageTitle = document.querySelector("#page-title");
const statusCard = document.querySelector("#status-card");
const relaySection = document.querySelector("#relay-section");
const connectionsPage = document.querySelector("#connections-page");
const settingsPage = document.querySelector("#settings-page");
const appSection = document.querySelector("#app-section");
const appAlertSlot = document.querySelector("#app-alert-slot");
const appSettingsSlot = document.querySelector("#app-settings-slot");
const homeManagement = document.querySelector("#home-management");
const homeConfig = document.querySelector("#home-config");
const connectionsConfig = document.querySelector("#connections-config");
const serviceState = document.querySelector("#service-state");
let appLocation;

const navigationMessage = document.querySelector("#navigation-message");
const pluginGlobalMessage = document.querySelector("#plugin-global-message");
const pages = ["home", "relays", "plugins", "settings"];
let currentPage = "home";
let navigationBlocked = false;

const presetIds = new Set(["p2mcp", "desktop-commander"]);
let pluginCatalog;
let pluginBusy = false;
let pluginFeedback = "";
const pluginFingerprints = new Map();
let pluginEditor;
let pluginPortDraft = "";
let pluginFilter = "all";
let rawLogText = "";
const headers = { Authorization: "Bearer " + token };
const preferenceKey = "ssmcp-menu-ui-v1";
const languageOptions = ["auto", "zh-CN", "en"];
const themeOptions = ["system", "light", "dark"];
const validPrefs = value => value && languageOptions.includes(value.language) && themeOptions.includes(value.theme);
let prefs = {language: "auto", theme: "system"};
try {
  const local = JSON.parse(window.localStorage.getItem(preferenceKey));
  if (validPrefs(local)) prefs = local;
} catch { /* Disabled storage and ephemeral menu origins are normal. */ }
language.value = prefs.language;
theme.value = prefs.theme;
let prefsLoaded = false;
let prefsTouched = false;
let prefsPending = false;
let prefsSaving = false;
let prefsRevision = 0;
let prefsRetryAt = 0;
let prefsError = false;
let scheme;
try { scheme = window.matchMedia?.("(prefers-color-scheme: dark)"); }
catch { /* CSS can still follow the system without matchMedia. */ }

function locale() {
  if (language.value === "zh-CN" || language.value === "en") return language.value;
  const candidates = Array.isArray(navigator.languages) ? [...navigator.languages, navigator.language] : [navigator.language];
  const preferred = candidates.find(tag => typeof tag === "string" && /^(zh|en)([-_]|$)/i.test(tag));
  return /^zh([-_]|$)/i.test(preferred || "") ? "zh-CN" : "en";
}

function applyTheme() {
  const choice = themeOptions.includes(theme.value) ? theme.value : "system";
  document.documentElement.dataset.theme = choice === "system"
    ? scheme ? (scheme.matches ? "dark" : "light") : "system"
    : choice;
}

function rememberBrowserPrefs(value) {
  try { window.localStorage.setItem(preferenceKey, JSON.stringify(value)); }
  catch { /* The authenticated device preference remains the durable copy. */ }
}

function readDevicePrefs(value) {
  if (prefsLoaded) return;
  prefsLoaded = true;
  if (!prefsTouched && validPrefs(value)) {
    language.value = value.language;
    theme.value = value.theme;
    rememberBrowserPrefs(value);
    function syncPluginFilters() {
  if (!pluginsFilters) return;
  for (const btn of (pluginsFilters.querySelectorAll?.(".filter-pill") || [])) {
    btn.setAttribute("aria-pressed", String(btn.dataset.filter === pluginFilter));
  }
}
if (pluginsFilters) {
  for (const btn of (pluginsFilters.querySelectorAll?.(".filter-pill") || [])) {
    btn.onclick = () => {
      pluginFilter = btn.dataset.filter || "all";
      syncPluginFilters();
      renderPlugins();
    };
  }
}
if (pluginReviewClose) {
  pluginReviewClose.onclick = () => {
    pluginReview.hidden = true;
    if (pluginReviewWrap) pluginReviewWrap.hidden = true;
  };
}
if (homePlugins) {
  homePlugins.onclick = () => {
    if (typeof showPage === "function") showPage("plugins");
    else document.querySelector("#nav-plugins")?.click();
  };
}
if (configRevert) {
  configRevert.onclick = () => {
    if (configRevert.disabled || savedConfig === undefined) return;
    editor.value = savedConfig;
    updateSave();
    editor.focus();
  };
}
applyTheme();
    translate();
  }
}

async function persistPrefs() {
  if (!prefsPending || prefsSaving || !view || disconnected || expired || Date.now() < prefsRetryAt) return;
  prefsSaving = true;
  const revision = prefsRevision;
  const value = {language: language.value, theme: theme.value};
  try {
    const response = await fetch("/ui-preferences", {
      method: "PUT", headers: {...headers, "Content-Type": "application/json"},
      body: JSON.stringify(value),
    });
    if (!response.ok) throw new Error();
    prefsError = false;
    if (revision === prefsRevision) prefsPending = false;
  } catch {
    prefsRetryAt = Date.now() + 5000;
    prefsError = true;
  } finally {
    prefsSaving = false;
    sync(preferencesMessage, "textContent", prefsError ? text("preferences_not_saved") : "");
    if (prefsPending && !prefsError) void persistPrefs();
  }
}

function changePreferences() {
  if (!languageOptions.includes(language.value)) language.value = "auto";
  if (!themeOptions.includes(theme.value)) theme.value = "system";
  prefsTouched = true;
  prefsPending = true;
  prefsRevision++;
  rememberBrowserPrefs({language: language.value, theme: theme.value});
  applyTheme();
  translate();
  // only explicit user changes are written; auto-detection is presentation-only.
  return persistPrefs();
}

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
  return locales[locale()][key];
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

function loginChoices(row, target, item, pending) {
  const options = element(row, "div", "choices login-options");
  const modes = item.login_modes || {};
  for (const [mode, capability, label] of [
    ["device-code", "device_code", "login_device_code"],
    ["mobile", "mobile", "login_mobile"],
    ["oauth", "oauth", "login_oauth"]
  ]) {
    const button = element(options, "button", "flat", text(label));
    const available = modes[capability] === true;
    button.disabled = pending || busy || !available;
    button.setAttribute("aria-pressed", String(item.login_mode === mode));
    button.title = available ? text(label) : text(mode === "mobile" ? "login_mobile_unavailable" : "login_mode_unavailable");
    button.onclick = () => { if (!button.disabled) return retryRelay(target, mode); };
  }
  if (!modes.mobile) element(row, "p", "detail", text("login_mobile_unavailable"));
}

function showPrompt(row, target, prompt, uri, mode) {
  const until = new Date(prompt.expires_at * 1000).toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" });
  const key = mode === "mobile" ? "mobile_login" : prompt.code ? "device_code" : "browser_login";
  const hint = element(row, "div", "line hint");
  element(hint, "span", "", text(key).replace("{time}", until));
  retryButton(hint, target, prompt.code ? "new_code" : "new_login", false);
  if (mode === "mobile") element(row, "p", "detail", text("login_mobile_pending"));
  if (!prompt.code) element(row, "p", "detail", text("login_oauth_local"));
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
    const key = JSON.stringify([locale(), item, state, expiredPrompt, pending, busy]);
    let row = relayList.children[index++];
    if (row && row.renderKey === key) continue;
    if (!row) row = element(relayList, "div", "relay");
    row.renderKey = key;
    row.replaceChildren();
    const line = element(row, "div", "line");
    element(line, "span", "relay-glyph").setAttribute("aria-hidden", "true");
    const name = element(line, "span", "relay-name");
    const separator = target.lastIndexOf("@");
    const parts = separator > 0 ? [["relay-account", target.slice(0, separator)], ["relay-host", target.slice(separator)]] : [["relay-account", target]];
    for (const [style, value] of parts) {
      const part = element(name, "span", style);
      for (const label of value.match(/[^.@]+[.@]?|[.@]/g) || []) element(part, "bdi", "", label);
    }
    element(line, "span", "relay-state", text("relay_" + state)).dataset.state = state;
    if (state === "failed" && item.detail) element(row, "p", "detail", item.detail);
    if (state === "authorizing" || state === "failed") loginChoices(row, target, item, pending);
    if (prompt && !pending) {
      const uri = loginUrl(prompt.url);
      if (!expiredPrompt && uri) {
        showPrompt(row, target, prompt, uri, item.login_mode);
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
  const dirty = editor.value !== savedConfig;
  const blocked = !view || disconnected || busy || config.hidden;
  sync(save, "disabled", blocked || !dirty);
  if (configRevert) sync(configRevert, "disabled", blocked || !dirty);
  if (configDirtyBadge) {
    configDirtyBadge.dataset.dirty = String(dirty);
    sync(configDirtyBadge, "textContent", text(dirty ? "config_unsaved" : "config_synced"));
  }
  if (configStats) {
    const val = editor.value || "";
    const lines = val ? val.split("\n").length : 0;
    sync(configStats, "textContent", text("config_stats").replace("{lines}", String(lines)).replace("{chars}", String(val.length)));
  }
}

function translate() {
  document.documentElement.lang = locale();
  pluginsSearch.placeholder = text("plugins_search");
  for (const item of document.querySelectorAll("[data-i18n]")) {
    item.textContent = text(item.dataset.i18n);
  }
  if (logFilter) {
    const label = text("log_filter_placeholder");
    logFilter.placeholder = label;
    logFilter.setAttribute("aria-label", label);
  }
  sync(preferencesMessage, "textContent", prefsError ? text("preferences_not_saved") : "");
  render();
}

function readVerifier(response) {
  if (appFeedback.key === "app_feed_old") appFeedback = { key: "app_hint" };
  const state = response.headers?.get("x-ssmcp-verifier");
  verifier = ["missing", "old", "unknown", "ready"].includes(state) ? state : null;
}

// Existing actionable relay/approval states remain visible while on other pages.
// Navigation changes only the presentation; the session fragment, editors,
// existing handlers and server state remain untouched.
function renderPageVisibility() {
  const relayAttention = (view?.relays || []).some(item =>
    ["authorizing", "failed", "trust"].includes(item.state) || item.prompt);
  const serviceAttention = disconnected || view?.state === "failed" || !!view?.trust;
  const overview = currentPage === "home" || currentPage === "relays";
  document.documentElement.dataset.page = currentPage;
  statusCard.hidden = !overview && !serviceAttention && !relayAttention;
  relaySection.hidden = !overview && !relayAttention;
  homeManagement.hidden = currentPage !== "home";
  connectionsPage.hidden = currentPage !== "relays";
  plugins.hidden = currentPage !== "plugins";
  settingsPage.hidden = currentPage !== "settings";
  const appAttention = ["app_pending", "app_check_failed", "app_install_failed", "app_feed_old", "app_busy", "app_unknown"].includes(appFeedback.key);
  const appTarget = currentPage === "settings" ? appSettingsSlot : appAlertSlot;
  if (appLocation !== appTarget) { appTarget.append(appSection); appLocation = appTarget; }
  appSection.hidden = currentPage !== "settings" && verifierMessage.hidden && !appAttention;
  const label = {home: "SSMCP", relays: text("menu_connections"), plugins: text("plugins_title"), settings: text("menu_settings")};
  sync(pageTitle, "textContent", label[currentPage]);
  for (const page of pages) document.querySelector("#nav-" + page).setAttribute("aria-current", page === currentPage ? "page" : "false");
  if (config.hidden && !busy) navigationBlocked = false;
  navigationMessage.hidden = !navigationBlocked;
  sync(navigationMessage, "textContent", navigationBlocked ? text("menu_finish_edit") : "");
  pluginGlobalMessage.hidden = currentPage === "plugins" || !pluginFeedback || pluginFeedback === "plugin_config_changed";
  sync(pluginGlobalMessage, "textContent", pluginGlobalMessage.hidden ? "" : text(pluginFeedback));
}

function renderApp() {
  const { key, version } = appFeedback;
  const warn = verifier && verifier !== "ready" && !["app_pending", "app_feed_old"].includes(key);
  sync(verifierMessage, "hidden", !warn);
  sync(verifierMessage, "textContent", warn ? text("verifier_" + verifier) : "");
  sync(app, "disabled", !view || disconnected || expired || key === "app_pending");
  sync(appMessage, "textContent", text(key).replace("{version}", () => version ? " " + version : ""));
  renderPageVisibility();
}

function render() {
  renderApp();
  renderPlugins();
  const count = renderRelays();
  const feedback = view?.start;
  const redundant = count && ["start_pending", "start_success", "trust_required"].includes(feedback?.key);
  const shellMessage = editing === "shell" && (messageKey?.startsWith("shell_") ||
    (!config.hidden && messageKey));
  sync(shellResult, "textContent", shellMessage ? describe({key: messageKey, detail: messageDetail}) : "");
  sync(message, "textContent", shellMessage ? "" : describe(messageKey ? { key: messageKey, detail: messageDetail }
    : startFeedback || (redundant ? null : feedback)));
  sync(status.dataset, "state", disconnected ? "failed" : view?.state || "");
  statusCard.dataset.state = status.dataset.state;
  const stateTitle = !disconnected && view?.state === "connected" ? text("menu_service_running") : text("menu_service_label");
  sync(serviceState, "textContent", stateTitle);
  const display = disconnected ? text(expired ? "menu_disconnected" : "menu_reconnecting")
    : !view ? text("loading")
    : count || text("menu_" + view.state) || text("status_" + view.state) || view.description;
  sync(status, "textContent", display.replace("{server}", () => view?.server || ""));

  if (logs.open && requestedLog) {
    const content = view?.log || text(view?.logError ? "log_unreadable" : "no_log");
    rawLogText = content;
    renderFilteredLog();
  }

  const disabled = !view || disconnected || busy;
  const startPending = feedback?.key === "start_pending";
  sync(start, "disabled", disabled || startPending);
  sync(stop, "disabled", disabled);
  for (const button of [edit, editShell]) {
    sync(button, "disabled", disabled);
    sync(button, "hidden", !config.hidden);
  }
  sync(homeConfig, "disabled", disabled || !config.hidden);
  if (homePlugins) sync(homePlugins, "disabled", !config.hidden);
  sync(connectionsConfig, "disabled", disabled || !config.hidden);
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
  renderPageVisibility();
}

function resolvePluginMounts(id, declared, catalog) {
  const prefixes = Array.isArray(catalog?.mount_prefixes) ? catalog.mount_prefixes : [];
  const active = Array.isArray(catalog?.active_mounts) ? catalog.active_mounts : [];
  const rawList = Array.isArray(declared) && declared.length ? declared : ["/" + id];
  const resolved = [];
  for (const m of rawList) {
    const clean = typeof m === "string" && m.startsWith("/") ? m : "/" + id;
    const direct = active.find(a => a === clean || a.endsWith(clean));
    if (direct) {
      resolved.push(direct);
    } else if (prefixes.length) {
      const p = prefixes[0].replace(/\/+$/, "");
      resolved.push(p + clean);
    } else {
      resolved.push(clean);
    }
  }
  return { paths: [...new Set(resolved)], prefix: prefixes[0] || "" };
}

function renderRuntime(runtime) {
  if (!runtime || runtime.kind !== "android-runtime" || runtime.id !== "ssmcp-unix") return;
  const row = element(pluginsRows, "div", "relay runtime-row");
  const top = element(row, "div", "line plugin-heading");
  const heading = element(top, "h2", "", text("runtime_title"));
  element(heading, "span", "plugin-id", text("plugin_kind_runtime") + " · ssmcp-unix");
  top.append(editShell);
  const ksuMeta = element(row, "div", "ksu-meta");
  if (runtime.companion_version) {
    const vc = runtime.companion_version_code ? " (" + runtime.companion_version_code + ")" : "";
    element(ksuMeta, "span", "ksu-chip version", runtime.companion_version + vc);
  } else if (runtime.core_version) {
    element(ksuMeta, "span", "ksu-chip version", runtime.core_version);
  }
  if (runtime.author) {
    element(ksuMeta, "span", "ksu-chip", text("plugin_author") + ": " + runtime.author);
  }
  const activeMounts = Array.isArray(pluginCatalog?.active_mounts) ? pluginCatalog.active_mounts : [];
  const bashMount = activeMounts.find(m => m === "/bash" || m.endsWith("/bash")) || "";
  element(row, "div", "ksu-mount", text("plugin_mount_path") + ": " + (bashMount || text("plugin_mount_shell_missing")));
  if (typeof runtime.description === "string" && runtime.description) {
    element(row, "p", "detail", runtime.description);
  }
  const active = ["bundled", "companion", "both", "unverified", "missing", "incomplete"].includes(runtime.active)
    ? runtime.active : "unverified";
  element(row, "p", "detail lead", text("runtime_active_" + active));
  const addon = ["not_installed", "ready", "disabled", "incompatible", "invalid"].includes(runtime.companion_status)
    ? runtime.companion_status : "invalid";
  if (addon !== "not_installed") element(row, "p", "detail", text("runtime_addon_" + addon));
  row.append(runtimeControls);
  runtimeControls.hidden = false;
  // Keep the security-relevant warning visible; detailed inventory and
  // independent update instructions are available without a wall of text.
  if (runtime.core_helpers_match !== true) {
    element(row, "p", "detail", text("runtime_helpers_unverified"));
  }
  const details = element(row, "details", "inset-note");
  element(details, "summary", "", text("runtime_details"));
  if (addon === "not_installed") element(details, "p", "detail", text("runtime_addon_" + addon));
  if (runtime.core_version) element(details, "p", "detail", text("runtime_core_version").replace("{version}", () => runtime.core_version));
  if (runtime.companion_version) element(details, "p", "detail", text("runtime_addon_version").replace("{version}", () => runtime.companion_version));
  element(details, "p", "detail", text("runtime_tools"));
  if (runtime.core_helpers_match === true) {
    element(details, "p", "detail", text("runtime_helpers_verified"));
  }
  element(details, "p", "detail", text("runtime_update_hint"));
  // The only link is the compiled-in official release page, never a URL
  // supplied by a local manifest. No browser POST can install root binaries.
  const release = element(details, "a", "external-link", text("runtime_releases"));
  release.href = "https://github.com/LIghtJUNction/ssmcp-android-unix/releases/latest";
  release.target = "_blank";
  release.rel = "noopener noreferrer";
}

function renderPlugins() {
  const unavailable = !view || disconnected || busy || pluginBusy || view?.start?.key === "start_pending";
  sync(pluginsRefresh, "disabled", unavailable);
  sync(pluginsMessage, "textContent", pluginFeedback ? text(pluginFeedback) : "");
  renderPageVisibility();
  // Avoid rebuilding the selected buttons on every status poll.
  const query = pluginsSearch.value.trim().toLowerCase();
  const key = JSON.stringify([locale(), unavailable, pluginCatalog, pluginBusy, pluginEditor, query, pluginFilter]);
  if (pluginsRows.renderKey === key) return;
  pluginsRows.renderKey = key;
  pluginsRows.replaceChildren();
  pluginsSearchEmpty.hidden = true;
  if (!pluginCatalog) return;
  const installed = new Map((pluginCatalog.installed || []).map(item => [item.id, item]));
  const registry = new Map((pluginCatalog.registry || []).map(item => [item.id, item]));
  const hasUpdate = (item, preset) => Boolean(item && preset && item.version && preset.version && item.version !== preset.version);
  if (pluginsSummary) {
    let enabledCount = 0, updatesCount = 0, availCount = 0;
    for (const [id, item] of installed.entries()) {
      if (item.enabled === true) enabledCount++;
      if (hasUpdate(item, registry.get(id))) updatesCount++;
    }
    for (const id of registry.keys()) if (!installed.has(id)) availCount++;
    pluginsSummary.hidden = false;
    pluginsSummary.replaceChildren();
    const stats = [
      ["installed", installed.size, "plugins_stat_installed", ""],
      ["installed", enabledCount, "plugins_stat_enabled", enabledCount > 0 ? "online" : ""],
      ["updates", updatesCount, "plugins_stat_updates", updatesCount > 0 ? "warn" : ""],
      ["available", availCount, "plugins_stat_available", ""],
    ];
    for (const [targetFilter, val, lbl, tone] of stats) {
      const card = element(pluginsSummary, "button", "plugin-stat");
      card.type = "button";
      card.dataset.active = String(pluginFilter === targetFilter && !(lbl === "plugins_stat_enabled"));
      const v = element(card, "span", "plugin-stat-val", String(val));
      if (tone) v.dataset.tone = tone;
      element(card, "span", "plugin-stat-lbl", text(lbl));
      card.onclick = () => {
        pluginFilter = pluginFilter === targetFilter ? "all" : targetFilter;
        syncPluginFilters();
        renderPlugins();
      };
    }
  }
  if (pluginFilter === "all") renderRuntime(pluginCatalog.runtime);
  let availableMatches = 0;
  const displayedGroups = new Set();
  let previousGroup, previousRow;
  for (const id of new Set([...installed.keys(), ...registry.keys()])) {
    const item = installed.get(id), preset = registry.get(id);
    if (pluginFilter === "installed" && !item) continue;
    if (pluginFilter === "available" && item) continue;
    if (pluginFilter === "updates" && !hasUpdate(item, preset)) continue;
    if (!item) {
      const matches = [id, preset?.name, preset?.description].some(value => typeof value === "string" && value.toLowerCase().includes(query));
      if (!matches) continue;
      availableMatches++;
    } else if (pluginFilter !== "all" && query) {
      const matches = [id, item?.name, item?.description].some(value => typeof value === "string" && value.toLowerCase().includes(query));
      if (!matches) continue;
    }
    const row = element(pluginsRows, "div", "relay plugin-catalog-row");
    const group = item ? "plugins_group_installed" : "plugins_group_available";
    if (previousRow && previousGroup !== group) previousRow.dataset.last = "true";
    if (!displayedGroups.has(group)) {
      row.dataset.first = "true";
      element(row, "p", "plugin-group", text(group));
      displayedGroups.add(group);
    }
    previousRow = row;
    previousGroup = group;
    const top = element(row, "div", "line plugin-heading");
    const heading = element(top, "h2", "", (item || preset).name);
    const reviewedPreset = presetIds.has(id) && !!preset;
    const configKnown = typeof item?.enabled === "boolean";
    if (item && reviewedPreset && configKnown) {
      const toggle = element(top, "button", "plugin-switch");
      toggle.setAttribute("role", "switch");
      toggle.setAttribute("aria-checked", String(item.enabled));
      toggle.setAttribute("aria-label", text("plugin_config_switch") + ": " + item.name);
      toggle.title = text(item.enabled ? "plugin_disable" : "plugin_enable");
      toggle.disabled = unavailable;
      // Never change the switch optimistically. The existing handler reviews,
      // confirms and reloads authoritative catalog data after the mutation.
      toggle.onclick = () => managePlugin(id, item.enabled ? "disable" : "enable");
    }
    const metadata = item || preset;
    const version = metadata.version;
    element(heading, "span", "plugin-id", [text("plugin_kind_mcp"), id].join(" · "));
    const ksuMeta = element(row, "div", "ksu-meta");
    element(ksuMeta, "span", "ksu-chip version", version ? "v" + version.replace(/^v/, "") : text("plugin_manifest_unknown"));
    if (hasUpdate(item, preset)) {
      element(ksuMeta, "span", "ksu-chip update-badge", text("plugin_update_available")
        .replace("{from}", "v" + item.version.replace(/^v/, ""))
        .replace("{to}", "v" + preset.version.replace(/^v/, "")));
    }
    if (typeof metadata.author === "string" && metadata.author) {
      element(ksuMeta, "span", "ksu-chip", text("plugin_author") + ": " + metadata.author);
    }
    if (typeof metadata.license === "string" && metadata.license) {
      element(ksuMeta, "span", "ksu-chip", metadata.license);
    }
    const mountInfo = resolvePluginMounts(id, metadata.mounts, pluginCatalog);
    element(row, "div", "ksu-mount", text("plugin_mount_path") + ": " + mountInfo.paths.join(", "));
    if (mountInfo.prefix) {
      element(row, "p", "detail", text("plugin_mount_prefix_note").replace("{prefix}", () => mountInfo.prefix));
    }
    element(row, "p", "detail plugin-state", text(item ? configKnown ? item.enabled ? "plugin_enabled" : "plugin_disabled" : "plugin_state_unknown" : "plugin_available")).dataset.enabled = String(item?.enabled === true);
    if (id === "desktop-commander" || id === "p2mcp") {
      element(row, "p", "detail", text(id === "p2mcp" ? "preset_p2mcp" : "preset_desktop"));
    } else if (typeof metadata.description === "string" && metadata.description) {
      element(row, "p", "detail", metadata.description);
    }
    const meta = element(row, "details", "inset-note plugin-meta");
    element(meta, "summary", "", text("plugin_details"));
    const field = (label, value) => element(meta, "p", "detail", text(label) + ": " + value);
    if (typeof metadata.description === "string" && metadata.description) element(meta, "p", "detail", metadata.description);
    let homepage = text("plugin_not_provided");
    if (typeof metadata.homepage === "string" && metadata.homepage) {
      try {
        const url = new URL(metadata.homepage);
        if (url.protocol === "https:") homepage = url.username || url.password || url.search || url.hash ? url.origin : url.origin + url.pathname;
      } catch { /* The catalog may not contain a public URL. */ }
    }
    field("plugin_source", homepage);
    field("plugin_author", (typeof metadata.author === "string" && metadata.author) || text("plugin_not_provided"));
    field("plugin_license", (typeof metadata.license === "string" && metadata.license) || text("plugin_not_provided"));
    field("plugin_code_signature", text("plugin_not_verified"));
    const fingerprint = pluginFingerprints.get(id + (item ? ":installed" : ":registry"));
    field("plugin_reviewed_fingerprint", fingerprint || text("plugin_not_verified"));
    field("plugin_namespace", mountInfo.paths.join(", "));
    field("plugin_declared_mounts", Array.isArray(metadata.mounts) && metadata.mounts.length ? metadata.mounts.join(", ") : text("plugin_mounts_not_provided"));
    field("plugin_tools", text("plugin_tools_not_verified"));
    if (item && reviewedPreset) {
      const inspect = element(meta, "button", "flat", text("plugin_inspect"));
      inspect.disabled = unavailable;
      inspect.onclick = () => managePlugin(id, "inspect");
    }
    if (pluginEditor?.id === id) renderPluginConfig(row, item, unavailable);
    if (!presetIds.has(id) || !preset) {
      element(row, "p", "detail", text("plugin_cli_only"));
      continue;
    }
    if (!item) element(row, "p", "detail", text("plugin_install_hint"));
    const actions = element(row, "div", "choices");
    if (item) {
      const editMain = element(actions, "button", "flat", text("plugin_edit_config"));
      editMain.disabled = unavailable;
      editMain.onclick = () => editConfig("config");
    }
    if (item && id === "p2mcp" && item.configurable === true) {
      const configure = element(actions, "button", "flat plugin-gear", text("plugin_configuration"));
      configure.disabled = unavailable;
      configure.onclick = () => openPluginConfig(id);
    } else if (item) {
      element(row, "p", "detail", text("plugin_settings_unavailable"));
    }
    if (item && reviewedPreset && configKnown) {
      const toggleAction = item.enabled ? "disable" : "enable";
      const toggleBtn = element(actions, "button", item.enabled ? "secondary" : "accent-btn", text("plugin_" + toggleAction));
      toggleBtn.disabled = unavailable;
      toggleBtn.onclick = () => managePlugin(id, toggleAction);
    }
    for (const action of item ? ["update", "remove"] : ["inspect_registry", "install"]) {
      const cls = action === "install" ? "primary" : action === "remove" ? "danger" : (action === "update" && hasUpdate(item, preset)) ? "accent-btn" : "secondary";
      const button = element(actions, "button", cls, text("plugin_" + action));
      button.disabled = unavailable;
      button.onclick = () => managePlugin(id, action);
    }
  }
  if (previousRow) previousRow.dataset.last = "true";
  pluginsSearchEmpty.hidden = !query || availableMatches > 0 || pluginCatalog.preset_error;
}

async function readPluginCatalog() {
  const response = await fetch("/plugins", { headers, cache: "no-store" });
  if (!response.ok) throw new Error("plugin_failure");
  pluginCatalog = await response.json();
  if (pluginCatalog.preset_error) pluginFeedback = "plugin_failure";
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

function renderPluginConfig(row, item, unavailable) {
  const panel = element(row, "div", "plugin-config");
  const review = pluginEditor.reviewed;
  if (!review) {
    element(panel, "p", "detail", text("plugin_cli_config"));
    return;
  }
  const declaration = element(panel, "details", "inset-note");
  element(declaration, "summary", "", text("plugin_inspect"));
  element(declaration, "pre", "", review.manifest.config);
  const field = pluginEditor.schema?.fields?.find(f => f.key === "port" && f.type === "integer");
  if (item.id !== "p2mcp" || !field || field.minimum !== 1 || field.maximum !== 65535
      || !Number.isInteger(field.value) || field.mutable_when_disabled !== true) {
    element(panel, "p", "detail", text("plugin_cli_config"));
    return;
  }
  if (item.enabled || pluginEditor.schema.enabled !== false) {
    element(panel, "p", "detail", text("plugin_disable_before_config"));
    const quickDisable = element(panel, "button", "secondary", text("plugin_disable_and_config"));
    quickDisable.disabled = unavailable;
    quickDisable.onclick = () => managePlugin(item.id, "disable");
    return;
  }
  const label = element(panel, "label", "line", text("plugin_port"));
  const input = element(label, "input", "");
  input.type = "number"; input.min = "1"; input.max = "65535"; input.step = "1"; input.inputMode = "numeric";
  input.value = pluginPortDraft;
  input.disabled = unavailable;
  const savePort = element(panel, "button", "flat", text("save_config"));
  const valid = () => /^\d+$/.test(input.value) && Number(input.value) >= 1 && Number(input.value) <= 65535;
  savePort.disabled = unavailable || !valid();
  input.oninput = () => { pluginPortDraft = input.value; savePort.disabled = unavailable || !valid(); };
  savePort.onclick = () => savePluginPort(item.id, review, Number(input.value));
}

async function openPluginConfig(id) {
  if (pluginBusy || busy || disconnected || !view) return;
  if (pluginEditor?.id === id) { pluginEditor = undefined; renderPlugins(); return; }
  pluginEditor = {id};
  pluginBusy = true;
  pluginFeedback = "";
  renderPlugins();
  try {
    if (presetIds.has(id)) {
      const reviewed = await pluginRequest(id, "inspect");
      if (!validPluginReview(reviewed, id)) throw new Error("plugin_failure");
      const schema = await pluginRequest(id, "config");
      if (schema.id !== id || schema.source !== "installed" || !Array.isArray(schema.fields)
          || schema.schema_version !== 1) throw new Error("plugin_failure");
      pluginEditor = {id, reviewed, schema};
      const field = schema.fields.find(f => f.key === "port" && f.type === "integer");
      pluginPortDraft = Number.isInteger(field?.value) ? String(field.value) : "";
    }
  } catch { pluginFeedback = "plugin_review_stale"; }
  finally { pluginBusy = false; renderPlugins(); }
}

async function savePluginPort(id, reviewed, port) {
  if (pluginBusy || busy || disconnected || !view || !Number.isInteger(port) || port < 1 || port > 65535) return;
  if (!config.hidden && editor.value !== savedConfig) {
    pluginFeedback = "start_save_required";
    renderPlugins();
    return;
  }
  if (!window.confirm(text("plugin_port_confirm").replace("{port}", String(port)))) return;
  pluginBusy = true;
  pluginFeedback = "";
  renderPlugins();
  try {
    await pluginRequest(id, "configure_port", reviewed, port);
    pluginFingerprints.delete(id + ":installed");
    const next = await pluginRequest(id, "inspect");
    if (!validPluginReview(next, id)) throw new Error("plugin_failure");
    const schema = await pluginRequest(id, "config");
    const field = schema.fields?.find(f => f.key === "port" && f.type === "integer");
    if (schema.id !== id || schema.source !== "installed" || field?.value !== port) throw new Error("plugin_failure");
    pluginEditor = {id, reviewed: next, schema};
    pluginPortDraft = String(field.value);
    await readPluginCatalog();
    pluginFeedback = "plugin_config_changed";
  } catch (error) { pluginFeedback = ["plugin_review_stale", "config_busy"].includes(error.message) ? error.message : "plugin_failure"; }
  finally { pluginBusy = false; renderPlugins(); }
}

function validPluginReview(review, id) {
  return review?.manifest?.id === id && typeof review.manifest.config === "string"
    && typeof review.fingerprint === "string" && /^[a-f0-9]{64}$/.test(review.fingerprint);
}
async function pluginRequest(id, action, reviewed, port) {
  const response = await fetch("/plugins", {
    method: "POST", headers: { ...headers, "Content-Type": "application/json" },
    body: JSON.stringify({ id, action, fingerprint: reviewed?.fingerprint, port }),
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
  pluginReview.hidden = true; if (pluginReviewWrap) pluginReviewWrap.hidden = true;
  renderPlugins();
  try {
    const inspection = ["inspect", "inspect_registry"].includes(action);
    const reviewAction = action === "update" ? "inspect_update"
      : action === "enable" || action === "inspect" ? "inspect" : "inspect_registry";
    let reviewed;
    if (inspection || ["install", "enable", "update"].includes(action)) {
      reviewed = await pluginRequest(id, reviewAction);
      if (!validPluginReview(reviewed, id)) throw new Error("plugin_failure");
      pluginReview.textContent = reviewed.manifest.name + " · " + reviewed.manifest.version + "\n\n" + reviewed.manifest.config;
      pluginReview.hidden = false; if (pluginReviewWrap) { pluginReviewWrap.hidden = false; pluginReviewWrap.scrollIntoView?.({ behavior: "smooth", block: "nearest" }); }
      if (inspection) pluginFingerprints.set(id + (action === "inspect" ? ":installed" : ":registry"), reviewed.fingerprint);
    }
    if (!inspection) {
      const reviewText = reviewed ? "\n\n" + pluginReview.textContent : "";
      const removalScope = action === "remove" ? "\n" + text("plugin_remove_hint") : "";
      if (!window.confirm(text("plugin_" + action) + " " + id + "?\n" + text("plugins_warning") + removalScope + reviewText)) return;
      await pluginRequest(id, action, reviewed);
      pluginFingerprints.delete(id + ":installed");
      pluginFingerprints.delete(id + ":registry");
      pluginEditor = undefined;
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
      readDevicePrefs(view.ui_preferences);
      if (prefsPending) void persistPrefs();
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
    if (configFilename) configFilename.textContent = file === "shell" ? "shell.toml" : "config.toml";
    configHelp.hidden = file !== "config";
    shellHelp.hidden = file !== "shell";
    (file === "shell" ? runtimeEditorHome : configHome).append(config);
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

async function retryRelay(target, mode) {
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
      body: JSON.stringify(mode ? { target, mode } : { target }),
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
pluginsRefresh.onclick = loadPlugins;
pluginsSearch.oninput = renderPlugins;
function goPage(page) {
  if (page === currentPage) return true;
  if (!config.hidden || busy) {
    navigationBlocked = true;
    renderPageVisibility();
    if (!config.hidden) editor.focus();
    return false;
  }
  currentPage = page;
  navigationBlocked = false;
  renderPageVisibility();
  pageTitle.scrollIntoView({block: "start"});
  pageTitle.focus({preventScroll: true});
  return true;
}
for (const page of pages) {
  document.querySelector("#nav-" + page).onclick = () => {
    if (goPage(page) && page === "plugins" && !pluginCatalog) return loadPlugins();
  };
}
const openLocalConfig = () => {
  if (goPage("settings") && !edit.disabled) return editConfig("config");
};
homeConfig.onclick = openLocalConfig;
connectionsConfig.onclick = openLocalConfig;
document.querySelector("#home-logs").onclick = () => {
  if (!goPage("settings")) return;
  logs.open = true;
  logs.scrollIntoView({block: "start"});
};

language.onchange = changePreferences;
theme.onchange = changePreferences;
window.addEventListener?.("languagechange", () => {
  if (language.value === "auto") translate();
});
const schemeChanged = () => { if (theme.value === "system") applyTheme(); };
if (scheme?.addEventListener) scheme.addEventListener("change", schemeChanged);
else if (scheme?.addListener) scheme.addListener(schemeChanged);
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
async function runRefresh() {
  if (reload.dataset.busy === "true") return;
  reload.dataset.busy = "true";
  try {
    await refresh();
  } finally {
    delete reload.dataset.busy;
  }
}
reload.onclick = runRefresh;
approve.onclick = () => decideTrust(true);
reject.onclick = () => decideTrust(false);
reset.onclick = () => {
  if (window.confirm(text("reset_confirm"))) return control("reset");
};


function renderFilteredLog() {
  const query = (logFilter?.value || "").trim().toLowerCase();
  const content = query
    ? rawLogText.split("\n").filter(line => line.toLowerCase().includes(query)).join("\n")
    : rawLogText;
  if (log.textContent !== content) {
    const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 32;
    log.textContent = content;
    if (atEnd) log.scrollTop = log.scrollHeight;
  }
}

if (logFilter) {
  logFilter.oninput = renderFilteredLog;
}
if (logCopy) {
  logCopy.onclick = async () => {
    const payload = log.textContent || "";
    if (!payload) return;
    if (!navigator?.clipboard?.writeText) return;
    try {
      await navigator.clipboard.writeText(payload);
      logCopy.textContent = text("log_copied");
      setTimeout(() => { logCopy.textContent = text("log_copy"); }, 1200);
    } catch { /* Clipboard permission denied or unavailable. */ }
  };
}
document.addEventListener?.("keydown", event => {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s" && !config.hidden && !save.disabled) {
    event.preventDefault();
    saveConfig();
    return;
  }
  const tag = document.activeElement?.tagName;
  if (event.key === "r" && !event.ctrlKey && !event.metaKey && !event.altKey && tag !== "INPUT" && tag !== "TEXTAREA" && tag !== "SELECT") {
    if (!reload.disabled) {
      event.preventDefault();
      runRefresh();
    }
  }
});

applyTheme();
translate();
if (!document.hidden) refresh();
