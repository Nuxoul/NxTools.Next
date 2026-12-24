(function (root, factory) {
  const api = factory();
  if (typeof module === "object" && module.exports) module.exports = api;
  root.NxToolsShadowStyles = api;
})(typeof globalThis !== "undefined" ? globalThis : this, function () {
  "use strict";
  // Same semantic vocabulary as popup-tokens.css, scoped inside injected roots.
  const tokens = `
    --nt-canvas: #18181b;
    --nt-surface-subtle: #1b1b1f;
    --nt-surface: #1f1f23;
    --nt-surface-raised: #27272a;
    --nt-surface-hover: #303034;
    --nt-surface-pressed: #353539;
    --nt-border-subtle: #343438;
    --nt-border: #48484f;
    --nt-border-strong: #585862;
    --nt-text: #f4f4f5;
    --nt-text-secondary: #a1a1aa;
    --nt-text-muted: #92929c;
    --nt-text-disabled: #71717a;
    --nt-accent: #bfc0c4;
    --nt-accent-hover: #dcdde0;
    --nt-accent-soft: #353539;
    --nt-accent-text: #18181b;
    --nt-success: #7fbf9a;
    --nt-success-soft: #22302a;
    --nt-warning: #d6a85f;
    --nt-warning-soft: #31291f;
    --nt-danger: #ff6b78;
    --nt-danger-soft: #35252a;`;
  const mediaEntry = `:host {
    ${tokens}
    font: 13px/20px "Segoe UI Variable Text", "Microsoft YaHei UI", "Segoe UI", sans-serif;
    position: fixed; display: inline-flex; width: max-content; min-width: 28px; height: 28px; overflow: visible;
    transition: opacity 0.2s ease;
  }
  :host([data-idle="1"]) { opacity: 0.35; }
  :host(:hover), :host(:focus-within) { opacity: 1; }
  :host([data-scale="80"]) .trigger { transform: scale(0.8); transform-origin: top right; }
  :host([data-scale="120"]) .trigger { transform: scale(1.2); transform-origin: top right; }
  *, *::before, *::after { box-sizing: border-box; }
  .trigger {
    display: inline-flex; align-items: center; justify-content: center;
    position: relative; min-width: 28px; width: auto; height: 28px; padding: 0;
    border: 1px solid var(--nt-border); border-radius: 6px;
    background: var(--nt-surface); color: var(--nt-text); cursor: pointer; font: inherit;
    box-shadow: 0 2px 8px rgba(0,0,0,.24);
  }
  .trigger:has(.quality-badge:not(:empty)) { padding: 0 7px 0 4px; gap: 3px; }
  .quality-badge { font-size: 11px; line-height: 16px; font-weight: 600; color: var(--nt-text); font-variant-numeric: tabular-nums; white-space: nowrap; }
  .quality-badge:empty { display: none; }
  .trigger:hover { background: var(--nt-surface-hover); border-color: var(--nt-accent); }
  .trigger[aria-expanded="true"] { border-color: var(--nt-accent); background: var(--nt-accent-soft); }
  .trigger:disabled { cursor: wait; opacity: .7; }
  .dismiss {
    position: absolute; top: -6px; right: -6px; z-index: 1;
    display: inline-flex; align-items: center; justify-content: center;
    width: 16px; height: 16px; padding: 0;
    border: 1px solid var(--nt-border); border-radius: 50%;
    background: var(--nt-surface-raised); color: var(--nt-text-secondary); cursor: pointer;
    box-shadow: 0 1px 4px rgba(0,0,0,.28);
  }
  .dismiss::before { content: ""; position: absolute; inset: -4px; border-radius: 50%; }
  .dismiss:hover { background: var(--nt-surface-hover); border-color: var(--nt-accent); color: var(--nt-text); }
  .dismiss svg { width: 10px; height: 10px; fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; }
  .status { position: fixed; left: 8px; bottom: 8px; max-width: min(360px,calc(100vw - 16px)); padding: 6px 10px; background: var(--nt-surface); border: 1px solid var(--nt-border); border-radius: 6px; color: var(--nt-text-secondary); font-size: 12px; line-height: 18px; text-align: left; overflow-wrap: anywhere; pointer-events: none; box-shadow: 0 6px 18px rgba(0,0,0,.28); }
  :focus-visible { outline: 2px solid var(--nt-accent); outline-offset: 2px; }
  .icon { display: inline-flex; align-items: center; justify-content: center; flex: none; width: 24px; height: 24px; }
  .icon svg { width: 16px; height: 16px; fill: currentColor; }
  .label { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  .status:empty { display: none; }
  .status.error { color: var(--nt-danger); border-color: var(--nt-danger); background: var(--nt-danger-soft); }
  .panel {
    position: absolute; right: 0; top: 34px; width: min(414px,calc(100vw - 16px));
    max-width: min(430px,calc(100vw - 16px)); max-height: min(456px,calc(100vh - 72px));
    padding: 0; overflow: hidden; display: flex; flex-direction: column;
    background: var(--nt-surface); border: 1px solid var(--nt-border); border-radius: 8px;
    box-shadow: 0 12px 32px rgba(0,0,0,.38); color: var(--nt-text);
  }
  .panel[hidden] { display: none; }
  .panel-head {
    flex: none; display: flex; align-items: center; gap: 8px; min-height: 40px;
    padding: 8px 10px 8px 12px; background: var(--nt-surface-subtle);
    border-bottom: 1px solid var(--nt-border-subtle);
  }
  .panel-title { display: inline-flex; align-items: center; gap: 6px; min-width: 0; }
  .panel-title strong { font-size: 13px; line-height: 18px; font-weight: 600; color: var(--nt-text); white-space: nowrap; }
  .panel-count {
    display: inline-flex; align-items: center; justify-content: center;
    min-width: 20px; height: 18px; padding: 0 6px; border-radius: 999px;
    background: var(--nt-surface-raised); border: 1px solid var(--nt-border-subtle);
    color: var(--nt-text-secondary); font-size: 11px; line-height: 16px; font-variant-numeric: tabular-nums;
  }
  .panel-filters { display: flex; align-items: center; gap: 2px; margin-left: auto; padding: 2px; border-radius: 6px; background: var(--nt-canvas); border: 1px solid var(--nt-border-subtle); }
  .panel-filters:empty { display: none; }
  .panel-filter {
    height: 22px; padding: 0 7px; border: 0; border-radius: 4px;
    background: transparent; color: var(--nt-text-secondary); font: inherit; font-size: 11px; line-height: 16px;
    cursor: pointer; white-space: nowrap; transition: background 120ms ease, color 120ms ease;
  }
  .panel-filter:hover { color: var(--nt-text); }
  .panel-filter.active { background: var(--nt-surface-raised); color: var(--nt-text); font-weight: 600; }
  .panel-close {
    flex: none; margin-left: 2px; width: 24px; height: 24px; padding: 0;
    display: inline-flex; align-items: center; justify-content: center;
    border: 1px solid transparent; border-radius: 6px; background: transparent;
    color: var(--nt-text-secondary); cursor: pointer;
  }
  .panel-filters:empty + .panel-close { margin-left: auto; }
  .panel-close:hover { background: var(--nt-surface-hover); color: var(--nt-text); }
  .panel-close svg { width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; }
  .subtitle-batch-bar {
    flex: none; display: flex; align-items: center; justify-content: space-between; gap: 8px;
    padding: 6px 12px; background: var(--nt-canvas); border-bottom: 1px solid var(--nt-border-subtle);
  }
  .subtitle-batch-bar[hidden] { display: none; }
  .subtitle-batch-copy { font-size: 12px; line-height: 16px; color: var(--nt-text-secondary); }
  .subtitle-batch-btn {
    flex: none; height: 24px; padding: 0 9px; border: 1px solid var(--nt-border); border-radius: 5px;
    background: var(--nt-surface-raised); color: var(--nt-text); font: inherit; font-size: 11px; font-weight: 600;
    cursor: pointer; white-space: nowrap;
  }
  .subtitle-batch-btn:hover { background: var(--nt-surface-hover); border-color: var(--nt-accent); }
  .choice-list { flex: 1; min-height: 0; overflow-y: auto; scrollbar-width: thin; scrollbar-color: var(--nt-border) transparent; padding: 6px; display: grid; gap: 4px; align-content: start; }
  .panel-empty { padding: 24px 12px; text-align: center; color: var(--nt-text-secondary); font-size: 12px; }
  .choice-item {
    border: 1px solid transparent; border-radius: 8px; background: transparent;
    transition: background 120ms ease, border-color 120ms ease;
  }
  .choice-item:hover { background: var(--nt-surface-subtle); border-color: var(--nt-border-subtle); }
  .choice-item.expanded { background: var(--nt-surface-subtle); border-color: var(--nt-border); }
  .choice-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 6px; padding: 4px 6px 4px 4px; }
  .choice {
    display: grid; grid-template-columns: auto minmax(0, 1fr); align-items: center; gap: 10px;
    width: 100%; min-height: 50px; padding: 4px 6px; text-align: left; font: inherit;
    cursor: pointer; background: transparent; border: 0; color: var(--nt-text); border-radius: 6px;
  }
  .choice:hover { background: var(--nt-surface-hover); }
  .choice:active { background: var(--nt-surface-pressed); }
  .choice-thumb {
    position: relative; overflow: hidden; flex: none;
    display: flex; align-items: center; justify-content: center;
    width: 72px; height: 42px; border: 1px solid var(--nt-border-subtle); border-radius: 6px;
    background: var(--nt-surface-raised); color: var(--nt-text-secondary);
  }
  .choice-thumb[data-kind="audio"], .choice-thumb[data-kind="subtitle"] { background: var(--nt-canvas); border-color: var(--nt-border-subtle); }
  .choice-thumb .choice-kind { border: 0; background: transparent; width: 100%; height: 100%; }
  .choice-thumb-media {
    position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover;
    opacity: 0; pointer-events: none; background: var(--nt-canvas);
  }
  .choice-thumb.has-media .choice-thumb-media { opacity: 1; }
  .choice-thumb.has-media > .choice-kind { visibility: hidden; }
  .choice-thumb-badge {
    position: absolute; right: 3px; bottom: 3px; z-index: 1; max-width: 66px;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap;
    padding: 0 4px; border-radius: 4px; background: rgba(24,24,27,.84);
    color: var(--nt-text); font-size: 10px; line-height: 15px; font-weight: 600;
    font-variant-numeric: tabular-nums; pointer-events: none;
  }
  .choice-kind { display: inline-flex; align-items: center; justify-content: center; width: 28px; height: 28px; border: 1px solid var(--nt-border-subtle); border-radius: 6px; background: var(--nt-surface-raised); color: var(--nt-text-secondary); }
  .choice-kind svg { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
  .choice-text { display: grid; gap: 2px; min-width: 0; }
  .choice-file { display: block; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; font-size: 13px; line-height: 20px; font-weight: 600; color: var(--nt-text); }
  .choice-meta { display: block; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--nt-text-secondary); font-family: inherit; font-size: 12px; line-height: 18px; font-variant-numeric: tabular-nums; }
  .choice-actions { display: flex; align-items: center; gap: 4px; flex: none; }
  .choice-action {
    display: inline-flex; align-items: center; gap: 4px; height: 28px; padding: 0 8px;
    border: 1px solid var(--nt-border-subtle); border-radius: 6px;
    background: var(--nt-surface-raised); color: var(--nt-text-secondary);
    font: inherit; font-size: 12px; line-height: 16px; font-weight: 500;
    cursor: pointer; white-space: nowrap; transition: background 120ms ease, border-color 120ms ease, color 120ms ease;
  }
  .choice-action:hover { background: var(--nt-surface-hover); border-color: var(--nt-border); color: var(--nt-text); }
  .choice-action svg { width: 13px; height: 13px; fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; flex: none; }
  .choice-play.is-playing { background: var(--nt-success-soft); border-color: var(--nt-success); color: var(--nt-success); }
  .choice-preview[aria-expanded="true"] { background: var(--nt-accent-soft); border-color: var(--nt-accent); color: var(--nt-text); }
  .video-preview {
    margin: 2px 6px 6px; padding: 8px; border: 1px solid var(--nt-border-subtle); border-radius: 6px;
    background: var(--nt-canvas); display: grid; gap: 8px;
  }
  .video-preview-stage {
    position: relative; width: 100%; border-radius: 6px; overflow: hidden;
    background: var(--nt-surface-subtle); border: 1px solid var(--nt-border-subtle);
    min-height: 120px; display: flex; align-items: center; justify-content: center;
  }
  .video-preview-cover, .video-preview-player { display: block; width: 100%; max-height: 184px; object-fit: contain; background: var(--nt-canvas); }
  .video-preview-empty { display: flex; align-items: center; justify-content: center; height: 120px; color: var(--nt-text-muted); }
  .video-preview-empty svg { width: 28px; height: 28px; fill: none; stroke: currentColor; stroke-width: 1.5; }
  .video-preview-note {
    position: absolute; left: 8px; bottom: 8px; max-width: calc(100% - 16px);
    padding: 2px 8px; border-radius: 4px; background: rgba(24,24,27,.86);
    color: var(--nt-text-secondary); font-size: 11px; line-height: 16px;
  }
  .video-preview-bar { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .video-preview-meta { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 11px; line-height: 16px; color: var(--nt-text-secondary); }
  .video-preview-download {
    flex: none; display: inline-flex; align-items: center; gap: 4px; height: 26px; padding: 0 9px;
    border: 1px solid var(--nt-accent); border-radius: 6px;
    background: var(--nt-accent); color: var(--nt-accent-text); font: inherit; font-size: 12px; font-weight: 600; cursor: pointer;
  }
  .video-preview-download:hover { background: var(--nt-accent-hover); }
  .video-preview-download svg { width: 13px; height: 13px; fill: none; stroke: currentColor; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
  .audio-dock {
    flex: none; padding: 8px 12px 10px; border-top: 1px solid var(--nt-border);
    background: var(--nt-surface-subtle); display: grid; gap: 6px;
  }
  .audio-dock[hidden] { display: none; }
  .audio-dock-head { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .audio-dock-title { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12px; line-height: 18px; font-weight: 600; color: var(--nt-text); }
  .audio-dock-time { flex: none; font-size: 11px; line-height: 16px; color: var(--nt-text-secondary); font-variant-numeric: tabular-nums; }
  .audio-dock-close {
    flex: none; width: 22px; height: 22px; padding: 0; border: 0; border-radius: 4px;
    display: inline-flex; align-items: center; justify-content: center;
    background: transparent; color: var(--nt-text-secondary); cursor: pointer;
  }
  .audio-dock-close:hover { background: var(--nt-surface-hover); color: var(--nt-text); }
  .audio-dock-close svg { width: 13px; height: 13px; fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; }
  .audio-dock-controls { display: flex; align-items: center; gap: 6px; }
  .audio-dock-btn {
    flex: none; width: 28px; height: 28px; padding: 0;
    display: inline-flex; align-items: center; justify-content: center;
    border: 1px solid var(--nt-border-subtle); border-radius: 6px;
    background: var(--nt-surface-raised); color: var(--nt-text); cursor: pointer;
  }
  .audio-dock-btn:hover { background: var(--nt-surface-hover); border-color: var(--nt-border); }
  .audio-dock-btn[aria-pressed="true"] { border-color: var(--nt-success); color: var(--nt-success); background: var(--nt-success-soft); }
  .audio-dock-btn svg { width: 14px; height: 14px; fill: none; stroke: currentColor; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }
  .audio-seek { flex: 1; min-width: 0; height: 4px; margin: 0; accent-color: var(--nt-accent); cursor: pointer; }
  .audio-seek:disabled { opacity: .45; cursor: default; }
  .audio-dock-download {
    flex: none; height: 28px; padding: 0 10px; border: 1px solid var(--nt-accent); border-radius: 6px;
    background: var(--nt-accent); color: var(--nt-accent-text); font: inherit; font-size: 12px; font-weight: 600; cursor: pointer;
  }
  .audio-dock-download:hover { background: var(--nt-accent-hover); }
  .audio-dock-error { margin: 0; font-size: 11px; line-height: 16px; color: var(--nt-warning); }
  .audio-dock-error[hidden] { display: none; }
  @media (prefers-reduced-motion: reduce) { *, *::before, *::after { animation: none !important; transition: none !important; } }`;
  const dropTarget = `:host {
    ${tokens}
    font: 13px/18px "Segoe UI Variable Text", "Microsoft YaHei UI", "Segoe UI", sans-serif;
    container-type: size;
  }
  *, *::before, *::after { box-sizing: border-box; }
  .target { display: grid; place-content: center; justify-items: center; gap: 4px; width: 100%; height: 100%; padding: 6px; text-align: center; background: var(--nt-surface); color: var(--nt-text); border: 1px dashed var(--nt-border); border-radius: 8px; box-shadow: 0 8px 24px rgba(0,0,0,.26); }
  .icon { display: inline-flex; align-items: center; justify-content: center; width: 20px; height: 20px; color: var(--nt-text-secondary); }
  .icon svg { width: 20px; height: 20px; fill: currentColor; }
  strong { font-size: 13px; line-height: 18px; font-weight: 600; white-space: nowrap; }
  small { font-size: 12px; line-height: 18px; color: var(--nt-text-secondary); max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  :host(.inside) .target { background: var(--nt-accent-soft); border-color: var(--nt-accent); border-style: solid; }
  @container (max-height: 65px) { .icon, small { display: none; } }
  @media (prefers-reduced-motion: reduce) { *, *::before, *::after { animation: none !important; transition: none !important; } }`;
  return { tokens, mediaEntry, dropTarget };
});
