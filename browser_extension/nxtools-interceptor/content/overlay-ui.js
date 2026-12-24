"use strict";

// Floating media panel list, type filter pills (video/audio/subtitle),
// one-click subtitle batch bar, and inline preview orchestration.
// Isolated-world content module: registered once on NxToolsContent (frozen,
// re-injection is a no-op). Holds no shared page state.
(function installNxToolsContentOverlayUi(content) {
  if (content.overlayUi) {
    return;
  }

  const { candidateMediaInfo } = content.media;
  const {
    resourceChoiceLabel,
    resourceChoiceQuality,
    resourceChoiceTypeText,
    resourceChoiceSizeText,
    formatMediaDuration,
    resourceChoiceFileText,
    resourceChoiceMetaText,
    subtitleDisplayLabel
  } = content.choices;
  const {
    makeSvg,
    releaseMediaNode,
    createThumbElement,
    buildVideoPreviewDrawer
  } = content.overlayMedia;
  const { createAudioDockController } = content.overlayAudioDock;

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

  function createOverlayPanelController(panel, hooks = {}) {
    let activeChoices = [];
    let activeContext = {};
    let activeFilter = "all";
    let expandedPreviewIndex = -1;
    let activeVideoElement = null;

    function stopVideoOnly() {
      if (activeVideoElement) {
        releaseMediaNode(activeVideoElement);
        activeVideoElement = null;
      }
    }

    const audioDock = createAudioDockController(panel, {
      onBeforePlay: stopVideoOnly,
      onDownload: (candidate) => hooks.onDownload?.(candidate)
    });

    function stopPlayback() {
      audioDock.stop();
      stopVideoOnly();
      expandedPreviewIndex = -1;
      for (const video of panel.querySelectorAll?.("video") || []) {
        releaseMediaNode(video);
      }
    }

    function matchesFilter(kind) {
      if (activeFilter === "audio") return kind === "audio";
      if (activeFilter === "subtitle") return kind === "subtitle";
      if (activeFilter === "video") return kind !== "audio" && kind !== "subtitle";
      return true;
    }

    function renderSubtitleBatchBar(bar, subtitleChoices) {
      if (!bar) return;
      const visible = subtitleChoices.length > 0 && (activeFilter === "all" || activeFilter === "subtitle");
      bar.hidden = !visible;
      if (!visible) {
        bar.replaceChildren();
        return;
      }
      const copy = makeEl("span", "subtitle-batch-copy", {
        text: `检测到 ${subtitleChoices.length} 条外挂字幕`
      });
      const allBtn = makeEl("button", "subtitle-batch-btn", {
        type: "button",
        text: subtitleChoices.length > 1 ? `仅下载全部字幕 (${subtitleChoices.length})` : "仅下载字幕"
      });
      allBtn.addEventListener("click", (event) => {
        if (!event.isTrusted) return;
        event.preventDefault();
        event.stopPropagation();
        hooks.onDownloadAllSubtitles?.(subtitleChoices);
      });
      bar.replaceChildren(copy, allBtn);
    }

    function renderList() {
      stopVideoOnly();
      const list = panel.querySelector(".choice-list");
      if (!list) return;

      const entries = activeChoices.map((candidate, index) => ({
        candidate,
        index,
        info: candidateMediaInfo(candidate)
      }));
      const subtitleChoices = entries
        .filter(({ info }) => info.kind === "subtitle")
        .map(({ candidate }) => candidate);
      renderSubtitleBatchBar(panel.querySelector(".subtitle-batch-bar"), subtitleChoices);

      const filtered = entries.filter(({ info }) => matchesFilter(info.kind));
      if (filtered.length === 0) {
        const emptyText = activeFilter === "audio"
          ? "当前页面暂未检测到可试听音频"
          : activeFilter === "subtitle"
            ? "当前页面暂未检测到外挂字幕"
            : "当前分类下暂无媒体资源";
        list.replaceChildren(makeEl("div", "panel-empty", { text: emptyText }));
        return;
      }

      const items = filtered.map(({ candidate, index, info }) => {
        const isAudio = info.kind === "audio";
        const isSubtitle = info.kind === "subtitle";
        const isExpanded = !isAudio && !isSubtitle && expandedPreviewIndex === index;
        const item = makeEl("div", `choice-item${isExpanded ? " expanded" : ""}`);
        item.dataset.kind = isSubtitle ? "subtitle" : isAudio ? "audio" : "video";

        const row = makeEl("div", "choice-row");
        const labelText = resourceChoiceLabel(candidate, index);
        const fileText = isSubtitle
          ? subtitleDisplayLabel(candidate, index)
          : resourceChoiceFileText(candidate, index);
        const detailText = resourceChoiceMetaText(candidate);
        const choice = makeEl("button", "choice", {
          type: "button",
          "aria-label": `${labelText}，${fileText}，${detailText}`,
          title: `${labelText}\n${fileText}\n${detailText}`
        });
        choice.dataset.index = String(index);

        const file = makeEl("span", "choice-file", { text: fileText });
        const durationText = formatMediaDuration(info.duration);
        const sizeText = info.size > 0 ? resourceChoiceSizeText(candidate) : "";
        const metaParts = isSubtitle
          ? [resourceChoiceTypeText(candidate), sizeText]
          : isAudio
            ? [resourceChoiceTypeText(candidate), durationText, sizeText]
            : [resourceChoiceQuality(candidate, index), resourceChoiceTypeText(candidate), sizeText];
        const meta = makeEl("span", "choice-meta", {
          text: metaParts.filter(Boolean).join(" · ")
        });
        const text = makeEl("span", "choice-text");
        text.append(file, meta);

        choice.append(createThumbElement(candidate, info, activeContext), text);
        choice.addEventListener("click", (event) => {
          if (!event.isTrusted) return;
          event.preventDefault();
          event.stopPropagation();
          hooks.onDownload?.(candidate);
        });

        const actions = makeEl("div", "choice-actions");
        if (isSubtitle) {
          const dlBtn = makeEl("button", "choice-action choice-subtitle-download", {
            type: "button",
            title: "仅下载此字幕",
            "aria-label": `仅下载字幕 ${fileText}`
          });
          dlBtn.append(makeSvg("download"), document.createTextNode("下载"));
          dlBtn.addEventListener("click", (event) => {
            if (!event.isTrusted) return;
            event.preventDefault();
            event.stopPropagation();
            hooks.onDownload?.(candidate);
          });
          actions.append(dlBtn);
        } else if (isAudio) {
          const playBtn = makeEl("button", "choice-action choice-play", {
            type: "button", title: "试听音频", "aria-pressed": "false", "aria-label": `试听 ${fileText}`
          });
          playBtn.dataset.index = String(index);
          playBtn.append(makeSvg("play", true), document.createTextNode("试听"));
          playBtn.addEventListener("click", (event) => {
            event.preventDefault();
            event.stopPropagation();
            audioDock.toggle(index);
          });
          actions.append(playBtn);
        } else {
          const previewBtn = makeEl("button", "choice-action choice-preview", {
            type: "button",
            title: isExpanded ? "收起预览" : "预览封面或播放",
            "aria-expanded": String(isExpanded),
            "aria-label": `${isExpanded ? "收起预览" : "预览封面"} ${fileText}`
          });
          previewBtn.dataset.index = String(index);
          previewBtn.append(makeSvg("eye"), document.createTextNode(isExpanded ? "收起" : "预览"));
          previewBtn.addEventListener("click", (event) => {
            event.preventDefault();
            event.stopPropagation();
            expandedPreviewIndex = expandedPreviewIndex === index ? -1 : index;
            renderList();
          });
          actions.append(previewBtn);
        }

        row.append(choice, actions);
        item.append(row);
        if (isExpanded) {
          item.append(buildVideoPreviewDrawer(candidate, index, info, activeContext, {
            onVideoMount: (video) => { activeVideoElement = video; },
            onVideoPlay: () => audioDock.stop(),
            onVideoError: (video) => { if (activeVideoElement === video) activeVideoElement = null; },
            onDownload: (target) => hooks.onDownload?.(target)
          }));
        }
        return item;
      });

      list.replaceChildren(...items);
      audioDock.syncPlayButtons();
    }

    function render(choices, context = {}) {
      stopPlayback();
      activeChoices = Array.isArray(choices) ? choices : [];
      activeContext = {
        activeMedia: context.activeMedia || null,
        pageThumbnail: String(context.pageThumbnail || ""),
        frameCache: new WeakMap()
      };
      activeFilter = "all";

      let videoCount = 0;
      let audioCount = 0;
      let subtitleCount = 0;
      for (const candidate of activeChoices) {
        const kind = candidateMediaInfo(candidate).kind;
        if (kind === "audio") audioCount += 1;
        else if (kind === "subtitle") subtitleCount += 1;
        else videoCount += 1;
      }
      const distinctKinds = Number(videoCount > 0) + Number(audioCount > 0) + Number(subtitleCount > 0);

      const head = makeEl("div", "panel-head");
      const titleGroup = makeEl("div", "panel-title");
      titleGroup.append(
        makeEl("strong", "", { text: "媒体资源" }),
        makeEl("span", "panel-count", { text: String(activeChoices.length) })
      );

      const filters = makeEl("div", "panel-filters", { role: "group", "aria-label": "筛选媒体类型" });
      if (distinctKinds >= 2) {
        const pills = [["all", "全部"]];
        if (videoCount > 0) pills.push(["video", `视频 ${videoCount}`]);
        if (audioCount > 0) pills.push(["audio", `音频 ${audioCount}`]);
        if (subtitleCount > 0) pills.push(["subtitle", `字幕 ${subtitleCount}`]);
        for (const [key, label] of pills) {
          const pill = makeEl("button", `panel-filter${key === "all" ? " active" : ""}`, {
            type: "button", text: label, "aria-pressed": String(key === "all")
          });
          pill.dataset.filter = key;
          pill.addEventListener("click", (event) => {
            event.preventDefault();
            event.stopPropagation();
            activeFilter = key;
            for (const other of filters.querySelectorAll(".panel-filter")) {
              const active = other.dataset.filter === key;
              other.classList.toggle("active", active);
              other.setAttribute("aria-pressed", String(active));
            }
            renderList();
          });
          filters.append(pill);
        }
      }

      const closeBtn = makeEl("button", "panel-close", { type: "button", title: "关闭列表 (Esc)", "aria-label": "关闭媒体资源列表" });
      closeBtn.append(makeSvg("close"));
      closeBtn.addEventListener("click", (event) => { event.preventDefault(); event.stopPropagation(); hooks.onClose?.(); });
      head.append(titleGroup, filters, closeBtn);

      const subtitleBar = makeEl("div", "subtitle-batch-bar");
      subtitleBar.hidden = true;
      panel.replaceChildren(head, subtitleBar, makeEl("div", "choice-list"), audioDock.build(activeChoices));
      renderList();
    }

    return { render, stopPlayback };
  }

  content.overlayUi = Object.freeze({ createOverlayPanelController });
})(globalThis.NxToolsContent || (globalThis.NxToolsContent = {}));
