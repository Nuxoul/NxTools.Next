"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const capturePolicy = require("../capture-policy.js");
const { loadBackground, EXTENSION_ROOT } = require("./harness/load-background.cjs");

test("projectResourceForPopup and projectResourceForStorage strip frameUrl and frameDocumentId", () => {
  const resource = {
    id: "7:https://cdn.test/video.mp4",
    url: "https://cdn.test/video.mp4",
    pageUrl: "https://page.test/watch?token=secret",
    referer: "https://page.test/watch?token=secret",
    frameUrl: "https://page.test/watch?token=secret",
    frameDocumentId: "doc-123",
    requestHeaders: { authorization: "Bearer secret" },
    cookieContext: { storeId: "firefox-default" }
  };
  const popup = capturePolicy.projectResourceForPopup(resource);
  const stored = capturePolicy.projectResourceForStorage(resource);
  assert.equal("frameUrl" in popup, false);
  assert.equal("frameDocumentId" in popup, false);
  assert.equal("frameUrl" in stored, false);
  assert.equal("frameDocumentId" in stored, false);
});

test("cross-origin redirect strips Authorization and Cookie headers from redirected capture", async () => {
  const bg = loadBackground({
    chrome: { tabs: [{ id: 7, active: true, url: "https://portal.test/files" }] }
  });
  await bg.settle();
  bg.chrome.api.webRequest.onBeforeSendHeaders.fire({
    requestId: "redir-1",
    tabId: 7,
    type: "media",
    url: "https://portal.test/download/video.mp4",
    requestHeaders: [
      { name: "Authorization", value: "Bearer portal-secret" },
      { name: "Cookie", value: "sid=portal-cookie" },
      { name: "Referer", value: "https://portal.test/files" }
    ]
  });
  bg.chrome.api.webRequest.onBeforeRedirect.fire({
    requestId: "redir-1",
    tabId: 7,
    type: "media",
    url: "https://portal.test/download/video.mp4",
    statusCode: 302,
    responseHeaders: [{ name: "Location", value: "https://cdn.thirdparty.test/signed.mp4" }]
  });
  bg.chrome.api.webRequest.onResponseStarted.fire({
    requestId: "redir-1",
    tabId: 7,
    type: "media",
    url: "https://cdn.thirdparty.test/signed.mp4",
    statusCode: 200,
    responseHeaders: [{ name: "Content-Type", value: "video/mp4" }]
  });
  await bg.settle();
  const captured = bg.evaluate('resourcesById.get("7:https://cdn.thirdparty.test/signed.mp4")');
  assert.ok(captured, "redirected resource is captured");
  assert.equal(captured.requestHeaders.authorization, undefined);
  assert.equal(captured.requestHeaders.cookie, undefined);
  assert.equal(captured.requestHeaders.referer, "https://portal.test/files");
});

test("subframe content_page_context_changed does not wipe tab resources", async () => {
  const bg = loadBackground({
    chrome: { tabs: [{ id: 7, active: true, url: "https://video.test/watch" }] }
  });
  await bg.settle();
  bg.chrome.api.webRequest.onResponseStarted.fire({
    requestId: "vid-1",
    tabId: 7,
    type: "media",
    url: "https://video.test/stream.mp4",
    statusCode: 200,
    responseHeaders: [{ name: "Content-Type", value: "video/mp4" }]
  });
  await bg.settle();
  assert.ok(bg.evaluate('resourcesById.has("7:https://video.test/stream.mp4")'));

  await bg.sendRuntimeMessage(
    { type: "content_page_context_changed", href: "https://ads.test/frame", reason: "navigation" },
    { id: bg.chrome.api.runtime.id, frameId: 5, tab: { id: 7, url: "https://video.test/watch" } }
  );
  assert.ok(bg.evaluate('resourcesById.has("7:https://video.test/stream.mp4")'), "subframe change preserves tab cache");

  await bg.sendRuntimeMessage(
    { type: "content_page_context_changed", href: "https://video.test/next", reason: "navigation" },
    { id: bg.chrome.api.runtime.id, frameId: 0, tab: { id: 7, url: "https://video.test/next" } }
  );
  assert.equal(bg.evaluate('resourcesById.has("7:https://video.test/stream.mp4")'), false, "top-frame navigation clears tab cache");
});

test("getFileExtension ignores dots in parent URL directory segments", async () => {
  const bg = loadBackground();
  await bg.settle();
  assert.equal(bg.realm.getFileExtension("https://example.test/v1.2/download"), "");
  assert.equal(bg.realm.getFileExtension("https://example.test/v1.2/archive.zip?sig=1"), "zip");
  assert.equal(bg.realm.ensureFileNameForUrl("artifact", "https://example.test/v1.2/download", "application/zip"), "artifact.zip");
});

test("popup_media_action forwards content-script failure and popup_clear_resources preserves mobile UA", async () => {
  const dnrCalls = [];
  const bg = loadBackground({
    chrome: {
      tabs: [{ id: 7, active: true, url: "https://site.test/page" }]
    },
    desktop: { respond: () => ({ ok: true, data: { tasks: [] } }) }
  });
  bg.chrome.api.declarativeNetRequest = {
    ResourceType: { MAIN_FRAME: "main_frame" },
    updateSessionRules(rules, cb) { dnrCalls.push(rules); cb(); }
  };
  bg.chrome.api.tabs.sendMessage = (_tabId, _msg, optsOrCb, maybeCb) => {
    const cb = typeof optsOrCb === "function" ? optsOrCb : maybeCb;
    cb({ ok: false, message: "画中画仅支持视频元素" });
  };
  await bg.settle();

  const mediaResult = await bg.sendRuntimeMessage(
    { type: "popup_media_action", index: 0, frameId: 0, payload: { Message: "pip" } },
    bg.senders.popup()
  );
  assert.equal(mediaResult.ok, false);
  assert.equal(mediaResult.message, "画中画仅支持视频元素");

  const toggle = await bg.sendRuntimeMessage(
    { type: "popup_toggle_feature", feature: "mobileUserAgent", currentView: "advanced" },
    bg.senders.popup()
  );
  assert.equal(toggle.operationResult.ok, true);
  assert.equal(bg.evaluate("mobileUserAgentTabs.has(7)"), true);

  await bg.sendRuntimeMessage(
    { type: "popup_clear_resources", tabId: 7, currentView: "resources" },
    bg.senders.popup()
  );
  assert.equal(bg.evaluate("mobileUserAgentTabs.has(7)"), true, "clearing resources must not disable mobile UA");
});

test("Firefox reports unsupported error when toggling mobile User-Agent without declarativeNetRequest", async () => {
  const bg = loadBackground({
    browser: "firefox",
    chrome: { tabs: [{ id: 7, active: true, url: "https://site.test/page" }] },
    desktop: { respond: () => ({ ok: true, data: { tasks: [] } }) }
  });
  bg.chrome.api.declarativeNetRequest = undefined;
  await bg.settle();
  const toggle = await bg.sendRuntimeMessage(
    { type: "popup_toggle_feature", feature: "mobileUserAgent", currentView: "advanced" },
    bg.senders.popup()
  );
  assert.equal(toggle.operationResult.ok, false);
  assert.match(toggle.operationResult.message, /不支持/);
  assert.equal(bg.evaluate("mobileUserAgentTabs.has(7)"), false);
});

test("content_blob_download_request succeeds even when captureResources is disabled", async () => {
  const bg = loadBackground({
    chrome: {
      tabs: [{ id: 7, active: true, url: "https://app.test/export" }],
      storage: { captureResources: false, interceptDownloads: true }
    },
    desktop: {
      respond(message) {
        if (message.type === "prepare_blob_upload") {
          const uploadId = "12345678-1234-4abc-8def-1234567890ab";
          return {
            ok: true,
            data: {
              uploadId,
              uploadUrl: `http://127.0.0.1:45555/nxtools/blob/${uploadId}/${"a".repeat(64)}`,
              maxBytes: 1024 * 1024,
              chunkBytes: 65536
            }
          };
        }
        if (message.type === "commit_blob_upload") {
          return {
            ok: true,
            accepted: true,
            handoffId: message.payload.handoffId,
            taskId: "blob-task-1",
            data: { handoffState: "persisted" }
          };
        }
        return { ok: true };
      }
    }
  });
  const uploadFrames = [];
  bg.chrome.api.webNavigation.getAllFrames = (_details, cb) => cb([{ frameId: 0 }, { frameId: 2 }]);
  bg.chrome.api.tabs.sendMessage = (_tabId, message, optsOrCb, maybeCb) => {
    const opts = typeof optsOrCb === "object" ? optsOrCb : {};
    const cb = typeof optsOrCb === "function" ? optsOrCb : maybeCb;
    if (message.type === "content_blob_info") {
      if (opts.frameId === 2) cb({ ok: true, size: 128, filename: "report.pdf", mime: "application/pdf" });
      else cb({ ok: false, message: "not in frame" });
      return;
    }
    if (message.type === "content_upload_blob") {
      uploadFrames.push(opts.frameId);
      cb({ ok: true, bytes: 128 });
      return;
    }
    cb({ ok: true });
  };
  await bg.settle();

  const res = await bg.sendRuntimeMessage({
    type: "content_blob_download_request",
    payload: { url: "blob:https://app.test/1111", filename: "report.pdf", mime: "application/pdf", size: 128, href: "https://app.test/export" }
  }, { id: bg.chrome.api.runtime.id, frameId: 0, tab: { id: 7, url: "https://app.test/export" } });
  assert.equal(res.ok, true);
  assert.deepEqual(uploadFrames, [2], "upload targets only the frame that owned the blob");
});

test("pickBilibiliTrack ranks non-payload tracks accurately without float precision wipeout", async () => {
  const bg = loadBackground();
  await bg.settle();
  const bigger = { id: "7:big", url: "https://upos-sz.bilivideo.com/big.m4s", mime: "video/mp4", size: 8_000_000, capturedAt: 1000 };
  const smaller = { id: "7:small", url: "https://upos-sz.bilivideo.com/small.m4s", mime: "video/mp4", size: 500_000, capturedAt: 1000 };
  const picked = bg.realm.pickBilibiliTrack([smaller, bigger], "video", new Set(), new Map());
  assert.equal(picked.id, "7:big");
});

test("content helpers preserve CDN srcset commas, narrow direct-download extensions, and reject >4KiB HTML inspection", async () => {
  const realm = { window: {}, location: { href: "https://site.test/page" }, chrome: { runtime: {} }, URL, TextDecoder, AbortController, setTimeout, clearTimeout };
  realm.globalThis = realm;
  const cx = vm.createContext(realm);
  for (const file of ["content/constants.js", "content/media-info.js", "content/media-inspection.js"]) {
    vm.runInContext(fs.readFileSync(path.join(EXTENSION_ROOT, file), "utf8"), cx, { filename: file });
  }
  const { constants, media, mediaInspection } = realm.NxToolsContent;
  assert.equal(constants.DIRECT_DOWNLOAD_EXTENSIONS.has("com"), false);
  assert.equal(constants.DIRECT_DOWNLOAD_EXTENSIONS.has("sh"), false);
  assert.equal(constants.DIRECT_DOWNLOAD_EXTENSIONS.has("ipynb"), false);
  assert.equal(constants.OVERLAY_MEDIA_EXTENSIONS.has("ts"), false);

  const srcset = "/cdn-cgi/image/width=800,quality=80/hero.jpg 1x, /cdn-cgi/image/width=1600,quality=80/hero.jpg 2x";
  assert.equal(media.firstSrcsetUrl(srcset), "/cdn-cgi/image/width=1600,quality=80/hero.jpg");

  // >4 KiB text/html error page must be rejected as unsupported, not ready/file.
  const htmlChunk = new TextEncoder().encode("<html><body>" + "x".repeat(5000) + "</body></html>");
  let readOnce = false;
  cx.fetch = async () => ({
    ok: true,
    headers: { get: (k) => (k.toLowerCase() === "content-type" ? "text/html; charset=utf-8" : "") },
    body: {
      getReader: () => ({
        read: async () => (readOnce ? { done: true } : ((readOnce = true), { done: false, value: htmlChunk })),
        cancel: async () => {},
        releaseLock() {}
      })
    }
  });
  const result = await mediaInspection.inspectMediaResource("https://site.test/login", { pageKey: "" });
  assert.equal(result.ok, false);
  assert.equal(result.inspection.state, "failed");
  assert.equal(result.inspection.reason, "unsupported");
});

test("page-hook skips SSE streams and does not hijack blob preview anchors without download attribute", async () => {
  const dispatched = [];
  let cloneCalled = false;
  const listeners = new Map();
  const fakeAnchor = {
    href: "blob:https://app.test/preview-1",
    getAttribute(name) { return name === "href" ? this.href : null; },
    hasAttribute(name) { return name === "href"; }
  };
  function FakeHTMLAnchorElement() {}
  FakeHTMLAnchorElement.prototype = { click() { return "native-click"; } };
  Object.setPrototypeOf(fakeAnchor, FakeHTMLAnchorElement.prototype);
  function FakeBlob(parts = [], opts = {}) { this.size = 10; this.type = opts.type || ""; }
  const realm = {
    location: { href: "https://app.test/chat" },
    document: { addEventListener() {}, documentElement: {} },
    Element: function FakeElement() {},
    HTMLElement: function FakeHTMLElement() {},
    Node: function FakeNode() {},
    HTMLAnchorElement: FakeHTMLAnchorElement,
    Blob: FakeBlob,
    URL: {
      createObjectURL: () => "blob:https://app.test/preview-1",
      revokeObjectURL() {}
    },
    CustomEvent: class { constructor(type, init) { this.type = type; this.detail = init?.detail; } },
    addEventListener(type, fn) { listeners.set(type, fn); },
    dispatchEvent(ev) { dispatched.push(ev); },
    setInterval() { return 1; },
    setTimeout() { return 1; },
    clearTimeout() {},
    TextDecoder,
    JSON: { parse: JSON.parse },
    fetch: async () => ({
      url: "https://app.test/api/stream",
      status: 200,
      ok: true,
      headers: { get: (k) => (k.toLowerCase() === "content-type" ? "text/event-stream" : null) },
      clone() { cloneCalled = true; return this; }
    })
  };
  realm.window = realm;
  realm.globalThis = realm;
  vm.runInNewContext(fs.readFileSync(path.join(EXTENSION_ROOT, "page-hook.js"), "utf8"), realm, { filename: "page-hook.js" });

  await realm.window.fetch("https://app.test/api/stream");
  assert.equal(cloneCalled, false, "SSE text/event-stream must never be cloned or buffered");

  realm.URL.createObjectURL(new FakeBlob([], { type: "application/pdf" }));
  assert.equal(fakeAnchor.click(), "native-click", "blob anchor without download attribute opens natively");
  assert.equal(dispatched.filter((e) => e.type === "nxtools-blob-download-request").length, 0);
});

test("popup classifies all connection failures as error tone and preserves non-numeric dropTarget defaults", () => {
  const nodes = new Map();
  const makeNode = (id = "") => ({
    id, value: "", checked: false, disabled: false, hidden: false, textContent: "", title: "", dataset: {},
    className: "", children: [],
    classList: { toggle() {}, add() {}, remove() {} },
    setAttribute() {}, getAttribute() { return null; }, removeAttribute() {}, hasAttribute() { return false; },
    addEventListener() {}, append() {}, replaceChildren() {}, querySelectorAll() { return []; }, querySelector() { return null; },
    contains() { return false; }, focus() {}, remove() {}, load() {}
  });
  const getNode = (id) => { if (!nodes.has(id)) nodes.set(id, makeNode(id)); return nodes.get(id); };
  const statusFooter = getNode("statusFooter");
  const document = {
    activeElement: null,
    getElementById: getNode,
    createElement: (tag) => ({ ...makeNode(tag), tagName: tag.toUpperCase() }),
    createElementNS: (_ns, tag) => ({ ...makeNode(tag), tagName: tag.toUpperCase() }),
    querySelector: (sel) => (sel === ".status-footer" ? statusFooter : null),
    querySelectorAll: () => [],
    addEventListener() {}
  };
  const cx = vm.createContext({
    console, URL, document, CSS: { escape: String }, setInterval: () => 1, clearInterval() {},
    setTimeout: () => 1, clearTimeout() {}, window: { close() {} },
    chrome: { storage: { local: { get: async () => ({}), set: async () => {} } }, runtime: { sendMessage: async () => ({}) } }
  });
  for (const file of ["format.js", "dom.js", "render.js", "actions.js"]) {
    vm.runInContext(fs.readFileSync(path.join(EXTENSION_ROOT, "popup", file), "utf8"), cx, { filename: file });
  }
  for (const failureText of ["原生宿主未注册", "扩展连接未获允许", "与 NxTools 的连接已断开", "NxTools 未运行"]) {
    assert.equal(vm.runInContext(`messageTone(${JSON.stringify(failureText)})`, cx), "error", `${failureText} must be error tone`);
  }
  getNode("captureMinimumKiB").value = "0";
  getNode("dropTargetWidth").value = "abc";
  getNode("dropTargetHeight").value = "px";
  const settings = vm.runInContext("collectSettings()", cx);
  assert.equal(settings.dropTargetWidth, 188);
  assert.equal(settings.dropTargetHeight, 86);
  assert.equal(vm.runInContext("selectedMediaIndex", cx), null);
});
