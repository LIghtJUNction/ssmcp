"use strict";

const token = location.hash.slice(1);
history.replaceState(null, "", "/");
const status = document.querySelector("#status");
const log = document.querySelector("#log");
const message = document.querySelector("#message");
const buttons = Array.from(document.querySelectorAll("button"));
const headers = { Authorization: "Bearer " + token };
const operations = {
  start: ["正在请求启动…", "已请求启动。", "启动失败，请查看下方日志和配置。"],
  stop: ["正在停止…", "已停止。", "停止失败，请查看下方日志。"],
  reset: ["正在重新初始化…", "已恢复内置模板。请重新配置并授权。", "重新初始化失败，请检查状态目录和模块文件。"],
};

async function refresh() {
  try {
    const response = await fetch("/status", { headers, cache: "no-store" });
    if (!response.ok) throw new Error();
    const view = await response.json();
    status.dataset.state = view.state;
    status.textContent = view.description;
    const atEnd = log.scrollHeight - log.scrollTop - log.clientHeight < 32;
    const text = view.log || "暂无日志";
    if (log.textContent !== text) {
      log.textContent = text;
      if (atEnd) log.scrollTop = log.scrollHeight;
    }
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
  const [pending, success, failure] = operations[action];
  message.textContent = pending;
  try {
    const response = await fetch("/" + action, { method: "POST", headers });
    message.textContent = response.ok ? success : failure;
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
document.querySelector("#reset").onclick = () => {
  if (window.confirm("将停止服务并清除配置、OAuth 登录和日志，然后恢复模块内置模板。确认重新初始化？")) {
    return control("reset");
  }
};
const poll = setInterval(refresh, 1500);
refresh();
