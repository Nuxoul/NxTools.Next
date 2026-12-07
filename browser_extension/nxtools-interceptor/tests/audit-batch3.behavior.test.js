"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { loadBackground, EXTENSION_ROOT } = require("./harness/load-background.cjs");
const { loadContent } = require("./harness/load-content.cjs");

function createPageHookRealm(options = {}) {
  const intervals = [];
  const timeouts = [];
  let timeoutSerial = 0;
  const messageListeners = [];
  const windowListeners = new Map();
  const documentListeners = new Map();
  const postedMessages = [];
  const dispatched = [];
  const cloneUrls = [];
  const nativeClicks = [];
  function FakeBlob(parts = [], opts = {}) {
    this._text = parts.map((part) => String(part)).join("");
    this.size = opts.sizeOverride ?? Buffer.byteLength(this._text, "utf8");
    this.type = opts.type || "";
    this.text = async () => this._text;
    this.slice = (start, end) => ({
      arrayBuffer: async () => Buffer.from(this._text, "utf8").subarray(start, end)
    });
  }
  function FakeHTMLAnchorElement(attrs = {}) {
    this._attrs = { ...attrs };
    this.href = attrs.href || "";
  }
  FakeHTMLAnchorElement.prototype = {
    click() { nativeClicks.push(this.href); return "native-click"; },
    getAttribute(name) { return this._attrs?.[name] ?? null; },
    hasAttribute(name) { return Boolean(this._attrs && name in this._attrs); },
    closest(selector) { return selector === "a[href]" && this.href ? this : null; }
  };
  const docElementAttrs = { ...(options.docElementAttrs || {}) };
  const originalJsonParse = function originalJsonParse(text) { return JSON.parse(text); };
  let blobSerial = 0;
  const responses = options.responses || {};
  const realm = {
    location: {
      href: options.href || "https://app.example.test/dashboard",
      hostname: options.hostname || "app.example.test",
      origin: options.origin || "https://app.example.test"
    },
    document: {
      readyState: "complete",
      addEventListener(type, fn) {
        if (!documentListeners.has(type)) documentListeners.set(type, []);
        documentListeners.get(type).push(fn);
      },
      querySelectorAll: () => [],
      getElementById: () => null,
      documentElement: {
        getAttribute: (name) => docElementAttrs[name] ?? null,
        setAttribute: (name, value) => { docElementAttrs[name] = String(value); },
        removeAttribute: (name) => { delete docElementAttrs[name]; }
      }
    },
    Element: function FakeElement() {},
    HTMLElement: function FakeHTMLElement() {},
    Node: function FakeNode() {},
    HTMLAnchorElement: FakeHTMLAnchorElement,
    Blob: FakeBlob,
    URL: {
      createObjectURL: () => `blob:https://app.example.test/item-${++blobSerial}`,
      revokeObjectURL() {}
    },
    CustomEvent: class { constructor(type, init) { this.type = type; this.detail = init?.detail; } },
    addEventListener(type, fn) {
      if (type === "message") messageListeners.push(fn);
      if (!windowListeners.has(type)) windowListeners.set(type, []);
      windowListeners.get(type).push(fn);
    },
    dispatchEvent(ev) {
      dispatched.push(ev);
      for (const fn of windowListeners.get(ev.type) || []) fn(ev);
    },
    postMessage(payload) { postedMessages.push(payload); },
    setInterval(fn, ms) { intervals.push({ fn, ms }); return intervals.length; },
    setTimeout(fn, ms) {
      const id = ++timeoutSerial;
      timeouts.push({ id, fn, ms, cleared: false });
      return id;
    },
    clearTimeout(id) {
      const entry = timeouts.find((t) => t.id === id);
      if (entry) entry.cleared = true;
    },
    TextDecoder,
    JSON: { parse: originalJsonParse },
    fetch: async (url) => {
      const target = String(url);
      if (target.startsWith("blob:")) {
        return { ok: false, status: 404, headers: { get: () => "" } };
      }
      const spec = responses[target] || { contentType: "application/json", body: "{\"ok\":true}" };
      return {
        url: target,
        status: 200,
        ok: true,
        headers: {
          get: (name) => {
            const lower = String(name).toLowerCase();
            if (lower === "content-type") return spec.contentType || "";
            if (lower === "content-length") return String(Buffer.byteLength(spec.body || "", "utf8"));
            return null;
          }
        },
        clone() {
          cloneUrls.push(target);
          return {
            text: async () => spec.body || ""
          };
        }
      };
    }
  };
  realm.Element.prototype = { setAttribute() {} };
  const context = vm.createContext(realm);
  realm.window = context;
  realm.globalThis = context;
  const vmWindow = vm.runInContext("window", context);
  vm.runInContext(
    fs.readFileSync(path.join(EXTENSION_ROOT, "page-hook.js"), "utf8"),
    context,
    { filename: "page-hook.js" }
  );
  return {
    realm: context, vmWindow, originalJsonParse, intervals, timeouts, messageListeners,
    windowListeners, documentListeners, postedMessages, dispatched, cloneUrls, nativeClicks,
    FakeBlob, FakeHTMLAnchorElement, docElementAttrs
  };
}

test("Audit3 Task6: page-hook preserves native JSON.parse, narrows fetch inspection, clears revoked Blobs, and skips YouTube polling off-site", async () => {
  const hook = createPageHookRealm({
    responses: {
      "https://app.example.test/api/users": { contentType: "application/json", body: "{\"users\":[1,2,3]}" },
      "https://app.example.test/bundle.js": { contentType: "application/javascript", body: "console.log('hi')" },
      "https://cdn.example.test/live/index.m3u8": {
        contentType: "application/vnd.apple.mpegurl",
        body: "#EXTM3U\nhttps://cdn.example.test/live/seg0.ts\n"
      },
      "https://api.bilibili.com/x/player/playurl?bvid=1": {
        contentType: "application/json",
        body: JSON.stringify({ data: { durl: [{ url: "https://cdn.example.test/clip.mp4" }] } })
      }
    }
  });

  assert.equal(hook.realm.JSON.parse, hook.originalJsonParse, "global JSON.parse must remain untouched");
  assert.equal(hook.intervals.length, 0, "non-YouTube pages must not install a 5s polling interval");

  await hook.realm.window.fetch("https://app.example.test/api/users");
  await hook.realm.window.fetch("https://app.example.test/bundle.js");
  assert.deepEqual(hook.cloneUrls, [], "ordinary JSON and JS responses must not be cloned or read");

  await hook.realm.window.fetch("https://cdn.example.test/live/index.m3u8");
  await hook.realm.window.fetch("https://api.bilibili.com/x/player/playurl?bvid=1");
  assert.deepEqual(hook.cloneUrls, [
    "https://cdn.example.test/live/index.m3u8",
    "https://api.bilibili.com/x/player/playurl?bvid=1"
  ]);

  const blobUrl = hook.realm.URL.createObjectURL(new hook.FakeBlob(["hello"], { type: "application/pdf" }));
  hook.realm.URL.revokeObjectURL(blobUrl);

  for (const listener of hook.messageListeners) {
    listener({
      source: hook.vmWindow,
      data: { __nxtoolsBlobInfoRequest: true, token: "revoked-check", url: blobUrl }
    });
  }
  for (let i = 0; i < 6; i += 1) {
    await new Promise((resolve) => setImmediate(resolve));
  }
  const reply = hook.postedMessages.find((msg) => msg.__nxtoolsBlobInfoResponse && msg.token === "revoked-check");
  assert.ok(reply, "blob info request answered");
  assert.equal(reply.ok, false, "revoked object URL must no longer be retained in objectUrlBlobs");
});

test("Audit3 Task6: non-media pages schedule zero overlay rAF reflows on load and scroll", () => {
  const f = loadContent({ href: "https://docs.example.test/guide" });
  assert.equal(f.intervals.length, 0, "no global setInterval polling");
  assert.equal(f.rafCount, 0, "no overlay rAF scheduled on non-media page load");
  f.fire("scroll");
  f.fire("resize");
  assert.equal(f.rafCount, 0, "scrolling non-media page schedules zero overlay rAF reflows");
  assert.equal(f.timeouts.filter((t) => !t.cleared).length, 0, "scrolling non-media page creates zero timers");
});

test("Audit3 Task6: background relies on static content_scripts instead of re-injecting on tab activation, focus or navigation", async () => {
  const tab = { id: 5, active: true, url: "https://example.test/article" };
  const bg = loadBackground({ chrome: { tabs: [tab] } });
  await bg.settle();

  const contentScriptInjections = () => bg.chrome.callsNamed("scripting.executeScript")
    .filter((call) => Array.isArray(call.args[0]?.files) && call.args[0].files.includes("content-script.js"));

  assert.equal(contentScriptInjections().length, 0, "startup does not blindly inject content script bundle");

  bg.chrome.api.tabs.onActivated.fire({ tabId: 5 });
  bg.chrome.api.windows.onFocusChanged.fire(1);
  bg.chrome.api.webNavigation.onCommitted.fire({ tabId: 5, frameId: 0, url: "https://example.test/next" });
  bg.chrome.api.webNavigation.onHistoryStateUpdated.fire({ tabId: 5, frameId: 0, url: "https://example.test/next#section" });
  await bg.settle();

  assert.equal(contentScriptInjections().length, 0, "tab activation/focus/navigation must not re-inject 11 content scripts");

  // scanTabForResources probes first via tabs.sendMessage and skips injectContentBridge when receiver replies ok.
  bg.chrome.setTabMessageHandler((_tabId, message) => (message.type === "content_scan_now" ? { ok: true, count: 0 } : undefined));
  await bg.evaluate("scanTabForResources(5, true)");
  assert.equal(contentScriptInjections().length, 0, "scanTabForResources skips injection when static content script responds");

  // When a pre-existing tab has no receiver, scanTabForResources falls back to injectContentBridge once.
  bg.chrome.setTabMessageHandler(() => {
    bg.chrome.api.runtime.lastError = { message: "Could not establish connection. Receiving end does not exist." };
    return undefined;
  });
  await bg.evaluate("scanTabForResources(5, true)");
  bg.chrome.api.runtime.lastError = null;
  assert.equal(contentScriptInjections().length, 1, "scanTabForResources injects on demand only when no receiver exists");
});

test("Audit3 Task7: disabledSites zero-intervenes on anchor clicks and code browsing routes avoid hard interception", () => {
  function clickAnchor(fixture, attrs) {
    const anchor = new fixture.HTMLAnchorElement(attrs);
    let prevented = false;
    let stopped = false;
    const event = {
      isTrusted: true,
      defaultPrevented: false,
      button: 0,
      altKey: false,
      ctrlKey: false,
      metaKey: false,
      shiftKey: false,
      target: anchor,
      preventDefault() { prevented = true; this.defaultPrevented = true; },
      stopPropagation() { stopped = true; },
      stopImmediatePropagation() { stopped = true; }
    };
    const before = fixture.messages.length;
    fixture.fire("click", event);
    const directMessages = fixture.messages.slice(before).filter((m) => m.type === "content_direct_download_request");
    return { prevented, stopped, directMessages };
  }

  // 1. Site disabled in storage at startup: zero preventDefault even on download-attributed anchor.
  const disabledFixture = loadContent({
    href: "https://disabled.example.test/files",
    storage: { nxtools_disabled_sites: ["disabled.example.test"] }
  });
  const onDisabled = clickAnchor(disabledFixture, {
    href: "https://disabled.example.test/archive.zip",
    download: "archive.zip"
  });
  assert.equal(onDisabled.prevented, false, "disabled site must not call preventDefault");
  assert.equal(onDisabled.directMessages.length, 0, "disabled site must not send direct download request");

  // 2. Live storage change toggling disabledSites updates content-script immediately.
  const liveFixture = loadContent({ href: "https://github.com/org/repo" });
  const githubBlob = clickAnchor(liveFixture, {
    href: "https://github.com/org/repo/blob/main/release.zip"
  });
  assert.equal(githubBlob.prevented, false, "GitHub /blob/ file view must not be hard-intercepted");
  assert.equal(githubBlob.directMessages.length, 0);

  const gitlabTree = clickAnchor(liveFixture, {
    href: "https://gitlab.com/org/repo/-/tree/main/pkg.tar.gz"
  });
  assert.equal(gitlabTree.prevented, false, "GitLab /-/tree/ view must not be hard-intercepted");

  const giteeBlob = clickAnchor(liveFixture, {
    href: "https://gitee.com/org/repo/blob/master/manual.pdf"
  });
  assert.equal(giteeBlob.prevented, false, "Gitee /blob/ view must not be hard-intercepted");

  // Genuine direct download link on enabled site still intercepts.
  const genuineDirect = clickAnchor(liveFixture, {
    href: "https://github.com/org/repo/releases/download/v1.0/app.zip"
  });
  assert.equal(genuineDirect.prevented, true, "genuine direct release download intercepts");
  assert.equal(genuineDirect.directMessages.length, 1);

  // Now disable github.com via storage.onChanged: even explicit download link becomes zero-intervention.
  liveFixture.fireStorageChange({ nxtools_disabled_sites: { oldValue: [], newValue: ["github.com"] } }, "local");
  const afterDisable = clickAnchor(liveFixture, {
    href: "https://github.com/org/repo/releases/download/v1.0/app.zip",
    download: "app.zip"
  });
  assert.equal(afterDisable.prevented, false, "live-disabled site stops intercepting clicks immediately");
  assert.equal(afterDisable.directMessages.length, 0);
});

test("Audit3 Task8: SW wake restores resources without persisting credentials and falls back to live tab cookie store for single and batch sends", async () => {
  const URL_SINGLE = "https://files.example.test/protected-single.zip";
  const URL_BATCH = "https://files.example.test/protected-batch.zip";
  const tab = {
    id: 7,
    active: true,
    url: "https://files.example.test/downloads",
    cookieStoreId: "firefox-container-2",
    incognito: false
  };
  function desktopResponder(message) {
    if (message.type === "create_task") {
      return { ok: true, accepted: true, handoffId: message.payload.handoffId, taskId: "task-single" };
    }
    if (message.type === "create_tasks") {
      return {
        ok: true,
        data: {
          queued: true,
          items: message.payload.items.map((item) => ({
            handoffId: item.handoffId,
            accepted: true,
            taskId: `batch-${item.handoffId}`
          }))
        }
      };
    }
    return { ok: true, data: { tasks: [] } };
  }

  // Session 1: capture resources and persist sanitized projection to storage.local.
  const first = loadBackground({ browser: "firefox", desktop: { respond: desktopResponder }, chrome: { tabs: [tab] } });
  await first.settle();
  for (const [reqId, url] of [["req-1", URL_SINGLE], ["req-2", URL_BATCH]]) {
    const details = {
      requestId: reqId,
      url,
      tabId: tab.id,
      cookieStoreId: tab.cookieStoreId,
      type: "media",
      requestHeaders: [
        { name: "Authorization", value: "Bearer secret-token" },
        { name: "Referer", value: "https://files.example.test/private-ref" }
      ]
    };
    first.chrome.api.webRequest.onBeforeSendHeaders.fire(details);
    first.chrome.api.webRequest.onResponseStarted.fire({
      ...details,
      statusCode: 200,
      responseHeaders: [{ name: "Content-Type", value: "application/zip" }]
    });
  }
  await first.settle();
  first.clock.advance(5000);
  await first.settle();

  const persistedSnapshot = JSON.parse(JSON.stringify(first.chrome.storage.local));
  const serialized = JSON.stringify(persistedSnapshot);
  assert.ok(serialized.includes(URL_SINGLE) && serialized.includes(URL_BATCH), "resource URLs persisted for SW wake");
  assert.ok(!serialized.includes("cookieContext"), "storage.local must not persist cookieContext");
  assert.ok(!serialized.includes("requestHeaders"), "storage.local must not persist requestHeaders");
  assert.ok(!serialized.includes("secret-token"), "storage.local must not persist Authorization header");
  assert.ok(!serialized.includes("private-ref"), "storage.local must not persist referer");
  assert.ok(!serialized.includes("firefox-container-2"), "storage.local must not persist cookieStoreId");

  // Session 2: fresh SW wakes up from sanitized storage.local while tab 7 is still open.
  const woken = loadBackground({
    browser: "firefox",
    desktop: { respond: desktopResponder },
    chrome: { tabs: [tab], storage: persistedSnapshot }
  });
  await woken.settle();
  const queries = [];
  woken.chrome.api.cookies.getAll = async (query) => {
    queries.push(JSON.parse(JSON.stringify(query)));
    return [{ name: "sid", value: `live-${query.storeId}`, path: "/", httpOnly: true }];
  };

  const singleResult = await woken.sendRuntimeMessage(
    { type: "popup_send_resource", resourceId: `7:${URL_SINGLE}` },
    woken.senders.popup()
  );
  assert.equal(singleResult.ok, true);
  const singlePayload = woken.desktop.requestsOfType("create_task").at(-1)?.message.payload;
  assert.equal(singlePayload?.cookie, "sid=live-firefox-container-2", "single send falls back to live tab cookie store after SW wake");

  const batchResult = await woken.realm.sendResourcesBatch([`7:${URL_BATCH}`]);
  assert.equal(batchResult.ok, true);
  const batchPayload = woken.desktop.requestsOfType("create_tasks").at(-1)?.message.payload.items[0];
  assert.equal(batchPayload?.cookie, "sid=live-firefox-container-2", "batch send falls back to live tab cookie store after SW wake");
  assert.ok(queries.length >= 2 && queries.every((q) => q.storeId === "firefox-container-2"));

  // Session 3: if tab 7 was closed while SW slept, fallback MUST NOT guess a default cookie jar.
  const closedTabWake = loadBackground({
    browser: "firefox",
    desktop: { respond: desktopResponder },
    chrome: { tabs: [], storage: persistedSnapshot }
  });
  await closedTabWake.settle();
  const closedQueries = [];
  closedTabWake.chrome.api.cookies.getAll = async (query) => {
    closedQueries.push(query);
    return [{ name: "sid", value: "wrong-default", path: "/" }];
  };
  const closedResult = await closedTabWake.sendRuntimeMessage(
    { type: "popup_send_resource", resourceId: `7:${URL_SINGLE}` },
    closedTabWake.senders.popup()
  );
  assert.equal(closedResult.ok, true);
  assert.equal(closedQueries.length, 0, "closed tab after SW wake must not query any default cookie store");
  assert.ok(!closedTabWake.desktop.requestsOfType("create_task").at(-1)?.message.payload?.cookie);
});

test("Audit3 Follow-Up #6: historyState sync avoids echo double-wipe, video unmount hides overlay, content_scan_now awaits hydration, and page-hook covers Douyin + TTL renewal + media LRU", async () => {
  // 1. background.js onHistoryStateUpdated sends background_page_navigated to tab after clearing resources.
  const tabMessages = [];
  const bg = loadBackground({ chrome: { tabs: [{ id: 9, active: true, url: "https://spa.example.test/v/1" }] } });
  await bg.settle();
  bg.chrome.setTabMessageHandler((tabId, msg) => {
    tabMessages.push({ tabId, msg });
    return { ok: true };
  });
  bg.chrome.api.webNavigation.onHistoryStateUpdated.fire({
    tabId: 9,
    frameId: 0,
    url: "https://spa.example.test/v/2"
  });
  await bg.settle();
  assert.ok(
    tabMessages.some((entry) => entry.tabId === 9 && entry.msg?.type === "background_page_navigated" && entry.msg.href === "https://spa.example.test/v/2"),
    "onHistoryStateUpdated must notify content-script via background_page_navigated"
  );

  // 2. content-script receiving background_page_navigated updates lastPageKey without echoing content_page_context_changed.
  const spa = loadContent({ href: "https://spa.example.test/v/1" });
  const beforeMsgs = spa.messages.length;
  spa.realm.location.href = "https://spa.example.test/v/2";
  const navReply = spa.dispatch({ type: "background_page_navigated", href: "https://spa.example.test/v/2" });
  assert.equal(navReply?.ok, true);
  spa.fire("nxtools-media-candidate", {
    detail: { url: "https://cdn.example.test/video-2.mp4", mime: "video/mp4", size: 4096 }
  });
  const afterNavMessages = spa.messages.slice(beforeMsgs);
  assert.equal(
    afterNavMessages.filter((m) => m.type === "content_page_context_changed").length,
    0,
    "background_page_navigated must not echo content_page_context_changed back to wipe new streams"
  );
  assert.ok(
    afterNavMessages.some((m) => m.type === "content_media_resource" && m.payload?.url === "https://cdn.example.test/video-2.mp4"),
    "new stream on navigated SPA page must still be reported"
  );

  // 3. MutationObserver inspects removedNodes so unmounting <video> hides stale overlay & prunes its candidate.
  const modal = loadContent({ href: "https://player.example.test/watch" });
  const video = new modal.HTMLVideoElement({ src: "https://cdn.example.test/modal-clip.mp4" });
  video.currentSrc = "https://cdn.example.test/modal-clip.mp4";
  video.readyState = 2;
  modal.elements.push(video);
  modal.dispatch({ type: "content_scan_now" });
  modal.flushRaf();
  const overlayHost = modal.realm.document.documentElement.children.find((el) => el.id === "nxToolsMediaDownload");
  assert.ok(overlayHost, "overlay host created for active <video>");
  assert.equal(overlayHost.style.display, "block", "overlay visible while <video> is mounted");
  const rafBeforeRemove = modal.rafCount;
  modal.elements.length = 0;
  for (const obs of modal.observers) {
    obs.fn([{ type: "childList", addedNodes: [], removedNodes: [video] }]);
  }
  assert.ok(modal.rafCount > rafBeforeRemove, "removing <video> must schedule overlay update");
  modal.flushRaf();
  assert.equal(overlayHost.style.display, "none", "unmounting <video> must hide stale overlay");

  // 4. Async storage.local.get hydration delays initial scanPage and content_scan_now on disabled sites.
  const deferredStorageCallbacks = [];
  const asyncMessages = [];
  const asyncRuntimeListeners = [];
  const asyncElements = [];
  const asyncRoot = path.resolve(EXTENSION_ROOT);
  class AsyncEl {
    constructor(tag = "div", attrs = {}) { this.tagName = tag.toUpperCase(); this.attributes = { ...attrs }; this.style = {}; this.children = []; }
    getAttribute(name) { return this.attributes[name] ?? null; }
    hasAttribute(name) { return name in this.attributes; }
    setAttribute(name, value) { this.attributes[name] = String(value); }
    removeAttribute(name) { delete this.attributes[name]; }
    querySelectorAll() { return []; }
    getBoundingClientRect() { return { width: 320, height: 180, left: 0, top: 0, right: 320, bottom: 180 }; }
    appendChild(c) { this.children.push(c); }
    remove() {}
  }
  class AsyncVideo extends AsyncEl { constructor(attrs) { super("video", attrs); } }
  asyncElements.push(new AsyncVideo({ src: "https://cdn.example.test/blocked-early.mp4" }));
  const asyncDoc = {
    title: "async",
    readyState: "complete",
    visibilityState: "visible",
    documentElement: new AsyncEl("html"),
    addEventListener() {},
    getElementById: () => null,
    querySelector: () => null,
    createElement: (tag) => new AsyncEl(tag),
    querySelectorAll: (sel) => (sel === "*" ? asyncElements : asyncElements.filter((e) => sel.includes(e.tagName.toLowerCase())))
  };
  const asyncRealm = {
    console, URL, TextDecoder, TextEncoder, AbortController,
    Element: AsyncEl, HTMLAnchorElement: AsyncEl, HTMLMediaElement: AsyncEl, HTMLAudioElement: AsyncEl, HTMLVideoElement: AsyncVideo, HTMLImageElement: AsyncEl,
    innerWidth: 900, innerHeight: 900,
    location: { href: "https://muted.example.test/watch", hostname: "muted.example.test" },
    document: asyncDoc, addEventListener() {},
    performance: { timeOrigin: Date.now(), getEntriesByType: () => [] },
    MutationObserver: class { observe() {} },
    PerformanceObserver: class { observe() {} },
    visualViewport: null, requestAnimationFrame: () => 1,
    setTimeout: () => 1, clearTimeout() {}, setInterval: () => 1,
    getComputedStyle: () => ({ backgroundImage: "none" }),
    chrome: {
      runtime: {
        id: "fixture", lastError: null, getURL: () => "data:text/javascript,",
        sendMessage(message, cb) { asyncMessages.push(message); cb?.({ ok: true }); },
        onMessage: { addListener(fn) { asyncRuntimeListeners.push(fn); } }
      },
      storage: {
        local: { get(defaults, cb) { deferredStorageCallbacks.push(() => cb({ ...defaults, nxtools_disabled_sites: ["muted.example.test"] })); } },
        onChanged: { addListener() {} }
      }
    }
  };
  asyncRealm.window = asyncRealm;
  const asyncCtx = vm.createContext(asyncRealm);
  const manifestContent = [...JSON.parse(fs.readFileSync(path.join(asyncRoot, "manifest.json"), "utf8")).content_scripts[0].js];
  if (!manifestContent.includes("content/media-inspection.js")) manifestContent.splice(manifestContent.indexOf("content-script.js"), 0, "content/media-inspection.js");
  for (const file of manifestContent) {
    vm.runInContext(fs.readFileSync(path.join(asyncRoot, file), "utf8"), asyncCtx, { filename: file });
  }
  assert.equal(asyncMessages.filter((m) => m.type === "content_media_resource").length, 0, "initial scanPage must wait for storage hydration");
  let scanReply = null;
  for (const listener of asyncRuntimeListeners) {
    listener({ type: "content_scan_now" }, {}, (reply) => { scanReply = reply; });
  }
  assert.equal(scanReply, null, "content_scan_now must wait until initial storage.local.get hydrates");
  for (const flush of deferredStorageCallbacks) flush();
  assert.deepEqual({ ...scanReply }, { ok: true, count: 0, pageThumbnail: "" });
  assert.equal(asyncMessages.filter((m) => m.type === "content_media_resource").length, 0, "hydrated disabled site captures zero media");

  // 5. page-hook: Douyin feed/post/related/mix endpoints, pendingDownloadBlobs TTL renewal, and bounded revoked media Blob LRU.
  const douyinUrls = [
    "https://www.douyin.com/aweme/v1/web/tab/feed/?count=10",
    "https://www.douyin.com/aweme/v1/web/module/feed/?count=10",
    "https://www.douyin.com/aweme/v1/web/aweme/post/?sec_user_id=1",
    "https://www.douyin.com/aweme/v1/web/aweme/related/?aweme_id=1",
    "https://www.douyin.com/aweme/v1/web/mix/aweme/?mix_id=1"
  ];
  const douyinResponses = {};
  for (const [idx, u] of douyinUrls.entries()) {
    douyinResponses[u] = {
      contentType: "application/json",
      body: JSON.stringify({ aweme_list: [{ video: { play_addr: { url_list: [`https://v26.douyinvod.com/clip-${idx}.mp4`] } } }] })
    };
  }
  const hook = createPageHookRealm({ responses: douyinResponses });
  for (const u of douyinUrls) {
    await hook.realm.window.fetch(u);
  }
  assert.deepEqual(hook.cloneUrls, douyinUrls, "all common Douyin feed/list endpoints must be inspected");

  // Pending download Blob TTL renewal on info + chunk access.
  const dlBlobUrl = hook.realm.URL.createObjectURL(new hook.FakeBlob(["0123456789abcdef"], { type: "application/octet-stream" }));
  const dlAnchor = new hook.FakeHTMLAnchorElement({ href: dlBlobUrl, download: "archive.bin" });
  dlAnchor.click();
  hook.realm.URL.revokeObjectURL(dlBlobUrl);
  const pinTimer1 = hook.timeouts.at(-1);
  assert.ok(pinTimer1 && pinTimer1.ms === 30_000 && !pinTimer1.cleared);
  for (const listener of hook.messageListeners) {
    listener({ source: hook.vmWindow, data: { __nxtoolsBlobInfoRequest: true, token: "ttl-info", url: dlBlobUrl } });
  }
  for (let i = 0; i < 4; i += 1) await new Promise((r) => setImmediate(r));
  assert.equal(pinTimer1.cleared, true, "__nxtoolsBlobInfoRequest must renew pendingDownloadBlobs TTL");
  const pinTimer2 = hook.timeouts.at(-1);
  assert.ok(pinTimer2 && pinTimer2.id !== pinTimer1.id && !pinTimer2.cleared);
  for (const listener of hook.messageListeners) {
    listener({
      source: hook.vmWindow,
      data: { __nxtoolsBlobChunkRequest: true, token: "ttl-chunk", url: dlBlobUrl, offset: 0, length: 8, expectedSize: 16 }
    });
  }
  for (let i = 0; i < 4; i += 1) await new Promise((r) => setImmediate(r));
  assert.equal(pinTimer2.cleared, true, "__nxtoolsBlobChunkRequest must renew pendingDownloadBlobs TTL");

  // Revoked media Blob bounded LRU (keeps recent <= 8 video/audio Blobs, evicts oldest, never keeps non-media Blobs).
  const mediaBlobUrls = [];
  for (let i = 0; i < 10; i += 1) {
    const u = hook.realm.URL.createObjectURL(new hook.FakeBlob([`video-bytes-${i}`], { type: "video/mp4" }));
    hook.realm.URL.revokeObjectURL(u);
    mediaBlobUrls.push(u);
  }
  for (const [label, target] of [["evicted", mediaBlobUrls[0]], ["retained", mediaBlobUrls[9]]]) {
    for (const listener of hook.messageListeners) {
      listener({ source: hook.vmWindow, data: { __nxtoolsBlobInfoRequest: true, token: `lru-${label}`, url: target } });
    }
  }
  for (let i = 0; i < 6; i += 1) await new Promise((r) => setImmediate(r));
  const evictedReply = hook.postedMessages.find((m) => m.__nxtoolsBlobInfoResponse && m.token === "lru-evicted");
  const retainedReply = hook.postedMessages.find((m) => m.__nxtoolsBlobInfoResponse && m.token === "lru-retained");
  assert.equal(evictedReply?.ok, false, "oldest revoked media Blob beyond cap 8 must be evicted");
  assert.equal(retainedReply?.ok, true, "recent revoked video/mp4 Blob must remain readable via bounded LRU");
});

test("Audit3 Follow-Up #7: captureExcludedSites wildcards and disabledSites bypass blob: and direct <a> clicks in both content-script and page-hook", () => {
  const excluded = loadContent({
    href: "https://files.corp.example.test/docs",
    storage: { captureExcludedSites: "*.corp.example.test\nprivate.example.org" }
  });
  assert.equal(
    excluded.realm.document.documentElement.getAttribute("data-nxtools-site-disabled"),
    "1",
    "content-script must publish blocked site state to page-hook via documentElement attribute"
  );
  const anchor = new excluded.HTMLAnchorElement({
    href: "https://files.corp.example.test/report.zip",
    download: "report.zip"
  });
  let prevented = false;
  let stopped = false;
  const before = excluded.messages.length;
  excluded.fire("click", {
    isTrusted: true, defaultPrevented: false, button: 0,
    altKey: false, ctrlKey: false, metaKey: false, shiftKey: false,
    target: anchor,
    preventDefault() { prevented = true; this.defaultPrevented = true; },
    stopPropagation() { stopped = true; },
    stopImmediatePropagation() { stopped = true; }
  });
  assert.equal(prevented, false, "captureExcludedSites wildcard match must not preventDefault");
  assert.equal(stopped, false, "captureExcludedSites wildcard match must not stopPropagation");
  excluded.fire("nxtools-blob-download-request", {
    detail: { url: "blob:https://files.corp.example.test/abc", filename: "report.bin" }
  });
  assert.equal(
    excluded.messages.slice(before).filter((m) => m.type === "content_direct_download_request" || m.type === "content_blob_download_request").length,
    0,
    "excluded site must forward neither direct nor blob download requests"
  );

  // page-hook respects blocked site state (via DOM attribute and nxtools-site-policy event) for blob: anchors.
  const hook = createPageHookRealm({ docElementAttrs: { "data-nxtools-site-disabled": "1" } });
  const blobUrl = hook.realm.URL.createObjectURL(new hook.FakeBlob(["secret"], { type: "application/octet-stream" }));
  const blobAnchor = new hook.FakeHTMLAnchorElement({ href: blobUrl, download: "secret.bin" });
  const clickRes = blobAnchor.click();
  assert.equal(clickRes, "native-click", "programmatic blob anchor.click() must pass straight through to browser on blocked site");
  assert.deepEqual(hook.nativeClicks, [blobUrl]);
  let docPrevented = false;
  let docStopped = false;
  for (const listener of hook.documentListeners.get("click") || []) {
    listener({
      target: blobAnchor,
      preventDefault() { docPrevented = true; },
      stopImmediatePropagation() { docStopped = true; }
    });
  }
  assert.equal(docPrevented, false, "page-hook must not preventDefault blob click on blocked site");
  assert.equal(docStopped, false, "page-hook must not stopImmediatePropagation blob click on blocked site");
  assert.equal(
    hook.dispatched.filter((ev) => ev.type === "nxtools-blob-download-request").length,
    0,
    "page-hook must not emit nxtools-blob-download-request on blocked site"
  );
});

test("Audit3 Follow-Up #8: explicit cookieContext:null never falls back to tabId, SW wake recovers live Referer in memory only, and cold entry points await ensurePersistentResourcesLoaded", async () => {
  const URL_DENIED_SINGLE = "https://files.example.test/no-cookies-single.zip";
  const URL_DENIED_BATCH = "https://files.example.test/no-cookies-batch.zip";
  const URL_RESTORED_SINGLE = "https://files.example.test/restored-single.mp4";
  const URL_RESTORED_BATCH = "https://files.example.test/restored-batch.mp4";
  const URL_RESTORED_PAGE = "https://files.example.test/restored-page.mp4";
  const tab = {
    id: 11,
    active: true,
    url: "https://files.example.test/gallery/42",
    title: "Gallery 42",
    cookieStoreId: "firefox-container-5",
    incognito: false
  };
  function desktopResponder(message) {
    if (message.type === "create_task") {
      return { ok: true, accepted: true, handoffId: message.payload.handoffId, taskId: "t1" };
    }
    if (message.type === "create_tasks") {
      return {
        ok: true,
        data: {
          queued: true,
          items: message.payload.items.map((item) => ({ handoffId: item.handoffId, accepted: true, taskId: `b-${item.handoffId}` }))
        }
      };
    }
    return { ok: true, data: { tasks: [] } };
  }

  // 1. Explicit cookieContext: null must NOT fall back to tabId even when tab 11 is open and includeCookies is true.
  const strictBg = loadBackground({ browser: "firefox", desktop: { respond: desktopResponder }, chrome: { tabs: [tab] } });
  await strictBg.settle();
  const strictCookieQueries = [];
  strictBg.chrome.api.cookies.getAll = async (q) => {
    strictCookieQueries.push(q);
    return [{ name: "sid", value: "should-not-leak", path: "/" }];
  };
  const strictNow = strictBg.realm.Date.now();
  strictBg.realm.cacheResource({
    id: `11:${URL_DENIED_SINGLE}`,
    tabId: 11,
    url: URL_DENIED_SINGLE,
    filename: "no-cookies-single.zip",
    cookieContext: null,
    capturedAt: strictNow
  });
  strictBg.realm.cacheResource({
    id: `11:${URL_DENIED_BATCH}`,
    tabId: 11,
    url: URL_DENIED_BATCH,
    filename: "no-cookies-batch.zip",
    cookieContext: null,
    capturedAt: strictNow
  });
  const deniedSingle = await strictBg.realm.sendResource(`11:${URL_DENIED_SINGLE}`);
  assert.equal(deniedSingle.ok, true);
  const deniedBatch = await strictBg.realm.sendResourcesBatch([`11:${URL_DENIED_BATCH}`]);
  assert.equal(deniedBatch.ok, true, JSON.stringify(deniedBatch));
  assert.equal(strictCookieQueries.length, 0, "explicit cookieContext:null must never fall back to live tab cookie store");
  assert.ok(!strictBg.desktop.requestsOfType("create_task").at(-1)?.message.payload?.cookie);
  assert.ok(!strictBg.desktop.requestsOfType("create_tasks").at(-1)?.message.payload?.items?.[0]?.cookie);

  // 2. Cold SW wake: sendResource, sendResourcesBatch, and downloadPageMedia await ensurePersistentResourcesLoaded()
  //    AND recover live Referer / sourcePageUrl in memory without persisting them back to storage.local.
  const now = strictNow;
  const persistedStorage = {
    nxtools_resource_cache: {
      11: [
        { id: `11:${URL_RESTORED_SINGLE}`, tabId: 11, url: URL_RESTORED_SINGLE, filename: "restored-single.mp4", mime: "video/mp4", size: 1024 * 1024, capturedAt: now },
        { id: `11:${URL_RESTORED_BATCH}`, tabId: 11, url: URL_RESTORED_BATCH, filename: "restored-batch.mp4", mime: "video/mp4", size: 1024 * 1024, capturedAt: now },
        { id: `11:${URL_RESTORED_PAGE}`, tabId: 11, url: URL_RESTORED_PAGE, filename: "restored-page.mp4", mime: "video/mp4", size: 1024 * 1024, capturedAt: now }
      ]
    },
    nxtools_last_active_tab: 11
  };
  const coldBg = loadBackground({
    browser: "firefox",
    desktop: { respond: desktopResponder },
    chrome: { tabs: [tab], storage: persistedStorage }
  });
  coldBg.chrome.api.cookies.getAll = async (q) => [{ name: "sid", value: `live-${q.storeId}`, path: "/" }];

  // Call immediately BEFORE coldBg.settle() to prove cold wake awaits ensurePersistentResourcesLoaded().
  const [coldSingle, coldBatch, coldPageMedia] = await Promise.all([
    coldBg.realm.sendResource(`11:${URL_RESTORED_SINGLE}`),
    coldBg.realm.sendResourcesBatch([`11:${URL_RESTORED_BATCH}`]),
    coldBg.realm.downloadPageMedia({ tab }, { selectedResourceId: `11:${URL_RESTORED_PAGE}` })
  ]);
  assert.equal(coldSingle.ok, true, "cold SW sendResource must await persistent resource load");
  assert.equal(coldBatch.ok, true, "cold SW sendResourcesBatch must await persistent resource load");
  assert.equal(coldPageMedia.ok, true, "cold SW downloadPageMedia must await persistent resource load");

  const recoveredSingle = coldBg.desktop.requestsOfType("create_task")
    .find((req) => req.message.payload?.url === URL_RESTORED_SINGLE)?.message.payload;
  assert.equal(recoveredSingle?.headers?.referer, tab.url, "SW wake single send must recover live tab Referer");
  assert.equal(recoveredSingle?.sourcePageUrl, tab.url);
  assert.equal(recoveredSingle?.sourcePageTitle, tab.title);
  assert.equal(recoveredSingle?.cookie, "sid=live-firefox-container-5");

  const recoveredBatch = coldBg.desktop.requestsOfType("create_tasks")[0]?.message.payload?.items?.[0];
  assert.equal(recoveredBatch?.headers?.referer, tab.url, "SW wake batch send must recover live tab Referer");
  assert.equal(recoveredBatch?.referrer, tab.url);
  assert.equal(recoveredBatch?.sourcePageUrl, tab.url);
  assert.equal(recoveredBatch?.sourcePageTitle, tab.title);

  // Ensure live Referer/pageUrl/cookieContext were NEVER persisted back into chrome.storage.local.
  coldBg.clock.advance(5000);
  await coldBg.settle();
  const persistedAfterSend = JSON.stringify(coldBg.chrome.storage.local);
  assert.ok(!persistedAfterSend.includes("gallery/42"), "live tab Referer/pageUrl must never be persisted back to storage.local");
  assert.ok(!persistedAfterSend.includes("Gallery 42"), "live tab title must never be persisted back to storage.local");
  assert.ok(!persistedAfterSend.includes("cookieContext"), "cookieContext must never be persisted to storage.local");
  assert.ok(!persistedAfterSend.includes("requestHeaders"), "requestHeaders must never be persisted to storage.local");
});
