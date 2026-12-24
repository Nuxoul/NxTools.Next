"use strict";

// Ranking and display text for the page media resource chooser.
// Isolated-world content module: registered once on the extension-private
// NxToolsContent namespace (re-injection is a no-op). Holds no shared mutable
// page state; content-script.js owns all overlay/drop/capture state.
(function installNxToolsContentChoices(content) {
  if (content.choices) {
    return;
  }

  const { runtimeMessage } = content.runtime;
  const { filenameFromUrl, mediaDimensions, currentPageKey, candidateMediaInfo, formatBytes, isOverlayMediaResourceUrl, isUsableGoogleVideoUrl } = content.media;

  function normalizeChoiceKey(url) {
    try {
      const parsed = new URL(url, location.href);
      parsed.hash = "";
      return parsed.toString();
    } catch {
      return String(url || "").split("#", 1)[0];
    }
  }

  function rankResourceChoice(candidate) {
    const info = candidateMediaInfo(candidate);
    const kindScore = info.kind === "video" || info.kind === "streaming"
      ? 2_000_000_000
      : info.kind === "audio"
        ? 1_000_000_000
        : info.kind === "subtitle"
          ? 500_000_000
          : 0;
    const completeScore = info.progressive ? 200_000_000 : 0;
    const heightScore = Math.min(info.height || 0, 4320) * 100_000;
    const sizeScore = Math.min(info.size || 0, 80_000_000) / 10;
    const timeScore = Number(candidate?.capturedAt || 0) / 100000;
    return kindScore + completeScore + heightScore + sizeScore + timeScore;
  }

  function selectOverlayChoices(ranked) {
    const subtitles = ranked.filter((candidate) => candidateMediaInfo(candidate).kind === "subtitle");
    const audioChoices = ranked.filter((candidate) => candidateMediaInfo(candidate).kind === "audio");
    const otherChoices = ranked.filter((candidate) => {
      const kind = candidateMediaInfo(candidate).kind;
      return kind !== "audio" && kind !== "subtitle";
    });
    const reservedAudio = Math.min(audioChoices.length, 6);
    const pickedOther = otherChoices.slice(0, Math.max(0, 16 - reservedAudio));
    const pickedAudio = audioChoices.slice(0, 16 - pickedOther.length);
    return [...pickedOther, ...pickedAudio, ...subtitles.slice(0, 8)];
  }

  function rankAndSelectOverlayChoices(combined) {
    const seen = new Set();
    const ranked = combined
      .filter((candidate) => !String(candidate.url || "").startsWith("blob:") || candidate.sourceUrl)
      .filter((candidate) => {
        const idKey = candidate.resourceId ? `id:${candidate.resourceId}` : "";
        const urlKey = normalizeChoiceKey(candidate.url);
        const normalizedUrlKey = urlKey ? `url:${urlKey}` : "";
        if ((!idKey && !normalizedUrlKey) || (idKey && seen.has(idKey)) || (normalizedUrlKey && seen.has(normalizedUrlKey))) return false;
        if (idKey) seen.add(idKey);
        if (normalizedUrlKey) seen.add(normalizedUrlKey);
        return true;
      })
      .sort((left, right) => rankResourceChoice(right) - rankResourceChoice(left));
    return selectOverlayChoices(ranked);
  }

  function localOverlaySubtitleCandidates(candidates, cutoff, pageKey) {
    return [...candidates]
      .filter((candidate) =>
        candidate?.elementKind === "subtitle" &&
        Number(candidate.capturedAt || 0) >= cutoff &&
        (!candidate.pageKey || candidate.pageKey === pageKey) &&
        /^https?:/i.test(String(candidate.url || "")))
      .sort((left, right) => Number(right.capturedAt || 0) - Number(left.capturedAt || 0))
      .slice(0, 16);
  }

  function localOverlayMediaCandidates(candidates, cutoff, pageKey) {
    return [...candidates]
      .filter((candidate) =>
        !globalThis.NxToolsCapturePolicy.discoveryCandidateReason(candidate) &&
        Number(candidate.capturedAt || 0) >= cutoff &&
        (!candidate.pageKey || candidate.pageKey === pageKey) &&
        isOverlayMediaResourceUrl(candidate.url, candidate) &&
        isUsableGoogleVideoUrl(candidate.url))
      .sort((left, right) => Number(right.capturedAt || 0) - Number(left.capturedAt || 0))
      .slice(0, 80);
  }

  function formatCompactQuality(height) {
    const value = Number(height || 0);
    if (!Number.isFinite(value) || value < 144) return "";
    if (value >= 2160) return "4K";
    if (value >= 1440) return "2K";
    return `${Math.round(value)}P`;
  }

  function compactQualityBadge(selected, candidates = []) {
    if (selected?.kind === "audio") return "";
    const intrinsicHeight = Number(selected?.media?.videoHeight || 0);
    if (intrinsicHeight >= 144) return formatCompactQuality(intrinsicHeight);
    let bestHeight = 0;
    for (const candidate of candidates) {
      const info = candidateMediaInfo(candidate);
      if (info.kind === "video" && info.height > bestHeight) bestHeight = info.height;
    }
    return formatCompactQuality(bestHeight);
  }

  function subtitleDisplayLabel(candidate, index = 0) {
    const label = String(candidate?.trackLabel || "").trim();
    const lang = String(candidate?.trackLang || "").trim();
    const joined = label && lang && label.toLowerCase() !== lang.toLowerCase()
      ? `${label} (${lang})`
      : (label || lang);
    return joined || resourceChoiceFileText(candidate, index) || `字幕 ${index + 1}`;
  }

  async function backgroundResourceChoiceCandidates(selected, localCandidates = []) {
    const pageKey = currentPageKey();
    const selectedDimensions = mediaDimensions(selected?.media);
    const response = await runtimeMessage({
      type: "content_get_resource_choices",
      href: location.href,
      pageKey,
      localCandidates: localCandidates.slice(0, 80).map(candidate => ({ url: candidate.url, mime: candidate.mime, mediaElement: candidate.mediaElement })),
      width: selectedDimensions.width,
      height: selectedDimensions.height,
      resolution: selectedDimensions.width > 0 && selectedDimensions.height > 0 ? `${selectedDimensions.width}x${selectedDimensions.height}` : "",
      requestedAt: Date.now()
    });
    if (currentPageKey() !== pageKey) return [];

    if (response.lastError || response.result?.ok === false || !Array.isArray(response.result?.choices)) {
      return localCandidates;
    }

    const excluded = new Set((response.result.excludedUrls || []).map(normalizeChoiceKey));
    return [...response.result.choices, ...localCandidates.filter(candidate => !excluded.has(normalizeChoiceKey(candidate.url)))];
  }

  function resourceChoiceLabel(candidate, index) {
    const info = candidateMediaInfo(candidate);
    if (info.kind === "subtitle") {
      const name = subtitleDisplayLabel(candidate, index);
      return candidate.label || `${name}${info.format ? ` · ${info.format}` : ""}`;
    }
    const kind = info.kind === "audio" ? "音频" : info.kind === "video" ? "视频" : "媒体";
    const quality = info.resolution || (info.height > 0 ? `${info.height}p` : info.width > 0 ? `${info.width}px` : `资源 ${index + 1}`);
    const format = info.format ? ` · ${info.format}` : "";
    const complete = info.progressive ? " · 音视频" : "";
    return candidate.label || `${quality} ${kind}${format}${complete}`;
  }

  function resourceChoiceMeta(candidate) {
    const info = candidateMediaInfo(candidate);
    const size = info.size > 0 ? formatBytes(info.size) : "";
    const itag = info.itag ? `itag ${info.itag}` : "";
    const fileName = candidate.filename && !/^videoplayback$/i.test(candidate.filename) ? candidate.filename : "";
    const parts = [];
    const pushUnique = (value) => {
      const text = String(value || "").trim();
      if (!text) {
        return;
      }

      const normalized = text.toLowerCase();
      if (parts.some((item) => {
        const existing = item.toLowerCase();
        return existing === normalized || existing.includes(normalized) || normalized.includes(existing);
      })) {
        return;
      }

      parts.push(text);
    };

    pushUnique(size);
    pushUnique(fileName);
    pushUnique(itag);
    String(candidate.meta || "")
      .split("·")
      .map((item) => item.trim())
      .forEach(pushUnique);
    pushUnique(info.progressive ? "可单文件播放" : info.kind === "video" ? "通常为仅视频轨" : "");
    return parts.join(" · ");
  }

  function resourceChoiceQuality(candidate, index) {
    const info = candidateMediaInfo(candidate);
    return info.resolution || (info.height > 0 ? `${info.height}p` : info.width > 0 ? `${info.width}px` : `资源 ${index + 1}`);
  }

  function resourceChoiceTypeText(candidate) {
    const info = candidateMediaInfo(candidate);
    const kind = info.kind === "audio" ? "音频" : info.kind === "video" ? "视频" : info.kind === "streaming" ? "流媒体" : info.kind === "subtitle" ? "字幕" : "媒体";
    return info.format ? `${kind} · ${info.format}` : kind;
  }

  function formatMediaDuration(value) {
    const total = Math.floor(Number(value || 0));
    if (!Number.isFinite(total) || total <= 0) {
      return "";
    }
    const hours = Math.floor(total / 3600);
    const minutes = Math.floor((total % 3600) / 60);
    const seconds = total % 60;
    if (hours > 0) {
      return `${hours}:${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
    }
    return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
  }

  function resourceChoiceSizeText(candidate) {
    const info = candidateMediaInfo(candidate);
    return info.size > 0 ? formatBytes(info.size) : "-";
  }

  function resourceChoiceSourceText(candidate) {
    const source = String(candidate?.source || candidate?.sourceType || "").trim();
    return source
      .replace(/^performance:/i, "性能:")
      .replace(/^webRequest-/i, "请求:")
      .replace(/xhr-response/ig, "XHR响应")
      .replace(/page-hook/ig, "hook")
      .replace(/request/ig, "请求");
  }

  function resourceChoiceFileText(candidate, index) {
    const fileName = candidate?.filename && !/^videoplayback(?:\.\w+)?$/i.test(candidate.filename)
      ? candidate.filename
      : filenameFromUrl(candidate?.url || "");
    return fileName || candidate?.label || `资源 ${index + 1}`;
  }

  function resourceChoiceTrackText(candidate) {
    const info = candidateMediaInfo(candidate);
    if (info.progressive) {
      return "音视频";
    }

    if (info.kind === "video") {
      return "仅视频轨";
    }

    if (info.kind === "audio") {
      return "仅音频轨";
    }

    return "";
  }

  function resourceChoiceMetaText(candidate) {
    const info = candidateMediaInfo(candidate);
    const source = resourceChoiceSourceText(candidate);
    const parts = [];
    if (source) {
      parts.push(`来源: ${source}`);
    }
    if (info.itag) {
      parts.push(`itag ${info.itag}`);
    }
    const mime = info.mime && info.mime !== "video/*" && info.mime !== "audio/*" ? info.mime : "";
    if (mime) {
      parts.push(mime);
    }
    const track = resourceChoiceTrackText(candidate);
    if (track) {
      parts.push(track);
    }
    return parts.join(" · ") || resourceChoiceMeta(candidate) || "点击发送到 NxTools";
  }

  function resourceChoiceDetail(candidate) {
    const fileName = resourceChoiceFileText(candidate, 0);
    const meta = resourceChoiceMetaText(candidate);
    return [fileName, meta].filter(Boolean).join(" · ") || "点击发送到 NxTools";
  }

  content.choices = Object.freeze({
    normalizeChoiceKey,
    rankResourceChoice,
    selectOverlayChoices,
    rankAndSelectOverlayChoices,
    localOverlayMediaCandidates,
    localOverlaySubtitleCandidates,
    compactQualityBadge,
    subtitleDisplayLabel,
    backgroundResourceChoiceCandidates,
    resourceChoiceLabel,
    resourceChoiceMeta,
    resourceChoiceQuality,
    resourceChoiceTypeText,
    resourceChoiceSizeText,
    formatMediaDuration,
    resourceChoiceSourceText,
    resourceChoiceFileText,
    resourceChoiceTrackText,
    resourceChoiceMetaText,
    resourceChoiceDetail
  });
})(globalThis.NxToolsContent || (globalThis.NxToolsContent = {}));
