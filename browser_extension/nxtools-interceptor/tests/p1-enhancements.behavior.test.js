"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { loadBackground } = require("./harness/load-background.cjs");
const { loadContent } = require("./harness/load-content.cjs");
const policy = require("../capture-policy.js");

const b64 = (text) => Buffer.from(text, "utf8").toString("base64");

test("P1-6 content script captures subtitle tracks and excludes metadata, chapters and thumbnail sprite tracks", () => {
  const f = loadContent();
  const zhTrack = new f.Element("track", {
    kind: "subtitles",
    srclang: "zh-CN",
    label: "简体中文",
    src: "https://cdn.example.test/subs/zh.vtt"
  });
  const captionTrack = new f.Element("track", {
    kind: "captions",
    srclang: "en",
    label: "English CC",
    src: "https://cdn.example.test/subs/en.srt"
  });
  const defaultKindTrack = new f.Element("track", {
    srclang: "ja",
    src: "https://cdn.example.test/subs/ja.ass"
  });
  const metadataTrack = new f.Element("track", {
    kind: "metadata",
    src: "https://cdn.example.test/meta/events.vtt"
  });
  const chaptersTrack = new f.Element("track", {
    kind: "chapters",
    src: "https://cdn.example.test/meta/chapters.vtt"
  });
  const spriteTrack = new f.Element("track", {
    kind: "subtitles",
    label: "Thumbnails",
    src: "https://cdn.example.test/meta/thumbnails.vtt"
  });
  const storyboardTrack = new f.Element("track", {
    src: "https://cdn.example.test/meta/storyboard_01.vtt"
  });

  f.elements.push(
    zhTrack,
    captionTrack,
    defaultKindTrack,
    metadataTrack,
    chaptersTrack,
    spriteTrack,
    storyboardTrack
  );
  f.dispatch({ type: "content_scan_now" });

  const captured = f.messages
    .filter((message) => message.type === "content_media_resource")
    .map((message) => message.payload);
  const urls = captured.map((item) => item.url);

  assert.ok(urls.includes("https://cdn.example.test/subs/zh.vtt"));
  assert.ok(urls.includes("https://cdn.example.test/subs/en.srt"));
  assert.ok(urls.includes("https://cdn.example.test/subs/ja.ass"));
  assert.ok(!urls.includes("https://cdn.example.test/meta/events.vtt"), "metadata track excluded");
  assert.ok(!urls.includes("https://cdn.example.test/meta/chapters.vtt"), "chapters track excluded");
  assert.ok(!urls.includes("https://cdn.example.test/meta/thumbnails.vtt"), "thumbnail track excluded");
  assert.ok(!urls.includes("https://cdn.example.test/meta/storyboard_01.vtt"), "storyboard track excluded");

  const zh = captured.find((item) => item.url.endsWith("/zh.vtt"));
  assert.equal(zh.elementKind, "subtitle");
  assert.equal(zh.mime, "text/vtt");
  assert.equal(zh.trackLang, "zh-CN");
  assert.equal(zh.trackLabel, "简体中文");
});

test("P1-6 background captures external subtitles via webRequest, classifies as subtitle, keeps cookie isolation and excludes thumbnail tracks", async () => {
  const tab = {
    id: 9,
    active: true,
    url: "https://video.example.test/watch/1",
    title: "Movie",
    cookieStoreId: "firefox-private-9"
  };
  const bg = loadBackground({
    chrome: { tabs: [tab] },
    desktop: {
      respond(message) {
        if (message.type === "create_task" || message.type === "open_download_dialog") {
          return {
            ok: true,
            accepted: true,
            handoffId: message.payload.handoffId,
            taskId: "sub-task-1",
            data: { accepted: true, handoffId: message.payload.handoffId, taskId: "sub-task-1", queued: true }
          };
        }
        return { ok: true, data: { tasks: [] } };
      }
    }
  });
  await bg.settle();

  bg.chrome.api.cookies.getAll = async (details) => {
    assert.equal(details.storeId, "firefox-private-9", "subtitle cookie lookup respects cookieStoreId");
    return [{ name: "sid", value: "secret-cookie", domain: "video.example.test", path: "/" }];
  };

  for (const [url, contentType] of [
    ["https://video.example.test/subs/zh.vtt", "text/vtt; charset=utf-8"],
    ["https://video.example.test/subs/en.srt", "application/x-subrip"],
    ["https://video.example.test/subs/anime.ass", "text/x-ass"],
    ["https://video.example.test/subs/legacy.ttml", "application/ttml+xml"],
    ["https://video.example.test/subs/storyboard.vtt", "text/vtt"]
  ]) {
    bg.chrome.api.webRequest.onResponseStarted.fire({
      tabId: tab.id,
      frameId: 0,
      type: "xmlhttprequest",
      url,
      statusCode: 200,
      initiator: "https://video.example.test",
      cookieStoreId: tab.cookieStoreId,
      responseHeaders: [
        { name: "Content-Type", value: contentType },
        { name: "Content-Length", value: "4096" }
      ]
    });
  }
  await bg.settle();

  const state = await bg.sendRuntimeMessage({ type: "popup_get_state", currentView: "tasks" }, bg.senders.popup());
  const subtitleResources = state.currentResources.filter((item) => item.description?.kind === "subtitle");
  assert.equal(subtitleResources.length, 4, "all four valid external subtitle formats captured");
  assert.ok(!state.currentResources.some((item) => item.url.includes("storyboard.vtt")), "thumbnail vtt excluded");
  for (const item of subtitleResources) {
    assert.equal(item.cookieContext, undefined, "popup projection omits cookieContext");
    assert.equal(item.requestHeaders, undefined, "popup projection omits requestHeaders");
  }

  const sendResult = await bg.sendRuntimeMessage(
    { type: "popup_send_resource", resourceId: subtitleResources[0].id },
    bg.senders.popup()
  );
  assert.equal(sendResult.ok, true);
  const sentRequest = bg.desktop.requestsOfType("open_download_dialog")[0] || bg.desktop.requestsOfType("create_task")[0];
  assert.ok(sentRequest, "desktop received subtitle handoff");
  assert.equal(sentRequest.message.payload.cookie, "sid=secret-cookie");
  const referer = sentRequest.message.payload.headers?.referer || sentRequest.message.payload.referrer || "";
  assert.ok(referer.startsWith("https://video.example.test"));
});

test("P1-6 popup exposes image and subtitle filter pills and filters captured resources cleanly", () => {
  const root = path.resolve(__dirname, "..");
  const html = fs.readFileSync(path.join(root, "popup.html"), "utf8");
  assert.match(html, /data-resource-filter="image"/, "popup has image filter pill");
  assert.match(html, /data-resource-filter="subtitle"/, "popup has subtitle filter pill");

  const context = vm.createContext({
    console,
    URL,
    document: {
      getElementById: () => null,
      querySelector: () => null,
      querySelectorAll: () => []
    }
  });
  for (const file of ["format.js", "dom.js"]) {
    vm.runInContext(fs.readFileSync(path.join(root, "popup", file), "utf8"), context, { filename: file });
  }

  const sample = [
    { id: "v1", filename: "clip.mp4", url: "https://cdn.test/clip.mp4", description: { kind: "video" } },
    { id: "i1", filename: "hero.webp", url: "https://cdn.test/hero.webp", description: { kind: "image" } },
    { id: "i2", filename: "canvas.png", url: "blob:https://cdn.test/123", description: { kind: "image" } },
    { id: "s1", filename: "zh.vtt", url: "https://cdn.test/zh.vtt", trackLang: "zh-CN", trackLabel: "中文", description: { kind: "subtitle" } },
    { id: "f1", filename: "pkg.zip", url: "https://cdn.test/pkg.zip", description: { kind: "download" } }
  ];
  context.sample = sample;

  vm.runInContext('currentResourceFilter = "image";', context);
  const images = vm.runInContext("filterResourceList(sample)", context);
  assert.deepEqual(Array.from(images, (item) => item.id), ["i1", "i2"]);

  vm.runInContext('currentResourceFilter = "subtitle";', context);
  const subtitles = vm.runInContext("filterResourceList(sample)", context);
  assert.deepEqual(Array.from(subtitles, (item) => item.id), ["s1"]);
  assert.equal(vm.runInContext('resourceKindLabel("subtitle")', context), "字幕");
  assert.equal(vm.runInContext("resourceTrackHint(sample[3])", context), "zh-CN · 中文");
});

test("P1-6 legacy scheme decoder unpacks thunder, flashget, qqdl and rejects malicious or malformed inputs", () => {
  const httpsTarget = "https://releases.example.test/files/app-v1.0.zip?token=abc_123";
  const httpTarget = "http://mirror.example.test/archive.tar.gz";

  const thunderValid = `thunder://${b64(`AA${httpsTarget}ZZ`)}`;
  const thunderUnpadded = `THUNDER://${b64(`AA${httpTarget}ZZ`).replace(/=+$/, "")}`;
  const flashgetValid = `flashget://${b64(`[FLASHGET]${httpsTarget}[FLASHGET]`)}&19269`;
  const qqdlValid = `qqdl://${b64(httpsTarget)}`;

  assert.equal(policy.decodeLegacyDownloadScheme(thunderValid), httpsTarget);
  assert.equal(policy.decodeLegacyDownloadScheme(thunderUnpadded), httpTarget);
  assert.equal(policy.decodeLegacyDownloadScheme(flashgetValid), httpsTarget);
  assert.equal(policy.decodeLegacyDownloadScheme(qqdlValid), httpsTarget);

  const maliciousAndMalformed = [
    `thunder://${b64("AAjavascript:alert(1)ZZ")}`,
    `thunder://${b64("AAfile:///C:/Windows/win.iniZZ")}`,
    `flashget://${b64("[FLASHGET]javascript:void(0)[FLASHGET]")}&1`,
    `qqdl://${b64("file:///etc/passwd")}`,
    `qqdl://${b64("ftp://files.example.test/a.bin")}`,
    `qqdl://${b64("data:text/html,<script>alert(1)</script>")}`,
    `thunder://${b64("MISSING_MARKERS")}`,
    `flashget://${b64("https://example.test/no-markers")}`,
    "thunder://!!!not-valid-base64!!!",
    "qqdl://////",
    "https://example.test/plain.zip"
  ];
  for (const input of maliciousAndMalformed) {
    assert.equal(policy.decodeLegacyDownloadScheme(input), "", `must reject ${input}`);
  }
});

test("P1-6 link collection and context menu unpack legacy schemes and refuse unsafe targets", async () => {
  const tab = { id: 12, active: true, url: "https://site.example.test/downloads", title: "Mirror" };
  const targetA = "https://cdn.example.test/a.zip";
  const targetB = "https://cdn.example.test/b.iso";
  const targetC = "http://cdn.example.test/c.7z";
  const thunderUrl = `thunder://${b64(`AA${targetA}ZZ`)}`;
  const flashgetUrl = `flashget://${b64(`[FLASHGET]${targetB}[FLASHGET]`)}&123`;
  const qqdlUrl = `qqdl://${b64(targetC)}`;
  const evilThunder = `thunder://${b64("AAjavascript:alert(1)ZZ")}`;

  const bg = loadBackground({
    chrome: { tabs: [tab] },
    desktop: {
      respond(message) {
        if (message.type === "create_task" || message.type === "open_download_dialog") {
          return {
            ok: true,
            accepted: true,
            handoffId: message.payload.handoffId,
            taskId: "legacy-1",
            data: { accepted: true, handoffId: message.payload.handoffId, taskId: "legacy-1", queued: true }
          };
        }
        return { ok: true, data: { tasks: [] } };
      }
    }
  });
  const execute = bg.chrome.api.scripting.executeScript;
  bg.chrome.api.scripting.executeScript = (details, callback) => {
    if (!details.func) return execute(details, callback);
    callback([{
      frameId: 0,
      result: {
        pageUrl: tab.url,
        links: [
          { url: thunderUrl },
          { url: flashgetUrl },
          { url: qqdlUrl },
          { url: evilThunder }
        ]
      }
    }]);
  };
  bg.chrome.api.cookies.getAll = async (details) => {
    assert.equal(details.storeId, "firefox-container-42", "paired cookie lookup respects cookieStoreId");
    return [{ name: "SESSDATA", value: "bili-secret", domain: "bilivideo.com", path: "/" }];
  };
  await bg.settle();

  const review = await bg.sendRuntimeMessage({ type: "popup_extract_links", mode: "page" }, bg.senders.popup());
  assert.equal(review.ok, true);
  assert.equal(review.linkReview.count, 3);
  const state = await bg.sendRuntimeMessage({ type: "popup_get_state", currentView: "tasks" }, bg.senders.popup());
  const urls = Array.from(state.currentResources, (item) => item.url).sort();
  assert.deepEqual(urls, [targetC, targetA, targetB].sort());

  // Context menu click on thunder:// sends decoded https:// URL.
  bg.chrome.api.contextMenus.onClicked.fire(
    { menuItemId: "nxtools-download-link", linkUrl: thunderUrl, pageUrl: tab.url },
    tab
  );
  await bg.settle();
  const sentTasks = [
    ...bg.desktop.requestsOfType("open_download_dialog"),
    ...bg.desktop.requestsOfType("create_task")
  ];
  assert.equal(sentTasks.length, 1);
  assert.equal(sentTasks[0].message.payload.url, targetA);

  // Context menu click on malicious thunder://javascript:... sends nothing.
  bg.chrome.api.contextMenus.onClicked.fire(
    { menuItemId: "nxtools-download-link", linkUrl: evilThunder, pageUrl: tab.url },
    tab
  );
  await bg.settle();
  const sentTasksAfter = [
    ...bg.desktop.requestsOfType("open_download_dialog"),
    ...bg.desktop.requestsOfType("create_task")
  ];
  assert.equal(sentTasksAfter.length, 1, "unsafe unpacked link must not be sent");
});

test("3C-2 Bilibili dual-track auto-merge sends create_paired_task with per-track metadata and .mp4 filename", async () => {
  const tab = {
    id: 42,
    active: true,
    url: "https://www.bilibili.com/video/BV1test123",
    title: "Bilibili Test Video",
    cookieStoreId: "firefox-container-42"
  };
  const videoUrl = "https://upos-sz-mirrorcos.bilivideo.com/upgcxcode/video_100080.m4s?deadline=9999999999";
  const audioUrl = "https://upos-sz-mirrorcos.bilivideo.com/upgcxcode/audio_30280.m4s?deadline=9999999999";
  const bg = loadBackground({
    chrome: {
      tabs: [tab]
    },
    desktop: {
      respond(message) {
        if (message.type === "create_paired_task") {
          return {
            ok: true,
            accepted: true,
            handoffId: message.payload.handoffId,
            taskId: "paired-bili-1",
            data: {
              accepted: true,
              handoffId: message.payload.handoffId,
              taskId: "paired-bili-1",
              queued: false
            }
          };
        }
        return { ok: true, data: { tasks: [] } };
      }
    }
  });
  bg.chrome.api.cookies.getAll = async (details) => {
    assert.equal(details.storeId, "firefox-container-42", "paired cookie lookup respects cookieStoreId");
    return [{ name: "SESSDATA", value: "bili-secret", domain: "bilivideo.com", path: "/" }];
  };
  await bg.settle();

  bg.chrome.api.webRequest.onBeforeSendHeaders.fire({
    requestId: "bili-v",
    tabId: tab.id,
    frameId: 0,
    type: "xmlhttprequest",
    method: "GET",
    url: videoUrl,
    initiator: "https://www.bilibili.com",
    cookieStoreId: tab.cookieStoreId,
    requestHeaders: [
      { name: "Referer", value: "https://www.bilibili.com/video/BV1test123" },
      { name: "Origin", value: "https://www.bilibili.com" }
    ]
  });
  bg.chrome.api.webRequest.onResponseStarted.fire({
    requestId: "bili-v",
    tabId: tab.id,
    frameId: 0,
    type: "xmlhttprequest",
    method: "GET",
    url: videoUrl,
    statusCode: 206,
    responseHeaders: [
      { name: "Content-Type", value: "video/mp4" },
      { name: "Content-Range", value: "bytes 0-1023/1234567" }
    ]
  });
  bg.chrome.api.webRequest.onBeforeSendHeaders.fire({
    requestId: "bili-a",
    tabId: tab.id,
    frameId: 0,
    type: "xmlhttprequest",
    method: "GET",
    url: audioUrl,
    initiator: "https://www.bilibili.com",
    cookieStoreId: tab.cookieStoreId,
    requestHeaders: [
      { name: "Referer", value: "https://www.bilibili.com/video/BV1test123" },
      { name: "Origin", value: "https://www.bilibili.com" }
    ]
  });
  bg.chrome.api.webRequest.onResponseStarted.fire({
    requestId: "bili-a",
    tabId: tab.id,
    frameId: 0,
    type: "xmlhttprequest",
    method: "GET",
    url: audioUrl,
    statusCode: 206,
    responseHeaders: [
      { name: "Content-Type", value: "audio/mp4" },
      { name: "Content-Range", value: "bytes 0-511/234567" }
    ]
  });
  await bg.settle();

  const reply = await bg.sendRuntimeMessage({
    type: "page_download_media",
    href: tab.url,
    title: tab.title,
    url: videoUrl,
    resourceCandidates: [videoUrl, audioUrl]
  }, bg.senders.content(tab));

  assert.equal(reply.ok, true, JSON.stringify(reply));
  assert.equal(reply.accepted, true);
  const paired = bg.desktop.requestsOfType("create_paired_task");
  assert.equal(paired.length, 1);
  const payload = paired[0].message.payload;
  assert.match(payload.fileName, /\.mp4$/i);
  assert.equal(payload.video.url, videoUrl);
  assert.equal(payload.audio.url, audioUrl);
  assert.equal(payload.video.size, 1234567);
  assert.equal(payload.audio.size, 234567);
  assert.equal(payload.video.cookie, "SESSDATA=bili-secret");
  assert.equal(payload.audio.cookie, "SESSDATA=bili-secret");
  assert.equal(payload.video.headers.origin, "https://www.bilibili.com");
  assert.equal(payload.audio.headers.origin, "https://www.bilibili.com");
  assert.equal(payload.video.headers.referer, "https://www.bilibili.com/video/BV1test123");
  assert.equal(payload.audio.headers.referer, "https://www.bilibili.com/video/BV1test123");

  // Reject incomplete selection in popup_merge_resources.
  const state = await bg.sendRuntimeMessage({ type: "popup_get_state", currentView: "tasks" }, bg.senders.popup());
  const firstId = state.currentResources[0].id;
  const badMerge = await bg.sendRuntimeMessage({
    type: "popup_merge_resources",
    resourceIds: [firstId]
  }, bg.senders.popup());
  assert.equal(badMerge.ok, false);
});
