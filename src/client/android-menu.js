"use strict";

const locales = SSMCP_LOCALES;
const token = location.hash.slice(1);
history.replaceState(null, "", "/");
const language = document.querySelector("#language");
const status = document.querySelector("#status");
const log = document.querySelector("#log");
const message = document.querySelector("#message");
const buttons = Array.from(document.querySelectorAll("button"));
const headers = { Authorization: "Bearer " + token };
const preferred = (navigator.languages || [navigator.language])
  .find(tag => /^(zh|en)([-_]|$)/i.test(tag));
language.value = /^zh/i.test(preferred || "") ? "zh-CN" : "en";

let view;
let messageKey;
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
  message.textContent = messageKey ? text(messageKey) : "";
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
  for (const button of buttons) button.disabled = !view || disconnected || busy;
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
  messageKey = action + "_pending";
  render();
  try {
    const response = await fetch("/" + action, { method: "POST", headers });
    messageKey = action + (response.ok ? "_success" : "_failure");
  } catch {
    messageKey = "module_disconnected";
  } finally {
    busy = false;
    await refresh();
  }
}

language.onchange = render;
document.querySelector("#start").onclick = () => control("start");
document.querySelector("#stop").onclick = () => control("stop");
document.querySelector("#refresh").onclick = refresh;
document.querySelector("#reset").onclick = () => {
  if (window.confirm(text("reset_confirm"))) return control("reset");
};
const poll = setInterval(refresh, 1500);
render();
refresh();
