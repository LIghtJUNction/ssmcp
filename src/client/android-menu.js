"use strict";

const locales = SSMCP_LOCALES;
const token = location.hash.slice(1);
history.replaceState(null, "", "/");
const language = document.querySelector("#language");
const status = document.querySelector("#status");
const log = document.querySelector("#log");
const message = document.querySelector("#message");
const loginMessage = document.querySelector("#login-message");
const config = document.querySelector("#config");
const editor = document.querySelector("#config-text");
const save = document.querySelector("#save");
const buttons = Array.from(document.querySelectorAll("button"));
const headers = { Authorization: "Bearer " + token };
const preferred = (navigator.languages || [navigator.language])
  .find(tag => /^(zh|en)([-_]|$)/i.test(tag));
language.value = /^zh/i.test(preferred || "") ? "zh-CN" : "en";

let view;
let messageKey;
let messageDetail;
let loginFeedback;
let savedConfig;
let disconnected = false;
let busy = false;

function text(key) {
  return locales[language.value][key];
}

function render() {
  document.documentElement.lang = language.value;
  for (const item of document.querySelectorAll("[data-i18n]")) {
    item.textContent = text(item.dataset.i18n);
  }
  message.textContent = messageKey ? describe({ key: messageKey, detail: messageDetail }) : "";
  loginMessage.textContent = describe(loginFeedback || view?.login);
  status.dataset.state = view?.state || "";
  if (disconnected) {
    status.textContent = text("menu_disconnected");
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
  const loginPending = (loginFeedback || view?.login)?.key === "login_pending";
  for (const button of buttons) button.disabled = !view || disconnected || busy || loginPending;
  save.disabled ||= config.hidden || editor.value === savedConfig;
  editor.readOnly = busy || loginPending;
}

function describe(feedback) {
  if (!feedback?.key) return "";
  const label = text(feedback.key);
  return feedback.detail ? label + "\n" + feedback.detail : label;
}

async function refresh() {
  try {
    const response = await fetch("/status", { headers, cache: "no-store" });
    if (!response.ok) throw new Error();
    view = await response.json();
  } catch {
    disconnected = true;
    clearInterval(poll);
  }
  render();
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
      loginFeedback = null;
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
      loginFeedback = null;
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

async function signIn() {
  if (!config.hidden && editor.value !== savedConfig) {
    loginFeedback = { key: "login_save_required" };
    render();
    return;
  }
  busy = true;
  loginFeedback = null;
  render();
  try {
    const response = await fetch("/login", { method: "POST", headers });
    if (!response.ok) {
      loginFeedback = await response.json().catch(() => ({ key: "login_failure" }));
    } else {
      await refresh();
    }
  } catch {
    loginFeedback = { key: "module_disconnected" };
  } finally {
    busy = false;
    render();
  }
}

language.onchange = render;
editor.oninput = render;
save.onclick = saveConfig;
document.querySelector("#edit").onclick = editConfig;
document.querySelector("#login").onclick = signIn;
document.querySelector("#start").onclick = () => control("start");
document.querySelector("#stop").onclick = () => control("stop");
document.querySelector("#refresh").onclick = refresh;
document.querySelector("#reset").onclick = () => {
  if (window.confirm(text("reset_confirm"))) return control("reset");
};
const poll = setInterval(refresh, 1500);
render();
refresh();
