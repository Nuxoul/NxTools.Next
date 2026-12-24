"use strict";

// Inline audio audition dock controller for the floating media panel.
// Isolated-world content module: registered once on NxToolsContent (frozen,
// re-injection is a no-op). Holds no shared page state.
(function installNxToolsContentOverlayAudioDock(content) {
  if (content.overlayAudioDock) {
    return;
  }

  const { candidateMediaInfo } = content.media;
  const { formatMediaDuration, resourceChoiceFileText } = content.choices;
  const { makeSvg, isDirectlyPlayableMediaUrl, releaseMediaNode } = content.overlayMedia;

  function makeEl(tag, className = "", attrs = {}) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    for (const [key, value] of Object.entries(attrs)) {
      if (key === "text") node.textContent = String(value);
      else if (key === "title") node.title = String(value);
      else if (key === "type") node.type = value;
      else node.setAttribute(key, String(value));
    }
    return node;
  }

  function createAudioDockController(panel, hooks = {}) {
    let activeChoices = [];
    let activeAudioIndex = -1;
    let activeAudioElement = null;
    let dock = null;

    function syncPlayButtons() {
      const playing = Boolean(activeAudioElement && !activeAudioElement.paused && !activeAudioElement.ended);
      for (const btn of panel.querySelectorAll?.(".choice-play") || []) {
        const isPlaying = Number(btn.dataset.index || -1) === activeAudioIndex && playing;
        btn.setAttribute("aria-pressed", String(isPlaying));
        btn.classList.toggle("is-playing", isPlaying);
        btn.replaceChildren(makeSvg(isPlaying ? "pause" : "play", true), document.createTextNode(isPlaying ? "暂停" : "试听"));
      }
      if (dock) {
        dock.toggle.setAttribute("aria-pressed", String(playing));
        dock.toggle.setAttribute("aria-label", playing ? "暂停试听" : "继续试听");
        dock.toggle.replaceChildren(makeSvg(playing ? "pause" : "play", true));
      }
    }

    function stop() {
      if (activeAudioElement) {
        releaseMediaNode(activeAudioElement);
        activeAudioElement = null;
      }
      activeAudioIndex = -1;
      if (dock?.root) dock.root.hidden = true;
      syncPlayButtons();
    }

    function updateProgress() {
      if (!dock || !activeAudioElement) return;
      const current = Number.isFinite(activeAudioElement.currentTime) ? activeAudioElement.currentTime : 0;
      const duration = Number.isFinite(activeAudioElement.duration) && activeAudioElement.duration > 0 ? activeAudioElement.duration : 0;
      dock.time.textContent = `${formatMediaDuration(current) || "00:00"} / ${duration > 0 ? formatMediaDuration(duration) : "--:--"}`;
      if (duration > 0 && panel.getRootNode?.()?.activeElement !== dock.seek) {
        dock.seek.value = String(Math.round(Math.max(0, Math.min(1, current / duration)) * 1000));
      }
    }

    function setError(text) {
      if (!dock) return;
      dock.error.textContent = text || "";
      dock.error.hidden = !text;
    }

    function toggle(index) {
      const candidate = activeChoices[index];
      if (!candidate) return;
      if (activeAudioIndex === index && activeAudioElement) {
        if (activeAudioElement.paused || activeAudioElement.ended) {
          setError("");
          void Promise.resolve(activeAudioElement.play()).catch(() => {
            setError("浏览器无法直接播放此音频，可直接点击下载");
            syncPlayButtons();
          });
        } else {
          activeAudioElement.pause();
        }
        syncPlayButtons();
        return;
      }

      hooks.onBeforePlay?.();
      stop();
      if (!dock) return;

      const info = candidateMediaInfo(candidate);
      const title = resourceChoiceFileText(candidate, index);
      activeAudioIndex = index;
      dock.root.hidden = false;
      dock.title.textContent = title;
      dock.title.title = title;
      dock.time.textContent = "00:00 / --:--";
      dock.seek.value = "0";
      dock.seek.disabled = true;
      dock.download.dataset.index = String(index);
      setError("");

      if (!isDirectlyPlayableMediaUrl(candidate.url, info.mime)) {
        setError("此音频流格式不支持浏览器直接试听，可直接点击下载");
        syncPlayButtons();
        return;
      }

      const audio = document.createElement("audio");
      audio.preload = "metadata";
      audio.src = candidate.url;
      activeAudioElement = audio;
      audio.addEventListener("loadedmetadata", () => {
        if (activeAudioElement !== audio) return;
        dock.seek.disabled = !(Number.isFinite(audio.duration) && audio.duration > 0);
        updateProgress();
      });
      audio.addEventListener("timeupdate", () => { if (activeAudioElement === audio) updateProgress(); });
      audio.addEventListener("play", () => { if (activeAudioElement === audio) syncPlayButtons(); });
      audio.addEventListener("pause", () => { if (activeAudioElement === audio) syncPlayButtons(); });
      audio.addEventListener("ended", () => { if (activeAudioElement === audio) { updateProgress(); syncPlayButtons(); } });
      audio.addEventListener("error", () => {
        if (activeAudioElement !== audio) return;
        audio.pause?.();
        dock.seek.disabled = true;
        setError("无法直接播放此音频（可能受防盗链或格式限制），可直接下载");
        syncPlayButtons();
      });

      syncPlayButtons();
      void Promise.resolve(audio.play()).catch(() => {
        if (activeAudioElement !== audio) return;
        setError("无法直接播放此音频，请检查页面播放权限或直接下载");
        syncPlayButtons();
      });
    }

    function build(choices) {
      activeChoices = Array.isArray(choices) ? choices : [];
      const root = makeEl("div", "audio-dock");
      root.hidden = true;
      const head = makeEl("div", "audio-dock-head");
      const title = makeEl("span", "audio-dock-title");
      const time = makeEl("span", "audio-dock-time", { text: "00:00 / --:--" });
      const closeBtn = makeEl("button", "audio-dock-close", { type: "button", title: "停止试听", "aria-label": "停止试听" });
      closeBtn.append(makeSvg("close"));
      closeBtn.addEventListener("click", (event) => { event.preventDefault(); event.stopPropagation(); stop(); });
      head.append(title, time, closeBtn);

      const controls = makeEl("div", "audio-dock-controls");
      const toggleBtn = makeEl("button", "audio-dock-btn", { type: "button", "aria-label": "播放或暂停" });
      toggleBtn.append(makeSvg("play", true));
      toggleBtn.addEventListener("click", (event) => {
        event.preventDefault();
        event.stopPropagation();
        if (activeAudioIndex >= 0) toggle(activeAudioIndex);
      });

      const seek = makeEl("input", "audio-seek", { type: "range", min: "0", max: "1000", value: "0", "aria-label": "音频进度" });
      seek.addEventListener("input", (event) => {
        event.stopPropagation();
        if (!activeAudioElement || !(activeAudioElement.duration > 0)) return;
        activeAudioElement.currentTime = (Number(seek.value || 0) / 1000) * activeAudioElement.duration;
        updateProgress();
      });

      const mute = makeEl("button", "audio-dock-btn", { type: "button", title: "静音", "aria-label": "静音切换" });
      mute.append(makeSvg("volume"));
      mute.addEventListener("click", (event) => {
        event.preventDefault();
        event.stopPropagation();
        if (!activeAudioElement) return;
        activeAudioElement.muted = !activeAudioElement.muted;
        mute.setAttribute("aria-pressed", String(activeAudioElement.muted));
        mute.replaceChildren(makeSvg(activeAudioElement.muted ? "muted" : "volume"));
      });

      const download = makeEl("button", "audio-dock-download", { type: "button", text: "下载" });
      download.addEventListener("click", (event) => {
        if (!event.isTrusted) return;
        event.preventDefault();
        event.stopPropagation();
        const candidate = activeChoices[Number(download.dataset.index || -1)];
        if (candidate) hooks.onDownload?.(candidate);
      });
      controls.append(toggleBtn, seek, mute, download);

      const error = makeEl("p", "audio-dock-error");
      error.hidden = true;
      root.append(head, controls, error);
      dock = { root, title, time, toggle: toggleBtn, seek, mute, download, error };
      return root;
    }

    return { build, toggle, stop, syncPlayButtons };
  }

  content.overlayAudioDock = Object.freeze({ createAudioDockController });
})(globalThis.NxToolsContent || (globalThis.NxToolsContent = {}));
