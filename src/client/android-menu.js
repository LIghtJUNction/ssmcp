"use strict";

const token = location.hash.slice(1);
history.replaceState(null, "", "/");
const status = document.querySelector("#status");
const message = document.querySelector("#message");
const buttons = Array.from(document.querySelectorAll("button"));
const headers = { Authorization: "Bearer " + token };

async function refresh() {
  try {
    const response = await fetch("/status", { headers, cache: "no-store" });
    if (!response.ok) throw new Error();
    const view = await response.json();
    status.dataset.state = view.state;
    status.textContent = view.description;
  } catch {
    status.textContent = "菜单已断开，请从模块重新打开。";
    for (const button of buttons) button.disabled = true;
    clearInterval(poll);
  }
}

let busy = false;
async function control(action) {
  if (busy) return;
  busy = true;
  for (const button of buttons) button.disabled = true;
  message.textContent = "";
  try {
    const response = await fetch("/" + action, { method: "POST", headers });
    message.textContent = response.ok ? (action === "start" ? "已请求启动。" : "已停止。")
      : "操作未完成，请查看模块日志和配置。";
  } catch {
    message.textContent = "无法连接模块。";
  } finally {
    busy = false;
    for (const button of buttons) button.disabled = false;
    await refresh();
  }
}

document.querySelector("#start").onclick = () => control("start");
document.querySelector("#stop").onclick = () => control("stop");
document.querySelector("#refresh").onclick = refresh;
const poll = setInterval(refresh, 1500);
refresh();
