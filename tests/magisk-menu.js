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

async function fixture(initiallyConnected = true) {
  const elements = new Map();
  for (const [, id] of html.matchAll(/\bid="([^"]+)"/g)) {
    elements.set("#" + id, {
      textContent: "", value: "", hidden: ["trust", "config"].includes(id), disabled: true,
      dataset: {}, scrollHeight: 0, scrollTop: 0, clientHeight: 0, focus() {},
      set innerHTML(_) { throw new Error("menu must render untrusted strings as text"); },
    });
  }
  const buttons = [...html.matchAll(/<button\b[^>]*\bid="([^"]+)"/g)].map(([, id]) => elements.get("#" + id));
  const translated = [...html.matchAll(/data-i18n="([^"]+)"/g)].map(([, key]) => {
    assert.ok(locales.en[key], key);
    return { dataset: { i18n: key }, textContent: "" };
  });
  let view = { state: "stopped", start: { key: "trust_required" }, trust: structuredClone(peer) };
  const calls = [];
  const confirms = [];
  let consent = true;
  let failure = false;
  let connected = initiallyConnected;
  let statusCode = 200;
  let timerId = 0;
  const timers = new Map();
  const context = vm.createContext({
    document: { documentElement: {}, querySelector: selector => {
      assert.ok(elements.has(selector), selector); return elements.get(selector);
    }, querySelectorAll: selector => selector === "button" ? buttons : translated },
    location: { hash: "#private-menu-token" },
    history: { replaceState(_state, _title, path) { assert.equal(path, "/"); } },
    navigator: { languages: ["en-US"] },
    window: { confirm(question) { confirms.push(question); return consent; } },
    AbortController,
    setTimeout(handler, delay) { timers.set(++timerId, { handler, delay }); return timerId; },
    clearTimeout(id) { timers.delete(id); },
    fetch: async (path, options) => {
      if (!connected) throw new Error("menu expired");
      assert.equal(options.headers.Authorization, "Bearer private-menu-token");
      if (path === "/status") return { ok: statusCode === 200, status: statusCode, json: async () => structuredClone(view) };
      calls.push([path, options]);
      if (path === "/trust/approve" || path === "/trust/reject") {
        if (failure) return { ok: false, status: 409, json: async () => ({ key: "trust_stale" }) };
        view.trust = null;
        view.start = { key: path.endsWith("approve") ? "trust_saved" : "trust_cancelled" };
        return { ok: true };
      }
      assert.equal(path, "/start");
      view.start = { key: "start_pending" };
      return { ok: true };
    },
  });
  vm.runInContext(source, context);
  await new Promise(resolve => setImmediate(resolve));
  return { elements, calls, confirms, timers,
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
    assert.equal(app.elements.get("#trust").hidden, false);
    assert.equal(app.elements.get("#trust-approve").disabled, false);
    assert.equal(app.elements.get("#trust-server").textContent, "https://" + peer.authority);
    assert.equal(app.elements.get("#trust-fingerprint").textContent, peer.fingerprint);
    app.consent(false);
    await app.elements.get("#trust-approve").onclick();
    assert.equal(app.calls.length, 0);
    app.consent(true);
    await app.elements.get("#trust-approve").onclick();
    assert.deepEqual(app.calls.map(([path]) => path), ["/trust/approve", "/start"]);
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
    assert.equal(app.elements.get("#status").textContent, locales.en.status_stopped);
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
  console.log("PASS Android menu trust controls, transient recovery, bounded retry, startup refresh, draft preservation, and expiry");
}

main().catch(error => { console.error(error); process.exitCode = 1; });
