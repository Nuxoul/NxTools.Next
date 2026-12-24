"use strict";

// Cover thumbnail resolution, live video frame snapshot, and inline video cover
// / playable preview helpers for the floating media entry (stateless module).
// Isolated-world content module: registered once on NxToolsContent (frozen,
// re-injection is a no-op). Holds no shared page state.
(function installNxToolsContentOverlayMedia(content) {
  if (content.overlayMedia) {
    return;
  }

  const SVG_NS = "http://www.w3.org/2000/svg";
  const { mediaKindIcon } = content.media;
  const { resourceChoiceFileText, resourceChoiceMetaText } = content.choices;

  const ACTION_ICONS = {
    play: ["M7 5.5l11 6.5-11 6.5V5.5z"],
    pause: ["M7 5.5h3.5v13H7z", "M13.5 5.5H17v13h-3.5z"],
    eye: ["M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z", "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z"],
    volume: ["M4 9.5h4l5-4v13l-5-4H4z", "M16.5 9a4.5 4.5 0 0 1 0 6", "M19 6.5a8 8 0 0 1 0 11"],
    muted: ["M4 9.5h4l5-4v13l-5-4H4z", "M16 9.5l5 5", "M21 9.5l-5 5"],
    download: ["M12 4v11", "M7.5 10.5L12 15l4.5-4.5", "M5 19h14"],
    close: ["M6 6l12 12", "M18 6l-12 12"]
  };

  function makeSvg(name, filled = false) {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    for (const d of ACTION_ICONS[name] || []) {
      const path = document.createElementNS(SVG_NS, "path");
      path.setAttribute("d", d);
      if (filled) path.setAttribute("fill", "currentColor");
      svg.append(path);
    }
    return svg;
  }

  function isHttpImageUrl(value) {
    return /^https?:\/\//i.test(String(value || "").trim());
  }

  function isDataImageUrl(value) {
    return /^data:image\//i.test(String(value || "").trim());
  }

  function isStreamingSource(url, mime) {
    const lowerUrl = String(url || "").toLowerCase();
    const lowerMime = String(mime || "").toLowerCase();
    return /\.(?:m3u8|m3u|mpd)(?:[?#]|$)/i.test(lowerUrl) ||
      lowerMime.includes("mpegurl") ||
      lowerMime.includes("dash+xml");
  }

  function isDirectlyPlayableMediaUrl(url, mime) {
    const text = String(url || "").trim();
    return /^https?:\/\//i.test(text) && !isStreamingSource(text, mime);
  }

  function captureVideoFrameDataUrl(videoElement) {
    if (typeof HTMLVideoElement === "undefined" || !(videoElement instanceof HTMLVideoElement)) {
      return "";
    }
    const width = Number(videoElement.videoWidth || 0);
    const height = Number(videoElement.videoHeight || 0);
    if (width <= 0 || height <= 0 || Number(videoElement.readyState || 0) < 2) {
      return "";
    }
    try {
      const scale = Math.min(1, 320 / width);
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(64, Math.round(width * scale));
      canvas.height = Math.max(36, Math.round(height * scale));
      const ctx = canvas.getContext("2d");
      if (!ctx) return "";
      ctx.drawImage(videoElement, 0, 0, canvas.width, canvas.height);
      const dataUrl = canvas.toDataURL("image/jpeg", 0.72);
      return isDataImageUrl(dataUrl) ? dataUrl : "";
    } catch {
      return "";
    }
  }

  function sameUrlWithoutHash(left, right) {
    return Boolean(left && right && String(left).split("#", 1)[0] === String(right).split("#", 1)[0]);
  }

  function findMatchingVideoElement(url, activeMedia) {
    if (typeof HTMLVideoElement === "undefined") return null;
    if (activeMedia instanceof HTMLVideoElement && sameUrlWithoutHash(activeMedia.currentSrc || activeMedia.src, url)) {
      return activeMedia;
    }
    for (const video of document.querySelectorAll("video")) {
      if (!(video instanceof HTMLVideoElement)) continue;
      if (sameUrlWithoutHash(video.currentSrc || video.src || video.getAttribute("src"), url)) return video;
    }
    return null;
  }

  function overlayThumbnailCandidates(candidate, info, context = {}) {
    const visualKind = info.kind === "audio" ? "audio" : "video";
    const candidates = [];
    const pushUnique = (type, src) => {
      const clean = String(src || "").trim();
      if (!clean || candidates.some((item) => item.type === type && item.src === clean)) return;
      candidates.push({ type, src: clean });
    };

    if (isHttpImageUrl(candidate?.poster) || isDataImageUrl(candidate?.poster)) {
      pushUnique("img", candidate.poster);
    }
    if (visualKind === "audio") {
      return candidates;
    }

    const matchedVideo = findMatchingVideoElement(candidate?.url, context.activeMedia);
    if (matchedVideo && isHttpImageUrl(matchedVideo.poster)) {
      pushUnique("img", matchedVideo.poster);
    }
    if (info.kind === "video" && isDirectlyPlayableMediaUrl(candidate?.url, info.mime)) {
      pushUnique("video", candidate.url);
    }
    const frameSource = matchedVideo || (context.activeMedia instanceof HTMLVideoElement ? context.activeMedia : null);
    if (frameSource) {
      let capturedFrame = context.frameCache?.get(frameSource);
      if (capturedFrame === undefined) {
        capturedFrame = captureVideoFrameDataUrl(frameSource);
        context.frameCache?.set(frameSource, capturedFrame);
      }
      if (capturedFrame) pushUnique("img", capturedFrame);
    }
    if (isHttpImageUrl(candidate?.thumbnail) || isDataImageUrl(candidate?.thumbnail)) {
      pushUnique("img", candidate.thumbnail);
    }
    if (isHttpImageUrl(context.pageThumbnail) || isDataImageUrl(context.pageThumbnail)) {
      pushUnique("img", context.pageThumbnail);
    }
    return candidates;
  }

  function releaseMediaNode(node) {
    if (!node) return;
    try {
      node.pause?.();
      node.removeAttribute?.("src");
      node.load?.();
    } catch {
      // Ignore cleanup errors on synthetic or detached media elements.
    }
  }

  function createThumbElement(candidate, info, context) {
    const visualKind = info.kind === "subtitle" ? "subtitle" : info.kind === "audio" ? "audio" : "video";
    const slot = document.createElement("span");
    slot.className = "choice-thumb";
    slot.dataset.kind = visualKind;

    const fallback = document.createElement("span");
    fallback.className = "choice-kind";
    fallback.dataset.kind = visualKind;
    fallback.append(mediaKindIcon(visualKind));
    slot.append(fallback);

    const compactQuality = info.height >= 2160
      ? "4K"
      : info.height > 0
        ? `${info.height}p`
        : info.format || "";
    const badgeText = visualKind === "subtitle"
      ? (info.format || "字幕")
      : visualKind === "audio"
        ? (info.format || "音频")
        : compactQuality;
    if (badgeText) {
      const badge = document.createElement("span");
      badge.className = "choice-thumb-badge";
      badge.textContent = badgeText.slice(0, 10);
      slot.append(badge);
    }

    if (visualKind === "subtitle") {
      return slot;
    }

    const sources = overlayThumbnailCandidates(candidate, info, context);
    let sourceIndex = 0;

    function mountNext() {
      const next = sources[sourceIndex];
      if (!next) return;
      let node;
      if (next.type === "video") {
        node = document.createElement("video");
        node.src = next.src.includes("#") ? next.src : `${next.src}#t=0.1`;
        node.preload = "metadata";
        node.muted = true;
        node.playsInline = true;
        node.setAttribute("muted", "");
        node.setAttribute("playsinline", "");
        node.setAttribute("tabindex", "-1");
        node.setAttribute("aria-hidden", "true");
      } else {
        node = document.createElement("img");
        node.src = next.src;
        node.alt = "";
        node.decoding = "async";
        if (isHttpImageUrl(next.src)) node.referrerPolicy = "no-referrer";
      }
      node.className = "choice-thumb-media";
      node.addEventListener(next.type === "video" ? "loadeddata" : "load", () => {
        slot.classList.add("has-media");
      }, { once: true });
      node.addEventListener("error", () => {
        releaseMediaNode(node);
        node.remove();
        slot.classList.remove("has-media");
        sourceIndex += 1;
        mountNext();
      }, { once: true });
      slot.append(node);
    }

    mountNext();
    return slot;
  }

  function buildVideoPreviewDrawer(candidate, index, info, context, callbacks = {}) {
    const drawer = document.createElement("div");
    drawer.className = "video-preview";

    const stage = document.createElement("div");
    stage.className = "video-preview-stage";
    const thumbSources = overlayThumbnailCandidates(candidate, info, context);
    const posterCandidate = thumbSources.find((item) => item.type === "img")?.src || "";

    function mountCoverFallback(noteText) {
      stage.replaceChildren();
      if (posterCandidate) {
        const img = document.createElement("img");
        img.className = "video-preview-cover";
        img.src = posterCandidate;
        img.alt = resourceChoiceFileText(candidate, index);
        if (isHttpImageUrl(posterCandidate)) img.referrerPolicy = "no-referrer";
        img.addEventListener("error", () => img.remove(), { once: true });
        stage.append(img);
      } else {
        const emptyCover = document.createElement("div");
        emptyCover.className = "video-preview-empty";
        emptyCover.append(mediaKindIcon("video"));
        stage.append(emptyCover);
      }
      if (noteText) {
        const badge = document.createElement("span");
        badge.className = "video-preview-note";
        badge.textContent = noteText;
        stage.append(badge);
      }
    }

    if (info.kind === "video" && isDirectlyPlayableMediaUrl(candidate.url, info.mime)) {
      const video = document.createElement("video");
      video.className = "video-preview-player";
      video.src = candidate.url;
      video.controls = true;
      video.playsInline = true;
      video.preload = "metadata";
      if (posterCandidate) video.poster = posterCandidate;
      callbacks.onVideoMount?.(video);
      video.addEventListener("play", () => callbacks.onVideoPlay?.());
      video.addEventListener("error", () => {
        callbacks.onVideoError?.(video);
        releaseMediaNode(video);
        mountCoverFallback("无法直接播放此视频，已显示封面");
      }, { once: true });
      stage.append(video);
    } else {
      mountCoverFallback(posterCandidate ? "视频封面预览 · 流媒体可直接下载" : "流媒体暂未提取到封面，可直接下载");
    }

    const bar = document.createElement("div");
    bar.className = "video-preview-bar";
    const detail = document.createElement("span");
    detail.className = "video-preview-meta";
    detail.textContent = resourceChoiceMetaText(candidate);
    const downloadBtn = document.createElement("button");
    downloadBtn.type = "button";
    downloadBtn.className = "video-preview-download";
    downloadBtn.append(makeSvg("download"), document.createTextNode("发送下载"));
    downloadBtn.addEventListener("click", (event) => {
      if (!event.isTrusted) return;
      event.preventDefault();
      event.stopPropagation();
      callbacks.onDownload?.(candidate);
    });
    bar.append(detail, downloadBtn);
    drawer.append(stage, bar);
    return drawer;
  }

  content.overlayMedia = Object.freeze({
    makeSvg,
    isDirectlyPlayableMediaUrl,
    captureVideoFrameDataUrl,
    overlayThumbnailCandidates,
    releaseMediaNode,
    createThumbElement,
    buildVideoPreviewDrawer
  });
})(globalThis.NxToolsContent || (globalThis.NxToolsContent = {}));
