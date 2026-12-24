'use strict';
// Real headless Chrome DOM verification for the enhanced floating media entry:
// video cover preview, inline cover/video drawer, audio sniffing, filter pills,
// and single-active inline audio audition playback + cleanup.
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const { spawn } = require('node:child_process');

const root = path.resolve(__dirname, '..');
const manifest = JSON.parse(fs.readFileSync(path.join(root, 'manifest.json'), 'utf8'));
const contentFiles = manifest.content_scripts[0].js;
const scratch = process.env.PI_SCRATCH_DIR || os.tmpdir();
const output = path.join(scratch, 'nxtools-extension-redesign');
const profile = fs.mkdtempSync(path.join(scratch, 'nxtools-overlay-media-'));
const chromePath = process.env.PROTOTYPE_CHROME || 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe';
const child = spawn(chromePath, [
  '--headless=new', '--remote-debugging-pipe', '--no-first-run', '--disable-background-networking',
  '--disable-component-update', '--disable-sync', '--disable-extensions', `--user-data-dir=${profile}`, 'about:blank'
], { stdio: ['ignore', 'ignore', 'pipe', 'pipe', 'pipe'] });

let serial = 0;
let buffer = '';
let session;
const waiting = new Map();
const exceptions = [];

child.stdio[4].on('data', (data) => {
  buffer += data.toString();
  let end;
  while ((end = buffer.indexOf('\0')) >= 0) {
    const text = buffer.slice(0, end);
    buffer = buffer.slice(end + 1);
    if (!text) continue;
    const m = JSON.parse(text);
    if (m.method === 'Runtime.exceptionThrown') {
      exceptions.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text);
      continue;
    }
    const pending = waiting.get(m.id);
    if (pending) {
      clearTimeout(pending.timer);
      waiting.delete(m.id);
      m.error ? pending.reject(new Error(JSON.stringify(m.error))) : pending.resolve(m.result);
    }
  }
});

function send(method, params = {}, sid = session) {
  return new Promise((resolve, reject) => {
    const id = ++serial;
    const timer = setTimeout(() => { waiting.delete(id); reject(new Error('CDP timeout ' + method)); }, 20000);
    waiting.set(id, { resolve, reject, timer });
    child.stdio[3].write(JSON.stringify({ id, method, params, ...(sid ? { sessionId: sid } : {}) }) + '\0');
  });
}

async function evaluate(expression) {
  const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails.exception?.description || r.exceptionDetails.text));
  return r.result.value;
}

async function trustedClick(rectExpression) {
  const rect = await evaluate(rectExpression);
  if (!rect || rect.width <= 0 || rect.height <= 0) {
    throw new Error(`CDP click target is not visible: ${JSON.stringify(rect)}`);
  }
  const x = rect.left + rect.width / 2;
  const y = rect.top + rect.height / 2;
  await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1 });
  await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', buttons: 0, clickCount: 1 });
}

const mockChrome = `
(() => {
  const listeners = [];
  window.__nx = { sent: [], listeners, responses: {} };
  Object.defineProperty(window, 'chrome', { configurable: true, value: {
    runtime: {
      id: 'fixture', lastError: null,
      getURL: () => 'data:text/javascript,',
      sendMessage(message, callback) {
        window.__nx.sent.push(message);
        const response = Object.hasOwn(window.__nx.responses, message.type)
          ? window.__nx.responses[message.type]
          : { ok: true };
        if (callback) setTimeout(() => callback(response), 0);
        return Promise.resolve(response);
      },
      onMessage: { addListener(fn) { listeners.push(fn); } }
    },
    storage: {
      local: { get(defaults, callback) { setTimeout(() => callback({ ...defaults }), 0); } },
      onChanged: { addListener() {} }
    }
  }});
  window.__nxDispatch = (message) => new Promise((resolve) => {
    let done = false;
    const results = listeners.map((fn) => fn(message, { id: 'fixture' }, (value) => { done = true; resolve(value); }));
    if (!done && !results.some((value) => value === true)) resolve('NO_RESPONSE');
    setTimeout(() => { if (!done) resolve('TIMEOUT'); }, 6000);
  });
})();`;

async function run() {
  const target = await send('Target.createTarget', { url: 'about:blank' }, null);
  session = (await send('Target.attachToTarget', { targetId: target.targetId, flatten: true }, null)).sessionId;
  await send('Page.enable');
  await send('Runtime.enable');
  await send('Network.enable');
  await send('Network.setBlockedURLs', { urls: ['http://*', 'https://*', 'ws://*', 'wss://*'] });
  await send('Emulation.setDeviceMetricsOverride', { width: 920, height: 700, deviceScaleFactor: 1, mobile: false });

  const frameId = (await send('Page.getFrameTree')).frameTree.frame.id;
  await send('Page.setDocumentContent', {
    frameId,
    html: `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><title>课程播放页</title></head>
      <body style="margin:0;background:#111114;color:#f4f4f5;font:14px/1.5 system-ui;padding:32px">
        <h2 style="margin:0 0 16px">媒体悬浮入口 · 封面预览与音频试听演示</h2>
        <div style="width:620px;height:350px;background:#1c1c22;border:1px solid #343438;border-radius:10px;position:relative;overflow:hidden">
          <video id="v" width="620" height="350" style="display:block;width:620px;height:350px;background:#0e0e11"></video>
        </div>
      </body></html>`
  });

  await evaluate(fs.readFileSync(path.join(root, 'page-hook.js'), 'utf8'));
  await evaluate(mockChrome);
  for (const file of contentFiles) {
    await evaluate(fs.readFileSync(path.join(root, file), 'utf8'));
  }
  await evaluate('new Promise((r) => setTimeout(r, 80))');

  // Synthesize two crisp cover PNGs + an audio spy for deterministic offline playback verification.
  await evaluate(`(() => {
    function makePoster(bgA, bgB, label) {
      const c = document.createElement('canvas'); c.width = 320; c.height = 180;
      const g = c.getContext('2d');
      g.fillStyle = bgA; g.fillRect(0, 0, 320, 180);
      g.fillStyle = bgB; g.fillRect(18, 18, 284, 144);
      g.fillStyle = '#f4f4f5'; g.font = 'bold 24px sans-serif'; g.fillText(label, 36, 98);
      g.fillStyle = '#a1a1aa'; g.font = '14px sans-serif'; g.fillText('1920 × 1080 · 封面预览', 36, 128);
      return c.toDataURL('image/png');
    }
    window.__poster1 = makePoster('#27272a', '#1f2937', '第一章 · 课程演示');
    window.__poster2 = makePoster('#27272a', '#2b2433', 'HLS 流媒体直播');
    window.__audioLog = [];
    const origCreate = document.createElement.bind(document);
    document.createElement = function(tag, options) {
      const node = origCreate(tag, options);
      if (String(tag).toLowerCase() === 'audio') {
        let playing = false;
        let muted = false;
        let currentTime = 0;
        let fakeSrc = '';
        Object.defineProperty(node, 'src', { configurable: true, get: () => fakeSrc, set: (v) => { fakeSrc = String(v || ''); } });
        node.removeAttribute = (name) => { if (name === 'src') fakeSrc = ''; };
        node.getAttribute = (name) => (name === 'src' ? fakeSrc : null);
        Object.defineProperty(node, 'paused', { configurable: true, get: () => !playing });
        Object.defineProperty(node, 'ended', { configurable: true, get: () => false });
        Object.defineProperty(node, 'duration', { configurable: true, get: () => 214 });
        Object.defineProperty(node, 'currentTime', { configurable: true, get: () => currentTime, set: (v) => { currentTime = Number(v || 0); } });
        Object.defineProperty(node, 'muted', { configurable: true, get: () => muted, set: (v) => { muted = Boolean(v); } });
        node.play = () => {
          playing = true;
          currentTime = 42;
          window.__audioLog.push({ op: 'play', src: fakeSrc });
          node.dispatchEvent(new Event('loadedmetadata'));
          node.dispatchEvent(new Event('play'));
          node.dispatchEvent(new Event('timeupdate'));
          return Promise.resolve();
        };
        node.pause = () => {
          playing = false;
          window.__audioLog.push({ op: 'pause', src: fakeSrc });
          node.dispatchEvent(new Event('pause'));
        };
        node.load = () => {
          window.__audioLog.push({ op: 'load', src: fakeSrc });
        };
      }
      return node;
    };
    window.__nx.responses.content_get_resource_choices = {
      ok: true,
      pageThumbnail: window.__poster2,
      choices: [
        { resourceId: 'v1', url: 'https://cdn.example.test/chapter1.mp4', filename: '课程演示 · 第一章.mp4', mime: 'video/mp4', kind: 'video', width: 1920, height: 1080, resolution: '1920x1080', format: 'MP4', size: 67108864, poster: window.__poster1, source: 'webRequest-response', capturedAt: Date.now() },
        { resourceId: 's1', url: 'https://cdn.example.test/live/master.m3u8', filename: '回放流媒体.m3u8', mime: 'application/vnd.apple.mpegurl', kind: 'streaming', width: 1280, height: 720, resolution: '1280x720', format: 'M3U8', size: 0, thumbnail: window.__poster2, source: 'page-hook', capturedAt: Date.now() - 1000 },
        { resourceId: 'a1', url: 'https://cdn.example.test/lecture-audio.mp3', filename: '原声讲解音轨.mp3', mime: 'audio/mpeg', kind: 'audio', format: 'MP3', duration: 214, size: 12582912, source: 'webRequest-response', capturedAt: Date.now() - 2000 },
        { resourceId: 'a2', url: 'https://cdn.example.test/bgm-track.m4a', filename: '背景配乐 · 高码率.m4a', mime: 'audio/mp4', kind: 'audio', format: 'M4A', duration: 185, size: 8388608, source: 'media-audio-ctor', capturedAt: Date.now() - 3000 }
      ]
    };
  })()`);

  // Trigger audio-only background push + video visibility so overlay appears.
  await evaluate(`__nxDispatch({ type: 'background_media_captured', payload: { url: 'https://cdn.example.test/lecture-audio.mp3', filename: '原声讲解音轨.mp3', mime: 'audio/mpeg', kind: 'audio', size: 12582912 } })`);
  await evaluate('new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))');

  const rows = [];
  const check = (pass, label, detail) => rows.push({ pass: Boolean(pass), label, detail });

  // Open the floating panel via trusted click.
  await trustedClick(`(() => { const r = document.getElementById('nxToolsMediaDownload').shadowRoot.querySelector('.trigger').getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);
  await evaluate('new Promise((r) => setTimeout(r, 120))');

  const listState = await evaluate(`(() => {
    const root = document.getElementById('nxToolsMediaDownload').shadowRoot;
    const thumbs = [...root.querySelectorAll('.choice-thumb')];
    const filters = [...root.querySelectorAll('.panel-filter')].map((b) => b.textContent);
    const playBtns = root.querySelectorAll('.choice-play').length;
    const previewBtns = root.querySelectorAll('.choice-preview').length;
    return {
      panelHidden: root.querySelector('.panel').hidden,
      count: root.querySelectorAll('.choice').length,
      filters,
      playBtns,
      previewBtns,
      firstThumbHasMedia: thumbs[0]?.classList.contains('has-media'),
      firstThumbNaturalW: thumbs[0]?.querySelector('img')?.naturalWidth || 0,
      secondThumbHasMedia: thumbs[1]?.classList.contains('has-media')
    };
  })()`);
  check(!listState.panelHidden && listState.count === 4, 'panel-opens-with-video-and-audio-choices', listState);
  check(listState.firstThumbHasMedia && listState.firstThumbNaturalW === 320 && listState.secondThumbHasMedia, 'video-cover-thumbnails-loaded', listState);
  check(listState.filters.length === 3 && listState.playBtns === 2 && listState.previewBtns === 2, 'filters-and-preview-play-actions-present', listState);

  fs.mkdirSync(output, { recursive: true });
  const shotList = await send('Page.captureScreenshot', { format: 'png' });
  fs.writeFileSync(path.join(output, 'overlay-list.png'), Buffer.from(shotList.data, 'base64'));

  // Click audio filter -> only 2 audio items shown; click "all" -> restores 4 items.
  await trustedClick(`(() => { const r = document.getElementById('nxToolsMediaDownload').shadowRoot.querySelector('[data-filter="audio"]').getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);
  check(await evaluate(`document.getElementById('nxToolsMediaDownload').shadowRoot.querySelectorAll('.choice').length`) === 2, 'audio-filter-shows-only-audio');
  await trustedClick(`(() => { const r = document.getElementById('nxToolsMediaDownload').shadowRoot.querySelector('[data-filter="all"]').getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);

  // Click 预览 on the HLS streaming item to verify large cover preview drawer.
  await trustedClick(`(() => { const r = document.getElementById('nxToolsMediaDownload').shadowRoot.querySelectorAll('.choice-preview')[1].getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);
  await evaluate('new Promise((r) => setTimeout(r, 80))');
  const previewState = await evaluate(`(() => {
    const root = document.getElementById('nxToolsMediaDownload').shadowRoot;
    const cover = root.querySelector('.video-preview-cover');
    const note = root.querySelector('.video-preview-note')?.textContent || '';
    return { hasCover: Boolean(cover && cover.naturalWidth === 320), note };
  })()`);
  check(previewState.hasCover && /封面/.test(previewState.note), 'video-cover-preview-drawer-renders', previewState);
  const shotPreview = await send('Page.captureScreenshot', { format: 'png' });
  fs.writeFileSync(path.join(output, 'overlay-video-preview.png'), Buffer.from(shotPreview.data, 'base64'));

  // Collapse preview and click 试听 on first audio track -> inline audio dock appears & plays.
  await trustedClick(`(() => { const r = document.getElementById('nxToolsMediaDownload').shadowRoot.querySelectorAll('.choice-preview')[1].getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);
  await trustedClick(`(() => { const r = document.getElementById('nxToolsMediaDownload').shadowRoot.querySelectorAll('.choice-play')[0].getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);
  await evaluate('new Promise((r) => setTimeout(r, 60))');
  const audioPlaying = await evaluate(`(() => {
    const root = document.getElementById('nxToolsMediaDownload').shadowRoot;
    const dock = root.querySelector('.audio-dock');
    const btns = [...root.querySelectorAll('.choice-play')];
    return {
      dockHidden: dock.hidden,
      title: root.querySelector('.audio-dock-title').textContent,
      time: root.querySelector('.audio-dock-time').textContent,
      firstPressed: btns[0].getAttribute('aria-pressed'),
      secondPressed: btns[1].getAttribute('aria-pressed')
    };
  })()`);
  check(!audioPlaying.dockHidden && audioPlaying.title === '原声讲解音轨.mp3' && audioPlaying.time === '00:42 / 03:34' && audioPlaying.firstPressed === 'true' && audioPlaying.secondPressed === 'false',
    'audio-audition-dock-plays-and-updates-progress', audioPlaying);
  const shotAudio = await send('Page.captureScreenshot', { format: 'png' });
  fs.writeFileSync(path.join(output, 'overlay-audio-playing.png'), Buffer.from(shotAudio.data, 'base64'));

  // Switching to second audio stops the first (single-active playback).
  await trustedClick(`(() => { const r = document.getElementById('nxToolsMediaDownload').shadowRoot.querySelectorAll('.choice-play')[1].getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);
  await evaluate('new Promise((r) => setTimeout(r, 40))');
  const switched = await evaluate(`(() => {
    const root = document.getElementById('nxToolsMediaDownload').shadowRoot;
    const btns = [...root.querySelectorAll('.choice-play')];
    return {
      title: root.querySelector('.audio-dock-title').textContent,
      firstPressed: btns[0].getAttribute('aria-pressed'),
      secondPressed: btns[1].getAttribute('aria-pressed'),
      pauses: window.__audioLog.filter((e) => e.op === 'pause').length
    };
  })()`);
  check(switched.title === '背景配乐 · 高码率.m4a' && switched.firstPressed === 'false' && switched.secondPressed === 'true' && switched.pauses >= 1,
    'audio-audition-is-single-active', switched);

  // Pressing Escape closes the panel, stops audio playback, and clears src.
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  await evaluate('new Promise((r) => setTimeout(r, 40))');
  const afterEscape = await evaluate(`(() => {
    const root = document.getElementById('nxToolsMediaDownload').shadowRoot;
    return {
      panelHidden: root.querySelector('.panel').hidden,
      dockHidden: root.querySelector('.audio-dock').hidden,
      lastLog: window.__audioLog.at(-1)
    };
  })()`);
  check(afterEscape.panelHidden && afterEscape.dockHidden && afterEscape.lastLog?.op === 'load' && afterEscape.lastLog?.src === '',
    'escape-closes-panel-and-releases-audio', afterEscape);
  check(exceptions.length === 0, 'no-runtime-exceptions', exceptions);

  const failed = rows.filter((row) => !row.pass);
  console.log(JSON.stringify({ passed: rows.length - failed.length, total: rows.length, failed, output }, null, 2));
  process.exitCode = failed.length ? 1 : 0;
}

run().catch((error) => { console.error(error); process.exitCode = 1; }).finally(async () => {
  try { await send('Browser.close', {}, null); } catch {}
  child.kill();
  for (const pending of waiting.values()) clearTimeout(pending.timer);
  setTimeout(() => { try { fs.rmSync(profile, { recursive: true, force: true }); } catch {} }, 300);
});
