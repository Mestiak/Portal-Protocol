<!-- Log Formatter composer modal: options, per-log control, rendered/code preview, limit handling. -->
<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { onDestroy, onMount, tick } from "svelte";
  import { cubicOut } from "svelte/easing";
  import { fade, fly } from "svelte/transition";
  import {
    analyzeLogFormatter,
    renderDiscordMarkdown,
    splitForDiscord,
  } from "../lib/logFormatterExport";
  import type { FormatterContext, FormatterLog, LogFormatterOptions } from "../lib/logFormatter";

  interface Props {
    logs: FormatterLog[];
    ctx: FormatterContext;
    open: boolean;
    onclose: () => void;
  }

  let { logs, ctx, open, onclose }: Props = $props();

  const CHAR_LIMIT = 2000;
  const NEAR_LIMIT = 1800;

  // Options reset each app session (never persisted); defaults match the old panel.
  let options = $state<LogFormatterOptions>({
    header: "",
    results: true,
    convergenceTime: true,
    bossTime: false,
    dates: false,
    specs: false,
    bestPull: false,
  });
  // Stable signature of the option set; used to retrigger the preview slide
  // when options change without remounting on every keystroke.
  const optionsVersion = $derived(JSON.stringify(options));

  let excludedKeys = $state<string[]>([]);
  let view = $state<"rendered" | "code">("rendered");
  let editedCode = $state<string | null>(null);
  let codeDraft = $state("");
  let copyIndex = $state(0);
  let splitEnabled = $state(true);
  let copyStatus = $state<{ kind: "ok" | "error"; text: string } | null>(null);
  let dialogEl = $state<HTMLDivElement | null>(null);
  let lastFocused: HTMLElement | null = null;
  let reduceMotion = $state(false);

  onMount(() => {
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    reduceMotion = mq.matches;
    const onChange = (event: MediaQueryListEvent) => {
      reduceMotion = event.matches;
    };
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  });

  function logKey(log: FormatterLog, index: number): string {
    return (
      log.url ||
      `no-url:${(log.boss_name ?? "").toLowerCase()}:${log.timestamp ?? ""}:${log.duration ?? ""}:${index}`
    );
  }

  const entries = $derived(logs.map((log, index) => ({ log, index })));
  const includedEntries = $derived(entries.filter((e) => !excludedKeys.includes(logKey(e.log, e.index))));
  const removedEntries = $derived(entries.filter((e) => excludedKeys.includes(logKey(e.log, e.index))));
  const includedLogs = $derived(includedEntries.map((e) => e.log));
  const analysis = $derived(analyzeLogFormatter(includedLogs, options, ctx));
  const omittedLogObjects = $derived(new Set(analysis.omitted.map((o) => o.log)));
  const visibleEntries = $derived(includedEntries.filter((e) => !omittedLogObjects.has(e.log)));
  const outputCount = $derived(visibleEntries.length);
  const omittedEntries = $derived<
    Array<{ log: FormatterLog; reason: string; restorable: boolean; index: number }>
  >([
    ...analysis.omitted.map((o) => {
      const entry = entries.find((e) => e.log === o.log);
      return { log: o.log, reason: o.reason, restorable: false, index: entry?.index ?? 0 };
    }),
    ...removedEntries.map((e) => ({ log: e.log, reason: "Removed in composer", restorable: true, index: e.index })),
  ]);
  const generatedText = $derived(analysis.text);
  const displayText = $derived(editedCode ?? generatedText);
  const charCount = $derived(displayText.length);
  const overLimit = $derived(charCount > CHAR_LIMIT);
  const chunks = $derived(splitForDiscord(displayText, CHAR_LIMIT));
  const splitActive = $derived(overLimit && splitEnabled);
  const edited = $derived(editedCode !== null);
  const hasConvergence = $derived(includedLogs.some((l) => l.is_convergence === true));
  const limitState = $derived<"ok" | "near" | "over">(
    overLimit ? "over" : charCount >= NEAR_LIMIT ? "near" : "ok"
  );
  const copyLabel = $derived.by(() => {
    if (outputCount === 0) return "Nothing to copy";
    if (overLimit && !splitEnabled) return "Copy blocked (too long)";
    if (splitActive) return `Copy message ${copyIndex + 1}/${chunks.length}`;
    return "Copy to Discord";
  });

  // Keep the code draft in sync with generated output unless the user edited it.
  $effect(() => {
    if (editedCode === null) codeDraft = generatedText;
  });

  // A new text restarts the multi-message copy stepper.
  $effect(() => {
    displayText;
    copyIndex = 0;
  });

  // Focus the dialog on open and return focus to the trigger on close.
  $effect(() => {
    if (open) {
      lastFocused = document.activeElement as HTMLElement | null;
      tick().then(() => dialogEl?.focus());
    } else if (lastFocused) {
      lastFocused.focus();
      lastFocused = null;
    }
  });

  let statusTimer: ReturnType<typeof setTimeout> | null = null;
  onDestroy(() => {
    if (statusTimer) clearTimeout(statusTimer);
  });

  function setStatus(kind: "ok" | "error", text: string) {
    copyStatus = { kind, text };
    if (statusTimer) clearTimeout(statusTimer);
    statusTimer = setTimeout(() => {
      copyStatus = null;
      statusTimer = null;
    }, 4000);
  }

  async function copyText(text: string): Promise<boolean> {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      try {
        const ta = document.createElement("textarea");
        ta.value = text;
        ta.setAttribute("readonly", "");
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        const ok = document.execCommand("copy");
        ta.remove();
        return ok;
      } catch {
        return false;
      }
    }
  }

  function regenerate() {
    editedCode = null;
    copyIndex = 0;
  }

  function toggleExclude(log: FormatterLog, index: number, exclude: boolean) {
    const key = logKey(log, index);
    if (exclude) {
      if (!excludedKeys.includes(key)) excludedKeys = [...excludedKeys, key];
    } else {
      excludedKeys = excludedKeys.filter((k) => k !== key);
    }
  }

  function restoreAll() {
    excludedKeys = [];
  }

  async function copyToDiscord() {
    if (outputCount === 0) return;
    if (overLimit && !splitEnabled) {
      setStatus("error", "Too long for one message. Enable Split or download a .txt file.");
      return;
    }
    if (!splitActive) {
      const ok = await copyText(displayText);
      setStatus(
        ok ? "ok" : "error",
        ok
          ? `Copied ${outputCount} log${outputCount === 1 ? "" : "s"} to Discord`
          : "Failed to copy to clipboard."
      );
      return;
    }
    const chunk = chunks[copyIndex];
    if (chunk === undefined) return;
    const ok = await copyText(chunk);
    if (!ok) {
      setStatus("error", "Failed to copy to clipboard.");
      return;
    }
    const next = copyIndex + 1;
    if (next >= chunks.length) {
      setStatus(
        "ok",
        `Copied ${chunks.length} message${chunks.length === 1 ? "" : "s"} — paste them one by one.`
      );
      copyIndex = 0;
    } else {
      copyIndex = next;
      setStatus("ok", `Message ${next}/${chunks.length} copied — copy the next message.`);
    }
  }

  async function copyAsTxt() {
    const ok = await copyText(displayText);
    setStatus(
      ok ? "ok" : "error",
      ok ? `Copied as .txt (${charCount.toLocaleString()} chars)` : "Failed to copy to clipboard."
    );
  }

  async function downloadTxt() {
    if (outputCount === 0) return;
    try {
      const path = await invoke<string>("save_text_file", {
        content: displayText,
        defaultName: `log-formatter-${new Date().toISOString().slice(0, 10)}.txt`,
      });
      const fileName = path.split(/[\\/]/).pop() ?? path;
      setStatus("ok", `Saved ${fileName}`);
    } catch (e) {
      const message = String(e);
      if (message.toLowerCase().includes("cancel")) return;
      setStatus("error", `Failed to save .txt: ${message}`);
    }
  }

  function onCodeInput(event: Event) {
    const value = (event.target as HTMLTextAreaElement).value;
    codeDraft = value;
    editedCode = value;
  }

  function getFocusable(): HTMLElement[] {
    if (!dialogEl) return [];
    const selector =
      'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
    return [...dialogEl.querySelectorAll<HTMLElement>(selector)].filter((el) => el.offsetParent !== null);
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      onclose();
      return;
    }
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      void copyToDiscord();
      return;
    }
    if (event.key === "Tab") {
      const focusable = getFocusable();
      if (focusable.length === 0) return;
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement as HTMLElement | null;
      if (event.shiftKey && (active === first || !dialogEl?.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    }
  }
</script>

{#if open}
  <div class="fm-overlay" transition:fade={{ duration: 150 }}>
    <button type="button" class="fm-backdrop" onclick={onclose} aria-label="Close Log Formatter" tabindex="-1"></button>
    <div
      class="fm-modal"
      transition:fly={{ y: reduceMotion ? 0 : 12, duration: reduceMotion ? 150 : 180, easing: cubicOut }}
      role="dialog"
      aria-modal="true"
      aria-labelledby="fm-title"
      tabindex="-1"
      bind:this={dialogEl}
      onkeydown={handleKeydown}
    >
      <header class="fm-header">
        <div class="fm-header-text">
          <h2 class="fm-title" id="fm-title"><i class="fa-solid fa-wand-magic-sparkles"></i> Log Formatter</h2>
          <p class="fm-subtitle">
            Format {outputCount} of {logs.length} logs for Discord{#if omittedEntries.length > 0}
              · {omittedEntries.length} omitted {omittedEntries.length === 1 ? "log" : "logs"}{/if}
          </p>
        </div>
        <div class="fm-header-right">
          <div class="fm-view-toggle" role="group" aria-label="Preview view">
            <button class:active={view === "rendered"} onclick={() => (view = "rendered")}>Rendered</button>
            <button class:active={view === "code"} onclick={() => (view = "code")}>Code</button>
          </div>
          <button type="button" class="fm-icon-btn" onclick={onclose} aria-label="Close Log Formatter">
            <i class="fa-solid fa-xmark"></i>
          </button>
        </div>
      </header>

      <div class="fm-body">
        <aside class="fm-options">
          <div>
            <h3 class="fm-section-title">Content</h3>
            <label class="fm-label" for="fm-header">Custom header</label>
            <textarea
              id="fm-header"
              class="fm-input"
              placeholder="e.g. Raid night logs! @everyone..."
              bind:value={options.header}
              rows="2"
            ></textarea>
          </div>

          <div>
            <h3 class="fm-section-title">Include</h3>
            <label class="fm-check">
              <input type="checkbox" bind:checked={options.results} />
              Show Victory / Failure results
            </label>
            {#if hasConvergence}
              <label class="fm-check">
                <input type="checkbox" bind:checked={options.convergenceTime} />
                Add total convergence time
              </label>
            {/if}
            <label class="fm-check">
              <input type="checkbox" bind:checked={options.bossTime} />
              Add boss time
            </label>
            <label class="fm-check">
              <input type="checkbox" bind:checked={options.dates} />
              Show dates
            </label>
            <label class="fm-check">
              <input type="checkbox" bind:checked={options.specs} />
              Show spec compositions
            </label>
            <label class="fm-check">
              <input type="checkbox" bind:checked={options.bestPull} />
              Best pull (lowest HP left)
            </label>
          </div>

          <div>
            <h3 class="fm-section-title">Logs ({logs.length})</h3>
            <div class="fm-log-list">
              {#each visibleEntries as entry (logKey(entry.log, entry.index))}
                {@const key = logKey(entry.log, entry.index)}
                {@const vl = ctx.vlRankLabel(entry.log.boss_name, entry.log.vl_rank)}
                <label class="fm-log-row" for={`fm-log-${key}`}>
                  <input
                    id={`fm-log-${key}`}
                    class="fm-log-check"
                    type="checkbox"
                    checked
                    onchange={(e) => toggleExclude(entry.log, entry.index, e.currentTarget.checked)}
                    aria-label="Include {entry.log.boss_name ?? 'log'} in output"
                  />
                  <span class="fm-log-main">
                    <span class="fm-log-title">{entry.log.boss_name ?? "Unknown log"}</span>
                    <span class="fm-log-meta">
                      {entry.log.success === true ? "Kill" : "Failed"} · {entry.log.num_players ?? "?"} players
                      {entry.log.timestamp ? ` · ${entry.log.timestamp.split(" ")[0]}` : ""}
                    </span>
                  </span>
                  {#if vl}<span class="fm-tag">{vl}</span>{/if}
                </label>
              {/each}
            </div>

            {#if omittedEntries.length > 0}
              <div class="fm-omitted">
                <h3 class="fm-section-title">Omitted ({omittedEntries.length})</h3>
                {#each omittedEntries as item (logKey(item.log, item.index))}
                  <div class="fm-omitted-item">
                    <span class="fm-omitted-text">
                      <strong>{item.log.boss_name ?? "Unknown log"}</strong> — {item.reason}
                      {#if item.log.timestamp}<span class="fm-hint"> · {item.log.timestamp.split(" ")[0]}</span>{/if}
                    </span>
                    {#if item.restorable}
                      <button
                        type="button"
                        class="fm-restore"
                        onclick={() => toggleExclude(item.log, item.index, false)}
                      >
                        Restore
                      </button>
                    {/if}
                  </div>
                {/each}
              </div>
            {/if}
          </div>

          <div>
            <h3 class="fm-section-title">Output</h3>
            <label class="fm-check">
              <input type="checkbox" bind:checked={splitEnabled} />
              Split &gt;2000 chars into multiple messages
            </label>
            <button type="button" class="fm-btn" onclick={downloadTxt} disabled={outputCount === 0}>
              <i class="fa-solid fa-download"></i> Download .txt
            </button>
          </div>
        </aside>

        <section class="fm-preview-pane">
          {#if edited}
            <div class="fm-edited">
              <span>Edited — option changes won't apply to your edit.</span>
              <button type="button" class="fm-restore" onclick={regenerate}>Discard edit / Regenerate</button>
            </div>
          {/if}

          {#if overLimit}
            <div class="fm-over" class:blocked={!splitEnabled}>
              <div class="fm-over-title">
                ⚠ {charCount.toLocaleString()} / {CHAR_LIMIT} chars — too long for one Discord message
              </div>
              <div>
                {#if splitEnabled}
                  This will send as {chunks.length} messages. Use the copy button to send them one by one.
                {:else}
                  Enable Split or download a .txt file to share this.
                {/if}
              </div>
            </div>
          {/if}

          <div class="fm-limit" class:near={limitState === "near"} class:over={limitState === "over"}>
            <div class="fm-limit-bar">
              <span style:width={`${Math.min(100, (charCount / CHAR_LIMIT) * 100)}%`}></span>
            </div>
            <div class="fm-limit-text">
              {charCount.toLocaleString()} / {CHAR_LIMIT} chars
              {overLimit ? " · over limit" : limitState === "near" ? " · near limit" : ""}
            </div>
          </div>

          {#if outputCount === 0}
            <div class="fm-empty">
              <p>Nothing to format — every selected log was removed or omitted.</p>
              {#if removedEntries.length > 0}
                <button type="button" class="fm-btn" onclick={restoreAll}>Restore all logs</button>
              {/if}
            </div>
          {:else if view === "rendered"}
            {#key optionsVersion + ":" + generatedText}
              <div class="fm-preview fm-preview--swap">{@html renderDiscordMarkdown(displayText)}</div>
            {/key}
          {:else}
            {#key optionsVersion + ":code"}
              <textarea
                              class="fm-code fm-code--swap"
                              value={codeDraft}
                              oninput={onCodeInput}
                              spellcheck="false"
                              aria-label="Formatted log output (code view)"
                            ></textarea>
            {/key}
          {/if}
        </section>
      </div>

      <div class="fm-status" class:ok={copyStatus?.kind === "ok"} class:error={copyStatus?.kind === "error"} role="status" aria-live="polite">
        {copyStatus ? `${copyStatus.kind === "ok" ? "✓" : "⚠"} ${copyStatus.text}` : ""}
      </div>

      <footer class="fm-footer">
        <button type="button" class="fm-link" onclick={regenerate} disabled={!edited}>Reset to generated</button>
        <div class="fm-spacer"></div>
        <button type="button" class="fm-btn" onclick={copyAsTxt} disabled={outputCount === 0}>Copy as .txt</button>
        <button
          type="button"
          class="fm-btn primary"
          onclick={copyToDiscord}
          disabled={outputCount === 0 || (overLimit && !splitEnabled)}
        >
          {copyLabel}
        </button>
      </footer>
    </div>
  </div>
{/if}

<style>
  .fm-overlay {
    position: fixed;
    inset: 0;
    z-index: 10000;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    background: rgba(0, 0, 0, 0.65);
  }

  .fm-backdrop {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    padding: 0;
    border: 0;
    background: transparent;
    cursor: default;
  }

  .fm-modal {
    position: relative;
    z-index: 1;
    display: flex;
    flex-direction: column;
    width: min(1180px, 100%);
    height: min(88vh, 900px);
    overflow: hidden;
    background: var(--bg-card);
    border: 1px solid var(--border);
    border-radius: 12px;
    box-shadow: 0 24px 80px rgba(0, 0, 0, 0.6);
  }

  .fm-header {
    flex: none;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 14px 18px;
    background: var(--bg-panel);
    border-bottom: 1px solid var(--border);
  }

  .fm-header-text {
    min-width: 0;
  }

  .fm-title {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0;
    font-size: 15px;
    font-weight: 700;
    color: var(--text);
  }

  .fm-title i {
    color: var(--accent);
  }

  .fm-subtitle {
    margin: 3px 0 0;
    font-size: 11px;
    color: var(--text-muted);
  }

  .fm-header-right {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .fm-view-toggle {
    display: inline-flex;
    padding: 2px;
    background: rgba(255, 255, 255, 0.04);
    border: 1px solid var(--border);
    border-radius: 8px;
  }

  .fm-view-toggle button {
    border: 0;
    border-radius: 6px;
    padding: 5px 10px;
    background: transparent;
    color: var(--text-muted);
    font-size: 11px;
    font-weight: 700;
    cursor: pointer;
  }

  .fm-view-toggle button.active {
    background: var(--accent);
    color: #fff;
  }

  .fm-icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 30px;
    height: 30px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
  }

  .fm-icon-btn:hover {
    color: var(--text);
    border-color: color-mix(in srgb, var(--accent) 50%, var(--border));
  }

  .fm-body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: 300px minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
  }

  .fm-options {
    display: flex;
    flex-direction: column;
    gap: 16px;
    padding: 16px;
    overflow-y: auto;
    min-height: 0;
    border-right: 1px solid var(--border);
  }

  .fm-preview-pane {
    display: flex;
    flex-direction: column;
    gap: 12px;
    min-width: 0;
    min-height: 0;
    padding: 16px 18px;
    overflow: hidden;
  }

  .fm-section-title {
    margin: 0 0 8px;
    padding-left: 8px;
    border-left: 2px solid var(--accent);
    font-size: 9px;
    font-weight: 800;
    letter-spacing: 0.07em;
    text-transform: uppercase;
    color: var(--text-muted);
  }

  .fm-label {
    display: block;
    margin-bottom: 6px;
    font-size: 11px;
    font-weight: 600;
    color: var(--text);
  }

  .fm-input {
    display: block;
    width: 100%;
    box-sizing: border-box;
    min-height: 50px;
    padding: 8px 10px;
    background: rgba(0, 0, 0, 0.25);
    border: 1px solid var(--border);
    border-radius: 8px;
    color: var(--text);
    font-family: var(--font);
    font-size: 12px;
    resize: vertical;
  }

  .fm-input:focus {
    outline: none;
    border-color: var(--accent);
  }

  .fm-check {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 0;
    font-size: 12px;
    color: var(--text);
    cursor: pointer;
  }

  .fm-check input {
    width: 15px;
    height: 15px;
    accent-color: var(--accent);
  }

  .fm-log-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 260px;
    padding: 6px;
    overflow-y: auto;
    background: rgba(0, 0, 0, 0.15);
    border: 1px solid var(--border);
    border-radius: 8px;
  }

  .fm-log-row {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 6px;
    border-radius: 6px;
    font-size: 11px;
  }

  .fm-log-row:hover {
    background: rgba(255, 255, 255, 0.04);
  }

  .fm-log-check {
    margin-top: 1px;
    accent-color: var(--accent);
  }

  .fm-log-main {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }

  .fm-log-title {
    overflow: hidden;
    color: var(--text);
    font-weight: 600;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .fm-log-meta {
    color: var(--text-muted);
    font-size: 10px;
  }

  .fm-tag {
    flex: none;
    padding: 2px 6px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.08);
    color: var(--text-muted);
    font-size: 9px;
    font-weight: 800;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    white-space: nowrap;
  }

  .fm-omitted {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin-top: 8px;
    padding: 10px;
    background: rgba(0, 0, 0, 0.15);
    border: 1px solid var(--border);
    border-radius: 8px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .fm-omitted-item {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 8px;
  }

  .fm-omitted-text {
    min-width: 0;
  }

  .fm-hint {
    color: var(--text-muted);
  }

  .fm-restore {
    flex: none;
    padding: 3px 8px;
    background: transparent;
    border: 1px solid var(--border);
    border-radius: 6px;
    color: var(--accent);
    font-size: 10px;
    font-weight: 700;
    cursor: pointer;
  }

  .fm-restore:hover {
    border-color: var(--accent);
  }

  .fm-edited {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 10px 12px;
    background: color-mix(in srgb, var(--warn) 12%, transparent);
    border: 1px solid color-mix(in srgb, var(--warn) 40%, transparent);
    border-radius: 8px;
    color: var(--warn);
    font-size: 11px;
  }

  .fm-over {
    padding: 10px 12px;
    background: color-mix(in srgb, var(--fail) 10%, transparent);
    border: 1px solid color-mix(in srgb, var(--fail) 40%, transparent);
    border-radius: 8px;
    color: var(--fail);
    font-size: 11px;
  }

  .fm-over.blocked {
    color: var(--warn);
    border-color: color-mix(in srgb, var(--warn) 40%, transparent);
    background: color-mix(in srgb, var(--warn) 10%, transparent);
  }

  .fm-over-title {
    margin-bottom: 2px;
    font-weight: 700;
  }

  .fm-limit {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .fm-limit-bar {
    height: 5px;
    overflow: hidden;
    background: rgba(255, 255, 255, 0.08);
    border-radius: 999px;
  }

  .fm-limit-bar span {
    display: block;
    height: 100%;
    background: var(--success);
    border-radius: inherit;
    transition: width 0.15s ease, background-color 0.15s ease;
  }

  .fm-limit.near .fm-limit-bar span {
    background: var(--warn);
  }

  .fm-limit.over .fm-limit-bar span {
    background: var(--fail);
  }

  .fm-limit-text {
    color: var(--text-muted);
    font-size: 10px;
    font-weight: 600;
  }

  .fm-limit.over .fm-limit-text {
    color: var(--fail);
  }

  .fm-empty {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;
    padding: 20px;
    background: var(--bg-panel);
    border: 1px solid var(--border);
    border-radius: 10px;
    color: var(--text-muted);
    font-size: 12px;
  }

  .fm-preview {
    flex: 1 1 auto;
    min-height: 0;
    overflow: auto;
    padding: 16px;
    background: #0b0b0d;
    border: 1px solid var(--border);
    border-radius: 10px;
    font-size: 13px;
    line-height: 1.5;
    color: var(--text);
  }

  .fm-preview :global(p) {
    margin: 0 0 8px;
  }

  .fm-preview :global(h1) {
    margin: 0 0 10px;
    font-size: 18px;
    line-height: 1.25;
  }

  .fm-preview :global(h2) {
    margin: 0 0 8px;
    font-size: 15px;
  }

  .fm-preview :global(strong) {
    color: #fff;
  }

  .fm-preview :global(blockquote) {
    margin: 0 0 8px;
    padding-left: 10px;
    border-left: 3px solid var(--border);
    color: var(--text-muted);
  }

  .fm-preview :global(ul) {
    margin: 0 0 8px;
    padding-left: 18px;
  }

  .fm-preview :global(a) {
    color: var(--accent);
  }

  .fm-preview :global(code) {
    padding: 1px 4px;
    background: rgba(255, 255, 255, 0.08);
    border-radius: 4px;
    font-size: 12px;
  }

  .fm-code {
    flex: 1 1 auto;
    min-height: 0;
    width: 100%;
    box-sizing: border-box;
    padding: 12px;
    background: #0b0b0d;
    border: 1px solid var(--border);
    border-radius: 10px;
    color: #d4d4d8;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 12px;
    line-height: 1.5;
    overflow-y: auto;
    resize: none;
  }

  .fm-code:focus {
      outline: none;
      border-color: var(--accent);
    }

    .fm-preview--swap,
    .fm-code--swap {
      animation: fm-swap-in 180ms cubic-bezier(0.22, 1, 0.36, 1) backwards;
    }

    @keyframes fm-swap-in {
      from {
        opacity: 0;
        transform: translateX(12px);
      }
      to {
        opacity: 1;
        transform: translateX(0);
      }
    }

  .fm-footer {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 12px 18px;
    background: var(--bg-panel);
    border-top: 1px solid var(--border);
  }

  .fm-spacer {
    flex: 1;
  }

  .fm-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 8px 12px;
    background: transparent;
    border: 1px solid var(--border);
    border-radius: 8px;
    color: var(--text);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
  }

  .fm-btn:hover:not(:disabled) {
    border-color: color-mix(in srgb, var(--accent) 50%, var(--border));
  }

  .fm-btn.primary {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }

  .fm-btn.primary:hover:not(:disabled) {
    background: color-mix(in srgb, var(--accent) 85%, #fff);
  }

  .fm-btn:disabled,
  .fm-link:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  .fm-link {
    padding: 6px 4px;
    background: transparent;
    border: 0;
    color: var(--accent);
    font-size: 12px;
    cursor: pointer;
  }

  .fm-status {
    min-height: 16px;
    padding: 0 18px 10px;
    color: var(--text-muted);
    font-size: 11px;
  }

  .fm-status.ok {
    color: var(--success);
  }

  .fm-status.error {
    color: var(--fail);
  }

  @media (max-width: 960px) {
    .fm-overlay {
      padding: 0;
    }

    .fm-modal {
      width: 100%;
      height: 100vh;
      height: 100dvh;
      border: 0;
      border-radius: 0;
    }

    .fm-body {
      grid-template-columns: 1fr;
      grid-template-rows: auto minmax(0, 1fr);
      overflow-y: auto;
    }

    .fm-options {
      max-height: 45vh;
      border-right: 0;
      border-bottom: 1px solid var(--border);
    }

    .fm-preview-pane {
      min-height: 40vh;
    }
  }

  @media (prefers-reduced-motion: reduce) {
      .fm-limit-bar span {
        transition: none;
      }

      .fm-preview--swap,
      .fm-code--swap {
        animation: none;
      }
    }
</style>