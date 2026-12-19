<!-- Portal Protocol - Log Uploader & Log Manager Suite
     Copyright (C) 2026 Mestiak
     Licensed under MIT License -->

<script lang="ts">
  import type { CategoryNode, FlatCategoryRow } from "./lib/manageLogsCategory";
  import {
    flattenCategoryTree,
    formatLogDuration,
    logModeLabel,
  } from "./lib/manageLogsCategory";

  let {
    tree,
    resetToken = 0,
  }: {
    tree: CategoryNode[];
    resetToken?: number;
  } = $props();

  let expanded = $state<Record<string, boolean>>({});

  function wingOrderIndex(name: string): number {
    const match = /^wing\s*(\d+)/i.exec(name);
    return match ? Number(match[1]) - 1 : 99;
  }

  const STRIKE_EXPANSION_ORDER: Record<string, number> = {
    "icebrood saga": 0,
    "end of dragons": 1,
    "secrets of the obscure": 2,
    "visions of eternity": 3,
    "heart of thorns": 4,
    "path of fire": 5,
    "other encounters": 6,
  };

  function strikeOrderIndex(name: string): number {
    return STRIKE_EXPANSION_ORDER[name.trim().toLowerCase()] ?? 99;
  }

  function normalizeStrikeOrder(nodes: CategoryNode[]): CategoryNode[] {
    return nodes.map((node) => {
      const children = node.children.length > 0 ? normalizeStrikeOrder(node.children) : node.children;
      if (/^strikes?$/i.test(node.name) && children.length > 0) {
        children.sort(
          (a, b) => strikeOrderIndex(a.name) - strikeOrderIndex(b.name) || a.order - b.order,
        );
      }
      return { ...node, children };
    });
  }

  function normalizeWingOrder(nodes: CategoryNode[]): CategoryNode[] {
    return nodes.map((node) => {
      const children = node.children.length > 0 ? normalizeWingOrder(node.children) : node.children;
      if (/raids?/i.test(node.name) && children.length > 0) {
        children.sort((a, b) => wingOrderIndex(a.name) - wingOrderIndex(b.name) || a.order - b.order);
      }
      return { ...node, children };
    });
  }

  let rows = $derived.by<FlatCategoryRow[]>(() =>
    flattenCategoryTree(normalizeWingOrder(normalizeStrikeOrder(tree)), expanded),
  );

  // Opening Manage Logs starts with a fully collapsed tree. The effect reads
  // only resetToken; expanded is intentionally written here.
  $effect(() => {
    if (resetToken > 0) expanded = {};
  });

  function toggle(key: string) {
    expanded[key] = !expanded[key];
    expanded = { ...expanded };
  }
</script>

{#if tree.length === 0}
  <div class="category-empty">
    <i class="fa-solid fa-folder-open"></i>
    <strong>No logs to show</strong>
    <span>Logs in History or a saved Folder will appear here.</span>
  </div>
{:else}
  <div class="category-tree" role="group" aria-label="Logs grouped by encounter">
    {#each rows as row (row.node.key)}
      {@const hasChildren = row.node.children.length > 0 || (row.node.logs?.length ?? 0) > 0}
      <div class="category-node" style="--depth:{row.depth}">
        <button
          type="button"
          class="category-row"
          class:is-leaf={!hasChildren}
          class:is-section={row.node.kind === "section"}
          class:is-expansion={row.node.kind === "expansion"}
          class:is-encounter={row.node.kind === "encounter"}
          class:is-boss={row.node.kind === "boss"}
          aria-expanded={hasChildren ? !!expanded[row.node.key] : undefined}
          onclick={hasChildren ? () => toggle(row.node.key) : undefined}
        >
          <span class="category-chevron" class:open={!!expanded[row.node.key]} aria-hidden="true">›</span>
          {#if row.node.icon}
            <img class="category-icon" src={row.node.icon} alt="" loading="lazy" />
          {:else if row.depth === 0}
            <span class="category-icon category-icon-fallback" aria-hidden="true">▤</span>
          {:else}
            <span class="category-spacer" aria-hidden="true"></span>
          {/if}
          <span class="category-name">{row.node.name}</span>
          <span class="category-count">{row.node.count}</span>
        </button>

        {#if row.node.logs && row.node.logs.length > 0 && expanded[row.node.key]}
          <div class="category-logs">
            {#each row.node.logs as log (log.file_path)}
              <div class="category-log-row">
                <span class="category-log-file" title={log.file_path}>{log.file_name}</span>
                <span class="category-log-meta">{log.timestamp.slice(0, 10)} · {formatLogDuration(log.duration)}</span>
                <span
                  class="category-log-mode"
                  class:is-lcm={log.is_lcm}
                  class:is-cm={log.is_cm && !log.is_lcm}
                  class:is-conv={log.is_convergence}
                >{logModeLabel(log)}</span>
              </div>
            {/each}
          </div>
        {/if}
      </div>
    {/each}
  </div>
{/if}

<style>
  .category-tree {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-height: 100%;
    padding: 2px 0 4px;
  }

  .category-node {
    min-width: 0;
  }

  .category-row {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 7px;
    min-height: 34px;
    padding: 4px 8px 4px calc(8px + var(--depth) * 14px);
    border: 1px solid transparent;
    border-radius: 8px;
    background: transparent;
    color: var(--text, #f1f2f4);
    font: inherit;
    text-align: left;
    cursor: pointer;
    transition:
      background-color 0.16s var(--ease-smooth),
      border-color 0.16s var(--ease-smooth),
      box-shadow 0.16s var(--ease-smooth),
      color 0.16s var(--ease-smooth);
  }

  .category-row:hover {
    background: color-mix(in srgb, #fff 5%, transparent);
    border-color: color-mix(in srgb, var(--accent, #6366f1) 30%, transparent);
    box-shadow: inset 2px 0 0 var(--accent, #6366f1);
  }

  .category-row:focus-visible {
    outline: 2px solid var(--accent, #6366f1);
    outline-offset: 1px;
  }

  .category-row:disabled {
    cursor: default;
  }

  .category-row.is-section {
    min-height: 38px;
  }

  .category-row.is-section .category-name {
    font-size: 13px;
    font-weight: 800;
  }

  .category-row.is-expansion {
    min-height: 34px;
  }

  .category-row.is-expansion .category-name {
    font-size: 12.5px;
    font-weight: 700;
  }

  .category-row.is-encounter .category-name {
    font-size: 12px;
    font-weight: 600;
  }

  .category-row.is-boss {
    min-height: 30px;
  }

  .category-row.is-boss .category-name {
    font-size: 12px;
    font-weight: 500;
    color: color-mix(in srgb, var(--text, #f1f2f4) 78%, transparent);
  }

  .category-row.is-boss:hover .category-name {
    color: var(--text, #f1f2f4);
  }

  .category-chevron {
    flex: 0 0 auto;
    width: 20px;
    height: 20px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: 50%;
    background: color-mix(in srgb, var(--accent, #6366f1) 14%, transparent);
    color: var(--accent, #6366f1);
    font-size: 11px;
    line-height: 1;
    transition:
      transform 0.18s var(--ease-spring),
      background-color 0.16s var(--ease-smooth);
  }

  .category-row:hover .category-chevron {
    background: color-mix(in srgb, var(--accent, #6366f1) 24%, transparent);
  }

  .category-chevron.open {
    transform: rotate(90deg);
  }

  .category-icon,
  .category-icon-fallback,
  .category-spacer {
    flex: 0 0 auto;
    width: 24px;
    height: 24px;
  }

  .category-icon {
    object-fit: contain;
    filter: drop-shadow(0 2px 6px rgba(0, 0, 0, 0.35));
    transition: transform 0.18s var(--ease-spring);
  }

  .category-row:hover .category-icon {
    transform: translateY(-1px) scale(1.06);
  }

  .category-icon-fallback {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border: 1px solid var(--border, #27272e);
    border-radius: 6px;
    color: var(--text-muted, #7c7f8a);
    font-size: 13px;
  }

  .category-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 12px;
    font-weight: 600;
  }

  .category-count {
    flex: 0 0 auto;
    min-width: 26px;
    padding: 2px 7px;
    border: 1px solid var(--border, #27272e);
    border-radius: 20px;
    background: color-mix(in srgb, #fff 6%, transparent);
    color: var(--text-muted, #7c7f8a);
    font-size: 10px;
    font-weight: 700;
    text-align: center;
    transition:
      color 0.16s var(--ease-smooth),
      border-color 0.16s var(--ease-smooth),
      background-color 0.16s var(--ease-smooth);
  }

  .category-row:hover .category-count {
    color: var(--text, #f1f2f4);
    border-color: color-mix(in srgb, var(--accent, #6366f1) 45%, transparent);
  }

  .category-row.is-section .category-count {
    color: var(--text, #f1f2f4);
    border-color: color-mix(in srgb, var(--accent, #6366f1) 35%, transparent);
  }

  .category-row.is-leaf .category-chevron {
    visibility: hidden;
  }

  .category-logs {
    margin: 1px 0 4px calc(8px + var(--depth) * 14px);
    padding-left: 9px;
    border-left: 1px solid color-mix(in srgb, var(--border, #27272e) 85%, transparent);
  }

  .category-log-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    align-items: center;
    gap: 8px;
    padding: 4px 6px;
    border-radius: 6px;
    color: var(--text-muted, #7c7f8a);
    font-size: 11px;
    animation: categoryLogIn 0.18s var(--ease-smooth) backwards;
    transition: background-color 0.14s var(--ease-smooth);
  }

  .category-log-row:hover {
    background: color-mix(in srgb, #fff 5%, transparent);
  }

  .category-log-file {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text, #f1f2f4);
    font-size: 11.5px;
    font-weight: 500;
  }

  .category-log-meta {
    flex: 0 0 auto;
    white-space: nowrap;
    font-size: 10px;
  }

  .category-log-mode {
    flex: 0 0 auto;
    min-width: 58px;
    padding: 2px 6px;
    border: 1px solid var(--border, #27272e);
    border-radius: 5px;
    text-align: center;
    font-size: 9px;
    font-weight: 700;
    letter-spacing: 0.04em;
    transition:
      color 0.16s var(--ease-smooth),
      border-color 0.16s var(--ease-smooth),
      background-color 0.16s var(--ease-smooth);
  }

  .category-log-mode.is-lcm {
    color: #f0abfc;
    border-color: rgba(232, 121, 249, 0.5);
    background: rgba(232, 121, 249, 0.12);
  }

  .category-log-mode.is-cm {
    color: #bfdbfe;
    border-color: rgba(96, 165, 250, 0.5);
    background: rgba(59, 130, 246, 0.12);
  }

  .category-log-mode.is-conv {
    color: #fde68a;
    border-color: rgba(245, 158, 11, 0.5);
    background: rgba(245, 158, 11, 0.12);
  }

  .category-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 7px;
    min-height: 240px;
    padding: 28px 24px;
    text-align: center;
    color: var(--text-muted, #7c7f8a);
    background: var(--bg-panel, #14141a);
    border: 1px dashed var(--border, #27272e);
    border-radius: var(--radius, 10px);
  }

  .category-empty i {
    font-size: 24px;
    color: var(--accent, #6366f1);
    animation: categoryEmptyPulse 2.4s var(--ease-smooth) infinite;
  }

  .category-empty strong {
    color: var(--text, #f1f2f4);
    font-size: 15px;
  }

  .category-empty span {
    max-width: 420px;
    font-size: 12px;
    line-height: 1.5;
  }

  @keyframes categoryLogIn {
    from {
      opacity: 0;
      transform: translateY(-2px);
    }
    to {
      opacity: 1;
      transform: translateY(0);
    }
  }

  @keyframes categoryEmptyPulse {
    0%,
    100% {
      opacity: 0.72;
      transform: scale(1);
    }
    50% {
      opacity: 1;
      transform: scale(1.04);
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .category-row,
    .category-chevron,
    .category-icon,
    .category-count,
    .category-log-row,
    .category-log-mode,
    .category-empty i {
      transition: none !important;
      animation: none !important;
    }
    .category-row:hover .category-icon {
      transform: none;
    }
  }
</style>