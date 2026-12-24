"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { loadBackground } = require("./harness/load-background.cjs");
const { loadContent } = require("./harness/load-content.cjs");

test("background resource choices preserve captured subtitles alongside video and audio", async () => {
  const pageUrl = "https://video.example.test/watch/42";
  const bg = loadBackground({
    chrome: { tabs: [{ id: 7, url: pageUrl, title: "Demo Video", active: true }] }
  });
  await bg.settle();
  const sender = bg.senders.content({ id: 7, url: pageUrl, title: "Demo Video" });

  await bg.sendRuntimeMessage({
    type: "content_media_resource",
    payload: {
      url: "https://cdn.example.test/video-1080.mp4",
      href: pageUrl,
      pageKey: pageUrl,
      mime: "video/mp4",
      size: 52428800,
      width: 1920,
      height: 1080,
      elementKind: "video",
      source: "content-media-source"
    }
  }, sender);
  await bg.sendRuntimeMessage({
    type: "content_media_resource",
    payload: {
      url: "https://cdn.example.test/sub-zh.vtt",
      href: pageUrl,
      pageKey: pageUrl,
      mime: "text/vtt",
      ext: "vtt",
      size: 8192,
      elementKind: "subtitle",
      trackKind: "subtitles",
      trackLang: "zh-CN",
      trackLabel: "简体中文",
      source: "content-track"
    }
  }, sender);
  await bg.sendRuntimeMessage({
    type: "content_media_resource",
    payload: {
      url: "https://cdn.example.test/sub-en.srt",
      href: pageUrl,
      pageKey: pageUrl,
      mime: "application/x-subrip",
      ext: "srt",
      size: 7200,
      elementKind: "subtitle",
      trackKind: "subtitles",
      trackLang: "en",
      trackLabel: "English",
      source: "content-track"
    }
  }, sender);

  const response = await bg.sendRuntimeMessage({
    type: "content_get_resource_choices",
    href: pageUrl,
    pageKey: pageUrl,
    localCandidates: []
  }, sender);
  assert.equal(response.ok, true);
  const choices = response.choices || [];
  const subtitles = choices.filter((item) => item.kind === "subtitle");
  const videos = choices.filter((item) => item.kind === "video");
  assert.equal(videos.length, 1);
  assert.equal(subtitles.length, 2);
  assert.equal(subtitles[0].trackLabel, "简体中文");
  assert.equal(subtitles[0].trackLang, "zh-CN");
  assert.match(subtitles[0].label, /简体中文/);
});

test("page_download_subtitles enforces tab ownership and subtitle kind before batch handoff", async () => {
  const pageUrl = "https://video.example.test/watch/99";
  const otherUrl = "https://other.example.test/";
  const bg = loadBackground({
    chrome: {
      tabs: [
        { id: 11, url: pageUrl, title: "Watch 99", active: true },
        { id: 12, url: otherUrl, title: "Other" }
      ]
    },
    desktop: {
      respond(request) {
        if (request.type === "create_tasks") {
          const items = request.payload?.items || [];
          return {
            ok: true,
            accepted: true,
            data: {
              queued: true,
              items: items.map((item, idx) => ({
                handoffId: item.handoffId,
                accepted: true,
                taskId: `sub-task-${idx + 1}`
              }))
            }
          };
        }
        return { ok: true, accepted: true };
      }
    }
  });

  await bg.settle();
  const sender11 = bg.senders.content({ id: 11, url: pageUrl, title: "Watch 99" });
  const sender12 = bg.senders.content({ id: 12, url: otherUrl, title: "Other" });

  await bg.sendRuntimeMessage({
    type: "content_media_resource",
    payload: {
      url: "https://cdn.example.test/video.mp4",
      href: pageUrl,
      pageKey: pageUrl,
      mime: "video/mp4",
      size: 1000000,
      elementKind: "video"
    }
  }, sender11);
  await bg.sendRuntimeMessage({
    type: "content_media_resource",
    payload: {
      url: "https://cdn.example.test/zh.vtt",
      href: pageUrl,
      pageKey: pageUrl,
      mime: "text/vtt",
      ext: "vtt",
      elementKind: "subtitle",
      trackLang: "zh-CN",
      trackLabel: "简体中文"
    }
  }, sender11);
  await bg.sendRuntimeMessage({
    type: "content_media_resource",
    payload: {
      url: "https://cdn.example.test/foreign.vtt",
      href: otherUrl,
      pageKey: otherUrl,
      mime: "text/vtt",
      ext: "vtt",
      elementKind: "subtitle",
      trackLang: "ja",
      trackLabel: "日本語"
    }
  }, sender12);

  const allIds = bg.evaluate(`[...resourcesById.values()].map(r => ({ id: r.id, url: r.url }))`);
  const videoId = allIds.find((r) => r.url.endsWith("video.mp4")).id;
  const ownSubId = allIds.find((r) => r.url.endsWith("zh.vtt")).id;
  const foreignSubId = allIds.find((r) => r.url.endsWith("foreign.vtt")).id;

  const reply = await bg.sendRuntimeMessage(
    { type: "page_download_subtitles", resourceIds: [videoId, ownSubId, foreignSubId], urls: [] },
    sender11
  );
  assert.equal(reply.ok, true);
  const batchEntries = bg.desktop.requestsOfType("create_tasks");
  assert.equal(batchEntries.length, 1, "create_tasks must be sent to desktop host");
  const items = batchEntries[0].message.payload?.items || [];
  assert.equal(items.length, 1, "only same-tab subtitle must be admitted");
  assert.equal(items[0].url, "https://cdn.example.test/zh.vtt");
});

test("overlay quality badge shows primary video resolution and omits audio or unknown height", () => {
  const fixture = loadContent({ storage: { mediaOverlayEnabled: true } });
  const { compactQualityBadge } = fixture.realm.NxToolsContent.choices;

  const video1080 = new fixture.HTMLVideoElement();
  video1080.videoWidth = 1920;
  video1080.videoHeight = 1080;
  assert.equal(compactQualityBadge({ kind: "video", media: video1080 }, []), "1080P");

  const video4k = new fixture.HTMLVideoElement();
  video4k.videoWidth = 3840;
  video4k.videoHeight = 2160;
  assert.equal(compactQualityBadge({ kind: "video", media: video4k }, []), "4K");

  const videoUnknown = new fixture.HTMLVideoElement();
  assert.equal(compactQualityBadge({ kind: "video", media: videoUnknown }, [{ kind: "video", height: 720 }]), "720P");
  assert.equal(compactQualityBadge({ kind: "video", media: videoUnknown }, []), "");
  assert.equal(compactQualityBadge({ kind: "audio", media: video1080 }, [{ kind: "video", height: 1080 }]), "");
});

test("overlay UI renders subtitle filter pill, subtitle rows, and trusted-click subtitle batch action", () => {
  const fixture = loadContent();
  const { createOverlayPanelController } = fixture.realm.NxToolsContent.overlayUi;

  function makeNode(tag) {
    const node = {
      tagName: String(tag).toUpperCase(),
      className: "",
      textContent: "",
      title: "",
      hidden: false,
      dataset: {},
      attributes: {},
      children: [],
      listeners: new Map(),
      classList: {
        toggle(name, force) {
          const parts = new Set(String(node.className || "").split(/\s+/).filter(Boolean));
          if (force) parts.add(name);
          else parts.delete(name);
          node.className = [...parts].join(" ");
        }
      },
      setAttribute(name, value) { this.attributes[name] = String(value); },
      getAttribute(name) { return this.attributes[name] ?? null; },
      addEventListener(type, fn) {
        if (!this.listeners.has(type)) this.listeners.set(type, []);
        this.listeners.get(type).push(fn);
      },
      append(...items) {
        for (const item of items) this.children.push(typeof item === "string" ? { textContent: item } : item);
      },
      replaceChildren(...items) {
        this.children = [];
        this.append(...items);
      },
      querySelector(selector) { return this.querySelectorAll(selector)[0] || null; },
      querySelectorAll(selector) {
        const cls = selector.startsWith(".") ? selector.slice(1) : "";
        const found = [];
        const walk = (el) => {
          for (const child of el.children || []) {
            if (cls && String(child.className || "").split(/\s+/).includes(cls)) found.push(child);
            else if (!cls && child.tagName && child.tagName.toLowerCase() === selector.toLowerCase()) found.push(child);
            walk(child);
          }
        };
        walk(this);
        return found;
      }
    };
    return node;
  }

  fixture.realm.document.createElement = makeNode;
  fixture.realm.document.createElementNS = (_ns, tag) => makeNode(tag);
  fixture.realm.document.createTextNode = (text) => ({ textContent: String(text) });

  const panel = makeNode("div");
  const downloaded = [];
  const batchSubtitles = [];
  const controller = createOverlayPanelController(panel, {
    onDownload: (candidate) => downloaded.push(candidate),
    onDownloadAllSubtitles: (subtitles) => batchSubtitles.push(subtitles),
    onClose: () => {}
  });

  controller.render([
    { resourceId: "v1", url: "https://cdn.example.test/1080.mp4", kind: "video", height: 1080, width: 1920, format: "MP4", size: 50_000_000 },
    { resourceId: "s1", url: "https://cdn.example.test/zh.vtt", kind: "subtitle", format: "VTT", trackLabel: "简体中文", trackLang: "zh-CN", size: 4096 },
    { resourceId: "s2", url: "https://cdn.example.test/en.srt", kind: "subtitle", format: "SRT", trackLabel: "English", trackLang: "en", size: 3072 }
  ]);

  const filterButtons = panel.querySelectorAll(".panel-filter");
  assert.deepEqual(filterButtons.map((btn) => btn.textContent), ["全部", "视频 1", "字幕 2"]);

  const batchBtn = panel.querySelector(".subtitle-batch-btn");
  assert.ok(batchBtn, "subtitle batch download button must be rendered");
  assert.equal(batchBtn.textContent, "仅下载全部字幕 (2)");

  // Synthetic untrusted click must be ignored.
  for (const fn of batchBtn.listeners.get("click") || []) {
    fn({ isTrusted: false, preventDefault() {}, stopPropagation() {} });
  }
  assert.equal(batchSubtitles.length, 0);

  // Trusted click downloads all subtitles in one call.
  for (const fn of batchBtn.listeners.get("click") || []) {
    fn({ isTrusted: true, preventDefault() {}, stopPropagation() {} });
  }
  assert.equal(batchSubtitles.length, 1);
  assert.deepEqual(batchSubtitles[0].map((item) => item.resourceId), ["s1", "s2"]);

  // Switching to subtitle filter renders only subtitle rows with direct Download button.
  const subPill = filterButtons.find((btn) => btn.dataset.filter === "subtitle");
  for (const fn of subPill.listeners.get("click") || []) {
    fn({ preventDefault() {}, stopPropagation() {} });
  }
  const visibleItems = panel.querySelectorAll(".choice-item");
  assert.equal(visibleItems.length, 2);
  assert.ok(visibleItems.every((item) => item.dataset.kind === "subtitle"));

  const firstSubBtn = panel.querySelector(".choice-subtitle-download");
  for (const fn of firstSubBtn.listeners.get("click") || []) {
    fn({ isTrusted: true, preventDefault() {}, stopPropagation() {} });
  }
  assert.equal(downloaded.length, 1);
  assert.equal(downloaded[0].resourceId, "s1");
});
