"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { loadBackground, EXTENSION_ROOT } = require("./harness/load-background.cjs");
const { loadContent } = require("./harness/load-content.cjs");

function createAudioHookRealm(options = {}) {
  const dispatched = [];
  const playCalls = [];
  const docElementAttrs = { ...(options.docElementAttrs || {}) };

  class FakeElement {
    constructor(tag = "div") {
      this.tagName = tag.toUpperCase();
      this._attrs = {};
    }
    setAttribute(name, value) { this._attrs[name] = String(value); }
    getAttribute(name) { return this._attrs[name] ?? null; }
    querySelectorAll() { return []; }
  }

  class FakeHTMLMediaElement extends FakeElement {
    constructor(tag = "video") {
      super(tag);
      this._src = "";
      this.currentSrc = "";
      this.duration = NaN;
      this.videoWidth = 0;
      this.videoHeight = 0;
      this.poster = "";
    }
    get src() { return this._src; }
    set src(value) { this._src = String(value || ""); this.currentSrc = this._src; }
    play() { playCalls.push(this._src); return Promise.resolve(); }
  }

  class FakeAudio extends FakeHTMLMediaElement {
    constructor(src) {
      super("audio");
      if (src !== undefined) {
        this._src = String(src || "");
        this.currentSrc = this._src;
      }
    }
  }

  const realm = {
    location: { href: "https://music.example.test/album/1", hostname: "music.example.test", origin: "https://music.example.test" },
    document: {
      readyState: "complete",
      addEventListener() {},
      querySelectorAll: () => [],
      getElementById: () => null,
      documentElement: {
        getAttribute: (name) => docElementAttrs[name] ?? null,
        setAttribute: (name, value) => { docElementAttrs[name] = String(value); },
        removeAttribute: (name) => { delete docElementAttrs[name]; }
      }
    },
    Element: FakeElement,
    HTMLMediaElement: FakeHTMLMediaElement,
    HTMLImageElement: class extends FakeElement {
      constructor() { super("img"); this._src = ""; }
      get src() { return this._src; }
      set src(v) { this._src = String(v || ""); }
    },
    Audio: FakeAudio,
    Blob: class {},
    URL: Object.assign(function FakeURL(input, base) { return new URL(input, base); }, {
      createObjectURL: () => "blob:https://music.example.test/1",
      revokeObjectURL() {}
    }),
    CustomEvent: class { constructor(type, init) { this.type = type; this.detail = init?.detail; } },
    addEventListener() {},
    dispatchEvent(event) { dispatched.push(event); },
    postMessage() {},
    setInterval() { return 1; },
    setTimeout() { return 1; },
    clearTimeout() {},
    TextDecoder,
    JSON
  };
  const context = vm.createContext(realm);
  realm.window = context;
  realm.globalThis = context;
  vm.runInContext(fs.readFileSync(path.join(EXTENSION_ROOT, "page-hook.js"), "utf8"), context, { filename: "page-hook.js" });
  return { realm: context, dispatched, playCalls, FakeAudio, FakeHTMLMediaElement };
}

test("page-hook captures detached new Audio(url), media.src and media.play() for HTTP(S) audio and video", async () => {
  const hook = createAudioHookRealm();
  const audio = new hook.realm.Audio("https://cdn.music.example/stream?id=42");
  assert.ok(audio instanceof hook.FakeAudio, "Audio wrapper preserves instanceof");

  const audio2 = new hook.realm.Audio();
  audio2.src = "https://cdn.music.example/tracks/song-2";
  await audio2.play();

  const video = new hook.FakeHTMLMediaElement("video");
  video.poster = "https://cdn.music.example/posters/clip.jpg";
  video.src = "https://cdn.music.example/clips/demo.mp4";

  const mediaEvents = hook.dispatched.filter((event) => event.type === "nxtools-media-candidate").map((event) => event.detail);
  const ctorEvent = mediaEvents.find((item) => item.url === "https://cdn.music.example/stream?id=42");
  assert.ok(ctorEvent, "new Audio(url) without file extension is reported");
  assert.equal(ctorEvent.mime, "audio/*");
  assert.equal(ctorEvent.elementKind, "audio");

  const srcEvent = mediaEvents.find((item) => item.url === "https://cdn.music.example/tracks/song-2");
  assert.ok(srcEvent, "audio.src assignment reports extensionless HTTP audio");
  assert.equal(srcEvent.mime, "audio/*");
  assert.equal(hook.playCalls.at(-1), "https://cdn.music.example/tracks/song-2");

  const videoEvent = mediaEvents.find((item) => item.url === "https://cdn.music.example/clips/demo.mp4");
  assert.ok(videoEvent, "video.src reports video candidate");
  assert.equal(videoEvent.poster, "https://cdn.music.example/posters/clip.jpg");
  assert.equal(videoEvent.elementKind, "video");
});

test("page-hook respects blocked site policy for Audio constructor and media.play()", async () => {
  const hook = createAudioHookRealm({ docElementAttrs: { "data-nxtools-site-disabled": "1" } });
  const audio = new hook.realm.Audio("https://cdn.music.example/blocked.mp3");
  await audio.play();
  assert.equal(hook.dispatched.filter((event) => event.type === "nxtools-media-candidate").length, 0);
});

test("background notifies top frame once per playable audio/video capture and reserves audio slots in resource choices", async () => {
  const tabMessages = [];
  const bg = loadBackground({
    chrome: { tabs: [{ id: 7, active: true, url: "https://media.example.test/watch", title: "Demo Page" }] }
  });
  await bg.settle();
  bg.chrome.setTabMessageHandler((tabId, message, options) => {
    tabMessages.push({ tabId, message, options });
    return { ok: true };
  });

  const fireResponse = async (url, mime) => {
    bg.chrome.api.webRequest.onResponseStarted.fire({
      requestId: `${url}:${Math.random()}`,
      tabId: 7,
      frameId: 0,
      url,
      type: "media",
      statusCode: 200,
      initiator: "https://media.example.test",
      responseHeaders: [{ name: "Content-Type", value: mime }, { name: "Content-Length", value: "204800" }]
    });
    await bg.settle();
  };

  await fireResponse("https://cdn.example.test/audio-stream?id=1", "audio/mpeg");
  await fireResponse("https://cdn.example.test/audio-stream?id=1", "audio/mpeg");
  await fireResponse("https://cdn.example.test/part0.m4s", "video/iso.segment");
  await fireResponse("https://cdn.example.test/archive.zip", "application/zip");

  const capturedNotices = bg.chrome.tabMessages.filter((entry) => entry.message?.type === "background_media_captured");
  assert.equal(capturedNotices.length, 1, "one deduped notification for playable audio, none for fragments or archives");
  assert.equal(capturedNotices[0].tabId, 7);
  assert.equal(capturedNotices[0].message.payload.kind, "audio");
  assert.equal(capturedNotices[0].message.payload.url, "https://cdn.example.test/audio-stream?id=1");

  // Add 14 video streams + 1 more audio stream + page thumbnail and verify audio is not crowded out of choices.
  bg.evaluate('pageThumbnailByTab.set(7, "https://img.example.test/cover.jpg")');
  for (let i = 0; i < 14; i += 1) {
    await fireResponse(`https://cdn.example.test/video-${i}.mp4`, "video/mp4");
  }
  await fireResponse("https://cdn.example.test/audio-stream?id=2", "audio/mp4");

  const result = await bg.sendRuntimeMessage(
    { type: "content_get_resource_choices", href: "https://media.example.test/watch" },
    bg.senders.content({ id: 7, url: "https://media.example.test/watch" })
  );
  assert.equal(result.ok, true);
  assert.equal(result.pageThumbnail, "https://img.example.test/cover.jpg");
  assert.ok(result.choices.length <= 16);
  assert.equal(result.choices.filter((choice) => choice.kind === "audio").length, 2, "audio tracks are preserved alongside many videos");
  assert.equal(result.choices.find((choice) => choice.kind === "video")?.thumbnail, "https://img.example.test/cover.jpg");

  // Clearing tab resources resets dedup so re-capturing on next page notifies again.
  bg.realm.clearTabResources(7);
  await fireResponse("https://cdn.example.test/audio-stream?id=1", "audio/mpeg");
  const afterClear = tabMessages.filter((entry) => entry.message?.type === "background_media_captured" && entry.message.payload.url.endsWith("id=1"));
  assert.equal(afterClear.length, 2);
});

test("content-script wakes floating overlay on background_media_captured audio without echoing back", () => {
  const f = loadContent({ href: "https://podcast.example.test/episode/1" });
  const beforeMsgs = f.messages.length;
  const reply = f.dispatch({
    type: "background_media_captured",
    payload: {
      url: "https://cdn.podcast.example/stream?id=77",
      filename: "episode-1.mp3",
      mime: "audio/mpeg",
      size: 4096000,
      kind: "audio",
      capturedAt: Date.now()
    }
  });
  assert.equal(reply?.ok, true);
  assert.equal(f.messages.slice(beforeMsgs).filter((m) => m.type === "content_media_resource").length, 0, "never echo background push back to background");
  f.flushRaf();
  const host = f.realm.document.documentElement.children.find((el) => el.id === "nxToolsMediaDownload");
  assert.ok(host, "floating overlay host created on audio-only page");
  assert.equal(host.style.display, "block");
  assert.equal(host.shadowRoot.querySelector(".label").textContent, "下载此音频");
});
