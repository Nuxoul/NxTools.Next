"use strict";

(function installNxToolsMediaBridge() {
  if (window.__nxToolsMediaBridgeInstalled) {
    return;
  }
  window.__nxToolsMediaBridgeInstalled = true;

  // Stateless helpers live in content/*.js (loaded first by the manifest and
  // injectContentBridge); this file owns all shared page state.
  const { OVERLAY_GAP, MEDIA_CANDIDATE_TTL_MS, DIRECT_DOWNLOAD_EXTENSIONS, MEDIA_SELECTOR, MEDIA_CONTAINER_SELECTOR } = NxToolsContent.constants;
  const { safeRuntimeSendMessage, normalizeMediaOverlayScale, isDocumentFullscreen, matchesBypassShortcut, inspectTrackElement, isLikelyWebBrowseRoute, parseExcludedSites, isSiteBlockedByPolicy, syncPageHookSiteBlocked, removedMediaElementUrls } = NxToolsContent.runtime;
  const { extensionOf, isInterestingUrl, isOverlayMediaResourceUrl, mediaElementKind, isUsableGoogleVideoUrl, filenameFromUrl, firstSrcsetUrl, mediaMimeFromElement, mediaDimensions, mediaCandidateKey, currentPageKey, performanceEntryCapturedAt, candidateMediaInfo } = NxToolsContent.media;
  const { observedMediaElement, sameMediaElementFacts } = NxToolsContent.media;
  const { rankAndSelectOverlayChoices, localOverlayMediaCandidates, localOverlaySubtitleCandidates, compactQualityBadge, backgroundResourceChoiceCandidates } = NxToolsContent.choices;
  const { blobInfoFromPage, uploadBlobFromPage, readBlobInPage, downloadBlobInPage } = NxToolsContent.blob;
  const { mediaHasPlayableSource, viewportFallbackRect, visibleElementRect, visibleMediaRect, hasMediaSurface, containerUrl, mediaContainerScore, mediaScore, mediaElements, selectionResolutionText, sameResourceUrl } = NxToolsContent.geometry;
  const { createOverlayPanelController } = NxToolsContent.overlayUi;

  const sent = new Map();
  const mediaCandidates = new Map();
  let detectedCount = 0;
  let overlayHost = null, overlayPanelController = null, overlayEnabled = true, overlayDismissed = false;
  let mediaOverlayHideInFullscreen = true, mediaOverlayScale = 100, overlayIdleTimer = 0, overlayHovered = false, bypassShortcut = "alt";
  let captureResourcesEnabled = false;
  let dropTargetHost = null;
  let dropTargetVisible = false;
  let dropTargetRect = null;
  let dropTargetHideTimer = 0;
  let dropTargetSettings = {
    enabled: true,
    position: "right-bottom",
    width: 188,
    height: 86
  };
  let interceptDownloadsEnabled = true, updateQueued = false, selectedMediaIndex = 0, resetTimer = 0;
  let lastPageKey = "", pageHookInjected = false, lastOverlayWakeAt = 0, viewportUpdateTimer = 0, mutationFlushTimer = 0;
  const STORAGE_DISABLED_SITES_KEY = "nxtools_disabled_sites";
  let disabledSites = new Set(), excludedSitePatterns = [], settingsHydrated = false;
  const settingsReadyWaiters = [], pendingMutationNodes = new Set();
  const isHtmlDocument = () => !document.contentType || /html/i.test(document.contentType);
  const updateDisabledSites = (list) => { disabledSites = new Set((Array.isArray(list) ? list : []).map((host) => String(host || "").trim().toLowerCase()).filter(Boolean)); };
  const updateExcludedSites = (value) => { excludedSitePatterns = parseExcludedSites(value); };
  const isCurrentSiteDisabled = () => isSiteBlockedByPolicy(location.hostname, disabledSites, excludedSitePatterns);
  const applySitePolicy = () => { const blocked = isCurrentSiteDisabled(); syncPageHookSiteBlocked(blocked); if (blocked) hideOverlayNow(); return blocked; };
  const whenSettingsHydrated = (fn) => { if (settingsHydrated) fn(); else settingsReadyWaiters.push(fn); };
  const hasPotentialOverlayMedia = () => mediaCandidates.size > 0 || mediaElements().length > 0 || Boolean(overlayHost && overlayHost.style.display !== "none");
  const hideOverlayNow = () => { clearTimeout(overlayIdleTimer); if (overlayHost) { closeOverlayPanel(false); overlayHost.style.display = "none"; } };

  function resetMediaCandidatesForNavigation(reason = "navigation", notifyBackground = true, force = false) {
    const nextKey = currentPageKey();
    if (!force && lastPageKey === nextKey) return false;
    lastPageKey = nextKey;
    mediaCandidates.clear();
    sent.clear();
    detectedCount = 0;
    overlayDismissed = false;
    scheduleOverlayUpdate();
    if (notifyBackground && (!window.top || window === window.top)) {
      safeRuntimeSendMessage({ type: "content_page_context_changed", href: location.href, pageKey: nextKey, reason });
    }
    return true;
  }

  function ensurePageContext() {
    if (!lastPageKey) {
      lastPageKey = currentPageKey();
      return;
    }

    resetMediaCandidatesForNavigation("detected-url-change");
  }

  function trackMediaCandidate(url, extra = {}) {
    let absoluteUrl;
    try {
      absoluteUrl = new URL(url, location.href).toString();
    } catch {
      return;
    }
    if (!isOverlayMediaResourceUrl(absoluteUrl, extra)) {
      return;
    }
    if (!isUsableGoogleVideoUrl(absoluteUrl)) {
      return;
    }

    const key = mediaCandidateKey(absoluteUrl);
    const previous = mediaCandidates.get(key);
    const capturedAt = Number(extra.capturedAt || Date.now());
    const evidence = NxToolsCapturePolicy.mergeCapturedResource(previous, { mediaElement: extra.mediaElement,
      discovery: NxToolsCapturePolicy.normalizeDiscovery(null, extra.mime) });
    const candidate = {
      ...previous,
      mediaElement: evidence.mediaElement,
      discovery: evidence.discovery,
      url: absoluteUrl,
      key,
      pageKey: extra.pageKey || currentPageKey(),
      filename: extra.filename || previous?.filename || "",
      mime: extra.mime || previous?.mime || "",
      ext: extra.ext || extensionOf(absoluteUrl) || previous?.ext || "",
      kind: extra.kind || previous?.kind || "",
      size: Number(extra.size || 0) > 0 ? Number(extra.size || 0) : Number(previous?.size || 0),
      width: Number(extra.width || 0) > 0 ? Number(extra.width || 0) : Number(previous?.width || 0),
      height: Number(extra.height || 0) > 0 ? Number(extra.height || 0) : Number(previous?.height || 0),
      duration: Number(extra.duration || extra.mediaElement?.duration || 0) > 0
        ? Number(extra.duration || extra.mediaElement?.duration || 0)
        : Number(previous?.duration || 0),
      poster: extra.poster || previous?.poster || "",
      sourceUrl: extra.sourceUrl || previous?.sourceUrl || "",
      sourceMime: extra.sourceMime || previous?.sourceMime || "",
      sourceSize: Number(extra.sourceSize || 0) > 0 ? Number(extra.sourceSize || 0) : Number(previous?.sourceSize || 0),
      source: extra.source || previous?.source || "content",
      capturedAt: Math.max(capturedAt, Number(previous?.capturedAt || 0))
    };
    mediaCandidates.set(key, candidate);
  }

  function pruneMediaCandidates() {
    const cutoff = Date.now() - MEDIA_CANDIDATE_TTL_MS;
    for (const [key, candidate] of mediaCandidates) {
      if (Number(candidate.capturedAt || 0) < cutoff) {
        mediaCandidates.delete(key);
      }
    }
  }

  function harvestPerformanceMediaCandidates(limit = 160) {
    if (!performance?.getEntriesByType) {
      return;
    }

    const entries = performance.getEntriesByType("resource").slice(-limit);
    for (const entry of entries) {
      const url = entry.name || "";
      const initiator = String(entry.initiatorType || "").toLowerCase();
      if (!isOverlayMediaResourceUrl(url) && !((initiator === "video" || initiator === "audio") && isInterestingUrl(url))) {
        continue;
      }

      trackMediaCandidate(url, {
        source: `performance:${initiator || "resource"}`,
        size: Math.max(0, Math.round(entry.transferSize || entry.encodedBodySize || 0)),
        capturedAt: performanceEntryCapturedAt(entry)
      });
    }
  }

  function recentMediaResourceCandidates(maxAgeMs = MEDIA_CANDIDATE_TTL_MS) {
    ensurePageContext();
    harvestPerformanceMediaCandidates();
    pruneMediaCandidates();
    return localOverlayMediaCandidates(mediaCandidates.values(), Date.now() - maxAgeMs, currentPageKey());
  }

  async function resourceChoiceCandidates(selected = null) {
    const localMedia = recentMediaResourceCandidates(100 * 1000);
    const localSubtitles = localOverlaySubtitleCandidates(mediaCandidates.values(), Date.now() - 10 * 60 * 1000, currentPageKey());
    const combined = await backgroundResourceChoiceCandidates(selected, [...localMedia, ...localSubtitles]);
    return rankAndSelectOverlayChoices(combined);
  }

  function sendResource(url, element, extra = {}) {
    ensurePageContext();
    let absoluteUrl;
    try {
      absoluteUrl = new URL(url, location.href).toString();
    } catch {
      return;
    }


    const previous = sent.get(absoluteUrl);
    const size = Number(extra.size || 0);
    const mime = String(extra.mime || mediaMimeFromElement(element) || "").toLowerCase();
    const dimensions = mediaDimensions(element);
    const resolvedWidth = Number(extra.width || dimensions.width || 0);
    const resolvedHeight = Number(extra.height || dimensions.height || 0);
    const mediaElement = observedMediaElement(element);
    const elementKind = mediaElement?.kind || extra.elementKind || mediaElementKind(element);
    if (!isInterestingUrl(absoluteUrl, { ...extra, mime, elementKind })) return;
    if (previous &&
        (!mime || previous.mime === mime) &&
        (!size || size <= previous.size) &&
        (!resolvedWidth || resolvedWidth <= previous.width) &&
        (!resolvedHeight || resolvedHeight <= previous.height) &&
        (!mediaElement || sameMediaElementFacts(previous.mediaElement, mediaElement))) {
      return;
    }

    sent.set(absoluteUrl, {
      mediaElement: mediaElement || previous?.mediaElement || null,
      mime: mime || previous?.mime || "",
      size: Math.max(size, previous?.size || 0),
      width: Math.max(resolvedWidth, previous?.width || 0),
      height: Math.max(resolvedHeight, previous?.height || 0)
    });
    trackMediaCandidate(absoluteUrl, {
      filename: element?.getAttribute?.("download") || element?.getAttribute?.("title") || extra.filename || "",
      mime,
      ext: extra.ext || extensionOf(absoluteUrl),
      size,
      width: resolvedWidth,
      height: resolvedHeight,
      duration: Number(extra.duration || mediaElement?.duration || 0),
      poster: extra.poster || videoPosterUrl(element),
      sourceUrl: extra.sourceUrl || "",
      sourceMime: extra.sourceMime || "",
      sourceSize: Number(extra.sourceSize || 0),
      elementKind,
      mediaElement,
      trackKind: extra.trackKind || "",
      trackLang: extra.trackLang || "",
      trackLabel: extra.trackLabel || "",
      pageKey: currentPageKey(),
      source: extra.source || "content",
      capturedAt: Number(extra.capturedAt || Date.now())
    });
    detectedCount += 1;
    scheduleOverlayUpdate();

    if (!captureResourcesEnabled) {
      return;
    }

    safeRuntimeSendMessage({
      type: "content_media_resource",
      payload: {
        url: absoluteUrl,
        href: location.href,
        filename: element?.getAttribute?.("download") ||
          element?.getAttribute?.("title") ||
          element?.getAttribute?.("aria-label") ||
          extra.filename ||
          document.title ||
          filenameFromUrl(absoluteUrl),
        mime: mime || mediaMimeFromElement(element),
        ext: extra.ext || extensionOf(absoluteUrl),
        size,
        width: resolvedWidth,
        height: resolvedHeight,
        pageKey: currentPageKey(),
        sourceUrl: extra.sourceUrl || "",
        sourceMime: extra.sourceMime || "",
        sourceSize: Number(extra.sourceSize || 0),
        elementKind,
        mediaElement,
        capturedAt: Number(extra.capturedAt || Date.now()),
        source: extra.source || "content",
        blobUrl: absoluteUrl.startsWith("blob:") ? absoluteUrl : "",
        trackKind: extra.trackKind || "", trackLang: extra.trackLang || "", trackLabel: extra.trackLabel || "",
        poster: extra.poster || videoPosterUrl(element)
      }
    });
  }

  function installPageHook() {
    if (pageHookInjected || !isHtmlDocument() || !document.documentElement || document.getElementById("nxToolsPageHookScript")) return;
    pageHookInjected = true;
    const script = document.createElement("script");
    script.id = "nxToolsPageHookScript";
    script.src = chrome.runtime.getURL("page-hook.js");
    script.async = false;
    script.onload = () => { syncPageHookSiteBlocked(isCurrentSiteDisabled()); script.remove(); };
    script.onerror = () => { pageHookInjected = false; script.remove(); };
    (document.documentElement || document.head || document.body).appendChild(script);
  }

  function scanElement(element) {
    const tag = element.tagName.toLowerCase();
    if (tag === "track") {
      const trackInfo = inspectTrackElement(element);
      if (trackInfo) sendResource(trackInfo.url, element, trackInfo);
      return;
    }
    const url = tag === "a" ? element.getAttribute("href") : element.currentSrc || element.getAttribute("src") || firstSrcsetUrl(element.getAttribute("srcset"));
    if (url) sendResource(url, element, { elementKind: mediaElementKind(element), source: String(url).startsWith("blob:") ? "content-blob-media" : "content" });
  }

  function scanMediaElementSources() {
    document.querySelectorAll("audio,video").forEach((element) => {
      const urls = [
        element.currentSrc,
        element.src,
        element.getAttribute("src"),
        ...[...element.querySelectorAll("source[src]")].map((source) => source.currentSrc || source.src || source.getAttribute("src"))
      ].filter(Boolean);
      for (const url of urls) {
        sendResource(url, element, {
          elementKind: mediaElementKind(element),
          source: String(url).startsWith("blob:") ? "content-blob-media" : "content-media-source"
        });
      }
    });
  }

  function scanCssBackgroundResources(limit = 240) {
    const urlPattern = /url\((['"]?)(.*?)\1\)/gi;
    for (const element of [...document.querySelectorAll("*")].slice(0, limit)) {
      let background = "";
      try {
        background = getComputedStyle(element).backgroundImage || "";
      } catch {
        background = "";
      }
      if (!background || background === "none") {
        continue;
      }

      urlPattern.lastIndex = 0;
      let match;
      while ((match = urlPattern.exec(background))) {
        const url = match[2] || "";
        if (!url || /^data:/i.test(url)) {
          continue;
        }
        sendResource(url, element, {
          mime: "image/*",
          source: "content-background"
        });
      }
    }
  }

  function scanPerformanceResources(limit = 120) {
    if (!performance?.getEntriesByType) {
      return;
    }

    for (const entry of performance.getEntriesByType("resource").slice(-limit)) {
      const url = entry.name || "";
      if (!isInterestingUrl(url)) {
        continue;
      }

      sendResource(url, null, {
        size: Math.max(0, Math.round(entry.transferSize || entry.encodedBodySize || 0)),
        source: `performance:${entry.initiatorType || "resource"}`,
        capturedAt: performanceEntryCapturedAt(entry)
      });
    }
  }

  function scanPage(deep = false) {
    if (isCurrentSiteDisabled() || (!captureResourcesEnabled && !overlayEnabled)) {
      return;
    }
    document.querySelectorAll(MEDIA_SELECTOR).forEach(scanElement);
    scanMediaElementSources();
    scanPerformanceResources();
    if (deep && captureResourcesEnabled) {
      scanCssBackgroundResources();
    }
  }

  function findVisibleMediaContainer() {
    let selected = null;
    const recentMediaUrls = recentMediaResourceUrls();
    const hasRecentMediaResource = recentMediaUrls.length > 0;
    const candidates = [...document.querySelectorAll(MEDIA_CONTAINER_SELECTOR)].slice(0, 180);
    for (const element of candidates) {
      if (!(element instanceof Element) ||
          element === overlayHost ||
          element.id === "nxToolsMediaDownload" ||
          element === document.documentElement ||
          element === document.body ||
          element.closest?.("#nxToolsMediaDownload")) {
        continue;
      }

      if (element instanceof HTMLMediaElement) {
        continue;
      }

      const rect = visibleElementRect(element, 120, 80);
      if (!rect || rect.visibleArea < 9600 || rect.visibleArea > innerWidth * innerHeight * 0.95) {
        continue;
      }

      if (!hasMediaSurface(element)) {
        continue;
      }

      const childMedia = [...element.querySelectorAll?.("video,audio") || []]
        .filter((media) => media instanceof HTMLMediaElement && mediaHasPlayableSource(media))
        .sort((left, right) => mediaScore(right, visibleMediaRect(right) || viewportFallbackRect()) - mediaScore(left, visibleMediaRect(left) || viewportFallbackRect()))[0] || null;
      if (!childMedia &&
          !hasRecentMediaResource &&
          !element.matches?.("[data-bvid], [data-aid], [data-video-id]")) {
        continue;
      }

      const score = mediaContainerScore(element, rect);
      if (!selected || score > selected.score) {
        selected = {
          element,
          media: childMedia,
          rect,
          score,
          kind: childMedia?.tagName?.toLowerCase?.() || "video",
          containerOnly: true
        };
      }
    }

    return selected;
  }

  function resourceOnlySelection() {
    const recent = recentMediaResourceCandidates(90 * 1000);
    if (recent.length === 0) {
      return null;
    }

    const kinds = recent.map((candidate) => candidateMediaInfo(candidate).kind);
    const kind = kinds.every((item) => item === "audio")
      ? "audio"
      : kinds.some((item) => item === "video" || item === "streaming")
        ? "video"
        : "media";
    return {
      media: null,
      rect: viewportFallbackRect(),
      score: 1,
      kind,
      resourceOnly: true
    };
  }

  function findActiveMedia() {
    let selected = null;
    for (const media of mediaElements()) {
      const rect = visibleMediaRect(media);
      if (!rect) {
        continue;
      }
      const score = mediaScore(media, rect);
      if (!selected || score > selected.score) {
        selected = { media, rect, score, kind: media.tagName.toLowerCase() };
      }
    }

    const container = findVisibleMediaContainer();
    if (container && (!selected || container.score > selected.score * 0.8)) {
      return container;
    }

    return selected || container || resourceOnlySelection();
  }

  function recentMediaResourceUrls() {
    return recentMediaResourceCandidates().map((candidate) => candidate.url);
  }

  function httpUrlOrEmpty(value) {
    if (!value) {
      return "";
    }
    try {
      const url = new URL(value, location.href);
      const text = url.toString();
      return /^https?:$/.test(url.protocol) && text.length <= 2048 ? text : "";
    } catch {
      return "";
    }
  }

  function videoPosterUrl(element) {
    return element instanceof HTMLVideoElement ? httpUrlOrEmpty(element.poster) : "";
  }

  // Popup thumbnail for resources that have no frame of their own (streams,
  // segments, audio): the active player's poster, any poster, then og:image.
  function pageThumbnailUrl() {
    const activePoster = videoPosterUrl(findActiveMedia()?.media);
    if (activePoster) {
      return activePoster;
    }
    for (const video of document.querySelectorAll("video[poster]")) {
      const poster = videoPosterUrl(video);
      if (poster) {
        return poster;
      }
    }
    const meta = document.querySelector('meta[property="og:image"], meta[name="og:image"], meta[name="twitter:image"], meta[property="twitter:image"], link[rel="image_src"]');
    return httpUrlOrEmpty(meta?.getAttribute("content") || meta?.getAttribute("href") || "");
  }

  function closeOverlayPanel(schedule = true) {
    if (!overlayHost?.shadowRoot) {
      return false;
    }

    overlayPanelController?.stopPlayback();
    const panel = overlayHost.shadowRoot.querySelector(".panel");
    if (!panel || panel.hidden) {
      return false;
    }

    panel.hidden = true;
    const button = overlayHost.shadowRoot.querySelector(".trigger");
    button?.setAttribute("aria-expanded", "false");
    const activeElement = overlayHost.shadowRoot.activeElement;
    if (activeElement && panel.contains(activeElement)) {
      button?.focus();
    }
    const label = overlayHost.shadowRoot.querySelector(".label");
    if (label) {
      label.textContent = "下载此媒体";
    }
    const status = overlayHost.shadowRoot.querySelector(".status");
    if (status) {
      status.textContent = "";
      status.className = "status";
    }
    if (schedule) {
      scheduleOverlayUpdate();
    }
    return true;
  }

  function isOverlayEvent(event) {
    if (!overlayHost) {
      return false;
    }

    const path = typeof event.composedPath === "function" ? event.composedPath() : [];
    return path.includes(overlayHost);
  }

  function handleOverlayOutsidePointer(event) {
    if (!isOverlayEvent(event)) {
      closeOverlayPanel();
    }
  }

  function handleOverlayKeydown(event) {
    if (event.key === "Escape" && closeOverlayPanel()) {
      event.stopPropagation();
    }
  }

  function handleOverlayViewportChange(event) {
    if (event && isOverlayEvent(event)) return;
    if (isCurrentSiteDisabled() || !overlayEnabled || overlayDismissed || !hasPotentialOverlayMedia()) return;
    closeOverlayPanel(false);
    if (viewportUpdateTimer) return;
    viewportUpdateTimer = setTimeout(() => { viewportUpdateTimer = 0; scheduleOverlayUpdate(); }, 100);
  }

  function ensureOverlay() {
    if (!isHtmlDocument() || !document.documentElement) return null;
    if (overlayHost) {
      if (overlayHost.isConnected === false) document.documentElement.appendChild(overlayHost);
      return overlayHost;
    }

    overlayHost = document.createElement("div");
    overlayHost.id = "nxToolsMediaDownload";
    Object.assign(overlayHost.style, {
      display: "none",
      left: "0",
      position: "fixed",
      top: "0",
      zIndex: "2147483647"
    });

    const root = overlayHost.attachShadow({ mode: "open" });
    // Adoptable stylesheets keep the overlay styled on pages whose CSP
    // forbids inline <style> elements.
    const entrySheet = new CSSStyleSheet();
    entrySheet.replaceSync(NxToolsShadowStyles.mediaEntry);
    root.adoptedStyleSheets = [entrySheet];
    root.innerHTML = `
      <button class="trigger" type="button" title="选择媒体资源" aria-haspopup="true" aria-controls="nxtools-media-panel" aria-expanded="false">
        <span class="icon"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M19 9h-4V3H9v6H5l7 7 7-7zM5 18v2h14v-2H5z"/></svg></span>
        <span class="quality-badge" aria-hidden="true"></span>
        <span class="label">下载此媒体</span>
        <span class="status" role="status" aria-live="polite"></span>
      </button>
      <button class="dismiss" type="button" title="暂时隐藏（刷新页面后恢复）" aria-label="暂时隐藏下载按钮">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/></svg>
      </button>
      <div class="panel" id="nxtools-media-panel" aria-label="媒体资源列表" role="group" hidden></div>
    `;

    const button = root.querySelector(".trigger");
    const dismiss = root.querySelector(".dismiss");
    const label = root.querySelector(".label");
    const status = root.querySelector(".status");
    const panel = root.querySelector(".panel");
    let activeOverlaySelection = null;
    overlayPanelController = createOverlayPanelController(panel, {
      onDownload: (candidate) => {
        if (activeOverlaySelection && candidate) {
          sendOverlayResource(activeOverlaySelection, candidate);
        }
      },
      onDownloadAllSubtitles: (subtitles) => {
        if (Array.isArray(subtitles) && subtitles.length > 0) {
          sendOverlaySubtitles(subtitles);
        }
      },
      onClose: () => {
        closeOverlayPanel();
      }
    });

    panel.addEventListener("keydown", (event) => {
      if (event.key !== "ArrowDown" && event.key !== "ArrowUp" &&
          event.key !== "Home" && event.key !== "End") {
        return;
      }
      const choices = [...panel.querySelectorAll(".choice")];
      if (choices.length === 0) {
        return;
      }
      const currentIndex = choices.indexOf(root.activeElement);
      let nextIndex;
      if (event.key === "ArrowDown") {
        nextIndex = currentIndex < 0 ? 0 : (currentIndex + 1) % choices.length;
      } else if (event.key === "ArrowUp") {
        nextIndex = currentIndex < 0
          ? choices.length - 1
          : (currentIndex - 1 + choices.length) % choices.length;
      } else if (event.key === "Home") {
        nextIndex = 0;
      } else {
        nextIndex = choices.length - 1;
      }
      event.preventDefault();
      choices[nextIndex]?.focus();
    });

    function setStatus(text, failed = false) {
      status.textContent = text || "";
      status.className = failed ? "status error" : "status";
      clearTimeout(resetTimer);
      if (text && !failed) {
        resetTimer = setTimeout(() => {
          status.textContent = "";
        }, 1600);
      }
    }

    function sendOverlaySubtitles(subtitles) {
      overlayPanelController?.stopPlayback();
      button.disabled = true;
      label.textContent = "正在发送字幕";
      setStatus("");
      if (panel) panel.hidden = true;
      button.setAttribute("aria-expanded", "false");
      safeRuntimeSendMessage({
        type: "page_download_subtitles",
        resourceIds: subtitles.map((item) => item.resourceId).filter(Boolean),
        urls: subtitles.map((item) => item.url).filter(Boolean),
        href: location.href
      }, (result, lastError) => {
        const ok = !lastError && result?.ok !== false;
        setStatus(lastError?.message || result?.message || (ok ? `已发送 ${subtitles.length} 条字幕` : "发送字幕失败"), !ok);
        label.textContent = "下载此媒体";
        button.disabled = false;
        scheduleOverlayUpdate();
      });
    }

    function sendOverlayResource(selected, chosenCandidate = null) {
      overlayPanelController?.stopPlayback();
      button.disabled = true;
      label.textContent = "正在发送";
      setStatus("");
      if (panel) {
        panel.hidden = true;
      }
      button.setAttribute("aria-expanded", "false");
      const resourceCandidates = chosenCandidate ? [chosenCandidate] : recentMediaResourceCandidates();
      const resourceUrls = resourceCandidates.map((candidate) => candidate.url);
      const selectedUrl = selected.media?.currentSrc || selected.media?.src || containerUrl(selected.element) || "";
      const selectedUrlIsRecent = !selectedUrl || resourceUrls.some((url) => sameResourceUrl(url, selectedUrl));
      const selectedDimensions = mediaDimensions(selected.media);
      const chosenInfo = chosenCandidate ? candidateMediaInfo(chosenCandidate) : null;
      safeRuntimeSendMessage({
        type: "page_download_media",
        url: chosenCandidate?.url || (selectedUrlIsRecent ? selectedUrl : ""),
        selectedResourceId: chosenCandidate?.resourceId || "",
        selectedResourceUrl: chosenCandidate?.url || "",
        selectedResourceFileName: chosenCandidate?.filename || "",
        selectedResourceMime: chosenCandidate?.mime || "",
        selectedResourceSize: Number(chosenCandidate?.size || 0),
        selectedResourceWidth: Number(chosenCandidate?.width || 0),
        selectedResourceHeight: Number(chosenCandidate?.height || 0),
        selectedResourceResolution: chosenInfo?.resolution || "",
        forceDirectResource: Boolean(chosenCandidate),
        selectionUrl: selectedUrl,
        selectionKind: selected.kind || "",
        width: selectedDimensions.width,
        height: selectedDimensions.height,
        resolution: selectedDimensions.width > 0 && selectedDimensions.height > 0 ? `${selectedDimensions.width}x${selectedDimensions.height}` : "",
        preferRecentResources: Boolean(resourceUrls.length && selectedUrl && !selectedUrlIsRecent),
        requestedAt: Date.now(),
        href: location.href,
        filename: document.title,
        poster: selected.media?.poster || "",
        resourceUrls,
        resourceCandidates
      }, (result, lastError) => {
        const ok = !lastError && result?.ok !== false;
        setStatus(lastError?.message || result?.message || (ok ? "已发送" : "发送失败"), !ok);
        label.textContent = "下载此媒体";
        button.disabled = false;
        scheduleOverlayUpdate();
      });
    }

    function showResourceChoices(selected, choices) {
      if (!panel || !overlayPanelController) {
        return false;
      }

      activeOverlaySelection = selected;
      overlayPanelController.render(choices, {
        activeMedia: selected?.media || null,
        pageThumbnail: pageThumbnailUrl()
      });
      panel.hidden = false;
      button.setAttribute("aria-expanded", "true");
      label.textContent = "选择资源";
      setStatus(`${choices.length} 项`);
      scheduleOverlayUpdate();
      return true;
    }

    button.addEventListener("click", async (event) => {
      if (!event.isTrusted) return;
      event.preventDefault();
      event.stopPropagation();
      if (panel?.hidden === false) {
        closeOverlayPanel();
        return;
      }

      const selected = findActiveMedia();
      if (!selected) {
        setStatus("未检测到媒体", true);
        return;
      }

      button.disabled = true;
      setStatus("读取资源");
      const pageKeyAtClick = currentPageKey();
      const choices = await resourceChoiceCandidates(selected);
      button.disabled = false;
      if (currentPageKey() !== pageKeyAtClick || overlayDismissed) { setStatus(""); return; }
      if (choices.length > 0) {
        showResourceChoices(selected, choices);
        return;
      }

      if (panel) {
        panel.hidden = true;
        button.setAttribute("aria-expanded", "false");
      }
      sendOverlayResource(selected, null);
    });

    // Hides the entry for this page view only; a reload or navigation to
    // another page shows it again.
    dismiss.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation();
      overlayDismissed = true;
      closeOverlayPanel(false);
      setStatus("");
      overlayHost.style.display = "none";
    });

    const clearIdle = () => { clearTimeout(overlayIdleTimer); overlayHost?.removeAttribute("data-idle"); };
    overlayHost.addEventListener("mouseenter", () => { overlayHovered = true; clearIdle(); });
    overlayHost.addEventListener("mouseleave", () => { overlayHovered = false; scheduleOverlayIdleFade(); });
    overlayHost.addEventListener("focusin", clearIdle);
    overlayHost.addEventListener("focusout", scheduleOverlayIdleFade);
    document.documentElement.appendChild(overlayHost);
    return overlayHost;
  }

  function scheduleOverlayIdleFade() {
    clearTimeout(overlayIdleTimer);
    if (!overlayHost || overlayHost.style.display === "none") return;
    const panel = overlayHost.shadowRoot?.querySelector(".panel");
    if (overlayHovered || (panel && panel.hidden === false)) { overlayHost.removeAttribute("data-idle"); return; }
    overlayIdleTimer = setTimeout(() => {
      if (!overlayHost || overlayHovered || overlayHost.shadowRoot?.activeElement) return;
      if (overlayHost.shadowRoot?.querySelector(".panel")?.hidden === false) return;
      overlayHost.dataset.idle = "1";
    }, 1500);
  }

  function wakeOverlay() {
    if (!overlayHost || overlayHost.style.display === "none") return;
    const now = Date.now();
    if (now - lastOverlayWakeAt < 150) return;
    lastOverlayWakeAt = now;
    overlayHost.removeAttribute("data-idle");
    scheduleOverlayIdleFade();
  }

  function handleBypassPointerDown(event) {
    if (event.isTrusted && event.button === 0 && bypassShortcut !== "none" && matchesBypassShortcut(event, bypassShortcut)) {
      safeRuntimeSendMessage({ type: "content_bypass_hint" });
    }
  }

  function updateOverlayPosition() {
    updateQueued = false;
    if (isCurrentSiteDisabled() || !overlayEnabled || overlayDismissed || (mediaOverlayHideInFullscreen && isDocumentFullscreen(document))) {
      hideOverlayNow();
      return;
    }
    if (!hasPotentialOverlayMedia()) { hideOverlayNow(); return; }
    const selected = findActiveMedia();
    if (!selected) {
      hideOverlayNow();
      return;
    }
    const host = ensureOverlay();
    if (!host) return;
    const wasHidden = host.style.display === "none" || !host.style.display;
    host.style.display = "block";
    host.dataset.scale = String(normalizeMediaOverlayScale(mediaOverlayScale));
    if (wasHidden) scheduleOverlayIdleFade();
    const shadowRoot = host.shadowRoot;
    const label = shadowRoot?.querySelector(".label");
    const qualityBadge = shadowRoot?.querySelector(".quality-badge");
    const button = shadowRoot?.querySelector(".trigger");
    const panel = shadowRoot?.querySelector(".panel");
    if (label && !button?.disabled && panel?.hidden !== false) {
      const resolution = selectionResolutionText(selected);
      const baseLabel = selected.kind === "audio" ? "下载此音频" : selected.kind === "video" ? "下载此视频" : "下载此媒体";
      label.textContent = resolution ? `${baseLabel} · ${resolution}` : baseLabel;
      if (qualityBadge) {
        qualityBadge.textContent = compactQualityBadge(selected, mediaCandidates.values());
      }
    }

    const gap = OVERLAY_GAP;
    const buttonWidth = host.offsetWidth || 112;
    const buttonHeight = host.offsetHeight || 32;
    let left;
    let top;

    // While the panel is open, a fallback anchor (the media left the
    // viewport between frames on video grids) must not re-anchor the open
    // panel to the fallback corner - that is the top-right flash.
    if (panel && panel.hidden === false && selected.rect.fallback) {
      return;
    }

    if (selected.rect.fallback) {
      left = innerWidth - buttonWidth - gap;
      top = Math.min(Math.max(72, gap), Math.max(gap, innerHeight - buttonHeight - gap));
    } else if ((selected.kind === "video" || selected.containerOnly) &&
               selected.rect.width >= buttonWidth + gap * 2 &&
               selected.rect.height >= buttonHeight + gap * 2) {
      left = selected.rect.right - buttonWidth - gap;
      top = selected.rect.top + gap;
    } else {
      left = selected.rect.right + gap;
      top = selected.rect.top + Math.max(0, (selected.rect.height - buttonHeight) / 2);

      if (left + buttonWidth > innerWidth - gap) {
        left = selected.rect.right - buttonWidth;
        top = selected.kind === "audio"
          ? selected.rect.top + Math.max(0, (selected.rect.height - buttonHeight) / 2)
          : selected.rect.top - buttonHeight - gap;
      }
      if (top < gap && selected.rect.left - buttonWidth - gap >= gap) {
        left = selected.rect.left - buttonWidth - gap;
        top = selected.rect.top;
      }
      if (top < gap) {
        top = selected.rect.bottom + gap;
      }
    }

    host.style.left = `${Math.max(gap, Math.min(left, innerWidth - buttonWidth - gap))}px`;
    host.style.top = `${Math.max(gap, Math.min(top, innerHeight - buttonHeight - gap))}px`;
  }

  function scheduleOverlayUpdate() {
    if (isCurrentSiteDisabled() || !overlayEnabled || overlayDismissed) { hideOverlayNow(); return; }
    if (!hasPotentialOverlayMedia() || updateQueued) return;
    updateQueued = true;
    requestAnimationFrame(updateOverlayPosition);
  }

  function mediaAt(index) {
    const items = mediaElements();
    const resolvedIndex = index >= 0 && index < items.length ? index : 0;
    selectedMediaIndex = resolvedIndex;
    return items[resolvedIndex] || null;
  }

  function buildMediaState(index) {
    const items = mediaElements();
    const active = findActiveMedia();
    const media = mediaAt(index);
    if (!media) {
      return {
        count: 0,
        src: [],
        paused: true,
        duration: 0,
        currentTime: 0,
        time: 0,
        volume: 1,
        loop: false,
        muted: false,
        speed: 1,
        activeIndex: -1,
        activeScore: 0,
        detectedCount
      };
    }

    return {
      count: items.length,
      src: items.map((item) => item.currentSrc || item.src || ""),
      types: items.map((item) => item.tagName.toLowerCase()),
      widths: items.map((item) => mediaDimensions(item).width),
      heights: items.map((item) => mediaDimensions(item).height),
      resolutions: items.map((item) => mediaResolutionText(item)),
      paused: media.paused,
      duration: Number.isFinite(media.duration) ? media.duration : 0,
      currentTime: Number.isFinite(media.currentTime) ? media.currentTime : 0,
      time: media.duration > 0 ? media.currentTime / media.duration : 0,
      volume: media.volume,
      loop: media.loop,
      muted: media.muted,
      speed: media.playbackRate,
      activeIndex: active ? items.indexOf(active.media) : selectedMediaIndex,
      activeScore: active?.score || mediaScore(media, visibleMediaRect(media) || { width: 0, height: 0 }),
      detectedCount
    };
  }

  async function handleMediaCommand(message) {
    const index = Number(message.index ?? selectedMediaIndex ?? 0);
    const media = mediaAt(index);
    if (message.Message === "getVideoState") {
      return buildMediaState(index);
    }
    if (!media) {
      return { ok: false, message: "当前页面没有媒体元素" };
    }

    switch (message.Message) {
      case "play":
        await media.play();
        break;
      case "pause":
        media.pause();
        break;
      case "speed":
        media.playbackRate = Math.max(0.25, Math.min(4, Number(message.speed || 1)));
        break;
      case "pip":
        if (media.tagName.toLowerCase() !== "video") {
          return { ok: false, message: "只有视频元素支持画中画" };
        }
        if (document.pictureInPictureEnabled === false) {
          return { ok: false, message: "当前页面或浏览器不允许画中画" };
        }
        if (document.pictureInPictureElement) {
          await document.exitPictureInPicture();
        } else if (media.requestPictureInPicture) {
          if (media.readyState < 2) {
            await media.play().catch(() => undefined);
          }
          await media.requestPictureInPicture();
        } else {
          return { ok: false, message: "当前视频不支持画中画" };
        }
        break;
      case "loop":
        media.loop = Boolean(message.action);
        break;
      case "muted":
        media.muted = Boolean(message.action);
        break;
      case "setVolume":
        media.volume = Math.max(0, Math.min(1, Number(message.volume ?? media.volume)));
        break;
      case "setTime":
        if (Number.isFinite(media.duration) && media.duration > 0) {
          media.currentTime = Math.max(0, Math.min(media.duration, Number(message.time ?? media.currentTime)));
        }
        break;
      case "screenshot": {
        const canvas = document.createElement("canvas");
        canvas.width = media.videoWidth || Math.max(1, Math.round(media.clientWidth));
        canvas.height = media.videoHeight || Math.max(1, Math.round(media.clientHeight));
        const context = canvas.getContext("2d");
        context?.drawImage(media, 0, 0, canvas.width, canvas.height);
        const link = document.createElement("a");
        link.href = canvas.toDataURL("image/png");
        link.download = `${document.title || "video"}-${Date.now()}.png`;
        link.click();
        break;
      }
      default:
        return { ok: false, message: "不支持的媒体指令" };
    }

    return { ok: true, state: buildMediaState(index) };
  }

  function normalizeDropTargetSettings(settings = {}) {
    const position = String(settings.dropTargetPosition || settings.position || "right-bottom");
    return {
      enabled: settings.dropTargetEnabled !== false && settings.enabled !== false,
      position: /^(left|center|right)-(top|bottom)$/i.test(position) ? position.toLowerCase() : "right-bottom",
      width: Math.max(96, Math.min(360, Number(settings.dropTargetWidth || settings.width || 188))),
      height: Math.max(48, Math.min(220, Number(settings.dropTargetHeight || settings.height || 86)))
    };
  }

  function dragDataHasUrl(dataTransfer) {
    const types = [...(dataTransfer?.types || [])].map((type) => String(type).toLowerCase());
    return types.includes("text/uri-list") || types.includes("text/plain") || types.includes("text/x-moz-url");
  }

  function urlFromDragData(dataTransfer) {
    const candidates = [
      dataTransfer?.getData("text/uri-list"),
      dataTransfer?.getData("text/x-moz-url"),
      dataTransfer?.getData("text/plain")
    ];

    for (const candidate of candidates) {
      const line = String(candidate || "")
        .split(/\r?\n/)
        .map((item) => item.trim())
        .find((item) => /^https?:\/\//i.test(item));
      if (line) {
        return line;
      }
    }

    return "";
  }

  function ensureDropTarget() {
    if (!isHtmlDocument() || !document.documentElement) return null;
    if (dropTargetHost) {
      if (dropTargetHost.isConnected === false) document.documentElement.appendChild(dropTargetHost);
      return dropTargetHost;
    }

    dropTargetHost = document.createElement("div");
    dropTargetHost.id = "nxToolsDropTarget";
    dropTargetHost.setAttribute("aria-hidden", "true");
    Object.assign(dropTargetHost.style, {
      display: "none",
      left: "0",
      position: "fixed",
      top: "0",
      zIndex: "2147483646"
    });

    const root = dropTargetHost.attachShadow({ mode: "open" });
    const dropSheet = new CSSStyleSheet();
    dropSheet.replaceSync(NxToolsShadowStyles.dropTarget);
    root.adoptedStyleSheets = [dropSheet];
    root.innerHTML = `
      <div class="target">
        <span class="icon"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M19 9h-4V3H9v6H5l7 7 7-7zM5 18v2h14v-2H5z"/></svg></span>
        <strong>拖到这里下载</strong>
        <small>发送到 NxTools 队列</small>
      </div>
    `;

    document.documentElement.appendChild(dropTargetHost);
    return dropTargetHost;
  }

  function computeDropTargetRect() {
    const gap = 18;
    const width = dropTargetSettings.width;
    const height = dropTargetSettings.height;
    const [xPos, yPos] = dropTargetSettings.position.split("-");
    const left = xPos === "left"
      ? gap
      : xPos === "center"
        ? Math.max(gap, (innerWidth - width) / 2)
        : Math.max(gap, innerWidth - width - gap);
    const top = yPos === "top"
      ? gap
      : Math.max(gap, innerHeight - height - gap);

    return {
      left,
      top,
      right: left + width,
      bottom: top + height,
      width,
      height
    };
  }

  function pointInRect(event, rect) {
    return rect &&
      event.clientX >= rect.left &&
      event.clientX <= rect.right &&
      event.clientY >= rect.top &&
      event.clientY <= rect.bottom;
  }

  function showDropTarget(event) {
    if (!dropTargetSettings.enabled || !dragDataHasUrl(event.dataTransfer)) {
      return false;
    }

    clearTimeout(dropTargetHideTimer);
    dropTargetHideTimer = 0;

    const host = ensureDropTarget();
    if (!host) {
      return false;
    }

    const nextRect = computeDropTargetRect();
    const shouldUpdateLayout = !dropTargetVisible ||
      !dropTargetRect ||
      dropTargetRect.left !== nextRect.left ||
      dropTargetRect.top !== nextRect.top ||
      dropTargetRect.width !== nextRect.width ||
      dropTargetRect.height !== nextRect.height;

    dropTargetRect = nextRect;
    if (shouldUpdateLayout) {
      Object.assign(host.style, {
        display: "block",
        left: `${dropTargetRect.left}px`,
        top: `${dropTargetRect.top}px`,
        width: `${dropTargetRect.width}px`,
        height: `${dropTargetRect.height}px`
      });
    } else if (host.style.display !== "block") {
      host.style.display = "block";
    }
    dropTargetVisible = true;
    return true;
  }

  function hideDropTargetNow() {
    clearTimeout(dropTargetHideTimer);
    dropTargetHideTimer = 0;
    if (!dropTargetVisible || !dropTargetHost) {
      return;
    }
    dropTargetHost.style.display = "none";
    dropTargetHost.classList.remove("inside");
    dropTargetVisible = false;
    dropTargetRect = null;
  }

  function hideDropTargetSoon(delayMs = 180) {
    clearTimeout(dropTargetHideTimer);
    dropTargetHideTimer = setTimeout(hideDropTargetNow, delayMs);
  }

  function handleDragLeave(event) {
    if (!dropTargetVisible || event.relatedTarget) return;
    hideDropTargetSoon();
  }

  function handleDragOver(event) {
    if (!event.isTrusted) return;
    if (!showDropTarget(event)) {
      return;
    }

    const inside = pointInRect(event, dropTargetRect);
    dropTargetHost?.classList.toggle("inside", inside);
    if (inside) {
      event.preventDefault();
      event.stopPropagation();
      if (event.dataTransfer) {
        event.dataTransfer.dropEffect = "copy";
      }
    }
  }

  function handleDrop(event) {
    if (!event.isTrusted) return;
    if (!dropTargetVisible || !pointInRect(event, dropTargetRect)) {
      hideDropTargetSoon();
      return;
    }

    const url = urlFromDragData(event.dataTransfer);
    hideDropTargetNow();
    if (!url) return;
    event.preventDefault();
    event.stopPropagation();

    safeRuntimeSendMessage({
      type: "drop_target_download",
      url,
      href: location.href,
      filename: document.title
    });
  }

  function closestDownloadAnchor(target) {
    for (let node = target; node && node !== document; node = node.parentElement) {
      if (node instanceof HTMLAnchorElement && node.href) {
        return node;
      }
    }

    return null;
  }

  function shouldInterceptDirectDownload(anchor, url) {
    if (!interceptDownloadsEnabled || isCurrentSiteDisabled() ||
        !(anchor instanceof HTMLAnchorElement) ||
        anchor.getAttribute("data-nxtools-pass-through") === "1" ||
        !/^https?:\/\//i.test(String(url || ""))) {
      return false;
    }
    if (anchor.hasAttribute("download")) return true;
    if (isLikelyWebBrowseRoute(url, anchor)) return false;
    return DIRECT_DOWNLOAD_EXTENSIONS.has(extensionOf(url));
  }

  function replayBrowserDownload(anchor) {
    try {
      anchor.setAttribute("data-nxtools-pass-through", "1");
      setTimeout(() => {
        try {
          anchor.removeAttribute("data-nxtools-pass-through");
        } catch {
          // Ignore cleanup failures on detached nodes.
        }
      }, 1500);
      anchor.click();
    } catch {
      try {
        location.href = anchor.href;
      } catch {
        // Nothing else to do.
      }
    }
  }

  function handleDirectDownloadClick(event) {
    if (!event.isTrusted || event.defaultPrevented || event.button !== 0 ||
        event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const anchor = closestDownloadAnchor(event.target);
    if (!anchor) return;
    let absoluteUrl = "";
    try { absoluteUrl = new URL(anchor.href || anchor.getAttribute("href") || "", location.href).toString(); } catch { return; }
    if (!shouldInterceptDirectDownload(anchor, absoluteUrl)) return;
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation?.();
    safeRuntimeSendMessage({
      type: "content_direct_download_request",
      url: absoluteUrl,
      href: location.href,
      filename: anchor.getAttribute("download") || filenameFromUrl(absoluteUrl) || anchor.getAttribute("title") || anchor.textContent
    }, (result, lastError) => {
      if (!lastError && result?.ok !== false) return;
      replayBrowserDownload(anchor);
    });
  }

  const isExtensionOverlayNode = (node) =>
    node === overlayHost || node === dropTargetHost || node?.id === "nxToolsMediaDownload" || node?.id === "nxToolsDropTarget" || Boolean(node?.closest?.("#nxToolsMediaDownload, #nxToolsDropTarget"));
  function flushPendingMutationNodes() {
    mutationFlushTimer = 0;
    if (isCurrentSiteDisabled() || (!captureResourcesEnabled && !overlayEnabled)) { pendingMutationNodes.clear(); return; }
    const batch = [...pendingMutationNodes].slice(0, 64);
    pendingMutationNodes.clear();
    let sawMedia = false;
    for (const node of batch) {
      if (node.isConnected === false) continue;
      if (node.matches?.(MEDIA_SELECTOR)) { scanElement(node); sawMedia = true; }
      node.querySelectorAll?.(MEDIA_SELECTOR).forEach((child) => { scanElement(child); sawMedia = true; });
    }
    if (sawMedia || hasPotentialOverlayMedia()) scheduleOverlayUpdate();
  }
  const observer = new MutationObserver((mutations) => {
    if (isCurrentSiteDisabled() || (!captureResourcesEnabled && !overlayEnabled)) return;
    let sawDirectMedia = false;
    for (const mutation of mutations) {
      if (mutation.type === "attributes" && mutation.target instanceof Element) {
        if (isExtensionOverlayNode(mutation.target)) continue;
        const tag = mutation.target.tagName.toLowerCase();
        if (tag === "audio" || tag === "video" || tag === "source" || tag === "track" || tag === "img" || tag === "a") {
          scanElement(mutation.target);
          if (tag === "audio" || tag === "video" || tag === "source") sawDirectMedia = true;
        }
        continue;
      }
      for (const node of mutation.addedNodes || []) {
        if (!(node instanceof Element) || isExtensionOverlayNode(node)) continue;
        if (node.matches?.(MEDIA_SELECTOR)) { scanElement(node); sawDirectMedia = true; continue; }
        if (pendingMutationNodes.size < 128) pendingMutationNodes.add(node);
      }
      for (const node of mutation.removedNodes || []) {
        if (!(node instanceof Element) || isExtensionOverlayNode(node)) continue;
        const removedUrls = removedMediaElementUrls(node);
        if (!removedUrls) continue;
        sawDirectMedia = true;
        for (const rawUrl of removedUrls) {
          try { mediaCandidates.delete(mediaCandidateKey(new URL(rawUrl, location.href).toString())); } catch {}
        }
      }
    }
    if (sawDirectMedia) scheduleOverlayUpdate();
    if (pendingMutationNodes.size > 0 && !mutationFlushTimer) mutationFlushTimer = setTimeout(flushPendingMutationNodes, 200);
  });

  document.addEventListener("loadedmetadata", (event) => {
    if (event.target instanceof Element) scanElement(event.target);
    scheduleOverlayUpdate();
  }, true);

  window.addEventListener("nxtools-media-candidate", (event) => {
    if (isCurrentSiteDisabled()) return;
    const detail = event.detail || {};
    sendResource(detail.url, null, {
      mime: detail.mime || "", ext: detail.ext || extensionOf(detail.url || ""),
      size: Number(detail.size || 0), width: Number(detail.width || 0), height: Number(detail.height || 0),
      duration: Number(detail.duration || 0), poster: detail.poster || "", elementKind: detail.elementKind || "",
      sourceUrl: detail.sourceUrl || "", sourceMime: detail.sourceMime || "", sourceSize: Number(detail.sourceSize || 0),
      filename: detail.filename || "", capturedAt: Number(detail.capturedAt || Date.now()), source: detail.source || "page-hook"
    });
  }, true);

  window.addEventListener("nxtools-blob-download-request", (event) => {
    if (isCurrentSiteDisabled()) return;
    const detail = event.detail || {};
    if (!String(detail.url || "").startsWith("blob:")) return;
    safeRuntimeSendMessage({
      type: "content_blob_download_request",
      payload: {
        url: detail.url, href: detail.href || location.href, filename: detail.filename || document.title || "",
        mime: detail.mime || "", ext: detail.ext || extensionOf(detail.url || ""),
        size: Number(detail.size || 0), width: Number(detail.width || 0), height: Number(detail.height || 0),
        sourceUrl: detail.sourceUrl || "", sourceMime: detail.sourceMime || "", sourceSize: Number(detail.sourceSize || 0),
        capturedAt: Number(detail.capturedAt || Date.now()), source: detail.source || "blob-download-click"
      }
    }, (result, lastError) => {
      if (NxToolsBlobTransferPolicy.handoffAccepted(result, lastError)) return;
      void downloadBlobInPage(detail.url, detail.filename || document.title || "");
    });
  }, true);

  document.addEventListener("play", scheduleOverlayUpdate, true);
  document.addEventListener("pause", scheduleOverlayUpdate, true);
  document.addEventListener("yt-navigate-start", () => resetMediaCandidatesForNavigation("youtube-navigate-start"), true);
  document.addEventListener("yt-navigate-finish", () => {
    resetMediaCandidatesForNavigation("youtube-navigate-finish");
    setTimeout(() => {
      ensurePageContext();
      scanPage();
    }, 250);
  }, true);
  document.addEventListener("dragenter", handleDragOver, true);
  document.addEventListener("dragover", handleDragOver, true);
  document.addEventListener("dragleave", handleDragLeave, true);
  document.addEventListener("drop", handleDrop, true);
  document.addEventListener("dragend", hideDropTargetNow, true);
  document.addEventListener("click", handleDirectDownloadClick, true);
  document.addEventListener("pointerdown", handleBypassPointerDown, true);
  document.addEventListener("pointerdown", handleOverlayOutsidePointer, true);
  document.addEventListener("pointermove", wakeOverlay, { passive: true });
  document.addEventListener("fullscreenchange", scheduleOverlayUpdate, { passive: true });
  document.addEventListener("webkitfullscreenchange", scheduleOverlayUpdate, { passive: true });
  document.addEventListener("keydown", handleOverlayKeydown, true);
  addEventListener("blur", (event) => { if (event.target === window) closeOverlayPanel(false); });
  addEventListener("resize", handleOverlayViewportChange, { passive: true });
  addEventListener("popstate", () => resetMediaCandidatesForNavigation("popstate"), { passive: true });
  addEventListener("hashchange", () => resetMediaCandidatesForNavigation("hashchange"), { passive: true });
  addEventListener("scroll", handleOverlayViewportChange, { passive: true });
  document.addEventListener("scroll", handleOverlayViewportChange, true);
  visualViewport?.addEventListener("resize", handleOverlayViewportChange, { passive: true });
  visualViewport?.addEventListener("scroll", handleOverlayViewportChange, { passive: true });

  if (typeof PerformanceObserver !== "undefined") {
    try {
      const performanceObserver = new PerformanceObserver((list) => {
        if (isCurrentSiteDisabled() || (!captureResourcesEnabled && !overlayEnabled)) {
          return;
        }
        for (const entry of list.getEntries()) {
          const url = entry.name || "";
          if (isInterestingUrl(url)) {
            sendResource(url, null, {
              size: Math.max(0, Math.round(entry.transferSize || entry.encodedBodySize || 0)),
              source: `performance:${entry.initiatorType || "resource"}`,
              capturedAt: performanceEntryCapturedAt(entry)
            });
          }
        }
      });
      performanceObserver.observe({ type: "resource", buffered: true });
    } catch {
      // Some pages disallow resource performance observation.
    }
  }

  chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
    if (message?.type === "media_overlay_set_enabled") {
      overlayEnabled = message.enabled !== false;
      scheduleOverlayUpdate();
      sendResponse({ ok: true });
      return true;
    }

    if (message?.type === "background_page_navigated") {
      resetMediaCandidatesForNavigation("background-history-state", false, true);
      sendResponse({ ok: true });
      return true;
    }

    if (message?.type === "background_media_captured") {
      if (!isCurrentSiteDisabled() && message.payload?.url) {
        ensurePageContext();
        trackMediaCandidate(message.payload.url, {
          ...message.payload,
          pageKey: currentPageKey(),
          source: "webRequest-response"
        });
        scheduleOverlayUpdate();
      }
      sendResponse({ ok: true });
      return true;
    }

    if (message?.type === "content_scan_now") {
      whenSettingsHydrated(() => {
        scanPage(true);
        sendResponse({ ok: true, count: detectedCount, pageThumbnail: pageThumbnailUrl() });
      });
      return true;
    }

    if (message?.type === "content_read_blob") {
      void readBlobInPage(message.url, message.filename).then(sendResponse, (error) => {
        sendResponse({
          ok: false,
          message: error instanceof Error ? error.message : "Blob 读取失败"
        });
      });
      return true;
    }

    if (message?.type === "content_download_blob") {
      void downloadBlobInPage(message.url, message.filename).then(sendResponse, (error) => {
        sendResponse({
          ok: false,
          message: error instanceof Error ? error.message : "Blob 下载失败"
        });
      });
      return true;
    }

    if (message?.type === "content_inspect_media_resource") {
      void NxToolsContent.mediaInspection.inspectMediaResource(message.url, {
        pageKey: message.pageKey,
        mime: message.mime,
        includeCredentials: message.includeCredentials === true
      }).then(sendResponse, () => sendResponse({
        ok: false,
        inspection: { state: "failed", kind: "unknown", requiresMerge: false, encrypted: false, live: false, message: "当前页面无法检查此资源", reason: "unavailable" },
        message: "当前页面无法检查此资源"
      }));
      return true;
    }

    if (message?.Message) {
      void handleMediaCommand(message).then(sendResponse, (error) => {
        sendResponse({
          ok: false,
          message: error instanceof Error ? error.message : "媒体操作失败"
        });
      });
      return true;
    }

    if (message?.type === "content_blob_info") {
      void blobInfoFromPage(message.url).then((result) => {
        sendResponse({
          ...result,
          filename: message.filename || filenameFromUrl(message.url) || `blob-${Date.now()}`
        });
      }, (error) => {
        sendResponse({
          ok: false,
          message: error instanceof Error ? error.message : "Blob 信息读取失败"
        });
      });
      return true;
    }

    if (message?.type === "content_upload_blob") {
      void uploadBlobFromPage(message.url, message.uploadUrl, message.expectedSize, message.chunkBytes)
        .then(sendResponse, (error) => {
          sendResponse({
            ok: false,
            message: error instanceof Error ? error.message : "Blob 上传失败"
          });
        });
      return true;
    }

    return false;
  });

  chrome.storage.local.get({
    interceptDownloads: true, bypassShortcut: "alt", captureResources: true, captureExcludedSites: "",
    mediaOverlayEnabled: true, mediaOverlayHideInFullscreen: true, mediaOverlayScale: 100,
    dropTargetEnabled: true, dropTargetPosition: "right-bottom", dropTargetWidth: 188, dropTargetHeight: 86,
    [STORAGE_DISABLED_SITES_KEY]: []
  }, (settings) => {
    interceptDownloadsEnabled = settings.interceptDownloads !== false;
    bypassShortcut = String(settings.bypassShortcut || "alt").toLowerCase();
    captureResourcesEnabled = settings.captureResources !== false;
    overlayEnabled = settings.mediaOverlayEnabled !== false;
    mediaOverlayHideInFullscreen = settings.mediaOverlayHideInFullscreen !== false;
    mediaOverlayScale = normalizeMediaOverlayScale(settings.mediaOverlayScale);
    dropTargetSettings = normalizeDropTargetSettings(settings);
    updateDisabledSites(settings[STORAGE_DISABLED_SITES_KEY]);
    updateExcludedSites(settings.captureExcludedSites);
    const blocked = applySitePolicy();
    settingsHydrated = true;
    while (settingsReadyWaiters.length) settingsReadyWaiters.shift()();
    if (blocked) return;
    if (captureResourcesEnabled || overlayEnabled) { sent.clear(); scanPage(false); }
    scheduleOverlayUpdate();
  });

  chrome.storage.onChanged.addListener((changes, areaName) => {
    if (areaName !== "local") return;
    if (changes[STORAGE_DISABLED_SITES_KEY] || changes.captureExcludedSites) {
      if (changes[STORAGE_DISABLED_SITES_KEY]) updateDisabledSites(changes[STORAGE_DISABLED_SITES_KEY].newValue);
      if (changes.captureExcludedSites) updateExcludedSites(changes.captureExcludedSites.newValue);
      if (!applySitePolicy()) { if (captureResourcesEnabled || overlayEnabled) { sent.clear(); scanPage(false); } scheduleOverlayUpdate(); }
    }
    if (changes.mediaOverlayEnabled) { overlayEnabled = changes.mediaOverlayEnabled.newValue !== false; if (overlayEnabled) overlayDismissed = false; scheduleOverlayUpdate(); }
    if (changes.mediaOverlayHideInFullscreen) { mediaOverlayHideInFullscreen = changes.mediaOverlayHideInFullscreen.newValue !== false; scheduleOverlayUpdate(); }
    if (changes.mediaOverlayScale) { mediaOverlayScale = normalizeMediaOverlayScale(changes.mediaOverlayScale.newValue); scheduleOverlayUpdate(); }
    if (changes.bypassShortcut) bypassShortcut = String(changes.bypassShortcut.newValue || "alt").toLowerCase();
    if (changes.interceptDownloads) interceptDownloadsEnabled = changes.interceptDownloads.newValue !== false;
    if (changes.captureResources) { captureResourcesEnabled = changes.captureResources.newValue !== false; if (captureResourcesEnabled && !isCurrentSiteDisabled()) { sent.clear(); scanPage(true); } }

    if (changes.dropTargetEnabled || changes.dropTargetPosition || changes.dropTargetWidth || changes.dropTargetHeight) {
      dropTargetSettings = normalizeDropTargetSettings({
        ...dropTargetSettings,
        dropTargetEnabled: changes.dropTargetEnabled?.newValue ?? dropTargetSettings.enabled,
        dropTargetPosition: changes.dropTargetPosition?.newValue ?? dropTargetSettings.position,
        dropTargetWidth: changes.dropTargetWidth?.newValue ?? dropTargetSettings.width,
        dropTargetHeight: changes.dropTargetHeight?.newValue ?? dropTargetSettings.height
      });
      if (!dropTargetSettings.enabled && dropTargetHost) {
        dropTargetHost.style.display = "none";
        dropTargetVisible = false;
      }
    }
  });

  installPageHook();
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", installPageHook, { once: true });
  }
  ensurePageContext();
  observer.observe(document.documentElement || document, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["src", "href", "srcset", "type", "controls", "autoplay", "loop", "role"]
  });
})();
