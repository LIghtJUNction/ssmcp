"use strict";

// Exercise the shipped menu handlers without a browser package or network access.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");

const locales = Object.fromEntries(["en", "zh-CN"].map(locale => [locale,
  Object.fromEntries(fs.readFileSync(`src/client/android-${locale}.txt`, "utf8").trim().split("\n")
    .map(line => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)])),
]));
assert.deepEqual(Object.keys(locales.en).sort(), Object.keys(locales["zh-CN"]).sort());
const html = fs.readFileSync("src/client/android-menu.html", "utf8");
const source = fs.readFileSync("src/client/android-menu.js", "utf8").replace("SSMCP_LOCALES", JSON.stringify(locales));
const peer = { challenge: "observed-nonce", authority: "relay.example:443", fingerprint: "SHA256:exact-observed-key", purpose: "publisher tunnel" };

function node(tagName) {
  return {
    tagName, textContent: "", value: "", hidden: false, disabled: false, children: [],
    dataset: {}, setAttribute(key,value) { this[key]=value; }, scrollHeight: 0, scrollTop: 0, clientHeight: 0, focus() { this.focused = true; }, scrollIntoView() { this.scrolled = true; },
    set innerHTML(_) { throw new Error("menu must render untrusted strings as text"); },
    append(child) { this.children.push(child); child.remove = () => this.children.splice(this.children.indexOf(child), 1); },
    replaceChildren() { this.children = []; },
    get lastElementChild() { return this.children.at(-1); },
  };
}

function find(element, tagName) {
  return element.children.flatMap(child => child.tagName === tagName ? [child] : find(child, tagName));
}

async function fixture(initiallyConnected = true, options = {}) {
  const elements = new Map();
  for (const [, id] of html.matchAll(/\bid="([^"]+)"/g)) {
    const item = node();
    item.hidden = ["trust", "config", "relays"].includes(id);
    item.disabled = true;
    elements.set("#" + id, item);
  }
  const buttons = [...html.matchAll(/<button\b[^>]*\bid="([^"]+)"/g)].map(([, id]) => elements.get("#" + id));
  const translated = [...html.matchAll(/data-i18n="([^"]+)"/g)].map(([, key]) => {
    assert.ok(locales.en[key], key);
    return { dataset: { i18n: key }, textContent: "" };
  });
  let view = { state: "stopped", start: { key: "trust_required" }, trust: structuredClone(peer) };
  if (options.devicePrefs) view.ui_preferences = options.devicePrefs;
  const preferenceWrites = [];
  const storage = new Map();
  const windowEvents = new Map();
  const schemeEvents = [];
  const device = { languages: options.languages ?? ["en-US"], language: options.language };
  const scheme = { matches: options.dark ?? false,
    addEventListener(event, cb) { assert.equal(event, "change"); schemeEvents.push(cb); } };
  const documentElement = { dataset: {} };
  const calls = [];
  const requests = [];
  let config = 'publisher_name = "phone"';
  let shell = 'auth = "none"';
  let hold;
  let appReply;
  let verifier;
  const confirms = [];
  const copies = [];
  let consent = true;
  let failure = false;
  let connected = initiallyConnected;
  let statusCode = 200;
  const pluginManifest = {id:"p2mcp",name:"p2mcp", version:"1.0.0", config:"[mounts]\n/p2mcp\nurl = \"http://127.0.0.1:7330/mcp\""};
  let pluginInstalled = null;
  let pluginFailureAction = null;
  let runtime = {id:"ssmcp-unix",kind:"android-runtime",active:"bundled",companion_status:"not_installed",
    core_version:"v0.30.4",companion_version:null,core_helpers_match:true,
    release_url:"https://attacker.invalid/should-not-be-used",update_method:"module_manager"};
  let presetError = false;


  let timerId = 0;
  const timers = new Map();
  const context = vm.createContext({
    URL,
    document: { createElement: node, documentElement, querySelector: selector => {
      assert.ok(elements.has(selector), selector); return elements.get(selector);
    }, querySelectorAll: selector => selector === "button" ? buttons : translated },
    location: { hash: "#private-menu-token" },
    history: { replaceState(_state, _title, path) { assert.equal(path, "/"); } },
    navigator: Object.assign(device, { clipboard: { writeText: async code => copies.push(code) } }),
    window: {
      confirm(question) { confirms.push(question); return consent; },
      addEventListener(event, callback) { windowEvents.set(event, callback); },
      matchMedia: options.noMatchMedia ? undefined : query => {assert.equal(query,"(prefers-color-scheme: dark)"); return scheme;},
      get localStorage() {
        if (options.noStorage) throw new Error("storage disabled");
        return { getItem(key) { return storage.get(key) ?? null; }, setItem(key,value) { storage.set(key,value); } };
      },
    },
    AbortController,
    setTimeout(handler, delay) { timers.set(++timerId, { handler, delay }); return timerId; },
    clearTimeout(id) { timers.delete(id); },
    fetch: async (path, options) => {
      if (!connected) throw new Error("menu expired");
      assert.equal(options.headers.Authorization, "Bearer private-menu-token");
      if (path === "/status" || path === "/status?log=0") {
        requests.push(path);
        if (hold) await hold;
        const snapshot = structuredClone(view);
        if (path !== "/status") delete snapshot.log;
        return { ok: statusCode === 200, status: statusCode, json: async () => snapshot };
      }
      if (path === "/ui-preferences") {
        assert.equal(options.method, "PUT");
        const value = JSON.parse(options.body);
        preferenceWrites.push(value);
        if (statusCode === 200) view.ui_preferences = value;
        return { ok: statusCode === 200 };
      }
      if (path === "/plugins") {
        calls.push([path, options]);
        if (options.method !== "POST") return { ok:true, json: async () => ({
          installed:pluginInstalled ? [{...pluginInstalled, configurable:true, description:"Synthetic local plugin", homepage:"https://example.invalid/p2mcp"}] : [],
          registry: presetError ? [] : [{...pluginManifest,description:"Synthetic searchable description"}], runtime, preset_error:presetError }) };
        const request = JSON.parse(options.body);
        assert.equal(request.id, "p2mcp");
        const review=manifest=>({manifest,fingerprint:require("node:crypto").createHash("sha256").update(JSON.stringify(manifest)).digest("hex")});
        const existing=pluginInstalled?{...pluginManifest,config:pluginInstalled.config}:pluginManifest;
        if (request.action.startsWith("inspect")) return {ok:true,json:async()=>review(["inspect","inspect_update"].includes(request.action)?existing:pluginManifest)};
        if (request.action === "config") return {ok:true,json:async()=>({schema_version:1,id:"p2mcp",source:"installed",enabled:pluginInstalled.enabled,
          fields:[{key:"port",type:"integer",minimum:1,maximum:65535,value:Number(pluginInstalled.config.match(/127\.0\.0\.1:(\d+)/)[1]),mutable_when_disabled:true}]})};
        if (request.action === pluginFailureAction) return {ok:false,status:409,json:async()=>({key:"plugin_review_stale"})};
        if (request.action==="configure_port") {
          assert.equal(pluginInstalled.enabled,false);
          assert.equal(request.fingerprint,review(existing).fingerprint);
          assert.equal(request.reviewed,undefined);
          pluginInstalled.config=pluginInstalled.config.replace(/127\.0\.0\.1:\d+\/mcp/, "127.0.0.1:"+request.port+"/mcp");
          return {ok:true,json:async()=>({changed:true})};
        }
        if (request.action==="install") assert.equal(request.fingerprint,review(pluginManifest).fingerprint);
        if (["update","enable"].includes(request.action)) assert.equal(request.fingerprint,review(existing).fingerprint);
        assert.equal(request.reviewed,undefined);
        if (request.action === "remove") pluginInstalled = null;
        else pluginInstalled = {...(pluginInstalled || pluginManifest), enabled: request.action === "update" ? pluginInstalled.enabled : request.action === "enable"};
        return {ok:true,json:async()=>({changed:true})};
      }
      if (path === "/shell") {
        calls.push([path, options]);
        if (options.method === "PUT") {
          if (options.body === "invalid") return { ok: false, status: 400, json: async () => ({ detail: "invalid auth" }) };
          shell = options.body;
        } else {
          assert.equal(options.cache, "no-store");
        }
        return { ok: true, headers: { get: name => name === "x-ssmcp-verifier" ? verifier : null }, text: async () => shell };
      }
      if (path === "/config") {
        if (options.method === "PUT") config = options.body;
        return { ok: true, text: async () => config };
      }
      calls.push([path, options]);
      if (path === "/app") return appReply;
      if (path === "/trust/approve" || path === "/trust/reject") {
        if (failure) return { ok: false, status: 409, json: async () => ({ key: "trust_stale" }) };
        view.trust = null;
        view.start = { key: path.endsWith("approve") ? "trust_saved" : "trust_cancelled" };
        return { ok: true };
      }
      if (path === "/retry") return { ok: true, status: 202 };
      assert.equal(path, "/start");
      view.start = { key: "start_pending" };
      return { ok: true };
    },
  });
  vm.runInContext(source, context);
  await new Promise(resolve => setImmediate(resolve));
  return { elements, calls, confirms, timers, copies, requests,
    preferenceWrites, documentElement, storage,
    browserLanguage(languages, language) { device.languages = languages; device.language = language; windowEvents.get("languagechange")(); },
    systemDark(dark) { scheme.matches=dark; for (const callback of schemeEvents) callback({matches:dark}); },
    visibility(hidden) { context.document.hidden = hidden; return context.document.onvisibilitychange(); },
    verifier(state) { verifier = state; },
    replyToApp(reply) { appReply = reply; },
    holdStatus() {
      let release;
      hold = new Promise(resolve => { release = resolve; });
      return () => { hold = null; release(); };
    },
    async update(status) { view = structuredClone(status); await vm.runInContext("refresh()", context); },
    runtime(value) { runtime = value; }, presetError(value) { presetError = value; }, pluginFailure(value) { pluginFailureAction = value; },
    consent(value) { consent = value; }, failure() { failure = true; },
    async disconnect() { connected = false; await vm.runInContext("refresh()", context); },
    async reconnect() { connected = true; await vm.runInContext("refresh()", context); },
    async expire() { statusCode = 401; await vm.runInContext("refresh()", context); },
    async pending() { view.start = { key: "start_pending" }; await vm.runInContext("refresh()", context); },
  };
}

async function main() {
  {
    const app = await fixture();
    const button = app.elements.get("#app");
    const message = app.elements.get("#app-message");
    assert.equal(button.disabled, false);
    assert.equal(message.textContent, locales.en.app_hint);
    assert.equal(app.calls.length, 0);
    let complete;
    app.replyToApp(new Promise(resolve => { complete = resolve; }));
    const pending = button.onclick();
    assert.equal(button.disabled, true);
    assert.equal(message.textContent, locales.en.app_pending);
    assert.equal(app.elements.get("#start").disabled, false);
    assert.equal(app.elements.get("#trust-approve").disabled, false);
    await app.elements.get("#refresh").onclick();
    await button.onclick();
    assert.deepEqual(app.calls.map(([path]) => path), ["/app"]);
    const options = app.calls[0][1];
    assert.equal(options.method, "POST");
    assert.equal(options.body, undefined);
    assert.equal(options.headers.Authorization, "Bearer private-menu-token");
    assert.equal(message.textContent, locales.en.app_pending);
    await app.elements.get("#start").onclick();
    assert.equal(app.elements.get("#message").textContent, locales.en.start_pending);
    complete({ ok: true, json: async () => ({ key: "app_available", installed: 16, latest: 17, version: "0.2.5" }) });
    await pending;
    assert.equal(button.disabled, false);
    assert.equal(message.textContent, locales.en.app_available.replace("{version}", " 0.2.5"));
    assert.equal(app.elements.get("#message").textContent, locales.en.start_pending);
    const language = app.elements.get("#language");
    language.value = "zh-CN";
    language.onchange();
    await app.visibility(true);
    await app.visibility(false);
    assert.equal(message.textContent, locales["zh-CN"].app_available.replace("{version}", " 0.2.5"));
    assert.deepEqual(app.calls.map(([path]) => path), ["/app", "/start"]);
    await app.disconnect();
    assert.equal(button.disabled, true);
    await button.onclick();
    await app.reconnect();
    assert.equal(button.disabled, false);
    assert.equal(app.calls.length, 2);
  }
  {
    const app = await fixture();
    const button = app.elements.get("#app");
    const message = app.elements.get("#app-message");
    for (const [key, status, expected = key] of [
      ["app_installed", 200], ["app_current", 200], ["app_busy", 409], ["app_feed_old", 409],
      ["app_check_failed", 502], ["app_install_failed", 500],
      ["start_success", 200, "app_unknown"], ["app_current", 500, "app_unknown"],
    ]) {
      app.replyToApp({ ok: status === 200, status, json: async () => ({ key }) });
      await button.onclick();
      assert.equal(message.textContent, locales.en[expected].replace("{version}", ""));
      assert.equal(button.disabled, false);
    }
    app.replyToApp({ ok: false, json: async () => { throw new Error("no JSON"); } });
    await button.onclick();
    assert.equal(message.textContent, locales.en.app_unknown);
    await app.expire();
    assert.equal(button.disabled, true);
    assert.deepEqual(app.calls.map(([path]) => path), Array(9).fill("/app"));
  }
  {
    const app = await fixture();
    assert.equal(app.elements.get("#trust").hidden, false);
    assert.equal(app.elements.get("#trust-approve").disabled, false);
    assert.equal(app.elements.get("#trust-server").textContent, "https://" + peer.authority);
    assert.equal(app.elements.get("#trust-fingerprint").textContent, peer.fingerprint);
    app.consent(false);
    await app.elements.get("#trust-approve").onclick();
    assert.equal(app.calls.length, 0);
    app.consent(true);
    await app.elements.get("#trust-approve").onclick();
    assert.deepEqual(app.calls.map(([path]) => path), ["/trust/approve"]);
    assert.deepEqual(JSON.parse(app.calls[0][1].body), {
      challenge: peer.challenge, authority: peer.authority, fingerprint: peer.fingerprint,
    });
    assert.ok(app.confirms.every(text => text.includes(peer.authority) && text.includes(peer.fingerprint)));
    assert.equal(app.elements.get("#trust").hidden, true);
  }
  {
    const app = await fixture();
    await app.elements.get("#trust-reject").onclick();
    assert.deepEqual(app.calls.map(([path]) => path), ["/trust/reject"]);
    assert.equal(app.confirms.length, 0);
  }
  {
    const app = await fixture();
    app.failure();
    await app.elements.get("#trust-approve").onclick();
    assert.deepEqual(app.calls.map(([path]) => path), ["/trust/approve"]);
    assert.equal(app.elements.get("#message").textContent, locales.en.trust_stale);
  }
  {
    const app = await fixture();
    app.elements.get("#config").hidden = false;
    app.elements.get("#config-text").value = "unsaved connection";
    await app.elements.get("#trust-approve").onclick();
    assert.equal(app.calls.length, 0);
    assert.equal(app.elements.get("#message").textContent, locales.en.start_save_required);
    await app.disconnect();
    assert.equal(app.elements.get("#trust-approve").disabled, true);
  }
  {
    const app = await fixture();
    app.elements.get("#config-text").value = "preserve my unsaved draft";
    await app.disconnect();
    assert.equal(app.elements.get("#trust-approve").disabled, true);
    assert.equal(app.elements.get("#refresh").disabled, false);
    assert.equal(app.elements.get("#status").textContent, locales.en.menu_reconnecting);
    assert.equal(app.timers.size, 1);
    assert.equal([...app.timers.values()][0].delay, 3000);
    await app.reconnect();
    assert.equal(app.elements.get("#trust-approve").disabled, false);
    assert.equal(app.elements.get("#status").textContent, locales.en.menu_stopped);
    assert.equal(app.elements.get("#config-text").value, "preserve my unsaved draft");
    assert.equal(app.timers.size, 1);
    assert.equal([...app.timers.values()][0].delay, 1500);
    await app.pending();
    assert.equal(app.elements.get("#start").disabled, true);
    assert.equal(app.elements.get("#refresh").disabled, false);
  }
  {
    const app = await fixture(false);
    assert.equal(app.elements.get("#refresh").disabled, false);
    for (let attempt = 0; attempt < 8; attempt++) await app.disconnect();
    assert.equal([...app.timers.values()][0].delay, 15000);
    await app.reconnect();
    assert.equal(app.elements.get("#trust-approve").disabled, false);
    await app.expire();
    assert.equal(app.elements.get("#refresh").disabled, true);
    assert.equal(app.elements.get("#status").textContent, locales.en.menu_disconnected);
    assert.equal(app.timers.size, 0);
  }
  {
    const app = await fixture();
    const list = app.elements.get("#relay-list");
    const expires_at = Math.floor(Date.now() / 1000) + 180;
    const first = { target: "a@failed.example", state: "failed", detail: "<img src=invalid>" };
    const second = { target: "b@online.example", state: "authorized" };
    const third = { target: "c@one.example", state: "authorizing", login_mode:"auto", login_modes:{device_code:true,mobile:true,oauth:false}, prompt: {
      code: "AAAA-BBBB", url: "https://one.example/device?user_code=AAAA-BBBB", expires_at,
    } };
    const fourth = { target: "d@two.example", state: "authorizing", login_mode:"oauth", login_modes:{device_code:false,mobile:false,oauth:true}, prompt: {
      code: "CCCC-DDDD", url: "https://two.example/device", expires_at,
    } };
    const status = { state: "partial", connections: [{ target: second.target, connected: true }],
      relays: [first, second, third, fourth], start: { key: "start_pending" }, trust: peer };
    await app.update(status);
    assert.equal(app.elements.get("#status").textContent, "1 / 4 online");
    assert.equal(app.elements.get("#stop").disabled, false);
    assert.equal(app.elements.get("#trust-approve").disabled, false);
    assert.equal(app.elements.get("#start").disabled, true);
    assert.equal(app.elements.get("#message").textContent, "");
    assert.equal(list.children.length, 4);
    assert.equal(find(list.children[0], "p")[0].textContent, first.detail);
    assert.equal(find(list.children[1], "span").find(item=>item.className==="relay-state").textContent, locales.en.relay_connected);
    assert.deepEqual(find(list, "code").map(node => node.textContent), ["AAAA-BBBB", "CCCC-DDDD"]);
    assert.deepEqual(find(list, "a").map(node => node.href), [third.prompt.url, fourth.prompt.url]);
    assert.ok(find(list, "a").every(link => link.target === "_blank" && link.rel === "noopener noreferrer"));
    const copy = find(list.children[3], "button").find(item => item.className === "flat copy");
    await copy.onclick();
    assert.deepEqual(app.copies, ["CCCC-DDDD"]);
    assert.equal(copy.textContent, locales.en.copied);
    await app.update(status);
    assert.ok(find(list.children[3], "button").includes(copy));
    const choice = (row,label) => find(row,"button").find(item=>item.textContent===locales.en[label]);
    assert.equal(choice(list.children[0],"login_device_code").disabled,true);
    assert.equal(choice(list.children[2],"login_device_code").disabled,false);
    assert.equal(choice(list.children[2],"login_mobile").disabled,false);
    assert.equal(choice(list.children[2],"login_oauth").disabled,true);
    assert.equal(choice(list.children[3],"login_mobile").disabled,true);
    assert.equal(choice(list.children[3],"login_oauth").disabled,false);
    assert.equal(choice(list.children[3],"login_oauth")["aria-pressed"],"true");
    await choice(list.children[2],"login_oauth").onclick();
    assert.equal(app.calls.length,0);
    await choice(list.children[2],"login_mobile").onclick();
    assert.deepEqual(JSON.parse(app.calls[0][1].body), { target: third.target, mode:"mobile" });
    await choice(list.children[0],"retry").onclick();
    assert.deepEqual(app.calls.map(([path]) => path), ["/retry","/retry"]);
    assert.deepEqual(JSON.parse(app.calls[1][1].body), { target: first.target });
    await app.disconnect();
    assert.equal(list.children.length, 0);
    await app.reconnect();
    assert.equal(find(list, "code").length, 2);
    third.prompt.expires_at = 1;
    fourth.prompt.url = "javascript:void(0)";
    await app.update(status);
    assert.equal(find(list, "code").length, 0);
    assert.equal(find(list, "a").length, 0);
    assert.ok(find(list.children[2], "p").some(item=>item.textContent===locales.en.login_expired));
    assert.ok(find(list.children[3], "p").some(item=>item.textContent===locales.en.invalid_login));
    fourth.prompt = { code: "", url: "https://two.example/authorize", expires_at };
    await app.update(status);
    assert.equal(find(list, "code").length, 0);
    assert.equal(find(list, "a")[0].href, fourth.prompt.url);
    await app.update({ state: "connected", connections: status.connections });
    assert.equal(list.children.length, 1);
    assert.equal(find(list, "a").length, 0);
    assert.equal(app.elements.get("#status").textContent, "1 / 1 online");
    await app.expire();
    assert.equal(list.children.length, 0);
  }
  {
    const app = await fixture();
    assert.deepEqual(app.requests, ["/status?log=0"]);
    await app.visibility(true);
    assert.equal(app.timers.size, 0);
    await app.visibility(false);
    assert.equal(app.requests.length, 2);
    assert.equal(app.timers.size, 1);

    const release = app.holdStatus();
    const pending = app.update({ state: "connected", log: "recent output" });
    const logs = app.elements.get("#logs");
    logs.open = true;
    const expanded = logs.ontoggle();
    assert.equal(app.requests.length, 3);
    release();
    await Promise.all([pending, expanded]);
    assert.deepEqual(app.requests.slice(-2), ["/status?log=0", "/status"]);
    assert.equal(app.elements.get("#log").textContent, "recent output");
    logs.open = false;
    await logs.ontoggle();
    const resume = app.holdStatus();
    const last = app.update({ state: "connected" });
    await app.visibility(true);
    resume();
    await last;
    assert.equal(app.requests.at(-1), "/status?log=0");
    assert.equal(app.timers.size, 0);
    await app.visibility(false);
    assert.equal(app.timers.size, 1);
    await app.expire();
    await app.visibility(true);
    await app.visibility(false);
    assert.equal(app.timers.size, 0);
  }
  {
    const app = await fixture();
    const editor = app.elements.get("#config-text");
    const save = app.elements.get("#save");
    const cancel = app.elements.get("#cancel");
    const edit = app.elements.get("#edit");
    await edit.onclick();
    assert.ok(edit.hidden && save.disabled);
    const original = editor.value;
    editor.value = "draft";
    editor.oninput();
    assert.equal(save.disabled, false);
    app.consent(false);
    cancel.onclick();
    assert.equal(editor.value, "draft");
    assert.equal(app.elements.get("#config").hidden, false);
    app.consent(true);
    cancel.onclick();
    assert.equal(editor.value, original);
    assert.equal(edit.hidden, false);
    await edit.onclick();
    editor.value = "updated";
    editor.oninput();
    await save.onclick();
    await edit.onclick();
    assert.equal(editor.value, "updated");
    assert.ok(save.disabled);
  }
  {
    const app = await fixture();
    const shell = app.elements.get("#edit-shell");
    const edit = app.elements.get("#edit");
    const editor = app.elements.get("#config-text");
    const save = app.elements.get("#save");
    const cancel = app.elements.get("#cancel");
    const message = app.elements.get("#shell-result");
    const language = app.elements.get("#language");
    assert.equal(shell.disabled, false);
    assert.equal(app.calls.length, 0);
    await shell.onclick();
    assert.ok(shell.hidden && edit.hidden && save.disabled);
    assert.equal(app.elements.get("#shell-title").focused, true);
    assert.equal(app.elements.get("#config-help").hidden, true);
    assert.equal(app.elements.get("#shell-help").hidden, false);
    assert.equal(editor.value, 'auth = "none"');
    editor.value = "invalid";
    editor.oninput();
    await save.onclick();
    assert.ok(message.textContent.includes("invalid auth"));
    assert.equal(editor.value, "invalid");
    assert.equal(save.disabled, false);
    const updated = 'auth = "device"';
    editor.value = updated;
    editor.oninput();
    await edit.onclick();
    language.value = "zh-CN";
    language.onchange();
    await app.disconnect();
    assert.equal(save.disabled, true);
    await app.reconnect();
    assert.equal(editor.value, updated);
    await save.onclick();
    assert.equal(message.textContent, locales["zh-CN"].shell_saved);
    assert.equal(shell.hidden, false);
    await edit.onclick();
    assert.equal(editor.value, 'publisher_name = "phone"');
    assert.equal(app.elements.get("#config-help").hidden, false);
    assert.equal(app.elements.get("#shell-help").hidden, true);
    cancel.onclick();
    await shell.onclick();
    assert.equal(editor.value, updated);
    cancel.onclick();
    assert.equal(shell.focused, true);
    assert.deepEqual(app.calls.map(([path, options]) => [path, options.method || "GET"]),
      [["/shell", "GET"], ["/shell", "PUT"], ["/shell", "PUT"], ["/shell", "GET"]]);
  }
  {
    const ui = await fixture();
    const button = ui.elements.get("#app");
    const hint = ui.elements.get("#verifier-message");
    const editor = ui.elements.get("#config-text");
    const save = ui.elements.get("#save");
    const open = ui.elements.get("#edit-shell");
    await open.onclick();
    assert.equal(hint.hidden, true);
    ui.verifier("missing");
    editor.value = 'auth = "biometric"';
    editor.oninput();
    await save.onclick();
    assert.equal(hint.textContent, locales.en.verifier_missing);
    assert.equal(hint.hidden, false);
    assert.ok(button.focused);
    assert.equal(ui.calls.filter(([path]) => path === "/app").length, 0);
    const lang = ui.elements.get("#language");
    lang.value = "zh-CN"; lang.onchange();
    assert.equal(hint.textContent, locales["zh-CN"].verifier_missing);
    ui.replyToApp({ok: true, json: async () => ({ key: "app_installed", installed: 21, version: "0.2.9" })});
    await button.onclick();
    assert.equal(hint.textContent, locales["zh-CN"].verifier_setup);
    for (const state of ["old", "unknown", "ready", null]) {
      ui.verifier(state); await open.onclick();
      assert.equal(hint.hidden, !state || state === "ready");
      if (!hint.hidden) assert.equal(hint.textContent, locales["zh-CN"]["verifier_" + state]);
      ui.elements.get("#cancel").onclick();
    }
  }
  {
    const ui = await fixture();
    const rows = ui.elements.get("#plugins-rows");
    await ui.elements.get("#plugins-refresh").onclick();
    const search = ui.elements.get("#plugins-search");
    const empty = ui.elements.get("#plugins-search-empty");
    const requestsBeforeSearch = ui.calls.length;
    search.value = "not-a-preset"; search.oninput();
    assert.equal(rows.children.length, 1); // runtime still visible
    assert.equal(empty.hidden, false);
    assert.ok(rows.children[0].children.some(n=>n.textContent===locales.en.runtime_active_bundled));
    search.value = "searchable description"; search.oninput();
    assert.equal(rows.children.length,2);
    search.value = " P2MCP "; search.oninput();
    assert.equal(rows.children.length, 2);
    assert.equal(empty.hidden, true);
    assert.ok(rows.children[1].children.some(n=>n.textContent===locales.en.plugins_group_available));
    assert.equal(ui.calls.length, requestsBeforeSearch);
    const install = find(rows, "button").find(b => b.textContent === locales.en.plugin_install);
    assert.ok(install);
    assert.equal(install.className, "primary");
    assert.equal(find(rows.children[0], "span")[0].textContent, locales.en.plugin_kind_runtime+" · ssmcp-unix");
    assert.equal(find(rows.children[1], "span")[0].textContent, locales.en.plugin_kind_mcp+" · p2mcp");
    assert.ok(find(rows.children[1], "span").some(n => n.className === "ksu-chip version" && n.textContent === "v1.0.0"));
    assert.equal(find(rows.children[1], "button").filter(b=>b.className==="primary").length, 1);
    ui.consent(false);
    await install.onclick();
    assert.ok(ui.confirms.at(-1).includes("p2mcp"));
    assert.ok(ui.confirms.at(-1).includes("[mounts]"));
    assert.equal(ui.calls.filter(([p,o]) => p==="/plugins" && o.body && JSON.parse(o.body).action==="install").length, 0);
    ui.consent(true);
    await find(rows,"button").find(b=>b.textContent===locales.en.plugin_install).onclick();
    assert.ok(rows.children[1].children.some(n=>n.textContent===locales.en.plugin_disabled));
    const installedBeforeFilter = ui.calls.length;
    search.value = "another"; search.oninput();
    assert.equal(rows.children.length, 2); // installed and runtime are never hidden
    assert.equal(empty.hidden, false);
    assert.ok(rows.children[1].children.some(n=>n.textContent===locales.en.plugin_disabled));
    assert.equal(ui.calls.length, installedBeforeFilter);
    search.value = ""; search.oninput();
    assert.equal(empty.hidden, true);
    await find(rows.children[1],"button").find(b=>b.textContent===locales.en.plugin_configuration).onclick();
    const port = find(rows.children[1],"input")[0];
    assert.equal(port.value,"7330");
    port.value="7399";
    port.oninput();
    await find(rows.children[1],"button").find(b=>b.textContent===locales.en.save_config).onclick();
    assert.equal(find(rows.children[1],"input")[0].value,"7399");
    await find(rows,"button").find(b=>b.textContent===locales.en.plugin_update).onclick();
    assert.ok(ui.confirms.at(-1).includes("7399"));
    await find(rows.children[1],"button").find(b=>b.textContent===locales.en.plugin_configuration).onclick();
    assert.equal(find(rows.children[1],"input")[0].value,"7399");
    const toggle = () => find(rows.children[1], "button").find(b=>b.role==="switch");
    const mutationCount = action => ui.calls.filter(([p,o])=>p==="/plugins" && o.body && JSON.parse(o.body).action===action).length;
    assert.equal(toggle()["aria-checked"],"false");
    assert.equal(find(rows.children[1],"button").filter(b=>b.className==="primary").length,0);
    ui.consent(false); await toggle().onclick();
    assert.equal(toggle()["aria-checked"],"false"); assert.equal(mutationCount("enable"),0);
    ui.consent(true); ui.pluginFailure("enable"); await toggle().onclick();
    assert.equal(toggle()["aria-checked"],"false"); assert.equal(ui.elements.get("#plugins-message").textContent,locales.en.plugin_review_stale);
    ui.pluginFailure(null); await toggle().onclick();
    assert.equal(toggle()["aria-checked"],"true");
    assert.ok(rows.children[1].children.some(n=>n.textContent===locales.en.plugin_enabled));
    assert.ok(ui.confirms.at(-1).includes(locales.en.plugins_warning));
    const beforeDisable=mutationCount("disable"); ui.consent(false); await toggle().onclick();
    assert.equal(toggle()["aria-checked"],"true"); assert.equal(mutationCount("disable"),beforeDisable);
    ui.consent(true); ui.pluginFailure("disable"); await toggle().onclick();
    assert.equal(toggle()["aria-checked"],"true");
    ui.pluginFailure(null); await toggle().onclick();
    assert.equal(toggle()["aria-checked"],"false");
    await find(rows.children[1], "button").find(b=>b.textContent===locales.en.plugin_inspect).onclick();
    const details=find(rows.children[1],"details").find(n=>n.className.includes("plugin-meta"));
    assert.ok(find(details,"p").some(n=>n.textContent.includes(locales.en.plugin_reviewed_fingerprint) && /[a-f0-9]{64}/.test(n.textContent)));
    assert.ok(find(details,"p").some(n=>n.textContent.includes("https://example.invalid/p2mcp")));
    assert.ok(find(details,"p").some(n=>n.textContent.includes(locales.en.plugin_mounts_not_provided)));
    assert.ok(!find(details,"p").some(n=>n.textContent.includes("[mounts]")));
    const before = ui.calls.filter(([p,o])=>p==="/plugins" && o.method==="POST").length;
    const language=ui.elements.get("#language"); language.value="zh-CN"; language.onchange();
    assert.equal(find(rows.children[1], "span")[0].textContent, locales["zh-CN"].plugin_kind_mcp+" · p2mcp");
    assert.ok(find(rows.children[1], "span").some(n => n.className === "ksu-chip version" && n.textContent === "v1.0.0"));
    assert.equal(ui.calls.filter(([p,o])=>p==="/plugins" && o.method==="POST").length,before);
    ui.consent(false); await find(rows.children[1],"button").find(b=>b.textContent===locales["zh-CN"].plugin_remove).onclick();
    assert.equal(mutationCount("remove"),0);
    assert.ok(ui.confirms.at(-1).includes(locales["zh-CN"].plugin_remove_hint));
    ui.consent(true); await find(rows.children[1],"button").find(b=>b.textContent===locales["zh-CN"].plugin_remove).onclick();
    assert.equal(mutationCount("remove"),1);
    assert.equal(find(rows.children[1],"button").some(b=>b.role==="switch"),false);
    assert.ok(find(rows.children[1],"button").some(b=>b.textContent===locales["zh-CN"].plugin_install));
  }
  {
    const ui = await fixture();
    const rows = ui.elements.get("#plugins-rows");
    await ui.elements.get("#plugins-refresh").onclick();
    assert.ok(rows.children[0].children.some(n=>n.textContent===locales.en.runtime_active_bundled));
    assert.ok(find(rows.children[0],"p").some(n=>n.textContent===locales.en.runtime_addon_not_installed));
    assert.ok(rows.children[0].children.includes(ui.elements.get("#runtime-controls")));
    assert.equal(find(rows.children[0],"a")[0].href,"https://github.com/LIghtJUNction/ssmcp-android-unix/releases/latest");
    ui.runtime({id:"ssmcp-unix",kind:"android-runtime",active:"unverified",companion_status:"ready",
      core_version:"v0.30.4",companion_version:"v1.1.0",core_helpers_match:false});
    ui.presetError(true);
    await ui.elements.get("#plugins-refresh").onclick();
    assert.equal(rows.children.length,1);
    assert.ok(rows.children[0].children.some(n=>n.textContent===locales.en.runtime_active_unverified));
    assert.ok(rows.children[0].children.some(n=>n.textContent===locales.en.runtime_addon_ready));
    assert.ok(find(rows.children[0],"p").some(n=>n.textContent.includes("v1.1.0")));
    assert.equal(ui.elements.get("#plugins-message").textContent,locales.en.plugin_failure);
    const language = ui.elements.get("#language"); language.value="zh-CN"; language.onchange();
    assert.ok(rows.children[0].children.some(n=>n.textContent===locales["zh-CN"].runtime_active_unverified));
    assert.equal(ui.calls.filter(([p,o])=>p==="/plugins" && o.method==="POST").length,0);
  }
  {
    const ui = await fixture(true, {languages:["fr-FR","zh-Hant-TW"], dark:true});
    const language = ui.elements.get("#language");
    const theme = ui.elements.get("#theme");
    assert.equal(language.value,"auto");
    assert.equal(theme.value,"system");
    assert.equal(ui.documentElement.lang,"zh-CN");
    assert.equal(ui.documentElement.dataset.theme,"dark");
    assert.deepEqual(ui.preferenceWrites,[]);
    ui.browserLanguage(["fr-FR","en-GB"], "zh-CN");
    ui.systemDark(false);
    assert.equal(ui.documentElement.lang,"en");
    assert.equal(ui.documentElement.dataset.theme,"light");
    assert.deepEqual(ui.preferenceWrites,[]);
    language.value="zh-CN"; await language.onchange();
    theme.value="dark"; await theme.onchange();
    assert.deepEqual(ui.preferenceWrites.at(-1),{language:"zh-CN",theme:"dark"});
    ui.browserLanguage(["en-US"], "en-US"); ui.systemDark(false);
    assert.equal(ui.documentElement.lang,"zh-CN");
    assert.equal(ui.documentElement.dataset.theme,"dark");
    assert.deepEqual(JSON.parse(ui.storage.get("ssmcp-menu-ui-v1")),{language:"zh-CN",theme:"dark"});
  }
  {
    const ui = await fixture();
    const previousRequests = ui.requests.length;
    const initialMutations = ui.calls.filter(([,o])=>["POST","PUT","DELETE"].includes(o.method)).length;
    for (const [page, title] of [["home","SSMCP"], ["relays",locales.en.menu_connections], ["plugins",locales.en.plugins_title], ["settings",locales.en.menu_settings]]) {
      await ui.elements.get("#nav-"+page).onclick();
      assert.equal(ui.elements.get("#page-title").textContent,title);
      assert.equal(ui.elements.get("#connections-page").hidden,page!=="relays");
      assert.equal(ui.elements.get("#plugins").hidden,page!=="plugins");
      assert.equal(ui.elements.get("#settings-page").hidden,page!=="settings");
      assert.equal(ui.elements.get("#nav-"+page)["aria-current"],"page");
      assert.equal(ui.elements.get("#trust").hidden,false);
      if (page!=="home") assert.ok(ui.elements.get("#page-title").focused);
    }
    assert.equal(ui.calls.filter(([,o])=>["POST","PUT","DELETE"].includes(o.method)).length,initialMutations);
    assert.equal(ui.requests.length, previousRequests);
    assert.deepEqual(ui.confirms, []);
    await ui.elements.get("#edit").onclick();
    const editor=ui.elements.get("#config-text"); editor.value+="\n# local unsaved fixture"; editor.oninput();
    await ui.elements.get("#nav-home").onclick();
    assert.equal(ui.elements.get("#settings-page").hidden,false);
    assert.equal(ui.elements.get("#config").hidden,false);
    assert.equal(ui.elements.get("#navigation-message").hidden,false);
    assert.ok(editor.value.includes("local unsaved fixture"));
    ui.consent(true); ui.elements.get("#cancel").onclick();
    await ui.elements.get("#nav-home").onclick();
    assert.equal(ui.elements.get("#settings-page").hidden,true);
    assert.equal(ui.elements.get("#navigation-message").hidden,true);
    const beforeShortcut = ui.calls.filter(([,o])=>["POST","PUT","DELETE"].includes(o.method)).length;
    await ui.elements.get("#home-config").onclick();
    assert.equal(ui.elements.get("#settings-page").hidden,false);
    assert.equal(ui.elements.get("#config").hidden,false);
    assert.equal(ui.calls.filter(([,o])=>["POST","PUT","DELETE"].includes(o.method)).length,beforeShortcut);
    ui.elements.get("#cancel").onclick();
    await ui.elements.get("#nav-home").onclick();
    ui.elements.get("#home-logs").onclick();
    assert.equal(ui.elements.get("#settings-page").hidden,false);
    assert.equal(ui.elements.get("#logs").open,true);
    assert.equal(ui.calls.filter(([,o])=>["POST","PUT","DELETE"].includes(o.method)).length,beforeShortcut);
  }
  {
    // The server copy works across a newly opened menu on another origin.
    // Detection continues if the browser denies storage or matchMedia.
    const ui = await fixture(true,{devicePrefs:{language:"en",theme:"light"},
      languages:["zh-CN"],noStorage:true,noMatchMedia:true});
    assert.equal(ui.documentElement.lang,"en");
    assert.equal(ui.documentElement.dataset.theme,"light");
    assert.deepEqual(ui.preferenceWrites,[]);
    const language=ui.elements.get("#language"), theme=ui.elements.get("#theme");
    language.value="auto"; await language.onchange();
    theme.value="system"; await theme.onchange();
    assert.equal(ui.documentElement.lang,"zh-CN");
    assert.equal(ui.documentElement.dataset.theme,"system");
    assert.deepEqual(ui.preferenceWrites.at(-1),{language:"auto",theme:"system"});
    ui.browserLanguage([], "en-US");
    assert.equal(ui.documentElement.lang,"en");
  }
  {
    const ui = await fixture(true);
    const logs = ui.elements.get("#logs");
    const logEl = ui.elements.get("#log");
    const logFilter = ui.elements.get("#log-filter");
    const logCopy = ui.elements.get("#log-copy");
    assert.equal(logFilter.placeholder, locales.en.log_filter_placeholder);
    assert.equal(logFilter["aria-label"], locales.en.log_filter_placeholder);
    logs.open = true;
    await logs.ontoggle();
    await ui.update({ state: "stopped", start: { key: "start_pending" }, log: "INFO ready\nWARN timeout\nINFO done" });
    assert.equal(logEl.textContent, "INFO ready\nWARN timeout\nINFO done");
    logFilter.value = "warn";
    logFilter.oninput();
    assert.equal(logEl.textContent, "WARN timeout");
    await logCopy.onclick();
    assert.equal(ui.copies.at(-1), "WARN timeout");
    assert.equal(logCopy.textContent, locales.en.log_copied);
    const language = ui.elements.get("#language");
    language.value = "zh-CN";
    await language.onchange();
    assert.equal(logFilter.placeholder, locales["zh-CN"].log_filter_placeholder);
    await logCopy.onclick();
    assert.equal(logCopy.textContent, locales["zh-CN"].log_copied);
  }
  console.log("PASS Android menu Bash and sudo settings, app install/check, trust, relay status, isolated sign-in, code expiry, retry, draft recovery, lazy logs, plugin runtime, localized system language/theme and background polling");
}

main().catch(error => { console.error(error); process.exitCode = 1; });
