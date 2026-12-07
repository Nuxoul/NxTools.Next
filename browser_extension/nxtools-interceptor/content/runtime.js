"use strict";

// Disconnect-safe runtime messaging to the background worker.
// Isolated-world content module: registered once on the extension-private
// NxToolsContent namespace (re-injection is a no-op). Holds no shared mutable
// page state; content-script.js owns all overlay/drop/capture state.
(function installNxToolsContentRuntime(content) {
  if (content.runtime) {
    return;
  }

  function runtimeLastError() {
    try {
      return chrome.runtime.lastError || null;
    } catch {
      return { message: "Extension context invalidated." };
    }
  }

  function safeRuntimeSendMessage(message, callback) {
    try {
      if (!globalThis.chrome?.runtime?.id || typeof chrome.runtime.sendMessage !== "function") {
        callback?.(undefined, { message: "Extension context invalidated." });
        return false;
      }

      chrome.runtime.sendMessage(message, (result) => {
        callback?.(result, runtimeLastError());
      });
      return true;
    } catch (error) {
      callback?.(undefined, {
        message: error instanceof Error ? error.message : "Extension message failed."
      });
      return false;
    }
  }

  function runtimeMessage(message) {
    return new Promise((resolve) => {
      safeRuntimeSendMessage(message, (result, lastError) => {
        resolve({ result, lastError });
      });
    });
  }

  function normalizeMediaOverlayScale(value) {
    const scale = Number(value);
    return scale === 80 || scale === 120 ? scale : 100;
  }

  function isDocumentFullscreen(doc) {
    return Boolean(doc?.fullscreenElement || doc?.webkitFullscreenElement);
  }

  function matchesBypassShortcut(event, shortcut) {
    if (shortcut === "alt") return Boolean(event.altKey && !event.ctrlKey && !event.metaKey);
    if (shortcut === "ctrl+alt") return Boolean(event.ctrlKey && event.altKey);
    if (shortcut === "shift+alt") return Boolean(event.shiftKey && event.altKey);
    return false;
  }

  const THUMBNAIL_TRACK_PATTERN = /(?:^|[\s._/-])(?:storyboard|sprites?|thumb(?:nail)?s?|thumbs|preview[-_]?thumbs?|bif)(?:[\s._/-]|$)/i;

  function isThumbnailSubtitleHint(url, label = "") {
    let pathText = String(url || "");
    try {
      pathText = new URL(pathText, location.href).pathname;
    } catch {
      // Fall back to raw text.
    }
    return THUMBNAIL_TRACK_PATTERN.test(pathText) || THUMBNAIL_TRACK_PATTERN.test(String(label || ""));
  }

  function subtitleMimeForExtension(ext) {
    switch (String(ext || "").toLowerCase()) {
      case "srt":
        return "application/x-subrip";
      case "ass":
        return "text/x-ass";
      case "ssa":
        return "text/x-ssa";
      case "ttml":
        return "application/ttml+xml";
      default:
        return "text/vtt";
    }
  }

  function inspectTrackElement(element) {
    if (!element || element.tagName?.toLowerCase?.() !== "track") {
      return null;
    }
    const constants = content.constants || {};
    const excludedKinds = constants.EXCLUDED_TRACK_KINDS || new Set(["metadata", "chapters"]);
    const subtitleExts = constants.SUBTITLE_EXTENSIONS || new Set(["ass", "srt", "ssa", "ttml", "vtt"]);
    const kind = String(element.getAttribute?.("kind") || element.kind || "").trim().toLowerCase();
    if (excludedKinds.has(kind)) {
      return null;
    }
    const src = String(element.getAttribute?.("src") || element.src || "").trim();
    if (!src) {
      return null;
    }
    const label = String(element.getAttribute?.("label") || element.label || "").trim();
    const srclang = String(element.getAttribute?.("srclang") || element.srclang || "").trim();
    if (isThumbnailSubtitleHint(src, label)) {
      return null;
    }
    let ext = "";
    try {
      const name = new URL(src, location.href).pathname.split("/").pop() || "";
      const dot = name.lastIndexOf(".");
      const candidate = dot >= 0 ? name.slice(dot + 1).toLowerCase() : "";
      if (subtitleExts.has(candidate)) {
        ext = candidate;
      }
    } catch {
      ext = "";
    }
    const resolvedExt = ext || "vtt";
    const mime = subtitleMimeForExtension(resolvedExt);
    let urlName = "";
    try {
      urlName = decodeURIComponent(new URL(src, location.href).pathname.split("/").pop() || "");
    } catch {
      urlName = "";
    }
    const stemHint = [label, srclang].filter(Boolean).join("-");
    const filename = ext && urlName
      ? urlName
      : (stemHint ? `${stemHint}.${resolvedExt}` : (urlName ? `${urlName}.${resolvedExt}` : `subtitle.${resolvedExt}`));
    return {
      url: src,
      mime,
      ext: resolvedExt,
      filename,
      elementKind: "subtitle",
      source: "content-track",
      trackKind: kind || "subtitles",
      trackLang: srclang,
      trackLabel: label
    };
  }

  const WEB_BROWSE_ROUTE_PATTERN = /\/(?:-\/)?(?:blob|tree|src|edit|blame|commits?|raw-view|wiki|issues|pull|pulls|merge_requests|compare|releases\/tag)\//i;

  function isLikelyWebBrowseRoute(url, anchor = null) {
    let parsed;
    try {
      parsed = new URL(String(url || ""), location.href);
    } catch {
      return false;
    }
    if (parsed.hash) {
      try {
        const current = new URL(location.href);
        if (parsed.origin === current.origin &&
            parsed.pathname === current.pathname &&
            parsed.search === current.search) {
          return true;
        }
      } catch {
        // Ignore invalid location.href in synthetic test realms.
      }
    }
    if (WEB_BROWSE_ROUTE_PATTERN.test(parsed.pathname)) {
      return true;
    }
    if (anchor && (anchor.hasAttribute?.("data-pjax") || anchor.hasAttribute?.("data-turbo-frame"))) {
      return true;
    }
    return false;
  }

  function sanitizeExcludedSiteToken(token) {
    const raw = String(token || "").trim().toLowerCase();
    if (!raw) return "";
    if (raw.includes("*")) {
      const stripped = raw.replace(/^[a-z][a-z0-9+.-]*:\/\//i, "").split(/[/?#]/)[0].replace(/:\d+$/, "");
      if (!stripped || !/^[a-z0-9.*-]+$/.test(stripped) || !/[a-z0-9]/.test(stripped)) {
        return "";
      }
      return stripped;
    }
    try {
      return new URL(raw.includes("://") ? raw : `https://${raw}`).hostname.toLowerCase();
    } catch {
      return "";
    }
  }

  function parseExcludedSites(value) {
    const list = Array.isArray(value)
      ? value
      : String(value || "").split(/[\r\n,;]+/);
    return [...new Set(list.map(sanitizeExcludedSiteToken).filter(Boolean))];
  }

  function matchesExcludedSiteHost(pattern, host) {
    if (!pattern || !host) return false;
    if (!pattern.includes("*")) return pattern === host;
    if (pattern.startsWith("*.") && !pattern.slice(2).includes("*")) {
      const suffix = pattern.slice(1);
      return host.length > suffix.length && host.endsWith(suffix);
    }
    const regexText = "^" + pattern.replace(/[.+?^${}()|[\]\\]/g, "\\$&").replace(/\*/g, "[^/]*") + "$";
    try {
      return new RegExp(regexText).test(host);
    } catch {
      return false;
    }
  }

  function isSiteBlockedByPolicy(hostname, disabledSet, excludedPatterns) {
    const host = String(hostname || "").trim().toLowerCase();
    if (!host) return false;
    if (disabledSet && disabledSet.has(host)) return true;
    for (const pattern of excludedPatterns || []) {
      if (matchesExcludedSiteHost(pattern, host)) return true;
    }
    return false;
  }

  function syncPageHookSiteBlocked(blocked) {
    try {
      const root = document?.documentElement;
      if (root?.setAttribute) {
        if (blocked) root.setAttribute("data-nxtools-site-disabled", "1");
        else root.removeAttribute?.("data-nxtools-site-disabled");
      }
      if (typeof window?.dispatchEvent === "function" && typeof CustomEvent === "function") {
        window.dispatchEvent(new CustomEvent("nxtools-site-policy", { detail: { blocked: Boolean(blocked) } }));
      }
    } catch {
      // Best-effort sync across isolated/main worlds.
    }
  }

  function removedMediaElementUrls(node) {
    if (!node || typeof node !== "object") return null;
    const tag = String(node.tagName || "").toLowerCase();
    const elements = [];
    if (tag === "video" || tag === "audio") {
      elements.push(node);
    } else if (typeof node.querySelectorAll === "function") {
      elements.push(...node.querySelectorAll("video, audio"));
    }
    if (elements.length === 0) return null;
    const urls = [];
    for (const element of elements) {
      const direct = element.currentSrc || element.getAttribute?.("src") || "";
      if (direct) urls.push(direct);
      if (typeof element.querySelectorAll === "function") {
        for (const source of element.querySelectorAll("source[src]")) {
          const src = source.getAttribute?.("src") || "";
          if (src) urls.push(src);
        }
      }
    }
    return urls;
  }

  content.runtime = Object.freeze({
    runtimeLastError,
    safeRuntimeSendMessage,
    runtimeMessage,
    normalizeMediaOverlayScale,
    isDocumentFullscreen,
    matchesBypassShortcut,
    isThumbnailSubtitleHint,
    inspectTrackElement,
    isLikelyWebBrowseRoute,
    parseExcludedSites,
    matchesExcludedSiteHost,
    isSiteBlockedByPolicy,
    syncPageHookSiteBlocked,
    removedMediaElementUrls
  });
})(globalThis.NxToolsContent || (globalThis.NxToolsContent = {}));
