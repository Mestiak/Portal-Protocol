<!-- Portal Protocol - Log Uploader & Log Manager Suite -->
<!-- Copyright (C) 2026 Mestiak -->
<!-- Licensed under MIT License -->

<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
    import { slide, scale, fly, fade } from "svelte/transition";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { getVersion } from "@tauri-apps/api/app";
  import { check, type Update } from "@tauri-apps/plugin-updater";
  import { relaunch } from "@tauri-apps/plugin-process";
  import { isPermissionGranted, requestPermission, sendNotification } from "@tauri-apps/plugin-notification";
  import FilterBar from "./FilterBar.svelte";
  import StatsModal from "./StatsModal.svelte";
  import LogFormatterModal from "./LogFormatterModal.svelte";
  import ExternalTab from "./ExternalTab.svelte";
  import AnalyticsDashboard from "./AnalyticsDashboard.svelte";
  import ApiTracker from "./ApiTracker.svelte";
  import PlannerTab from "./PlannerTab.svelte";
  import CategoryTree from "../CategoryTree.svelte";
    import type { CategoryNode, CategoryLog } from "../lib/manageLogsCategory";
    import {
      iconForExpansion,
      iconForSection,
      normalizeManageLogPath,
    } from "../lib/manageLogsCategory";
  import { PROFESSIONS, ELITE_SPEC_ICONS, SPEC_CORE, PROFESSION_GROUPS } from "../lib/professionData";
  import { APP_FONTS, DEFAULT_FONT_ID, fontStack, ensureGoogleFontsLink } from "../lib/fonts";
  import { soundEngine, type SoundId, type SoundSettings } from "../lib/soundEngine";
  import { buildStatsCache } from "../lib/statsCache";
  import type { FormatterContext } from "../lib/logFormatter";
  import "../app.css";

  // Load the webfonts as soon as the UI starts, independent of config load.
  ensureGoogleFontsLink();

  type ModeBackfillResult = {
    defaults_done: boolean;
    ei_done: boolean;
    processed: number;
    fixed: number;
    ei_attempted: number;
    ei_resolved: number;
    ei_failed: number;
    remaining_ei: number;
    canceled: boolean;
  };

  type ModeBackfillProgress = {
    phase: string;
    processed: number;
    total: number;
    fixed: number;
    current_boss: string;
    remaining_ei: number;
    done: boolean;
  };

  // Preset accent colors for the Appearance palette (click = instant re-skin).
  const ACCENT_PRESETS = [
    "#6366f1", // indigo (default)
    "#10b981", // emerald
    "#f59e0b", // amber
    "#ec4899", // rose
    "#06b6d4", // cyan
    "#8b5cf6", // violet
    "#ef4444", // red
    "#14b8a6", // teal
  ];

  // ─── Runtime / type imports ─────────────────────────────────────────

  interface PlayerInfo {
    display_name: string;
    account: string;
    profession: number;
    elite_spec: number;
    role: string;
    subgroup: number;
    dps?: number;
    cleave_dps?: number;
  }

  interface UploadRecord {
    file_name: string;
    file_path: string;
    timestamp: string;
    status: string;
    stage?: string;
    subfolder_id?: string | null;
    url?: string;
    boss_name?: string;
    success?: boolean;
    duration?: number;
    duration_seconds?: number;
    is_cm?: boolean;
    is_lcm?: boolean;
    is_quick_play?: boolean;
    local_fallback?: boolean;
    num_players?: number;
    players?: PlayerInfo[];
    error_msg?: string;
    boss_hp_left?: number;
    is_convergence?: boolean;
    boss_duration?: number;
    group_dps?: number; // Kitty Golem group DPS (badge, golem-only for now)
    is_story?: boolean; // true => story instance (Personal Story grouping)
    map_id?: number; // story instance map id (stable classification key)
    is_wvw?: boolean; // World vs World log
    wvw_enemy_count?: number;
    notes?: LogNote[];
    wingman_status?: string | null;
    wingman_account?: string | null;
    /// Discord webhook delivery state: undefined/null = n/a, true = pending re-send
    /// (last send failed; retried on next successful upload of this log), false = delivered.
    discord_pending?: boolean | null;
    /// Set of VL rank ids awarded to this log (a log can earn more than one rank).
    /// Stored as an array; older data with a single string is migrated on load.
    vl_rank?: string[] | string | null;
    /// Harvest Temple (Dragonvoid) multi-dragon HP breakdown. Present only for
    /// that strike; null for every other encounter. `order` is the canonical
    /// fight sequence (Jormag → Primordus → Kralkatorrik → Zhaitan → → Soo-Won → Mordremoth).
    bosses_hp?: DragonHp[] | null;
    /// Harvest Temple (Dragonvoid) add-species evidence from local EVTC: per-add
    /// `died` flag and last-seen `hp_left`. Present only for Dragonvoid local-fallback
    /// or direct enriched logs; undefined/absent otherwise.
    dragonvoid_add_evidence?: {
      died: Record<string, boolean>;
      hp_left: Record<string, number>;
    }
    is_favorite?: boolean; // true = log is in favorites | null;
        missing_from_history?: boolean; // true = Feed snapshot had no History row
        cerus_empowered_stacks?: number;
    /// Conjured Amalgamated arm breakdown (Normal + CM). Present only for CA
    /// logs; undefined otherwise. `body_hp_left` is the boss body HP; the arm
    /// fields are each arm's remaining HP. An arm at <=1% is "Killed" (this
    /// covers a near-dead arm that regenerates — 1% is treated as gone).
    ca_arms?: {
      body_hp_left: number;
      right_arm_hp_left: number;
      left_arm_hp_left: number;
    } | null;
    /// Twin Largos individual-twin HP (Normal + CM). Present only for Twin Largos
    /// logs; undefined otherwise. `null` for a twin NOT engaged at wipe
    /// (phase-1/2 single-twin phase). Each field is percent remaining; <=1% is
    /// "Killed".
    twin_largos?: {
      nikare_hp_left: number | null;
      kenut_hp_left: number | null;
    } | null;
    /// Statue of Darkness (Eyes of the Statue) individual-eye HP. Present only
    /// for Statue of Darkness logs; undefined otherwise. `null` for an eye NOT
    /// engaged at wipe. Each field is percent remaining; <=1% is "Killed".
    eyes?: {
      darkness_hp_left: number | null;
      despair_hp_left: number | null;
    } | null;
    /// Voice & Claw of the Fallen individual-entity HP. Present only for Voice
    /// and Claw logs; undefined otherwise. `null` for an entity NOT engaged at
    /// wipe. Each field is percent remaining; <=1% is "Killed".
    voice_claw?: {
      voice_hp_left: number | null;
      claw_hp_left: number | null;
    } | null;
    /// Aetherblade Hideout final-boss HP. Present only for Aetherblade Hideout
    /// logs; undefined otherwise. Shows Mai Trin's HP when the group wiped on
    /// her (phase 1, she stalls at ~10%), else Echo of Scarlet's HP (phase 2).
    /// `null` for an entity NOT engaged. Each field is percent remaining; <=1%
    /// is "Killed".
    aetherblade?: {
      maitrin_hp_left: number | null;
      scarlet_hp_left: number | null;
    } | null;
    /// Old Lion's Court Watchknight HP. Present only for Old Lion's Court logs;
    /// undefined otherwise. `phase` is the wipe phase number (1-indexed). Each
    /// field is a Watchknight's percent remaining; `null` if that Watchknight
    /// was never engaged at wipe. `cc_wipe` is true when the wipe happened
    /// during a Puzzle/CC phase.
    old_lions_court?: {
      phase: number;
      cc_wipe: boolean;
      vermilion_hp_left: number | null;
      indigo_hp_left: number | null;
      arsenite_hp_left: number | null;
    } | null;
    /// Ura CM/LCM health regeneration phase tracking.
        /// "AHR" = After Health Regeneration (Ura has healed past 1%, no more regen).
        ura_health_regen?: string;
        /// Backend diagnostics for failed uploads (HTTP status, cause category, etc.).
        diagnostics?: any;
      }
  interface FeedEntry {
    filePath: string;
    record: UploadRecord | null;
  }
  interface DragonHp {
    key: string;        // stable id, e.g. "jormag"
    name: string;       // display name, e.g. "Jormag"
    hp_left: number;    // percent 0..100
    died: boolean;      // true => reached and defeated
    order: number;      // canonical fight index
    icon?: string | null; // optional /bosses icon override (interphase chips)
  }
  // Full Harvest Temple timeline element (dragons + interphases), in left→right
  // fight order. `icon` (when set) resolves to /bosses/{icon}.png; otherwise the
  // default the{key}void.png dragon icon is used. `kind`: "dragon" | "heart" | "miniboss".
  interface DragonPhase {
    key: string;
    name: string;
    icon?: string | null;
    kind: string;
    cleared: boolean;   // false => reached but not cleared (wipe point / in progress)
    order: number;
    raw: string;
  }
  interface LogNote {
    id: string;
    text: string;
    created_at: string;
  }

  interface SavedSession {
    id: string;
    name: string;
    color: string;
    logs: UploadRecord[];
    subfolders?: { id: string; name: string; color: string; logs: UploadRecord[] }[];
  }

  // ─── Settings State ────────────────────────────────────────────────
  let logs_directory = $state("");
  let dps_report_token = $state("");
  let showDpsToken = $state(false);
  let discord_webhook = $state(""); // legacy single-url (kept for compat; UI uses discord_webhooks)
  let discord_webhooks = $state<Array<{ id: string; label: string; url: string; enabled: boolean; mention_roles: Array<{ label: string; token: string }>; mention?: string | null; thread_id: string | null; filters: { kinds: string[]; outcomes: string[]; only_cm: boolean | null; only_lcm: boolean | null; bosses: string[] }; _showFilters?: boolean; _collapsed?: boolean; _showAdvanced?: boolean; _roleFormOpen?: boolean }>>([]);
  // Tier 1 (2026-07-23): transient per-webhook UI state, kept OUT of persisted config.
  let whTest = $state<Record<string, { status: "idle" | "testing" | "ok" | "err"; msg: string }>>({});
  let whThreadHelp = $state<Record<string, boolean>>({});
  let auto_upload = $state(true);
  let autostart = $state(false);
  let wingman_enabled = $state(false);
  let wingman_account = $state("");
  let wingman_accounts = $state<string[]>([]);
  let wingmanAccountsText = $state("");
  let newWingmanAccount = $state("");
  let wvw_enabled = $state(false);
  let use_backup_dps = $state(true);
  let max_concurrent_uploads = $state(2);
  let watch_stability_delay_ms = $state<number>(500);
  let watch_poll_interval_ms = $state<number>(5000);
  let max_upload_retries = $state<number>(3);
  let min_log_seconds = $state<number>(0);
  let log_cache_max_files = $state<number>(50);
  let stats_cache_max_logs = $state<number>(50);
  let reduce_motion = $state(false);
  let hide_on_startup = $state(false);
  let compact_mode = $state(false);
  let accent = $state("var(--accent)");
  let app_font = $state(DEFAULT_FONT_ID);
  let sidebarOpen = $state(true);
  let activeMenuCard = $state<string | null>(null);
  let gw2_accounts = $state<any[]>([]);
  // Size of the EI JSON cache — the cache that actually serves the Stats modal
  // when EI is enabled (the raw dps.report cache is bypassed in that case).
  let statsCacheSize = $state<number>(0);
  let statsCacheCount = $state<number>(0);
  let showClearCacheModal = $state(false);
  let historyCacheSize = $state<number>(0);
  let historyCacheCount = $state<number>(0);
  let historyDbBytes = $state<number>(0);
  let historyDbReclaimable = $state<number>(0);
  let historyDbIntegrity = $state<boolean | null>(null);
  let dbMaintBusy = $state<string>("");
  let modeBackfillStatus = $state<ModeBackfillResult | null>(null);
  let modeBackfillDryRun = $state<ModeBackfillResult | null>(null);
  let modeBackfillProgress = $state<ModeBackfillProgress | null>(null);
  let modeBackfillBusy = $state<"" | "dry" | "apply" | "canceling">("");
  let showModeBackfillConfirm = $state(false);
  let modeBackfillBackupPath = $state<string | null>(null);
    let modeBackfillBackupError = $state("");
    let modeBackfillStartedAt = $state(0);
    let modeBackfillStuck = $state(false);
    let modeBackfillBackendStuck = $state(false);
    let modeBackfillResetArmed = $state(false);
    let modeBackfillStuckTimer: ReturnType<typeof setTimeout> | null = null;
  let showClearHistoryModal = $state(false);
  let clearHistoryError = $state<string | null>(null);
  let showCloseBackupModal = $state(false);
    let isClosing = $state(false);
    let closeBackupDone = $state(false);
    let closeBackupError = $state<string | null>(null);
    let closeBackupEmpty = $state(false);
    let closeBackupRetrying = $state(false);
    let closeBackupTimer: ReturnType<typeof setTimeout> | null = null;
  let html_cache_max_files = $state<number>(50);
  let htmlCacheSize = $state<number>(0);
  let htmlCacheCount = $state<number>(0);
  let showClearHtmlCacheModal = $state(false);
  let eiReportParsing = $state<string | null>(null);
  // Set true once loadConfig() has finished hydrating state from disk, so the
  // autosave $effect below doesn't fire (and rewrite disk) with empty defaults
  // during startup. Prevents a race where the first computed read re-saves a
  // half-hydrated config.
  let configLoaded = $state(false);
  let settingsDirty = $state(false);
  let suppressDirtyToast = false;
  let suppressDirty = false;
  // Debounce timer for the global settings autosave (persistConfig) so a burst
  // of setting changes (e.g. typing a numeric field) only writes disk once.
  let configSaveTimer: ReturnType<typeof setTimeout> | null = null;
  let activeTab = $state("feed");
  let navLinksEl = $state<HTMLElement | null>(null);
  let footerNavEl = $state<HTMLElement | null>(null);
  let tabIndicator = $state({ left: 0, top: 0, width: 0, height: 0, visible: false });
  let footerIndicator = $state({ left: 0, top: 0, width: 0, height: 0, visible: false });
  function updateTabIndicator() {
    const top = navLinksEl?.querySelector<HTMLElement>(".nav-btn.active") ?? null;
    const foot = footerNavEl?.querySelector<HTMLElement>(".nav-btn.active") ?? null;
    const active = top ?? foot;
    if (!active) {
      tabIndicator = { ...tabIndicator, visible: false };
      footerIndicator = { ...footerIndicator, visible: false };
      return;
    }
    const rect = { left: active.offsetLeft, top: active.offsetTop, width: active.offsetWidth, height: active.offsetHeight, visible: true };
    if (top) { tabIndicator = rect; footerIndicator = { ...footerIndicator, visible: false }; }
    else { footerIndicator = rect; tabIndicator = { ...tabIndicator, visible: false }; }
  }
  // Re-measure whenever the active tab (or sidebar layout) changes.
  $effect(() => { activeTab; queueMicrotask(updateTabIndicator); });
  // Re-measure once on mount (fonts/layout settle).
  onMount(() => {
    const id = requestAnimationFrame(updateTabIndicator);
    return () => cancelAnimationFrame(id);
  });

  // ── Subfolder sliding underline indicator (mirrors nav-tab-indicator motion) ──
  let subfolderTabsEl = $state<HTMLElement | null>(null);
  let subfolderIndicator = $state({ left: 0, top: 0, width: 0, visible: false });
  function toggleArr(arr: string[], v: string) {
    const i = arr.indexOf(v);
    if (i >= 0) arr.splice(i, 1); else arr.push(v);
  }
  function updateSubfolderIndicator() {

    const active = subfolderTabsEl?.querySelector<HTMLElement>(".subfolder-tab.active, .filter-btn.tab.active") ?? null;
    const container = subfolderTabsEl;
    if (!active || !container) { subfolderIndicator = { ...subfolderIndicator, visible: false }; return; }
    // Anchor to the active tab's own row (handles flex-wrap: wrap).
    const top = active.offsetTop + active.offsetHeight - 2;
    subfolderIndicator = {
      left: active.offsetLeft,
      top,
      width: active.offsetWidth,
      visible: true,
    };
  }
  $effect(() => { subFolderId; queueMicrotask(updateSubfolderIndicator); });
  onMount(() => {
    const id = requestAnimationFrame(updateSubfolderIndicator);
    return () => cancelAnimationFrame(id);
  });

  let isSaving = $state(false);
  let saveMessage = $state("");
  let manualFilePath = $state("");
  let manualUploadError = $state("");
  let manualUploadSuccess = $state("");
  let isDragging = $state(false);
  let expanded = $state<Record<string, boolean>>({});
  let notesOpen = $state<Record<string, boolean>>({});
  let kaiPhasesCollapsed = $state(true);
  // Live Wingman retry UI state per log path: null = idle, 'sending' = in-flight.
  // The persistent record.wingman_status drives 'failed'/'done'; this only adds the
  // transient 'sending'/'verifying' phase so the animation can play.
  let wingmanUi = $state<Record<string, "sending" | "verifying" | null>>({});
  // Exponential backoff for failed Wingman retries: 20s → 40s → 80s → 160s → cap 5min.
  let wingmanRetryAt = $state<Record<string, number>>({});
  let wingmanRetryCount = $state<Record<string, number>>({});
  // Cooldown (ms) between verify calls per log to avoid tight verify→pending→verify loops.
  let verifyCooldown = $state<Record<string, number>>({});
  // Manual badge clicks are allowed more often than the background sweep, but
  // not infinitely: a short per-log guard keeps double-clicks from hammering
  // Wingman while still making the click feel responsive.
  let wingmanManualCooldown = $state<Record<string, number>>({});
  const WM_MANUAL_VERIFY_COOLDOWN_MS = 10000;
  // Background re-check cadence for stuck queued logs, and how many to check
  // per sweep. The per-log cooldown (2 min) is the real fairness limit; the
  // sweep cap keeps one busy client from turning into a request storm.
  const WM_AUTO_VERIFY_COOLDOWN_MS = 120000;
  const WM_AUTO_VERIFY_MAX_PER_SWEEP = 3;

  // Serial retry queue: drains failed Wingman imports one at a time (with a gap)
  // so N clients recovering simultaneously don't stampede the server. Concurrency 1.
  const WM_SEND_GAP_MS = 2000;
  let wingmanQueue = $state<string[]>([]);
  // Persist Wingman queue to localStorage so it survives app restarts.
  $effect(() => {
    if (!wingman_enabled) {
      wingmanQueue = [];
      wingmanQueueRunning = false;
      wingmanDrawerOpen = false;
    }
  });
  // Persist Wingman queue to localStorage so it survives app restarts.
    $effect(() => {
      try { localStorage.setItem("wingmanQueue", JSON.stringify(wingmanQueue)); } catch {}
    });
    // Drop stale queue entries once history loads: imported logs and deleted files.
      // `done` is ambiguous (queued vs imported), so it stays for a verify/sync pass.
      $effect(() => {
        if (!allHistory.length) return;
        const historyByPath = new Map(allHistory.map((h) => [h.file_path, h]));
        const filtered = wingmanQueue.filter((fp) => {
          const h = historyByPath.get(fp);
          if (!h) return false;
          const status = h.wingman_status as string | null | undefined;
          return status !== "imported" && status !== "inDB";
        });
        const changed =
          filtered.length !== wingmanQueue.length ||
          filtered.some((fp, i) => fp !== wingmanQueue[i]);
        if (!changed) return;
        wingmanQueue = filtered;
        try { localStorage.setItem("wingmanQueue", JSON.stringify(wingmanQueue)); } catch {}
        if (wingmanQueue.length === 0) wingmanQueueRunning = false;
      });
  let wingmanQueueRunning = $state(false);
  let wingmanQueueDone = $state(0);

  // Mirror of the Wingman queue, but for dps.report On Hold logs. Re-uploads parked
  // logs one at a time (gap spacing) so recovery doesn't stampede dps.report. The
  // x/total counter drives the "Re-uploading x/total" line below the dps.report API.
  const DPS_RETRY_GAP_MS = 4000;
  let dpsQueue = $state<string[]>([]);
  let dpsQueueRunning = $state(false);
  let dpsQueueDone = $state(0);

  // ── Global Upload Queue (visible on every tab) ──────────────────────────
  // Mirrors the Rust-side queue snapshot: every pending (queued + active) log,
  // not just the active uploads. Driven by the `queue-status` event so it stays
  // live without polling. `uploadPaused` reflects the Rust pause gate.
  type QueueEntry = { file_path: string; file_name: string; state: "queued" | "active" | "done" | "skipped"; reason?: string };
  let uploadQueue = $state<QueueEntry[]>([]);
  let pendingQueuedPaths = new Set<string>();
  let pendingSkipped = 0;
  let pendingSkippedNames: string[] = [];
  let queueToastTimer: ReturnType<typeof setTimeout> | null = null;
  let uploadPaused = $state(false);
  let queueDrawerOpen = $state(false);
  let wingmanDrawerOpen = $state(false);
  // Drag-in cascade: set true briefly when logs land so the queue bar animates.
  let queuePulse = $state(false);
  let queuePulseTimer: ReturnType<typeof setTimeout> | null = null;
  function pulseQueue() {
    queuePulse = true;
    if (queuePulseTimer) clearTimeout(queuePulseTimer);
    queuePulseTimer = setTimeout(() => { queuePulse = false; }, 600);
  }
  let queuedCount = $derived(uploadQueue.filter((q) => q.state === "queued").length);
  let activeCount = $derived(uploadQueue.filter((q) => q.state === "active").length);
  let doneCount = $derived(uploadQueue.filter((q) => q.state === "done").length);
  let skippedCount = $derived(uploadQueue.filter((q) => q.state === "skipped").length);

  async function togglePauseUploads() {
      const wasPaused = uploadPaused;
      uploadPaused = !wasPaused; // optimistic
      try {
        if (wasPaused) await invoke("resume_uploads");
        else await invoke("pause_uploads");
      } catch (e) { console.error("pause/resume uploads failed", e); uploadPaused = wasPaused; }
    }

    // ─── Missing-logs scan (Uploads tab) ────────────────────────────────────
    // Derived from disk + History + live queue. The backend returns one page; the
    // frontend keeps a short "Show more" tail so the modal can page without a
    // separate persisted missing list.
    type MissingStatus = "ready" | "queued" | "active";
        type MissingBatchStatus = "queued" | "uploading" | "completed" | "failed" | "onHold" | "excluded" | "deleted";
        interface MissingLogItem {
          path: string;
          name: string;
          relativePath: string;
          sizeBytes: number;
          modifiedMs: number;
          status: MissingStatus;
        }
        interface MissingLogsSnapshot {
              schemaVersion: number;
              folderPath: string;
              folderName: string;
              totalLogs: number;
              missingCount: number;
              readyCount: number;
              queuedCount: number;
              activeCount: number;
              unreadableCount: number;
              excludedConvergences: number;
              excludedMinFight: number;
              scannedAtMs: number;
              error: string | null;
              items: MissingLogItem[];
              hasMore: boolean;
            }
            interface MissingScanOptions {
                      excludeConvergences: boolean;
                      includeMinFightSkipped: boolean;
                    }
        interface MissingBatchItem {
          path: string;
          name: string;
          relativePath: string;
          sizeBytes: number;
          modifiedMs: number;
          status: MissingBatchStatus;
                    error: string | null;
                    checkMinFight?: boolean;
                  }
        interface MissingStartOptions {
                          excludeConvergences: boolean;
                          checkMinFight: boolean;
                          deleteMinFight: boolean;
                        }
        interface MissingStartResult {
                  requested: number;
                  enqueued: number;
                  alreadyQueued: number;
                  paused: boolean;
                  error: string | null;
                  items: MissingBatchItem[];
                  excludedConvergences: number;
                  excludedMinFight: number;
                }
                interface MinFightDeleteItem {
                  path: string;
                  name: string;
                  deleted: boolean;
                  kept: boolean;
                  durationSec: number | null;
                  limitSec: number | null;
                  error: string | null;
                }
                interface MinFightDeleteResult {
                  requested: number;
                  deleted: number;
                  kept: number;
                  failed: number;
                  items: MinFightDeleteItem[];
                }

        let missingSnapshot = $state<MissingLogsSnapshot | null>(null);
                let missingModalOpen = $state(false);
                let missingMinimized = $state(false);
                let manageTab = $state<"missed" | "category">("category");
                let categoryResetToken = $state(0);
                let categoryRefreshToken = $state(0);
        let categoryRefreshing = $state(false);
        let missingScanning = $state(false);
        let missingLoadingMore = $state(false);
        let missingStarting = $state(false);
        let missingError = $state("");
        let missingExtraItems = $state<MissingLogItem[]>([]);
        let missingBatchItems = $state<MissingBatchItem[]>([]);
        let missingExcludeConvergences = $state(true);
            let missingExcludeMinFight = $state(false);
        let missingDeleteMinFight = $state(false);
        let deletingShortLogs = $state(false);
        let deleteShortLogsError = $state("");
        let deleteShortLogsSummary = $state("");
        let deleteShortLogsDetail = $state("");
            // Default the min-fight filter on when Settings sets a threshold; keep the
            // user's choice otherwise. The effect depends only on the setting.
            $effect(() => {
              missingExcludeMinFight = min_log_seconds > 0;
            });
        let missingStartPending = $state(0);
        let missingStartPaused = $state(false);
        let missingScanSeq = 0;
                let missingScanButton: HTMLButtonElement | null = $state(null);
                let missingRefreshTimer: ReturnType<typeof setTimeout> | null = null;
                let modalActionStatus = $state("");
                let modalActionTimer: ReturnType<typeof setTimeout> | null = null;

                function showModalActionStatus(message: string, autoHideMs?: number) {
                  modalActionStatus = message;
                  if (modalActionTimer) clearTimeout(modalActionTimer);
                  modalActionTimer =
                    autoHideMs == null
                      ? null
                      : setTimeout(() => {
                          modalActionTimer = null;
                          modalActionStatus = "";
                        }, autoHideMs);
                }

        let missingBatchUploading = $derived(missingBatchItems.filter((i) => i.status === "uploading").length);
        let missingBatchQueued = $derived(missingBatchItems.filter((i) => i.status === "queued").length);
        let missingBatchCompleted = $derived(missingBatchItems.filter((i) => i.status === "completed").length);
        let missingBatchFailed = $derived(missingBatchItems.filter((i) => i.status === "failed").length);
                let missingBatchExcluded = $derived(missingBatchItems.filter((i) => i.status === "excluded").length);
                let missingBatchDeleted = $derived(missingBatchItems.filter((i) => i.status === "deleted").length);
                        let missingBatchLimit = $state(200);
                        let missingBatchActiveItem = $derived(
                          missingBatchItems.find((i) => i.status === "uploading" || i.status === "onHold")
                        );
                        // Render a capped window with the active upload pinned first. Sorting and
                        // painting all 3,000+ rows on every status event is what made resume feel
                        // frozen; the rest stays in memory and pages in on demand.
                        let missingBatchPage = $derived.by(() => {
                          const active = missingBatchActiveItem;
                          const rest = active
                            ? missingBatchItems.filter((i) => i !== active).slice(0, missingBatchLimit - 1)
                            : missingBatchItems.slice(0, missingBatchLimit);
                          return active ? [active, ...rest] : rest;
                        });
                        let missingBatchHasMore = $derived(missingBatchItems.length > missingBatchPage.length);
    let missingSortedSnapshotItems = $derived.by(() => {
          const rank: Record<MissingStatus, number> = { active: 0, queued: 1, ready: 2 };
          return [...(missingSnapshot?.items ?? []), ...missingExtraItems].sort(
            (a, b) => rank[a.status] - rank[b.status] || b.modifiedMs - a.modifiedMs,
          );
        });
        // Logs missing outside the current batch. Once a batch finishes, the batch
        // list would otherwise stay visible and hide newer missing logs until restart.
        let missingBatchPaths = $derived(new Set(missingBatchItems.map((item) => item.path)));
        let missingOtherItems = $derived.by(() => {
          if (!missingSnapshot) return [];
          return missingSortedSnapshotItems.filter((item) => !missingBatchPaths.has(item.path));
        });
        let missingSnapshotLoadedCount = $derived(
          missingSnapshot ? missingSnapshot.items.length + missingExtraItems.length : 0,
        );
        let missingSnapshotHasMore = $derived(
          !!missingSnapshot && missingSnapshotLoadedCount < missingSnapshot.missingCount,
        );
        let missingBatchActive = $derived(
                  missingBatchItems.some((i) => i.status === "queued" || i.status === "uploading" || i.status === "onHold"),
                );
                let missingBatchPaused = $derived(uploadPaused && missingBatchUploading === 0);
        let missingCanStart = $derived(
          !!missingSnapshot &&
            !missingScanning &&
            !missingStarting &&
            !missingBatchActive &&
            ((missingSnapshot.readyCount ?? 0) > 0 ||
              (missingDeleteMinFight && (missingSnapshot.excludedMinFight ?? 0) > 0)),
        );
        let missingPrimaryLabel = $derived.by(() => {
          if (missingStarting) return "Preparing…";
          if (missingBatchActive) return "Uploading…";
          if (missingBatchPaused) return "Paused";
          if (
            missingDeleteMinFight &&
            missingSnapshot &&
            (missingSnapshot.readyCount ?? 0) === 0 &&
            (missingSnapshot.excludedMinFight ?? 0) > 0
          )
            return "Delete short logs";
          return "Start missing";
        });
        let missingBadgeLabel = $derived.by(() => {
          if (missingBatchItems.length === 0) {
            if (missingStartPaused && missingStartPending > 0) return `Queued ${missingStartPending}`;
            return String(missingSnapshot?.readyCount ?? 0);
          }
          if (missingBatchActive) {
                                return missingBatchUploading > 0
                                  ? `Uploading ${missingBatchUploading}`
                                  : `Queued ${missingBatchQueued}`;
                              }
                              if (missingBatchPaused) return "Paused";
                              if (
                                missingBatchItems.length > 0 &&
                                !missingBatchActive &&
                                !missingBatchPaused &&
                                missingOtherItems.length > 0
                              ) {
                                return `Other ${missingOtherItems.length}`;
                              }
                              if (missingBatchFailed > 0) return `Failed ${missingBatchFailed}`;
                              if (missingBatchDeleted > 0) {
                                return missingBatchCompleted > 0
                                  ? `Completed ${missingBatchCompleted} · Deleted ${missingBatchDeleted}`
                                  : `Deleted ${missingBatchDeleted}`;
                              }
                              return `Completed ${missingBatchCompleted}`;
        });
        let missingBadgeVisible = $derived(
              missingBatchItems.length > 0 || (missingSnapshot?.readyCount ?? 0) > 0,
            );
            let missingLoadedCount = $derived(
          missingBatchItems.length > 0
            ? missingBatchItems.length
            : missingSnapshot
              ? missingSnapshot.items.length + missingExtraItems.length
              : 0,
        );
        let missingHasMore = $derived(
          missingBatchItems.length === 0 &&
            !!missingSnapshot &&
            missingLoadedCount < missingSnapshot.missingCount,
        );

        function formatMissingBytes(bytes: number): string {
          if (bytes < 1024) return `${bytes} B`;
          const units = ["KB", "MB", "GB"];
          let value = bytes / 1024;
          let unit = 0;
          while (value >= 1024 && unit < units.length - 1) {
            value /= 1024;
            unit += 1;
          }
          return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
        }

        function formatMissingDate(ms: number): string {
          return new Date(ms).toLocaleString();
        }

        function missingBatchStatusLabel(status: MissingBatchStatus): string {
          switch (status) {
            case "queued":
              return "Queued";
            case "uploading":
              return "Uploading";
            case "completed":
              return "Completed";
            case "failed":
              return "Failed";
            case "onHold":
              return "On hold";
            case "excluded":
                          return "Excluded";
                        case "deleted":
                          return "Deleted";
                      }
                    }

        function missingBatchStatusIcon(status: MissingBatchStatus): string {
          switch (status) {
            case "queued":
              return "fa-hourglass-half";
            case "uploading":
              return "fa-spinner fa-spin";
            case "completed":
              return "fa-circle-check";
            case "failed":
              return "fa-triangle-exclamation";
            case "onHold":
              return "fa-pause";
            case "excluded":
                          return "fa-circle-slash";
                        case "deleted":
                          return "fa-trash-can";
                      }
                    }

        function updateMissingBatchStatus(path: string, status: MissingBatchStatus, error?: string | null) {
                      const idx = missingBatchItems.findIndex((item) => item.path === path);
                      if (idx === -1) return;
                      const current = missingBatchItems[idx];
                      const terminal: MissingBatchStatus[] = ["completed", "failed", "excluded", "deleted"];
                      const currentTerminal = terminal.includes(current.status);
                      const nextTerminal = terminal.includes(status);
                      // A terminal row is final; do not let a late duplicate/early stage event
                      // move it backwards. Terminal error text still refreshes if it's missing.
                      if (currentTerminal && !nextTerminal) return;
                                            const next = missingBatchItems.slice();
                                            next[idx] = { ...current, status, error: error ?? current.error };
                                            missingBatchItems = next;
                                          }

                    // Reconcile batch rows with the live queue and feed/history records.
                    // Start may enqueue a log and finish it before the frontend replaces the
                    // batch array, so a row can otherwise stay "Queued" forever and disable
                    // Start. This is idempotent and only touches rows still in flight.
                    function syncMissingBatchWithLiveState() {
                                          const queueByPath = new Map(uploadQueue.map((q) => [q.file_path, q.state]));
                                          // Build the record indexes once per sync. Looking each batch row up
                                          // with uploads.find/allHistory.find made every queue event O(batch *
                                          // uploads), which froze the app while a large missing batch drained.
                                          const uploadByPath = new Map(uploads.map((u) => [u.file_path, u]));
                                          const historyByPath = new Map(allHistory.map((h) => [h.file_path, h]));
                                          let changed = false;
                                          const next = new Array(missingBatchItems.length);
                                          for (let i = 0; i < missingBatchItems.length; i++) {
                                            const item = missingBatchItems[i];
                                            if (item.status === "completed" || item.status === "failed" || item.status === "excluded" || item.status === "deleted") {
                                              next[i] = item;
                                              continue;
                                            }
                                            const queueState = queueByPath.get(item.path);
                                            if (queueState === "active") {
                                              changed = true;
                                              next[i] = { ...item, status: "uploading" as MissingBatchStatus };
                                              continue;
                                            }
                                            if (queueState === "queued") {
                                              if (item.status !== "queued") {
                                                changed = true;
                                                next[i] = { ...item, status: "queued" as MissingBatchStatus };
                                              } else {
                                                next[i] = item;
                                              }
                                              continue;
                                            }
                                            const record = uploadByPath.get(item.path) ?? historyByPath.get(item.path);
                                            if (!record) {
                                              next[i] = item;
                                              continue;
                                            }
                                            if (record.status === "Completed" || record.status === "Duplicate") {
                                              changed = true;
                                              next[i] = { ...item, status: "completed" as MissingBatchStatus };
                                            } else if (record.status === "Failed") {
                                              changed = true;
                                              next[i] = { ...item, status: "failed" as MissingBatchStatus, error: record.error_msg ?? null };
                                            } else if (record.status === "On Hold") {
                                              changed = true;
                                              next[i] = { ...item, status: "onHold" as MissingBatchStatus, error: record.error_msg ?? null };
                                            } else if (record.status === "Skipped") {
                                                                                          const isDeleted = (record.error_msg ?? "").startsWith("Deleted:");
                                                                                          changed = true;
                                                                                          next[i] = {
                                                                                            ...item,
                                                                                            status: (isDeleted ? "deleted" : "excluded") as MissingBatchStatus,
                                                                                            error: record.error_msg ?? null,
                                                                                          };
                                                                                        } else if (record.status === "Processing" || record.status === "Uploading") {
                                              changed = true;
                                              next[i] = { ...item, status: "uploading" as MissingBatchStatus };
                                            } else {
                                              next[i] = item;
                                            }
                                          }
                                          if (changed) missingBatchItems = next;
                                        }

    async function refreshMissingLogs(options: { showLoading?: boolean } = {}) {
              const showLoading = options.showLoading ?? missingModalOpen;
              const seq = ++missingScanSeq;
              missingExtraItems = [];
              if (showLoading) {
                missingScanning = true;
                showModalActionStatus("Scanning…");
              }
              try {
                  const options: MissingScanOptions = {
                                  excludeConvergences: missingExcludeConvergences,
                                  // Skipped logs stay hidden while min-fight checking is on, and
                                  // come back when the user explicitly allows them to upload.
                                  includeMinFightSkipped: !missingExcludeMinFight,
                                };
                  const snapshot = await invoke<MissingLogsSnapshot>("scan_missing_logs", { options });
                  if (seq !== missingScanSeq) return;
            missingSnapshot = snapshot;
                  missingError = snapshot.error ?? "";
            } catch (e) {
              if (seq !== missingScanSeq) return;
              missingError = typeof e === "string" ? e : String(e);
            } finally {
                  // The latest scan owns the loading flag, even if it was started without a
                  // loading spinner. Otherwise a background scan can leave the flag stuck
                  // on and disable Rescan after a pause/resume.
                  if (seq === missingScanSeq) {
                    missingScanning = showLoading;
                    if (missingModalOpen) {
                      if (missingError) showModalActionStatus("Scan failed", 2400);
                      else showModalActionStatus("Scanned", 1600);
                    }
                  }
                }
              }

          async function showMissingMore() {
            if (missingLoadingMore || !missingSnapshot || !missingSnapshotHasMore) return;
            missingLoadingMore = true;
            try {
              const page = await invoke<MissingLogItem[]>("get_missing_logs_page", {
                              offset: missingSnapshotLoadedCount,
                              limit: 200,
                              options: {
                                excludeConvergences: missingExcludeConvergences,
                                includeMinFightSkipped: !missingExcludeMinFight,
                              },
                            });
            if (page.length > 0) missingExtraItems = [...missingExtraItems, ...page];
          } catch (e) {
            missingError = typeof e === "string" ? e : String(e);
          } finally {
            missingLoadingMore = false;
          }
        }

        function showMissingBatchMore() {
          if (missingLoadingMore) return;
          missingBatchLimit += 200;
        }

    async function openManageLogs(tab: "missed" | "category" = "category") {
          manageTab = tab;
          missingModalOpen = true;
          missingMinimized = false;
          missingExtraItems = [];
          categoryResetToken++;
          if (tab === "missed") {
            await refreshMissingLogs({ showLoading: true });
          }
        }

        async function refreshCategoryLogs() {
                          if (categoryRefreshing) return;
                          categoryRefreshing = true;
                          categoryRefreshToken++;
                          showModalActionStatus("Refreshing category…");
                          try {
                          await tick();
                          // Keep the spinner visible for a beat so a fast re-read doesn't look
                          // like the button did nothing.
                          await new Promise((resolve) => setTimeout(resolve, 180));
                        } finally {
                          categoryRefreshing = false;
                          if (missingModalOpen) showModalActionStatus("Refreshed", 1600);
                        }
                        }

    function minimizeMissingLogs() {
      missingMinimized = true;
    }

    function restoreMissingLogs() {
      missingMinimized = false;
    }

    async function closeMissingLogs() {
          if (modalActionTimer) clearTimeout(modalActionTimer);
          modalActionTimer = null;
          modalActionStatus = "";
          missingModalOpen = false;
          missingMinimized = false;
          missingExtraItems = [];
      if (missingScanButton) {
        await tick();
        missingScanButton.focus();
      }
    }

    async function startMissingUploads() {
          if (missingStarting || missingBatchActive) return;
                    missingStarting = true;
                              missingError = "";
          try {
            const result = await invoke<MissingStartResult>("start_missing_uploads", {
                          options: {
                                                      excludeConvergences: missingExcludeConvergences,
                                                      checkMinFight: missingExcludeMinFight,
                                                      deleteMinFight: missingDeleteMinFight,
                                                    },
                        });
            if (result.error) missingError = result.error;
            missingBatchLimit = 200;
                        missingBatchItems = result.items ?? [];
                                                            syncMissingBatchWithLiveState();
                                                missingExtraItems = [];
                                                const deletedCount = missingBatchItems.filter((i) => i.status === "deleted").length;
                                    missingStartPending = result.enqueued;
            missingStartPaused = result.paused;
            await refreshMissingLogs({ showLoading: false });
            const excluded = (result.excludedConvergences ?? 0) + (result.excludedMinFight ?? 0);
            if (result.enqueued > 0) {
              showToast(
                result.paused
                  ? `Queued ${result.enqueued} missing log${result.enqueued === 1 ? "" : "s"} — uploads stay paused.${excluded > 0 ? ` ${excluded} excluded.` : ""}${deletedCount > 0 ? ` ${deletedCount} deleted.` : ""}`
                  : `Queued ${result.enqueued} missing log${result.enqueued === 1 ? "" : "s"}.${excluded > 0 ? ` ${excluded} excluded.` : ""}${deletedCount > 0 ? ` ${deletedCount} deleted.` : ""}`,
                result.paused ? "default" : "success",
              );
            } else if (!result.error) {
              showToast(
                excluded > 0
                  ? `Nothing to upload — ${excluded} log${excluded === 1 ? "" : "s"} excluded by the filters.`
                  : "No missing logs to upload.",
                "default",
              );
            }
          } catch (e) {
            missingError = typeof e === "string" ? e : String(e);
          } finally {
                      missingStarting = false;
                    }
                  }

              async function deleteShortLogsNow() {
                                  if (deletingShortLogs) return;
                                  deletingShortLogs = true;
                                  deleteShortLogsError = "";
                                  deleteShortLogsSummary = "";
                                  deleteShortLogsDetail = "";
                                  try {
                                    const result = await invoke<MinFightDeleteResult>("delete_min_fight_logs");
                                    const referenced = result.items.filter((item) => item.kept && item.error?.startsWith("Referenced by")).length;
                                    const cleared = result.items.filter((item) => item.kept && item.error === "No longer short; marker cleared.").length;
                                    const gone = result.items.filter((item) => item.kept && item.error === "File is already gone; marker cleared.").length;
                                    const otherKept = Math.max(0, result.kept - referenced - cleared - gone);
                                    const firstFailed = result.items.find((item) => !item.deleted && !item.kept && item.error)?.error ?? "";
                                    const summary = (result.deleted > 0
                                                            ? `Deleted ${result.deleted}. Kept ${result.kept}: ${referenced} referenced, ${cleared} no longer short (marker cleared), ${gone} already gone${otherKept ? `, ${otherKept} other` : ""}.`
                                                            : `Nothing deleted. Kept ${result.kept}: ${referenced} referenced, ${cleared} no longer short (marker cleared), ${gone} already gone${otherKept ? `, ${otherKept} other` : ""}.`) +
                                                          (cleared > 0
                                                            ? ` ${cleared} previously hidden long log${cleared === 1 ? "" : "s"} that were actually long are now visible as missed.`
                                                            : "");
                                    const detail = firstFailed || (result.deleted === 0
                                      ? result.items.find((item) => item.kept && item.error && !item.error.startsWith("Referenced by") && item.error !== "No longer short; marker cleared." && item.error !== "File is already gone; marker cleared.")?.error ?? ""
                                      : "");
                                    deleteShortLogsSummary = summary;
                                    deleteShortLogsDetail = detail;
                                    if (result.deleted > 0) {
                                      showToast(
                                                                `${summary}${result.failed > 0 ? ` ${result.failed} failed.` : ""}`,
                                                                "success",
                                                              );
                                    } else {
                                      deleteShortLogsError = detail;
                                    }
                                    await refreshMissingLogs({ showLoading: false });
                                  } catch (e) {
                                    deleteShortLogsError = typeof e === "string" ? e : String(e);
                                  } finally {
                                    deletingShortLogs = false;
                                  }
                                }

              function requestDeleteShortLogs() {
                    if (deletingShortLogs || missingBatchActive || missingStarting) return;
                    const count = missingSnapshot?.excludedMinFight ?? 0;
                                        if (count <= 0) return;
                                        openConfirm(
                                          "Delete marked logs?",
                                          `${count} log${count === 1 ? "" : "s"} ${count === 1 ? "is" : "are"} marked as min-fight skips. The app will delete only the ones actually shorter than your ${min_log_seconds}-second limit. Referenced files and longer files will be kept, and stale markers will be cleared. This cannot be undone.`,
                                          () => deleteShortLogsNow(),
                                        );
                  }

              function requestStartMissingUploads() {
                    if (missingStarting || missingBatchActive) return;
                    const count = missingSnapshot?.excludedMinFight ?? 0;
                    const ready = missingSnapshot?.readyCount ?? 0;
                    if (missingDeleteMinFight && count > 0) {
                      openConfirm(
                                              "Delete marked logs before upload?",
                                              `${count} log${count === 1 ? "" : "s"} ${count === 1 ? "is" : "are"} marked as min-fight skips. Only the ones actually shorter than your ${min_log_seconds}-second limit will be deleted; referenced and longer files will be kept, and stale markers will be cleared. ` +
                                                (ready > 0
                                                  ? `${ready} ready log${ready === 1 ? "" : "s"} will be uploaded after that.`
                                                  : "There are no ready logs to upload."),
                                              () => startMissingUploads(),
                                            );
                      return;
                    }
                    startMissingUploads();
                  }

              async function pauseMissingUploads() {
      try {
        await invoke("pause_uploads");
        uploadPaused = true;
        await refreshMissingLogs({ showLoading: false });
        showToast("Uploads paused.", "default");
      } catch (e) {
        missingError = typeof e === "string" ? e : String(e);
      }
    }

    async function resumeMissingUploads() {
      try {
        await invoke("resume_uploads");
        uploadPaused = false;
        missingStartPaused = false;
        missingStartPending = 0;
        await refreshMissingLogs({ showLoading: false });
        showToast("Uploads resumed.", "success");
      } catch (e) {
        missingError = typeof e === "string" ? e : String(e);
      }
    }

    function handleMissingKeydown(e: KeyboardEvent) {
      if (e.key !== "Escape" || !missingModalOpen) return;
      e.preventDefault();
      if (missingMinimized) restoreMissingLogs();
      else closeMissingLogs();
    }

  function enqueueDpsRetry(file_path: string) {
    if (!dpsQueue.includes(file_path)) {
      const freshBatch = dpsQueue.length === 0 && !dpsQueueRunning;
      dpsQueue = [...dpsQueue, file_path];
      if (freshBatch) dpsQueueDone = 0; // reset progress for a new drain
    }
    processDpsQueue();
  }

  async function processDpsQueue() {
    if (dpsQueueRunning) return;
    if (dpsQueue.length === 0) return;
    const dpsStatus = (dpsReportStatus as string);
    // Pause during any non-online dps.report state; queue persists until recovery.
    if (dpsStatus !== "online") return;
    dpsQueueRunning = true;
    try {
      while (dpsQueue.length > 0) {
        const dpsStatusNow = (dpsReportStatus as string);
        if (dpsStatusNow !== "online") break; // pause; remaining stays queued
        const fp = dpsQueue[0];
        // Skip if dps.report already succeeded for this log (avoids redundant re-upload)
        const rec = uploads.find((u) => u.file_path === fp) ?? allHistory.find((h) => h.file_path === fp);
        if (rec && rec.url && rec.status === "Completed") {
          dpsQueueDone += 1;
          dpsQueue = dpsQueue.slice(1);
          continue;
        }
        await invoke("trigger_manual_upload", { filePath: fp })
          .catch((e) => console.error("dps.report retry failed:", e));
        // Let the upload-status event land so `uploads`/`allHistory` reflect the
        // new status before we decide whether this slot is resolved.
        await new Promise((r) => setTimeout(r, 50));
        // After the upload attempt, inspect the live feed/history record for this path.
        // A terminal/logless state means this queue slot is resolved—drain it so the
        // sidebar counter doesn't persist after success (including 422 duplicate).
        const record = uploads.find((u) => u.file_path === fp) ?? allHistory.find((h) => h.file_path === fp);
        const terminal = !record || ["Completed","Duplicate","Failed","Processing","Skipped"].includes(record.status);
        if (terminal) {
          dpsQueueDone += 1;
          dpsQueue = dpsQueue.slice(1);
        } else if (record.status === "On Hold") {
          // Recovery didn't resolve it yet; pause this slot and let the 20s
          // safety net retry later. Draining here caused an infinite loop +
          // counter inflation (re-enqueue on every poll).
          break;
        }
        await new Promise((r) => setTimeout(r, DPS_RETRY_GAP_MS)); // spacing + UI paint
      }
    } finally {
      dpsQueueRunning = false;
    }
  }

  function enqueueWingmanRetry(file_path: string) {
    if (!wingman_enabled) return; // Wingman disabled — no retries
    const rec = allHistory.find((h) => h.file_path === file_path) ?? uploads.find((u) => u.file_path === file_path);
    if (rec?.is_wvw) return; // WvW logs are excluded from Wingman
    if (wingmanQueue.includes(file_path)) return;
    const freshBatch = wingmanQueue.length === 0 && !wingmanQueueRunning;
    wingmanQueue = [...wingmanQueue, file_path];
    if (freshBatch) wingmanQueueDone = 0; // reset progress for a new drain
    processWingmanQueue();
  }

  async function processWingmanQueue() {
    if (wingmanQueueRunning) return;
    if (wingmanQueue.length === 0) return;
    wingmanQueueRunning = true;
    try {
      while (wingmanQueue.length > 0) {
        const fp = wingmanQueue[0];
        // Respect exponential backoff: skip if not yet due.
        const due = wingmanRetryAt[fp] ?? 0;
        if (Date.now() < due) {
          // Move to back of queue and wait briefly.
          wingmanQueue = [...wingmanQueue.slice(1), fp];
          await new Promise((r) => setTimeout(r, 1000));
          continue;
        }
        if ((wingmanStatus as string) === "offline") {
          await new Promise((r) => setTimeout(r, 2000));
          continue;
        }
        wingmanUi[fp] = "sending";
        const hasUrl = allHistory.find((h) => h.file_path === fp)?.url;
        const cmd = (hasUrl && dpsReportStatus === "online") ? "retry_wingman_import" : "retry_wingman_raw_upload";
        await invoke(cmd, { filePath: fp })
          .catch((e) => { console.error("Wingman retry failed:", e); showToast(`Wingman upload failed: ${e}`, "default"); })
          .finally(() => { wingmanUi[fp] = null; });
        // Apply exponential backoff if still failed.
        const rec = allHistory.find((h) => h.file_path === fp);
        if (rec?.wingman_status === "failed") {
          const n = (wingmanRetryCount[fp] ?? 0) + 1;
          wingmanRetryCount[fp] = n;
          const base = 20000 * Math.pow(2, n - 1);
          const jitter = base * (0.8 + Math.random() * 0.4); // ±20%
          const delay = Math.min(jitter, 300000);
          wingmanRetryAt[fp] = Date.now() + delay;
        } else {
          // Success: clear backoff.
          wingmanRetryCount[fp] = 0;
          wingmanRetryAt[fp] = 0;
        }
        wingmanQueueDone += 1;
        wingmanQueue = wingmanQueue.slice(1);
        await new Promise((r) => setTimeout(r, WM_SEND_GAP_MS)); // spacing + UI paint
      }
    } finally {
      wingmanQueueRunning = false;
    }
  }

  // Manual retry: enqueue instead of firing immediately (subsumes the offline
    // guard — queued items simply wait for recovery).
    function sendToWingman(file_path: string) {
      if (wingmanUi[file_path] === "sending") return;
      enqueueWingmanRetry(file_path);
    }

    // Pending/Queued badge click (and the background safety net): ask Wingman for
      // the current truth, then recover if it is still in flight or was not found.
      // The retry path prechecks checkLogQueuedOrDB / checkUpload, so this is safe
      // for a log that is already queued or imported — it will just confirm the
      // state instead of duplicating. The result is patched into the rendered
      // history/filter arrays immediately so the badge updates without a filter
      // change or a full page reload.
      function verifyWingmanLog(file_path: string, manual: boolean) {
        if (wingmanUi[file_path] === "verifying") return;
        const now = Date.now();
        const cooldown = manual ? wingmanManualCooldown : verifyCooldown;
        const cooldownMs = manual ? WM_MANUAL_VERIFY_COOLDOWN_MS : WM_AUTO_VERIFY_COOLDOWN_MS;
        if (cooldown[file_path] && now - cooldown[file_path] < cooldownMs) {
          if (manual) showToast("Wingman is already being checked — give it a few seconds.", "default");
          return;
        }
        cooldown[file_path] = now;
        wingmanUi[file_path] = "verifying";
        invoke<string>("verify_wingman_status", { filePath: file_path })
          .then((result) => {
            if (result === "imported" || result === "queued" || result === "failed" || result === "in_progress") {
              updateLogInUploads(file_path, (l: any) =>
                l.wingman_status === result ? l : { ...l, wingman_status: result },
              );
            }
            if (result === "unavailable") {
              showToast("Wingman is unavailable right now — try again in a moment.", "default");
            } else if (manual && (result === "in_progress" || result === "failed")) {
              sendToWingman(file_path);
            }
          })
          .catch((e) => {
            console.error("Wingman verify failed:", e);
            showToast(`Could not check Wingman: ${e}`, "default");
          })
          .finally(() => {
            wingmanUi[file_path] = null;
          });
      }

      function verifyAndRecoverWingman(file_path: string) {
        verifyWingmanLog(file_path, true);
      }

  let wingmanRetryCooldown = $state<Record<string, number>>({});
  // On Wingman recovery, sweep all failed logs into the queue. Jitter spreads
  // client start times so recovery doesn't trigger a synchronized herd.
  // A per-log cooldown prevents the same failing log from being re-enqueued
  // on every recovery blip (which caused an infinite retry loop + drawer spam).
  function enqueueAllFailedOnRecovery() {
    if (wingmanStatus !== "online") return; // defer until online
    const COOLDOWN_MS = 300000; // 5 min
    const now = Date.now();
    const collectFailed = (logs: UploadRecord[]) =>
      logs.filter((h) => h.wingman_status === "failed" && !h.is_wvw && !h.is_convergence && !h.is_story && !(wingmanRetryCooldown[h.file_path] && now - wingmanRetryCooldown[h.file_path] < COOLDOWN_MS)).map((h) => h.file_path);
    const failedSet = new Set<string>();
    for (const fp of collectFailed(allHistory)) failedSet.add(fp);
    for (const fp of collectFailed(uploads)) failedSet.add(fp);
    for (const s of sessions) {
      for (const fp of collectFailed(s.logs ?? [])) failedSet.add(fp);
      for (const sf of s.subfolders ?? []) {
        for (const fp of collectFailed(sf.logs ?? [])) failedSet.add(fp);
      }
    }
    const failed = [...failedSet];
    if (failed.length === 0) return;
    const jitter = Math.floor(Math.random() * 15000);
    setTimeout(() => {
      for (const fp of failed) {
        wingmanRetryCooldown[fp] = Date.now();
        enqueueWingmanRetry(fp);
      }
    }, jitter);
  }

  // Manual "Retry all failed" (sidebar button): enqueue every failed log NOW,
  // no jitter — the user explicitly asked, so no herd-avoidance delay needed.
  // NOTE: failedWingmanCount ($derived on allHistory) is defined after allHistory
  // is declared, further down — it can't live here (used-before-declaration).
  function retryAllFailedWingman() {
    for (const h of allHistory) {
      if (h.wingman_status === "failed" && !h.is_wvw && !h.is_convergence && !h.is_story) enqueueWingmanRetry(h.file_path);
    }
  }

  // Plain-language failure hints for common backend/network issues.
  function likelyCause(log: UploadRecord): string | null {
    const raw = (log.error_msg ?? "") as string;
    const r = String(raw).toLowerCase();
    if (!raw) return null;
    if (/already upload|422|duplicate|exists/i.test(r)) return "This log was already uploaded to dps.report.";
    if (/wingman|gw2wingman/i.test(r) && /offline|unreachable|5\d\d|connect/i.test(r)) return "GW2 Wingman is unreachable right now.";
    if (/dps\.report|uploadcontent|5\d\d|connect/i.test(r)) return "dps.report is unreachable right now.";
    if (/timeout|timed?\s*out/i.test(r)) return "The upload took too long — likely a temporary network hiccup.";
    if (/eiu|elite\s*insight|pars/i.test(r)) return "Elite Insights couldn’t parse this log.";
    if (/io|enoent|eacces|permission|read/i.test(r)) return "The app couldn’t read the log file.";
    if (/cancel|cancelled/i.test(r)) return "The upload was cancelled before it finished.";
    return raw;
  }

  // ─── Void Lounge (VL) ranks ────────────────────────────────────────────────
  interface VlRankDef {
    id: string;
    label: string;
    icon: string;
    text_color: string;
    bg_color: string;
    description: string;
    url: string | null;
    auto: string | null;
  }
  interface VlEncounter {
    key: string;
    display: string;
    ranks: VlRankDef[];
    aliases?: string[];
    cm_only?: boolean;
    lcm_only?: boolean;
  }
  function vlEncounterFor(log: UploadRecord): VlEncounter | undefined {
    const key = normalizeBoss(log.boss_name);
    // For LCM logs, prefer the LCM-specific encounter if one exists for this boss.
    if (log.is_lcm === true) {
      const lcmMatch = vlCatalog.find((e) => e.lcm_only === true && (e.key === key || (e.aliases ?? []).includes(key)));
      if (lcmMatch) return lcmMatch;
      // No LCM-specific encounter — LCM logs don't fall back to CM encounters.
      return undefined;
    }
    // Fall back to the default (CM or mode-agnostic) encounter.
    return vlCatalog.find((e) => e.key === key || (e.aliases ?? []).includes(key));
  }
  let vlCatalog = $state<VlEncounter[]>([]);
  invoke("get_vl_rank_catalog").then((c) => { vlCatalog = c as VlEncounter[]; }).catch(() => {});

  /** Ranks for the VL Rank FilterBar dropdown, filtered by the current cmMode. */
  function vlDropdownRanks(cmMode: "all" | "cm" | "lcm" | "normal" | "quickplay"): { id: string; label: string; icon: string }[] {
    const visible = vlCatalog.filter((e) => {
      if (cmMode === "cm") return !e.lcm_only;
      if (cmMode === "lcm") return !e.cm_only;
      return true; // "all" | "normal" | "quickplay" — show everything
    });
    return visible.flatMap((e) => e.ranks.map((r) => ({ id: r.id, label: r.label, icon: r.icon })));
  }

  // Installed app version (from tauri.conf.json), shown in Settings next to "Check for updates".
  let appVersion = $state<string>("…");
  getVersion().then((v) => { appVersion = v; }).catch(() => {});

  // Elite Insights release version (kept in sync when the bundled EI is bumped).
  const EI_VERSION = "3.34.0.0";

  // Update native window title with version when appVersion changes
  $effect(() => {
    if (appVersion && appVersion !== "…") {
      getCurrentWindow().setTitle(`Portal Protocol v${appVersion}`).catch(() => {});
    }
  });

  // Patch notes versions registry (newest first). `image` is an optional
  // screenshot bundled in /static, shown above the notes in the modal + history panel.
  type PatchNoteItem = { title: string; desc: string; url?: string };
  type PatchNoteCategory = { category: string; items: PatchNoteItem[] };
  type PatchNoteVersion = { version: string; date: string; image?: string; notes: PatchNoteCategory[] };
  const PATCH_NOTES_DATA: PatchNoteVersion[] = [
        {
                version: "0.9.1",
                date: "December 2026",
                notes: [
                  {
                    category: "👥 Who this update is for",
                    items: [
                      { title: "Already on 0.9.0", desc: "The Missing Logs scanner, sequential batch uploads, and Min fight skips are already in your app. The new thing in 0.9.1 is the option to delete short logs instead of skipping them, plus the Delete N now button, and a new Sound card with four built-in sounds, volume, and optional custom MP3/WAV." },
                                            { title: "Updating from 0.8.9", desc: "The Missing Logs scanner/batch, Min fight skips, and the delete option are all new in 0.9.1. You'll also get one-time data organization, independent Upload Feed cards, clearer delete actions, broader export/import, faster History/settings saves, and the new Sound card." },
                      { title: "Either way", desc: "The first launch migrates folders, Upload Feed order, deleted-path list, and min-fight skips once. Existing logs, folders, and feed should be unchanged; old JSON files remain as rollback copies. Deleting is opt-in: opening the app or scanning with the delete option unchecked does not delete anything." }
                    ]
                  },
                  {
                    category: "⚙️ Settings recovery and Manage Logs",
                    items: [
                      { title: "Config repair and merge", desc: "If config.json is missing, incomplete, or unreadable, the app backs it up before repair, fills only missing settings from the newest useful backup, and never overwrites values already present. Folders and squad plans are not copied from old JSON because the database is authoritative. If there is no readable config and no usable backup, it uses defaults in memory and leaves the bad file in place." },
                      { title: "Manage Logs Category tab", desc: "Manage Logs now opens on a read-only Category browser of History and saved folders, grouped by encounter with counts and collapsed by default. It does not upload, delete, or change the queue. Missed Logs still owns scanning, batches, pause/resume, and min-fight deletion." },
                      { title: "Clearer Refresh/Rescan feedback", desc: "Refresh and Rescan show their busy state and a status line: Refreshing… or Scanning…, then Refreshed or Scanned, or Scan failed. Opening and closing the Manage Logs window now slides the card; reduced-motion users get no movement." }
                    ]
                  },
                  {
                    category: "🗄️ Data organization and Feed independence",
                    items: [
                      { title: "One-time data setup", desc: "After installing 0.9.1, open the app once and let it finish. It may take a little longer than usual on this first open while it copies your existing folders, Upload Feed order, deleted-path list, and min-fight skips into the new storage. This happens once; later launches are normal. Your existing logs, folders, and feed should be unchanged, and the old JSON files are left in place as a rollback copy." },
                      { title: "Feed cards are independent", desc: "The Upload Feed now keeps its own snapshot of each card, so it can still show a log after its History row is removed. If a Feed entry has no matching record, it shows an explicit Missing from History row instead of disappearing. Feed entries are no longer filtered out just because a log is in a Folder or missing from History." },
                      { title: "Clearer delete actions", desc: "Remove from Feed affects only the Feed. Delete from History removes the History row and leaves the file, Feed, and Folders alone. Delete log and file removes the History row and the .evtc/.zevtc file but leaves Feed/Folder entries. Remove from Feed stops the watcher from re-adding the log." }
                    ]
                  },
                  {
                    category: "🗑️ Delete short logs instead of skipping",
                    items: [
                      { title: "Delete option in Missed logs", desc: "When Check min-fight on upload is on, a new checkbox lets you delete logs under the Min fight limit instead of skipping them. With Start missing, longer logs upload normally and short logs are deleted from the log folder. Delete N now deletes the currently hidden short logs immediately, without starting an upload. This is new in 0.9.1." },
                      { title: "Safety checks", desc: "Short logs are measured with the full log parse, not a quick guess. A log is deleted only when its measured fight time is below your Min fight limit. Files that cannot be parsed, are not regular .evtc/.zevtc files, are referenced by History/Feed/Folder/Session, or are outside the configured log folder are left in place. Deletion is permanent; there is no trash or undo. Skip-only mode is still available." },
                      { title: "Who gets this", desc: "If you downloaded 0.9.0, this is new in 0.9.1. If you are updating from 0.8.9 to 0.9.1, the Missing Logs scanner/batch, Min fight skips, and this delete option are all new. Upgrading does not turn deletion on by default; you must choose it. Manual uploads are exempt, and if Min fight is 0 the option is disabled." }
                    ]
                  },
                  {
                    category: "📤 Portable export/import and performance",
                    items: [
                      { title: "Export/import includes more data", desc: "Export now includes Folders/Subfolders, the Upload Feed (including missing entries), deleted-path suppression, and min-fight skip reasons with durations/limits, not just settings. Import replaces those stores with the exported snapshot and creates a backup first. It is a restore of that export, not a merge with current data." },
                      { title: "Snappier History and settings saves", desc: "Favorite toggles, notes, status changes, ranks, and single-log updates now write only the affected row(s) instead of rewriting the whole History table. Settings saves no longer rewrite the folder list or embed large folder arrays. VL rank sync still updates History and any Folder copies, so folder-only logs can still carry ranks." }
                    ]
                  },
                  {
                    category: "🔊 Sounds",
                    items: [
                      { title: "Built-in sounds and volume", desc: "Four built-in upload sounds (Classic Chime default, Soft Bell, Rising Two-Note, Success Arpeggio) with a 0-100 volume slider (default 70). Preview and uploads use the same volume." },
                      { title: "Test/Stop and custom sound", desc: "Test/Stop previews the selected sound even when upload sounds are off. Import an MP3/WAV custom sound (5 MB max, 10 seconds max); it is copied into the app config sounds folder and shown by filename, with Replace and Remove." },
                      { title: "Cooldown, fallback, and scope", desc: "Logs finishing within 250 ms share one sound. If a custom file is missing or cannot be decoded, the app falls back to the selected built-in. Uploads play only on successful completion; failed and On Hold uploads stay silent. Custom audio is local-only and not included in Settings export/import." }
                    ]
                  },
                  {
                    category: "🐞 Fixes",
                    items: [
                      { title: "Multi-phase duration (e.max(e) → e.max(t))", desc: "A bug in the full-scan duration calculation used the current end value instead of the latest one. A 91-second log could be measured as about 10 seconds, so valid long logs could be skipped by Min fight. The app now uses the final combat-end marker and seeks to the start of the file before the full scan. New uploads and missed-log scans use the fixed calculation; the regression test covers a 91s first end marker followed by a 100s later marker." },
                      { title: "Min-fight checks", desc: "Min-fight checks use the full log parse, so valid logs are less likely to be skipped as too short. Short logs are recorded with the measured duration and limit." },
                      { title: "Unreadable failed logs", desc: "The History Delete Unparseable Failed Logs button now includes logs that could not be read because they were locked, empty, or permission denied. If the file is still locked, the History entry is kept and the cleanup reports the error instead of deleting it." },
                      { title: "Feed and queue polish", desc: "The Feed shows a clear Missing from History panel when needed, filter changes apply reliably, and the upload queue shows the actual skip reason such as Min fight: 7.0s (limit 10s)." }
                    ]
                  },
                  {
                    category: "💬 Feedback & Requests",
                    items: [
                      { title: "Get in Touch", desc: "Something look wrong, or is there a mechanic you'd like added? DM me on Discord — Mestiak. Bug reports and requests are both welcome." }
                    ]
                  }
                ]
              },
        {
                version: "0.9.0",
              date: "December 2026",
              notes: [
                {
                  category: "🧭 Boon Uptime — Provider Icons",
                  items: [
                    {
                      title: "Quickness & Alacrity Icons for Boon Providers",
                      desc: "Open any log card and press Stats, then go to Boon Uptime. Players who generate Quickness or Alacrity now show the matching icon next to their name. Icons are based on outgoing boon generation (at least 20%), so players who only consume boons show nothing, and the icons follow the selected phase. There is no healer distinction: any provider gets the regular Quickness or Alacrity icon."
                    }
                  ]
                },
                {
                  category: "📥 Missing Logs",
                  items: [
                    { title: "Scan and Upload Missing Logs", desc: "Open the Uploads tab and press Scan Missing Logs. It finds .evtc/.zevtc files still on disk that are not in History and are not already queued or uploading. You can exclude convergences and choose whether to check Min fight on upload, then press Start missing to upload them in order. Missing logs upload as a sequential batch with pause/resume and per-log status." },
                    { title: "On Hold When dps.report Is Down", desc: "If dps.report is unavailable, missing-log uploads can be parked On Hold instead of being marked failed or lost. The logs stay in the batch so you can see what happened and recover them when the service is back." }
                  ]
                },
                {
                  category: "💬 Feedback & Requests",
                  items: [
                    { title: "Get in Touch", desc: "Something look wrong, or is there a mechanic you'd like added? DM me on Discord — Mestiak. Bug reports and requests are both welcome." }
                  ]
                }
              ]
            },
            {
              version: "0.8.9",
              date: "December 2026",
              notes: [
          {
            category: "✨ New Encounter",
          items: [
            { title: "Freezie — Secret Lair of the Snowmen", desc: "The Wintersday strike now has a personalized Freezie photo/icon, a Wintersday category, the Secret Lair of the Snowmen header, and the boss name Freezie." }
          ]
        },
        {
          category: "🧾 Log Formatter",
          items: [
            { title: "Composer Modal", desc: "Format selected logs for Discord in a composer: remove or restore individual logs, set a custom header, include results, convergence time, boss time, dates, specs or the best pull, and view a live rendered or code preview. It reports omitted logs, splits content that exceeds Discord's 2000-character limit, and downloads a .txt file." },
            { title: "History Toolbar", desc: "The History toolbar stays visible while scrolling and now includes a Log Formatter button, so you can format the logs you are viewing without leaving the tab." }
          ]
        },
        {
          category: "🧭 History Filtering",
          items: [
            { title: "Filter Your History", desc: "The History tab now filters by result (success or failed), encounter type (raid, strike, fractal, convergence), mode (Normal, CM, LCM, Quick Play), boss, rank, profession, date range (including custom), has notes/favorites, and free text for a boss, player or account. The Filters button shows how many filters are active, and Clear All Filters resets them." },
            { title: "Counts That Match", desc: "The counter now shows how many logs match your filters, for example \"Showing 2280 of 4493\", instead of the number on the current page. You can see at a glance how much of your history a filter covers." },
            { title: "Faster History Loading", desc: "The History tab now asks the database for just the 25 logs on the current page and runs the filter there, so opening History or changing a filter no longer waits for all of your logs to be read first." }
          ]
        },
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Old Lion's Court CM Logs", desc: "CM logs for Old Lion's Court were being shown as Normal Mode. The parser now recognizes all three color variants in both modes, so those logs show the correct mode and CM badges." },
            { title: "Skipped Logs Say Why", desc: "When a log is skipped because it is already in your history, the queue row now says so under the file name, and the message explains it instead of looking like a generic queue update." },
            { title: "No Stale Content When Switching Tabs", desc: "Switching between Uploads, Analytics, History and the other tabs no longer leaves the previous view on screen for a moment, such as content appearing at the bottom before the new view settles. The views now transition in the same space." },
            { title: "Best Pull Line", desc: "The Best Pull line now handles fights without HP and uses consistent wording, so it does not show a misleading number or disappear on supported logs." },
            { title: "Preview Position", desc: "Toggling Log Formatter options no longer displaces the preview to the bottom; it stays in place while the formatted output updates." },
            { title: "Accessibility & Copy Status", desc: "Screen-reader labels on the formatter controls are clearer, and the copy/split status announces when output is too long for one message or when a split is active." }
          ]
        },
        {
          category: "💬 Feedback & Requests",
          items: [
            { title: "Get in Touch", desc: "Something look wrong, or is there a mechanic you'd like added? DM me on Discord — Mestiak. Bug reports and requests are both welcome." }
          ]
        }
      ]
    },
    {
      version: "0.8.3",
      date: "November 2026",
      notes: [
        {
          category: "📊 Stats — Phases on Every Boss",
          items: [
            { title: "Pick a Phase", desc: "The Stats window has a phase selector: Full Fight, plus every phase Elite Insights found (100%–70%, burn windows, add phases). Every number in the window follows the phase you pick." },
            { title: "Per 10 min", desc: "Rescales damage to a per-10-minute rate, so a short pull and a long one can be compared fairly." }
          ]
        },
        {
          category: "🛡️ Defense Tab",
          items: [
            { title: "Defensive MVP", desc: "The top three players on a defensive score: how much damage they avoided, and how rarely they went down or died. Gold, silver and bronze cards." },
            { title: "Damage Taken", desc: "How much damage each player took. Least taken ranks first." },
            { title: "Hits Mitigated", desc: "Hits that never landed: blocked, evaded, dodged, or made invulnerable." },
            { title: "Downed", desc: "How many times each player went down, and how long they spent down." },
            { title: "CC Received", desc: "How many times each player was crowd controlled, and for how long." },
            { title: "Barrier", desc: "Damage absorbed by barrier." },
            { title: "Down Recap", desc: "The boss's icon beside the three skills that took the most players down, with how many went down to each and how many of those died." },
            { title: "Downs", desc: "Every down in the fight, in order: the time, the profession, and the player." },
            { title: "Deaths", desc: "Every death in the fight, in order, with the skill that caused it." },
            { title: "Mitigation Matrix", desc: "One row per player: blocked, evaded, dodged, invuln, interrupted, downed and dead, shaded so the outliers stand out. Click a row for that player's full damage split." }
          ]
        },
        {
          category: "💚 Support Tab",
          items: [
            { title: "Support MVP", desc: "The top three players on cleanses, breakbar damage, revives and boon strips." },
            { title: "Cleanses", desc: "Conditions removed from allies." },
            { title: "Breakbar Damage", desc: "Damage dealt to enemy CC bars — the real crowd-control contribution, and the same 'Breakbar' number Elite Insights shows under Damage Stats." },
            { title: "Boon Strips", desc: "Enemy boons removed." },
            { title: "Revives", desc: "Players resurrected, and the time spent resurrecting them." },
            { title: "Stun Breaks", desc: "Stuns removed from allies." },
            { title: "Boons Generated", desc: "Who gave the squad its boons, with a chip per boon and the uptime they provided." },
            { title: "Support Detail", desc: "The same numbers laid out as one table." },
            { title: "Healing", desc: "Not shown — Elite Insights only reports it when its healing module is enabled, and it is off for these logs." }
          ]
        }
      ]
    },
    {
      version: "0.8.8",
      date: "November 2026",
      notes: [
        {
          category: "🌐 External Logs — New Tab",
          items: [
            { title: "Analyze shared log links", desc: "The new External tab reads GW2 Wingman links and shows a log card with the same badges, fight time, player count and HP styling as the regular feed. Check Stats opens the usual Stats modal, including its encounter-specific tabs." },
            { title: "Find on Wingman", desc: "Paste a dps.report link to see whether Wingman already has the fight. If it does, its log is added so you can open it with Check Stats. If it does not, the tab says so and offers an explicit Import button. Nothing is queued automatically and nothing is polled. Direct dps.report fetching is disabled for now because that site returned HTTP 403; the code stays behind a feature flag." },
            { title: "Saved workspace", desc: "External cards persist across restarts with their notes, source link and last-checked time. Raw Elite Insights JSON is cached on disk and parsed stats use the compact cache, so reopening Check Stats is fast. Service status shows an outage banner when Wingman is down." },
            { title: "Card polish", desc: "Buttons have clear hover, press and loading states. Failed-log HP uses the red heart icon in the same row as fight time and player count. Not on Wingman yet is orange, Already queued on Wingman is bold white, and the Opening stats toast is green. Deleting a saved log now collapses its card smoothly before it disappears." }
          ]
        },
        {
          category: "🐉 Multi-Boss Encounters",
          items: [
            { title: "Dragon Council strip", desc: "Harvest Temple / The Dragonvoid shows the same per-dragon and interphase strip as the regular cards, with cleared state, remaining HP and a check or cross mark. A compact cached version appears quickly." },
            { title: "Per-target HP rows", desc: "Twin Largos, Statue of Darkness, Voice & Claw, Conjured Amalgamate, Aetherblade Hideout and Old Lion's Court show each target separately instead of one misleading HP number. Old Lion's Court also shows its phase and CC-wipe flag. The single boss HP line is hidden for these fights." },
            { title: "Boss ID audit", desc: "Wingman trigger IDs and Elite Insights species IDs are separate namespaces that overlap; mixing them could label Twin Largos as Conjured Amalgamate. External cards now use Wingman's own ID list. All 63 Wingman boss IDs are covered, including two IDs above 65,535 that used to be truncated. Regular uploads were unaffected because they take their names from the EVTC file and dps.report's API." }
          ]
        },
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Boss HP Shows the Boss", desc: "On fights with summoned adds, the remaining-HP number could come from a minion instead of the boss — an Adina wipe showed 12% where the boss was at 7%, and some Qadim wipes showed a damaged add instead of an untouched boss. The app now reads the main boss directly. Logs saved before this fix keep their old number until they are processed again." },
            { title: "Large Wingman JSON downloads", desc: "Full reports of 35 MB or more used to fail because a 30-second timeout cut the stream off. Downloads now have a longer timeout." },
            { title: "Boss names from IDs", desc: "Several species-to-name entries were wrong (Voice & Claw, Boneskinner, Eparch, the eyes and others). They now match Elite Insights' species table, with icon aliases for the canonical names." }
          ]
        },
        {
          category: "💬 Feedback & Requests",
          items: [
            { title: "Get in Touch", desc: "Something look wrong, or is there a mechanic you'd like added? DM me on Discord — Mestiak. Bug reports and requests are both welcome." }
          ]
        }
      ]
    },
    {
      version: "0.8.7",
      date: "November 2026",
      notes: [
        {
          category: "🧭 Raids & Strikes — Part 2 of 3",
          items: [
            { title: "The encounter-tab rollout continues", desc: "This is part 2 of 3 in the raids and strikes mechanics pass. Part 1 brought Vale Guardian teleports, Deimos oils and Dhuum CM pick ups to the Stats modal. This part covers Statues of Darkness and Ura, and makes Deimos oils count every slick. More encounters are coming in part 3." }
          ]
        },
        {
          category: "⚔️ Encounter Tabs",
          items: [
            { title: "Statues of Darkness — Stun Overrides", desc: "See every Daze, Fear or Knockdown applied to either eye — who did it, which skill did it, and how long the eye stayed incapacitated. The light orb's own Flare stuns appear alongside them, so you can tell a planned stun from an accidental override." },
            { title: "Filter by Eye", desc: "Switch between Both eyes, Eye of Judgment only and Eye of Fate only. Rankings, counts and the feed all follow the selection, which makes it easy to spot someone using the wrong control on the wrong side." },
            { title: "Eye Teleports", desc: "When an eye blinks to a new spot, that moment is marked on the same timeline in orange. A missed stun now has an explanation instead of a mystery gap." },
            { title: "Skill Names You Can Trust", desc: "Skills are named from a generated table of crowd-control skills built from official GW2 data, so far more rows name the real skill — including mech and minion commands such as Jade Mortar and Artillery Slash that used to read as unknown." },
            { title: "Deimos — Oils, Reworked", desc: "Oils are counted from each slick's own damage instead of its first-hit trigger, so no pool goes missing. Every down is credited to the slick that actually dealt the damage." },
            { title: "Ura — Bloodstone Shards", desc: "A Shards tab for every mode of Ura: every pick-up, which geyser lost its Hardened Crust, who was freed from the Pressure Blast bubbles and how long each person floated. Shards lost when the carrier went down are reported too." },
            { title: "Shard Mistakes, Explained", desc: "When a shard did nothing, the tab says why — out of range, early, wasted, or beaten by another player who cleared that wave or geyser first. Those labels are inferred from the log, so the combat replay is still the final word." }
          ]
        },
        {
          category: "📍 Where to Find Them",
          items: [
            { title: "Click Stats on any log card", desc: "All of these boss mechanics live in the Stats modal. Open a log card, press Stats, and pick the encounter-specific tab at the top of the window — nothing to set up first." },
            { title: "Encounters With Their Own Tabs", desc: "Vale Guardian — Teleports · Deimos — Oils · Dhuum CM — Pick Ups · Statues of Darkness — Stun Overrides · Ura — Shards · Cerus — Shadows / Orbs / Empowered · Harvest Temple — Revealed." }
          ]
        },
        {
          category: "💬 Feedback & Requests",
          items: [
            { title: "Get in Touch", desc: "Something look wrong, or is there a mechanic you'd like added? DM me on Discord — Mestiak. Bug reports and requests are both welcome." }
          ]
        }
      ]
    },
    {
      version: "0.8.6",
      date: "November 2026",
      notes: [
        {
          category: "⚔️ Encounter Tabs",
          items: [
            { title: "Vale Guardian — Teleports", desc: "A Teleports tab for Vale Guardian: every Unstable Magic Spike on each player, split between the boss and the split guardians, with timestamps and what caused any down that followed." },
            { title: "Deimos — Oils", desc: "An Oils tab for Deimos, normal and CM: every Rapid Decay slick a player set off, plus who went down to it and when." },
            { title: "Dhuum CM — Pick Ups", desc: "A Pick Ups tab for Dhuum CM: every Ender's Echo hold per player, with per-player totals, a hold timeline against the fight clock, and which holds took someone." }
          ]
        }
      ]
    },
    {
      version: "0.8.5",
      date: "November 2026",
      notes: [
        {
          category: "📊 Analytics — Rebuilt",
          items: [
            { title: "Encounter Activity", desc: "Your play as a calendar. Brighter days are busier, greener days are cleaner, and the days you didn't play now show up instead of silently disappearing." },
            { title: "Compare by Phase", desc: "The Player Performance chart has a phase selector — pick the full fight or any phase and compare target or cleave DPS per player in it, with the same hover detail." },
            { title: "Attempt Timeline", desc: "Every attempt on one chart, with a lane per boss and a dot per pull. Hover a dot for the boss, the time and how far you got." },
            { title: "Attempts Feed", desc: "Every kill and wipe, newest first, with the boss, mode, time, duration (or boss HP left) and squad size." },
            { title: "Squad Defense", desc: "Your squad's mitigation rate over time, read from each log's Elite Insights report." },
            { title: "Squad Healing", desc: "Healing per hour for each log, plus a healer leaderboard with profession icons and each healer's biggest sources." },
            { title: "More Filters", desc: "Narrow the whole tab by squad size, or to the logs a specific player took part in." },
            { title: "Export CSV", desc: "The boss breakdown and player performance as a spreadsheet, alongside the existing Markdown report." }
          ]
        }
      ]
    },
    {
      version: "0.8.4",
      date: "November 2026",
      notes: [
        {
          category: "🐉 Cerus Stats — Rebuilt",
          items: [
            { title: "Stat Cards", desc: "Orb Block Efficiency, Shadows Reached Cerus, Empowered Stacks, Squad Rage Hits and Total of Boon Stripped, restyled as clean panels with the value up top." },
            { title: "Empowered, Phase by Phase", desc: "Each phase is its own card: who held the stacks, ranked, with the orbs that fed them and a bar showing the split. Stacks go to the player who actually took them, and a collapsible history feed walks the fight in order." },
            { title: "Fight Timeline", desc: "The fight on five lanes: orbs blocked and leaked, Cry of Rage hits, shadows reaching Cerus, and close spawns. Every phase is banded behind the lanes and an efficiency line runs along the bottom. Hover a dot for the details." },
            { title: "Squad Mechanics", desc: "Restyled to match, with rank, profession icons and click-to-sort columns." }
          ]
        }
      ]
    },
    {
      version: "0.8.2",
      date: "November 2026",
      notes: [
        {
          category: "🎨 Appearance",
          items: [
            { title: "More Fonts", desc: "A bigger font selection — Outfit, Inter, DM Sans, Manrope, Space Grotesk, Fredoka, a terminal-style font, or your system font." },
            { title: "Font Picker Fixed", desc: "Every font in the list now actually applies. The terminal-style option used to fall back to a plain system font, and one option looked identical to the default." },
            { title: "Quieter Settings", desc: "Changing the font saves right away and no longer pops up the 'settings saved' message." }
          ]
        },
        {
          category: "📁 Capture Session",
          items: [
            { title: "Easier End-of-Session Filing", desc: "When you end a session, the app shows exactly what will be filed — the boss names, not just a number — and lets you rename the subfolder and pick its colour with a live preview." },
            { title: "Don't Save", desc: "You can end a session without filing it. The logs simply stay in your Uploads Feed." },
            { title: "Duplicate Name Warning", desc: "If a subfolder with that name already exists in the folder, the app warns you instead of quietly creating a second one." },
            { title: "Keyboard Support", desc: "The filing window works without the mouse — it focuses the name field, Enter jumps to the folder list, and the arrow keys move between folders." }
          ]
        }
      ]
    },
    {
      version: "0.8.1",
      date: "November 2026",
      notes: [
        {
          category: "🎮 Bosses & Encounters",
          items: [
            { title: "Elite Insights Updated to 3.33.0.0", desc: "Better boss recognition and updated damage numbers for the latest balance patch." },
            { title: "Better Challenge Mode Detection", desc: "Challenge Mode and Legendary Challenge Mode are now read straight from Elite Insights, so each log shows the right mode more often." },
            { title: "CM and LCM Filters Separated", desc: "The CM filter shows only Challenge Mode logs, and the LCM filter shows only Legendary Challenge Mode logs." },
            { title: "Vloxx Strike vs. Convergence", desc: "Vloxx (Nexus of Eternity) strike logs now show under Strikes, and the Vloxx Convergence shows under Convergences." }
          ]
        },
        {
          category: "🎨 UI & Settings",
          items: [
            { title: "Folder Moves", desc: "Moving logs into folders or subfolders no longer pops up the 'settings saved' message." }
          ]
        }
      ]
    },
    {
      version: "0.8.0",
      date: "November 2026",
      notes: [
        {
          category: "🛡️ Stability",
          items: [
            { title: "WvW Crash Hardening", desc: "Local EVTC parsing is now wrapped in catch_unwind: a panic on an oversized or malformed log degrades to a 'Failed' card with an error message instead of crashing the app." }
          ]
        },
        {
          category: "🎮 Bosses & Encounters",
          items: [
            { title: "Ura AHR Fix", desc: "Ura 'After Health Regeneration' (AHR) badge is now only set when EI creates a 'Healed' / '100% - 1%' phase (actual regeneration past 1%). Ordinary CM phase names ('70% - 1%', '40% - 1%') no longer trigger a false AHR badge." },
            { title: "Ura CM Recognition", desc: "Ura CM kill logs are detected via the 70M HP threshold; classification relies on the bundled Elite Insights parser." }
          ]
        },
        {
          category: "🎨 UI & Settings",
          items: [
            { title: "Save Settings Toast", desc: "Toggling the sidebar and marking favorites / adding notes no longer triggers the 'Unsaved settings changes' toast." },
            { title: "History Instant Updates", desc: "Favorite and note changes now reflect immediately on the rendered History card without needing a filter change or reload." },
            { title: ".NET 10 Runtime (Elite Insights)", desc: "The bundled Elite Insights parser now requires the free .NET 10 Desktop Runtime (upgraded from .NET 8). Install it to keep full local parsing; otherwise uploads fall back to dps.report.", url: "https://dotnet.microsoft.com/en-us/download/dotnet/10.0" }
          ]
        }
      ]
    },
    {
      version: "0.7.9",
      date: "November 2026",
      notes: [
        {
          category: "🗄️ History & Storage",
          items: [
            { title: "SQLite History", desc: "History migrated from history.json to a local SQLite database (history.db). history.json loaded the entire history into memory for every filter/pagination action, which got slow and capped at 5,000 records; SQLite keeps everything on disk and queries only the page you're viewing, so filters and Next/Prev stay instant even with thousands of logs." },
            { title: "DB Migration", desc: "Migration runs once, automatically, on first launch after updating: existing history.json records are imported into history.db, and the original file is kept as a fallback." },
            { title: "Server-Side Filtering", desc: "Server-side filtered, paginated history queries (boss, type, rank, profession, date/time, search) — no more loading everything into memory." },
            { title: "Database Maintenance", desc: "Settings → Storage & Cache Maintenance now has dedicated buttons for the history database: Optimize DB (VACUUM compacts the file after bulk deletes), Rebuild Index (REINDEX rebuilds search indexes), Check Integrity (PRAGMA integrity_check verifies the database is sound), Backup DB (timestamped copy to history_backups/)." }
          ]
        },
        {
          category: "🎮 Bosses & Encounters",
          items: [
            { title: "Nexus of Eternity Convergence CM", desc: "Added recognition and support for the Nexus of Eternity Convergence (Challenge Mode) — Vloxx — including group header, CM badge, icon, and duration parsing." }
          ]
        }
      ]
    },
    {
      version: "0.7.8",
      date: "November 2026",
      notes: [
        {
          category: "🎨 UI & Integrations",
          items: [
            { title: "dps.report Token Visibility", desc: "Added a show/hide (eye) toggle next to the dps.report User Token field." },
            { title: "WvW Webhook Filter", desc: "Added a 'wvw' encounter type filter to webhooks (included in the All preset)." },
            { title: "Clears Tab API", desc: "API keys now auto-save when added/removed; added a Refresh clears button and a link to the ArenaNet applications page in the Add API modal." },
            { title: "Settings Save Notification", desc: "Added a floating, shiny 'Unsaved settings changes' toast with a Save Settings button that applies settings without restarting." },
            { title: "Upload Queue Revamp", desc: "Optimistic pause/resume, batch 'Queued N logs' toast, per-row cancel, clear-finished, persisted pause, live concurrency, progress bar, aria-expanded." },
            { title: "Harvest Temple Wipe Fallback", desc: "Cleared dragons before an unlisted wipe point are now marked correctly on wipe logs." },
            { title: "Wingman Retry Panel", desc: "Wingman retries now have a bottom-right panel with per-item cancel and Cancel all; auto-clears when Wingman is disabled." }
          ]
        }
      ]
    },
    {
      version: "0.7.7",
      date: "November 2026",
      notes: [
        {
          category: "🐛 Bug Fixes",
          items: [
            { title: "False \"Online\" Masking Outage", desc: "When dps.report's health check reported Online but uploads returned HTTP 500, the app now flips dps.report to Offline after 2 consecutive 5xx responses — stopping the retry loop and keeping On Hold logs parked until the service truly recovers." },
            { title: "Conjured Amalgamate Name", desc: "No longer shows the raw encounter ID 43974 — the proper boss name and image now display on all log cards." },
            { title: "Twin Largos Icon", desc: "Nikare/Kenut now resolve to the correct boss icon when dps.report reports individual boss names." }
          ]
        },
        {
          category: "🔧 Improvements",
          items: [
            { title: "On Hold Recovery", desc: "On Hold logs re-upload one at a time with spacing when dps.report comes back online; the counter only increments when a slot is truly resolved (no more infinite loop)." }
          ]
        }
      ]
    },
    {
      version: "0.7.6",
      date: "November 2026",
      notes: [
        {
          category: "✨ New Features",
          items: [
            { title: "Faster, Parallel Uploads", desc: "Different logs now parse with Elite Insights at the same time instead of one-by-one." },
            { title: "New Badges", desc: "Retrying in Xs (backoff countdown), Paused (when uploads are paused), plus a cancel (✕) button on queued items." },
            { title: "Upload Audit Log", desc: "Every Wingman result is saved to upload_audit.jsonl in your config folder for troubleshooting." },
            { title: "Wingman Badge Statuses", desc: "Imported (already in DB), Queued in Wingman (accepted into Wingman's queue, not in the DB yet), Verifying… (re-checking, light blue), Uploading… (EI running), Pending (waiting for Wingman), Completed (fresh import), Send to Wingman (retry), Wingman offline (service down), Retrying in Xs (backoff), Paused (queued while paused)." },
            { title: "Upload Flow", desc: "Log → dps.report (link + success/failed) → Wingman link import when a link exists; On Hold (no link) → local Elite Insights raw upload to Wingman." }
          ]
        },
        {
          category: "🔧 Improvements",
          items: [
            { title: "Reliable Offline Detection", desc: "A service is only marked down after 3 failed checks in a row — no more false 'offline' flaps." },
            { title: "Exponential Backoff", desc: "Failed Wingman retries wait 20s, then 40s, 80s, 160s (max 5 min) instead of retrying every 20s." },
            { title: "Queue Survives Restarts", desc: "The Wingman queue is saved and restored, so pending work isn't lost if you close the app." },
            { title: "Broader Recovery", desc: "Recovery now also scans logs inside sessions and subfolders, and waits for Wingman to be online before sweeping." },
            { title: "Safer Elite Insights", desc: "Bundled EI is checked at startup; a hung EI run times out after 5 minutes instead of blocking forever." },
            { title: "Pending Click Re-checks", desc: "Clicking a Pending badge now runs a quick Wingman database check (Verifying… badge)." }
          ]
        }
      ]
    },
    {
      version: "0.7.5",
      date: "November 2026",
      notes: [
        {
          category: "✨ New Features",
          items: [
            { title: "Wingman Raw Upload Fallback", desc: "When dps.report is down, the app runs local Elite Insights and uploads the JSON+HTML bundle directly to Wingman." },
            { title: "On Hold Card Revamp", desc: "On Hold logs get their own header, hide the stepper, and show Fight Time, HP% left, players, and date." }
          ]
        },
        {
          category: "🔧 Improvements",
          items: [
            { title: "On Hold Recovery", desc: "On Hold logs now re-upload to dps.report and update in place instead of being skipped." },
            { title: "Wingman Orphan Recovery", desc: "Stuck in_progress Wingman uploads (including resolved logs) are re-checked every 20s and on restart; EI runs have a 5-minute timeout." },
            { title: "Wingman Badge Statuses", desc: "Imported (already in DB), Verifying… (re-checking Wingman, light blue), Uploading… (EI running and bundle sending), Pending (waiting for Wingman to finish), Completed (fresh import), Send to Wingman (retry), Wingman offline (service down)." },
          ]
        }
      ]
    },
    {
      version: "0.7.4",
      date: "November 2026",
      notes: [
        {
          category: "✨ New Features",
          items: [
            { title: "Harvest Temple Revealed Tab", desc: "New tab in Stats modal tracking the first player revealed per phase, with skill name/icon, clone/phantasm name, or Auto Attack." },
            { title: "On-Demand EI Parsing", desc: "Stats runs Elite Insights on demand when no cached report exists, so offline stats work for older logs." },
            { title: "Compact Stats Cache", desc: "Stats writes a small compact cache after first load; subsequent opens are instant even after restart." }
          ]
        },
        {
          category: "🔧 Improvements",
          items: [
            { title: "Stats Offline-First", desc: "Stats now prefers local EI over dps.report and falls back only if needed." },
            { title: "arcdps Sidecar Cleanup", desc: "Upload-time EI runs now delete both .log and .html sidecar files." }
          ]
        }
      ]
    },
    {
      version: "0.7.3",
      date: "October 21, 2026",
      notes: [
        {
          category: "✨ New Features",
          items: [
            { title: "Open EI HTML Report in Browser", desc: "Logs that have been locally parsed by Elite Insights now have an 'Open in Browser' button that opens the generated HTML report in the user's default browser." }
          ]
        },
        {
          category: "📦 Dependencies",
          items: [
            { title: "Elite Insights CLI Updated to v3.31.0.0", desc: "Bundled EI parser updated from v3.30.2 to v3.31.0.0. Version bumps: GW2EIParserCommons 0.330.2 → 0.331.0.0, GW2EIEvtcParser 0.88.2 → 0.89.0.0 (new file: System.Diagnostics.EventLog.Messages.dll). The download_ei.cjs CI script now renames the GUI exe to the CLI exe name after extraction, so fresh CI builds correctly produce 'GuildWars2EliteInsights-CLI.exe' instead of the GUI 'GuildWars2EliteInsights.exe'." }
          ]
        },
        {
          category: "🏆 New Void Lounge Ranks",
          items: [
            { title: "Legendary Conqueror of Vloxx (LCM)", desc: "New Void Lounge rank for Vloxx (Nexus of Eternity) Legendary Challenge Mode. Auto-awarded on successful LCM clear. Badge: bg #25393f, text #2ff2fc. Icon: /static/rank_icons/Vloxx_LCM/legendaryconquerorofvloxx.png." }
          ]
        },
        {
          category: "🐉 New Encounters",
          items: [
            { title: "Vloxx LCM Support", desc: "Vloxx (Nexus of Eternity) now supports Legendary Challenge Mode detection. LCM threshold set to 85M HP (matching EI v3.31's GetLogMode). The encounter is registered in vl_ranks.rs with the LCM-only 'legendaryconquerorofvloxx' rank, and uploader.rs now marks Vloxx as lcm: true (previously lcm: false, treated as CM-only). EVTC parser updated with the 85M HP LCM threshold for boss ID 28106." }
          ]
        },
        {
          category: "🛠️ Additional Fixes",
          items: [
            { title: "Stepper Cards Cleaned Up", desc: "Extra action buttons hidden while a log is uploading/parsing; only cancel remains." },
            { title: "Card Menus Match Action Buttons", desc: "Three-dots and right-click menus now include all action buttons, including right-click on log cards." },
            { title: "Badge Order & Wingman Icon", desc: "Badges now show Mode → VL Rank → Success/Fail → Imported; Wingman badges use the Wingman icon." },
            { title: "Wingman Imports More Reliable", desc: "Requests time out instead of hanging; Wingman status check prevents duplicate imports; new Queued/Uploading badges; import status read from Wingman response." },
            { title: "Service Health Checks More Reliable", desc: "dps.report and backup treated offline on any server error; needs two bad checks in a row; Wingman connection accepts True/true." },
            { title: "Wingman Alt Accounts", desc: "Settings let you add/reorder multiple GW2 accounts (primary on top); logs tagged with detected account; cards show Alt badge." },
            { title: "Harvest Temple (Dragon Council) Improvements", desc: "Dragon HP/clear status from EI per-dragon phases; Kaineng shows phase timeline on wipe logs; removed false-positive Quick Play buff." },
            { title: "Vloxx LCM Repair", desc: "Old Vloxx logs tagged as CM are re-checked once at startup and flipped to LCM when appropriate; persistent banner notifies when fixed." }
          ]
        }
      ]
    },
    {
      version: "0.7.2",
      date: "October 12, 2026",
      notes: [
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Quick Play Badge Detection Fixed", desc: "Quick Play logs were incorrectly displaying as \"Normal Mode\" instead of \"Quick Play\" on the log card. Three root causes were identified and fixed:(1) **Local EVTC Parser** (`evtc_parser.rs` — `parse_is_quick_play`): the function only checked `isBuff == 1`, the old arcDPS format. New arcDPS builds (>= 20260501) encode buff applications as state change events (statechange 18 = BuffInitial, 69 = BuffApply, 70 = BuffChange) without setting `isBuff == 1`. The parser now recognizes all three state change values in addition to the legacy `isBuff == 1` check.(2) **Boss Name Allowlist** (`uploader.rs` — `QUICK_PLAY_BOSS_NAMES`): two typos — `\"prototypvermilion\"` and `\"prototyparsenite\"` (missing 'e' in \"prototype\") — caused Old Lion's Court Prototype variant logs to fail the allowlist match, silently discarding the local parse result. Fixed to correct names.(3) **EI Runner Allowlist** (`ei_runner.rs` — `qp_allowed_bosses`): the EI enrichment path's allowlist was missing all four Prototype variant boss names (`prototypevermilion`, `prototypearsenite`, `prototypeindigo`, `prototypegold`). All added for consistency. **Fallback:** added a `fightMode`-based fallback that checks `metadata.fightMode` (when set to `\"Quickplay Normal Mode\"` or `\"fm-quickplay\"`) to mark the log as Quick Play when local detection is indeterminate (`is_quick_play` is `None`). The fallback never overwrites a local `Some(false)` result. **ApiTracker Clears:** Quick Play logs are now excluded from weekly clears tracking and staleness checks. **Tests:** 6 unit tests added covering new-format state change detection (18/69/70), old-format detection (`isBuff == 1`), non-QP skill ID rejection, and non-player target rejection." },
            { title: "Convergence VL Rank Leakage Fixed", desc: "Janthir CM Convergences (e.g. Decima CM Convergence) were incorrectly receiving raid boss Void Lounge ranks (e.g., \"The Stormsinger\" for Decima) because convergences share boss names with raid bosses. Fix: `vl_ranks.rs` added `is_convergence: bool` parameter to `auto_rank_for()` and `auto_petrified_for()` — both return `None`/`false` early when `is_convergence` is true, preventing raid-boss VL ranks from being auto-awarded on convergence logs. `uploader.rs` updated all 4 call sites to pass `record.is_convergence == Some(true)`. `+page.svelte` added early return to `vlCurrentRanks()` for convergence logs." }
          ]
        },
        {
          category: "🚀 Improvements",
          items: [
            { title: "Slower Watcher Polling (5s, Configurable)", desc: "The folder watcher that detects new `.evtc`/`.zevtc` files when auto-upload is enabled now polls every 5 seconds instead of every 1 second, reducing background network spikes. Configurable via `AppConfig.watch_poll_interval_ms` in config; floor of 100ms enforced; existing configs without this setting automatically default to 5000ms." },
            { title: "In-Memory History Dedup (O(1) Instead of O(n) Disk Reads)", desc: "Previously, every time the watcher detected a file, the app loaded the entire `history.json` from disk (2,100+ records) just to check if the file was already uploaded. Now, at app startup, all already-uploaded file paths are loaded once into an in-memory `HashSet`. New detections do a fast hash-table lookup, eliminating repeated disk reads." },
            { title: "Path Normalization for Dedup Check", desc: "The already-uploaded check normalizes file paths before comparing. `C:\\logs\\file.EvTC`, `c:/logs/FILE.evtc`, and `C:\\Logs\\File.evtc` are all treated as the same file, preventing duplicate uploads from path casing or separator differences." },
            { title: "Cache Invalidation on History Changes", desc: "The in-memory history cache is now rebuilt from disk every time history is modified — whether clearing all history, deleting a single log from history, or bulk-deleting logs. The cache never gets stale." },
            { title: "Version Alignment", desc: "Bumped `Cargo.toml` from 0.7.0 to 0.7.1 to align with `package.json` and `tauri.conf.json`." },
            { title: "Elite Insights CLI Update (v3.30.0 → v3.30.2)", desc: "Re-extracted the bundled EI from the correct CLI-only package instead of the full GUI package, fixing a long-standing issue where local EI parsing would silently fall back to dps.report-only mode. Version bump: GW2EIParserCommons 0.330.0 → 0.330.2, GW2EIEvtcParser 0.88.0 → 0.88.2. New files: `runtimes/win/lib/net8.0/` folder (native .NET 8 DLLs). `portal_protocol.conf` carried over from `ei_backup/`. `ei_backup/` updated with v3.30.2 source package." },
            { title: "Vloxx (Nexus of Eternity) CM Support", desc: "Vloxx was incorrectly treated as \"Normal mode only\" — now correctly detects as CM when the boss has 70M+ HP (per EI's health-based detection). CM status now comes from the bundled Elite Insights parser instead of dps.report, preventing overwrites from the fallback path. Ura AHR (After Health Regeneration) badge detection fixed for edge cases where EI uses different phase names." }
          ]
        },
        {
          category: "🏆 New Void Lounge Ranks",
          items: [
            { title: "Crustacean Corraler (Kela CM)", desc: "Auto-awarded on successful Kela CM kill. Badge: bg `#33272e`, text `#b64955`." },
            { title: "True Visionary (Vloxx CM)", desc: "Auto-awarded on successful Vloxx CM kill; players must be alive in the 10% phase. Badge: bg `#1f2b43`, text `#5793df`." }
          ]
        },
        {
          category: "🙏 Credits & Thanks",
          items: [
            { title: "Quick Play Detection Research", desc: "Thanks to the Void Lounge Council for assistance with arcDPS state change format verification." }
          ]
        }
      ]
    },
    {
      version: "0.7.1",
      date: "September 22, 2026",
      notes: [
        {
          category: "✨ New Features",
          items: [
            { title: "Void Lounge Ranks", desc: "You can now mark your logs with their respective Void Lounge rank to keep track of your log progress. Ranks are shown as color-coded badges on log cards and can be assigned or removed via the VL Rank button on each log. Available for Cerus (Temple of Febe), Harvest Temple (The Dragonvoid), Greer, the Blightbringer, Decima, the Stormsinger, and Ura, the Steamshrieker (CM and LCM)." },
            { title: "Favorite Logs", desc: "You can now mark logs as favorites with a star button on each log card. Favorites get a dedicated filter in the Filter Bar so you can quickly pull up your important logs across Feed, History, and Folders. Starred logs are persisted across app restarts." },
            { title: "Boss Collapse/Expand in Logs", desc: "Click boss name headers (e.g., DECIMA, URA, GREER) in Uploads Feed, History Log, Folders, and Subfolders to collapse and expand individual boss log groups. Chevron indicator on the left shows state. All sections expanded by default." }
          ]
        },
        {
          category: "🙏 Credits & Thanks",
          items: [
            { title: "Void Lounge Council", desc: "Thanks to the Void Lounge Council for granting permission to use their authorized rank icons in this app. Their icons give the VL Rank badges their authentic look and feel. Icons provided by the Void Lounge Discord server." }
          ]
        },
        {
          category: "🎨 UI Enhancements",
          items: [
            { title: "Version Row in Settings", desc: "The Settings screen now shows the installed Portal Protocol version and the bundled Elite Insights version in a dedicated version row, so you can see at a glance which app and parser versions you're running." },
            { title: "Sticky Toolbar Fix", desc: "Fixed the copy/paste toolbar on log cards not staying visible when scrolling through long log lists. The toolbar now sticks to the top of the viewport as you scroll." }
          ]
        },
        {
          category: "📦 Dependencies",
          items: [
            { title: "Elite Insights Updated to v3.30", desc: "Bundled EI parser updated from v3.29 to v3.30. Adds support for Nexus of Eternity raid and convergence, FlyTo events, new buffs, and more." }
          ]
        },
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Cookie Vulnerability Fixed (GHSA-pxg6-pf52-xh8x)", desc: "Fixed a Dependabot-flagged vulnerability in the cookie package by applying an npm override to a patched version. No functional changes to the app." },
            { title: "Notes State Sync", desc: "Fixed an issue where notes created in one view (e.g., Feed) didn't appear in other views (e.g., Folders) until switching tabs. All source arrays are now updated together." },
            { title: "Auto-Updater Fixed", desc: "Fixed auto-updater not finding new releases. Now correctly queries GitHub Releases for updates." }
          ]
        }
      ]
    },
    {
      version: "0.7.0",
      date: "September 20, 2026",
      notes: [
        {
          category: "✨ New Features",
          items: [
            { title: "Public GitHub Repository", desc: "Portal Protocol is now open-source on GitHub. Full source code available at https://github.com/Mestiak/Portal-Protocol under MIT License." },
            { title: "GitHub Actions CI/CD", desc: "Automatic builds for Windows, macOS, and Linux on every tag push. Draft releases created with signed installers for all platforms." },
            { title: "Wiki Documentation", desc: "Comprehensive documentation published to the GitHub Wiki, covering installation, features, settings, and troubleshooting." },
            { title: "Auto-Updater via GitHub Releases", desc: "The Tauri auto-updater now queries GitHub Releases directly. Updates delivered natively through GitHub's infrastructure." }
          ]
        },
        {
          category: "📝 Notes Feature",
          items: [
            { title: "Notes Reactivity Fixed", desc: "Notes added or deleted in Feed, History, Folders, and Subfolders now update the UI instantly without needing to close/reopen." },
            { title: "Notes Count Badge", desc: "Notes button displays a badge with the number of notes on a log." },
            { title: "Notes Button Highlight", desc: "Notes button visually highlights (accent color) when a log has notes." },
            { title: "Keyboard Shortcut", desc: "Press Enter in the notes input field to quickly add a note." },
            { title: "Has Notes Filter", desc: "New filter option in the Filter Bar to show only logs with notes attached." }
          ]
        },
        {
          category: "📦 Dependencies",
          items: [
            { title: "Elite Insights Updated to v3.30", desc: "Bundled EI parser updated from v3.29 to v3.30. Adds support for Nexus of Eternity raid and convergence, FlyTo events, new buffs, and more." }
          ]
        },
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Notes State Sync", desc: "Fixed notes created in one view not appearing in other views until switching tabs. All source arrays now update together." }
          ]
        }
      ]
    },

    {
      version: "0.6.9",
      date: "September 16, 2026",
      notes: [
        {
          category: "✨ New Features",
          items: [
            { title: "Nexus of Eternity in Weekly Clears Tab", desc: "Added Nexus of Eternity (Vloxx) raid encounter to the weekly Clears tracking tab under the Visions of Eternity grouping. Your clears will now be tracked and displayed correctly." },
            { title: "Updated Elite Insights to v3.29", desc: "Updated the bundled Elite Insights parser to version 3.29." }
          ]
        },
        {
          category: "🎨 UI Enhancements",
          items: [
            { title: "Parallel Parsing & Upload", desc: "The app now Parses the log and Uploads it to dps.report simultaneously, so the permalink appears as soon as the upload completes — no need to wait for EI parsing to finish." },
            { title: "Settings Scroll Performance", desc: "Improved the settings code to make the Settings much more smoother while scrolling. Removed redundant array spreading from webhook inputs and added CSS containment for better GPU compositing." },
            { title: "Sticky Pagination Bar", desc: "History tab pagination bar now sticks to the bottom of the viewport, so you can navigate pages without scrolling all the way down." },
            { title: "Settings Button Styling", desc: "Updated the Export Settings, Import Settings, Open Settings Folder, Save Settings, Check for updates, and Reset saved window size/position buttons to use a consistent indigo accent style, while keeping red for destructive actions like Clear Cache and Clear History." },
            { title: "Visual Refinements", desc: "Refined UI animations, hover effects, and visual feedback throughout the app." }
          ]
        },
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Boss HP Display Fixed", desc: "Fixed boss name parsing mismatch that caused some encounters with multiple HP bars (Twin Largos, Eyes of Fate/Judgement, Old Lion's Court) to not display all target HP values correctly." }
          ]
        }
      ]
    },
    {
      version: "0.6.8",
      date: "September 15, 2026",
      notes: [
        {
          category: "✨ New Features",
          items: [
            { title: "Quick Play Mode Support", desc: "It now detects QP buffs (77676, 79492) on eligible Fractals and Strikes and properly display a Quick Play badge on log cards" },
            { title: "Kaineng Overlook Multi-Phase Support", desc: "Kaineng Overlook logs now display a full phase timeline when the group wipes. Each phase shows the targets engaged (Minister Li, Enforcer/Mindblade/Ritualist split, Mech Rider/Sniper split), their HP at wipe, and whether the phase was cleared. Only shown on wipe logs — kill logs keep the compact full-fight view." },
            { title: "Ura CM/LCM Health Regeneration Badge", desc: "Added support to Ura CM and LCM logs when the boss health regenerates. The app correctly displays a badge next to the HP% Left if Ura reaches 1% and regenerates its health." },
            { title: "Nexus of Eternity Strike Added", desc: "Added support for the new Nexus of Eternity strike (Vloxx) under the Visions of Eternity grouping. Logs now display the correct boss name, header, and icon." }
          ]
        },
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Convergences CM Time Display Fixed", desc: "Convergence CM logs now correctly display both 'Total Convergence Time' (the full instance duration from first pull to final wipe) and 'Total Boss Time' (the specific boss fight duration). Previously, only the boss time was shown as the total time, making it appear shorter than the actual convergence run." }
          ]
        },
        {
          category: "✨ UI Polish & Visual Enhancements",
          items: [
            { title: "Smooth Entrance Animations", desc: "Log cards now slide up with a staggered entrance animation when they appear in the feed. Mode badges (CM, LCM, QP, AHR) pop into view with a spring effect." },
            { title: "Button Press Feedback", desc: "All buttons now scale down and fade slightly when pressed, giving instant tactile feedback that your action registered." },
            { title: "Upload Stage Transitions", desc: "The upload stepper stages now transition smoothly between states instead of hard-cutting." },
            { title: "Success/Error State Animations", desc: "Status indicators now animate — a pop effect for successes and a shake for errors." },
            { title: "AHR Badge Pulse", desc: "The AHR (After Health Regeneration) badge pulses with a subtle glow ring when it first appears on a log card." },
            { title: "Kaineng Phase Accordion", desc: "Kaineng Overlook phases now slide in with a staggered animation and the toggle button has press feedback." },
            { title: "Focus Ring Animation", desc: "Input fields and textareas now show an animated accent-colored focus ring when selected." },
            { title: "Checkbox Spring", desc: "Checkboxes now have a subtle bounce animation when toggled." }
          ]
        }
      ]
    },
    {
      version: "0.6.7",
      date: "August 23, 2026",
      notes: [
        {
          category: "📊 Analytics",
          items: [
            { title: "Cerus Leaderboard", desc: "Filter the Analytics tab to a Cerus fight (CM, LCM, or Normal) and a new Cerus Leaderboard appears with a Load button. Click it to aggregate every matching log in your history into one per-player ranking — Orbs collected, Cry of Rage hits, Envy Wall strips, Malice damage, and Avg DPS (the same Avg DPS source as the Top Players chart) — plus cohort cards with mini per-log sparklines (Orb Efficiency, Total Orbs, Empowered Gained, Rage Hits, Shadows Reached, Players Stripped, Boons Corrupted, and a new Best Pull = the lowest boss HP% left across your selected logs). It builds only when you click Load, so changing filters never lags the app, and the numbers stay put until you reload. Built on demand from your logs (dps.report / local EI); no new uploads needed." },
            { title: "Profession Filter on Analytics", desc: "The Analytics tab now has its own Professions filter (the same two-step core → elite-spec picker used in Feed/History). Picking a core profession or a specific elite spec narrows every aggregate — Total Encounters, Kill Rate, Squad Composition, Wipe Depth, Boss Breakdown, and the comparison DPS series — to logs containing that profession." },
            { title: "Profession Icons in Comparison Chart", desc: "Hovering a point in the Player Performance Comparison chart now shows a row per player ordered as colored dot → profession icon → toon name → account name, with the DPS value on the right. The profession icon is the player's elite-spec icon when they run one, otherwise their core profession icon, so you can tell specs apart at a glance." },
            { title: "Elite Specs in Squad Composition", desc: "The Squad Composition chart now breaks the squad down by elite specialization (e.g. Scourge, Dragonhunter, Firebrand) instead of only core professions, so you can see exactly which specs your group brings. Core players still appear under their core profession name, and each spec keeps its core profession color." }
          ]
        },
        {
          category: "✨ Enhancements",
          items: [
            { title: "Boon Uptime & Mechanics Tabs Moved to the Top", desc: "Inside the Combat Stats modal, the Boon Uptime tab (and the Statistics / Revealed / Shadows / Orbs / Empowered tabs on Cerus) now live in a horizontal tab strip across the top of the modal instead of a left sidebar. The table gets the full width, so more boon columns fit without crowding." },
            { title: "Golem DPS Badge", desc: "Kitty Golem log cards now show a Damage Dealt badge next to the fight duration — the full, un-abbreviated squad DPS for that log (e.g. 35,257, not 35k). It's accent-outlined with a rounded-square shape and a profession icon, and only appears on golem logs." }
          ]
        },
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Close-Spawn vs Walk-in Now Split Correctly on the Shadow Timeline", desc: "On the Cerus Statistics fight-timeline chart, every shadow that reached the boss was being labelled a 'Close Spawn' with a player name — even ones that actually spawned far away by the door and walked in. The chart now distinguishes the two by where the malice was DROPPED: if it spawned within 250u of Cerus (a real placement mistake) the dot is orange and reads 'Malice Dropped Near Boss — Player' (showing the player's toon name); if it spawned far and the squad failed to stop it, the dot is purple and reads 'Shadow Reached Boss' with no player blamed. Verified against the replay: a shadow that reached Cerus at 5:56 was a walk-in, not a close spawn, and now shows correctly without naming anyone." },
            { title: "Boon Uptime Now Matches dps.report", desc: "The Boon Uptime tab was dividing uptime by the whole fight length (dps.report's 'Phase Duration' — which counts time you were dead or downed), so a player who died showed a falsely low % (e.g. 93% instead of 94%). It now uses 'Phase Active Duration' — only the time you were alive and in combat — which is the fair measure of boon-keeping and the number dps.report quotes as its headline. Both denominators exist in the data: Phase Duration = % of the entire log the boon was up; Phase Active = % of your alive/in-combat time the boon was up. We switched to Phase Active because deaths shouldn't punish your boon keepers' numbers." },
            { title: "Rage Hits Now Show Per Player", desc: "On the Cerus Stats → Squad Mechanics table, the Cry of Rage Hits column was stuck at 0 even when the 'Squad Rage Hits' card said someone failed the dome. It was reading each player's damage taken and dropping any hit under 20k — but on CM the Cry of Rage tick is ~11k, so real failures vanished. The column now reads the same dome-failure event the card uses, so they always agree (e.g. a player who actually failed the dome now correctly shows 1)." },
            { title: "Late Shadows No Longer Counted as Orbs", desc: "On Cerus, Malicious Shadows that reached the boss near the end of the fight were being mis-counted as 'Orbs +5 stacks' instead of Shadows Reached. The shadow detector only looked 20s after each shadow spawned, but end-of-fight shadows walk in and consume orbs 40–60s later, so their empowered gains fell outside the window and landed in the orb pile. The window now reaches the end of the fight, so late shadows are correctly counted as Shadows Reached (e.g. a log that showed 1 shadow now correctly shows 3)." }
          ]
        }
      ]
    },
    {
      version: "0.6.6",
      date: "August 22, 2026",
      notes: [
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Cerus Petrified Rank Fixed", desc: "On Cerus CM logs, the Petrified rank was wrongly awarded even when the fight ended above 50% HP. You now only earn it if the boss actually drops to 50% or below with 10 or fewer Empowered stacks. Any logs already in your history that got it by mistake are automatically corrected on next launch." }
          ]
        }
      ]
    },
    {
      version: "0.6.5",
      date: "August 22, 2026",
      image: "/patch_notes/uploadviewer.png",
      notes: [
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Upload Queue Shows Every Log You Drag", desc: "When you dragged several logs at once, any that were already in your Uploads History vanished from the queue drawer — only the new ones showed. The drawer now registers every dropped file the moment it arrives, so the whole batch is visible. Logs you've already uploaded stay in the drawer as a 'Skipped' row (amber) for a few seconds so you can see they were caught by the dedupe, and finished logs linger briefly as 'Done' before clearing." },
            { title: "Qadim the Peerless No Longer Tagged as Daily", desc: "In the Raid Tracker, Qadim the Peerless was wrongly showing a 'DAILY' badge on days when only the regular Qadim is the daily raid bounty. The badge now matches the boss exactly by name, so a boss only gets the DAILY tag when it's actually the daily — Qadim the Peerless is no longer confused with Qadim." }
          ]
        },
        {
          category: "✨ Enhancements",
          items: [
            { title: "Configurable Log Cache Cap (Storage Settings)", desc: "The dps.report Log Cache used to silently cap at a hard-coded 50 files. Storage & Cache Maintenance now has a 'Max Cached Logs to Keep' slider (0–200, default 50) so you control how many parsed logs stay on disk for instant Stats re-opening. A hover tooltip (the ⓘ next to the label) explains what it does: higher keeps more history ready, lower saves disk, and 0 = keep everything (unbounded). Moving the slider prunes older cached logs immediately, and the live count updates right away." }
          ]
        }
      ]
    },
    {
      version: "0.6.4",
      date: "August 22, 2026",
      notes: [
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Player Deselect Now Sticks", desc: "In the Player Performance Comparison, removing a player with the ✕ on the chip or unchecking them in the 'Compare Players' dropdown used to get silently undone by the auto-fill — so the name snapped right back. The auto-fill now only re-seeds when you change the boss/mode/date scope, never on a manual add/remove, so a player you drop stays dropped until you pick a new filter." },
            { title: "Comparison Auto-Fills on Date Range", desc: "The chart only auto-populated when you selected a specific Boss. Picking a custom date range (with boss left on 'All') stayed empty. It now seeds the top-DPS players for any meaningful scope — a specific boss, a specific mode, or a custom date window — and re-seeds when you change that scope." },
            { title: "Compare Players Menu No Longer Clips Off-Screen", desc: "On a narrow window the 'Compare Players' dropdown opened leftward and got cut off at the left edge. It now flips to grow rightward from the button when there isn't room, and re-positions live as you resize the window with the menu open." }
          ]
        },
        {
          category: "✨ Enhancements",
          items: [
            { title: "Color-Coded Boon Uptime", desc: "The Boon Uptime table in the Combat Stats modal now tints each uptime cell by how well the boon was kept up — green (≥90%), yellow-green (80–89%), amber (50–79%), and red (below 50%) — so you can spot under-covered boons at a glance. Might is shown by stack count and isn't color-graded." },
            { title: "Filter Boon Uptime by Subgroup", desc: "Subgroup chips (All | 1 | 2 …) sit above the Boon Uptime table — click one to show only that subgroup's players, and use each subgroup row's chevron to collapse it. Sorting still mirrors the DPS/Cleave columns." }
          ]
        }
      ]
    },
    {
      version: "0.6.3",
      date: "August 20, 2026",
      notes: [
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Whisper of Jormag No Longer Shows Dragon Council", desc: "The Harvest Temple 'Dragon Council' strip was wrongly appearing on Whisper of Jormag (and other Icebrood Saga strikes whose phases contain a dragon fragment). It's now gated to The Dragonvoid only, on both the backend and frontend — so already-uploaded logs stop showing it without needing a re-import." },
            { title: "Uploads Feed Delete No Longer Says 'From History'", desc: "The 'Remove group' confirmation in the Uploads Feed said the logs would be deleted 'from history'. The Feed and History Log are separate lists, so the text now correctly says the group is removed from the Uploads Feed view and stays in Uploads History." },
            { title: "Conjured Amalgamated Shows Real HP Left on a Fail", desc: "On a failed Conjured Amalgamated log the card always showed 100% HP Left. Elite Insights reports HP per fight-form, and the app was only reading the first form — which is the un-reached one on a wipe. It now reads the last form the group actually fought, so the HP Left matches the phase you wiped on." },
            { title: "Removed HP Left on Pre-Events", desc: "The card and Discord formatter were showing a '% HP Left' on encounters that have no boss. This is now hidden for the non-boss pre-events — Spirit Run (W1), Twisted Castle, River of Souls, Gate Wing 7, and Personal Story — so they show success/fail only, with no misleading HP percentage." }
          ]
        },
        {
          category: "✨ Enhancements",
          items: [
            { title: "Added Support for Conjured Amalgamated", desc: "Conjured Amalgamated is now fully supported in Portal Protocol (both Normal and Challenge Mode). On a wipe the card shows the boss's real HP Left, and it now also displays each arm's health — Right Arm and Left Arm HP Left, each with a fist icon — so you can see exactly which arm you were engaging when you wiped. A destroyed arm (or one down to ~0%) shows as 'Killed Right/Left Arm'." },
            { title: "Added Individual HP Left for Twin Largos", desc: "Twin Largos (Normal and Challenge Mode) now shows each twin's HP individually on a wipe instead of a single combined percentage. During the one-at-a-time phases, only the twin you were actually fighting appears; once the fight splits into both twins, the card shows both Nikare and Kenut HP Left (or 'Killed' when a twin is at ~0%)." },
            { title: "Added Individual HP Left for Statue of Darkness (Eyes)", desc: "Statue of Darkness now shows each eye's HP individually on a wipe — the Eye of Fate and the Eye of Judgment each get their own HP Left line (or 'Killed' at ~0%). They weren't being detected before, so the card showed nothing." },
            { title: "Added Individual HP Left for Voice & Claw", desc: "Voice & Claw now shows each of the two Fallen keepers' HP separately on a wipe — the Voice and the Claw each get their own HP Left line (or 'Killed' at ~0%)." },
            { title: "Added HP Left for Aetherblade Hideout", desc: "Aetherblade Hideout now shows the right boss's HP Left on a wipe. The fight has two phases, so it shows Captain Mai Trin's HP Left when you wipe on phase 1 (she stalls around 10% and never reaches 0), and Echo of Scarlet's HP Left once you push into phase 2 — so the card matches the boss you actually fell to." },
            { title: "Local Parsing Now Prompts for .NET 10", desc: "Portal Protocol runs Elite Insights locally for richer log cards. EI is framework-dependent and needs the free .NET 10 Desktop Runtime. If it's missing, uploads still work (they fall back to dps.report) — and now the app shows a notice with a direct download link so you can enable full local parsing. Dismiss it once with 'Understood' and it stays gone." }
          ]
        }
      ]
    },
    {
      version: "0.6.2",
      date: "August 19, 2026",
      notes: [
        {
          category: "📊 Analytics Improvements",
          items: [
            { title: "Auto Top-4 DPS Comparison", desc: "The Player Performance chart now auto-selects your top 4 players by Avg DPS for the current filter, and re-selects them whenever you change the encounter or range — so it always opens with your best performers instead of one stale name. Picks you make manually are kept until you change them." },
            { title: "KPI Trend Arrows", desc: "The summary cards (Total / Kills / Wipes / Kill Rate / Avg Duration / Fastest Kill) now show a ▲/▼ vs the previous equal-length window (last 7/30/90 days). Green means good (more kills, faster, higher rate), red means bad (more wipes, slower)." },
            { title: "Richer Export Report", desc: "The exported Markdown report now includes a full Player Performance table with Avg DPS and Max DPS for every player in the filtered logs, plus the profession breakdown." },
            { title: "Insight Cards", desc: "Plain-language takeaways now appear above the summary cards: who leads Avg DPS, whether kill rate is up or down vs the previous window, and which boss you wiped on most." }
          ]
        },
        {
          category: "🕒 Filters & Comparison",
          items: [
            { title: "Time Range Filter", desc: "Filtering by date/time now respects Custom date ranges with optional Start/End time, and the Mode (CM/LCM) filter is applied correctly — so counts and charts match the logs you actually selected." },
            { title: "Comparison Only Shows Filtered Players", desc: "The Player Performance Comparison now only appears once a boss is selected, and its 'Compare Players' dropdown lists only the players present in the current filter's logs — no more names from unrelated runs." }
          ]
        },
        {
          category: "🕒 Custom Date Time Range",
          items: [
            { title: "Filter by Time, Not Just Day", desc: "Custom date ranges now include optional Start/End time inputs. Useful when you run the same boss with the same CM/LCM badge multiple times in one day — you can isolate a single run's window instead of the whole day." }
          ]
        },
        {
          category: "🐞 Bug Fixes",
          items: [
            { title: "Analytics Hover Tooltip No Longer Cut Off", desc: "In the Player Performance Comparison chart, the hover tooltip (player names, DPS, and character names) could get clipped at the left/right edges of the chart, hiding part of the text. The tooltip now measures its own width and clamps itself inside the chart, and flips below the dot when you hover near the top — so the full information always stays on screen." }
          ]
        }
      ]
    },
    {
      version: "0.6.1",
      date: "August 18, 2026",
      notes: [
        {
          category: "🐉 Challenge Mode Detection Fixes",
          items: [
            { title: "Minister Li, Keep Construct & Harvest Temple Marked Normal", desc: "These End-of-Dragons raid bosses were always detected as Normal even on CM clears. Fixed via each fight's own signal: Minister Li (CM species 24266), Keep Construct (CM HP vs Normal), Harvest Temple (CM-only add in the agent table)." },
            { title: "Old Logs Auto-Repaired", desc: "Already-uploaded logs wrongly flagged Normal are now fixed automatically on next launch — no delete/re-upload needed." }
          ]
        },
        {
          category: "🛠️ History Self-Heal",
          items: [
            { title: "Old Logs Repaired Automatically", desc: "If an already-uploaded log had the wrong Mode badge (Challenge vs Normal), the app now re-checks those logs against dps.report on launch and fixes the ones that are wrong — no need to delete and re-upload." },
            { title: "Why We Added It", desc: "Our Challenge Mode detection fixes only apply to brand-new uploads. The self-heal was added so your existing history gets corrected too, without any manual cleanup. It runs once, marks every record as verified, then stays quiet — it won't pop up again unless a new wrong badge appears." }
          ]
        },
        {
          category: "🔄 Automatic Update Notifications",
          items: [
            { title: "Update Toasts Without Restarting", desc: "The app now checks for new updates from the server once every hour while it's open." },
            { title: "No More Nagging", desc: "The hourly check toasts a version once, then relies on the persistent banner; it pauses during an in-progress install and never auto-downloads." }
          ]
        },
        {
          category: "♿ Accessibility & UI Polish",
          items: [
            { title: "Log Card Menus Now Speak", desc: "The 'More actions' (⋯) button on each log card now has a proper accessible name and announces whether the menu is open or closed — screen readers no longer just hear a silent 'button'." },
            { title: "ApiTracker & Analytics Are Keyboard-Friendly", desc: "Account tabs are now real tabs (announce the selected account), the remove-account ✕ and copy buttons have spoken labels, and live status (connected account, backfill progress) is announced as it changes." },
            { title: "Consistent Colors Under the Hood", desc: "Hard-coded colors in the main screen were swapped for the app's named design tokens. No visual change for you — but it keeps the UI consistent and makes future theming cleaner." },
            { title: "Large Histories Stay Snappy", desc: "We confirmed the upload feed and history lists are already capped and paginated, so a long upload history won't slow the app down." }
          ]
        },
        {
          category: "🐞 Appearance Fixes",
          items: [
            { title: "Color Dots Now Apply Correctly", desc: "Four of the preset accent dots (indigo, emerald, amber, red) were wired to CSS variable names instead of real colors, so picking them broke the app's accent. They're now proper colors and every dot in the palette works." },
            { title: "Custom Color Picker Is Now a Smooth Modal", desc: "The old native color picker was laggy because the browser rendered its popup on the same thread as the app and repainted everything while you dragged. It's now a custom modal (🎨 Accent Color) with preset dots, a hue slider, and a saturation/lightness square. While you drag, only the little preview chip inside the modal updates — the app and feed stay frozen — and your color is committed to the whole app in one shot when you hit Apply. No more lag." }
          ]
        }
      ]
    },
    {
      version: "0.6.0",
      date: "August 15, 2026",
      notes: [
        {
          category: "⚠️ Failed Logs Marked as Success — Global Fix",
          items: [
            { title: "Wrong Success on Every Failed Log", desc: "Fixed a bug where a failed run of ANY encounter was incorrectly marked as a successful kill. The local parser was double-converting the boss HP percentage (dividing an already-percentage value by 100 again), which pushed the remaining-HP check below the kill threshold on every wipe log and reported them as kills. The HP value is now used as-is (0–100%), so failed runs of all bosses correctly show as wipes and cleared runs as kills." },
            { title: "Re-Processing Already-Uploaded Logs", desc: "Logs uploaded before this update may still show the old incorrect 'Success' verdict. To fix them: delete the log from the Upload Feed, delete it from History, and delete the file from your saved Logs folder/subfolder (if you have log saving enabled). Then re-upload the log file — the fixed parser will mark it correctly." }
          ]
        }
      ]
    },
    {
      version: "0.5.9",
      date: "August 14, 2026",
      notes: [
        {
          category: "🛠️ Local Parser Enhancements",
          items: [
            { title: "Success Check & Qadim Kills", desc: "Added detection for server-side Reward events (CBTEVT_REWARD, statechange 22). Bosses like Qadim that transition to friendly NPCs at the end of the fight (e.g. leaving the boss at 0.20% HP) are now correctly evaluated as successful kills (0.00% HP) instead of being flagged as close wipes." },
            { title: "Cairn CM Detection", desc: "Added specialized buff scanning for Cairn CM. Because Cairn does not change health pools in CM (20M in both) and does not emit the generic CM statechange event, we now scan for the presence of Countdown (buff 38098) or Petrified (buff 38235) to identify Challenge Mode." },
            { title: "Deimos & Multi-Agent CM Checks", desc: "Fixed a bug where the parser stopped scanning at the first matching boss agent. For encounters with multiple addresses (like Deimos), the parser now checks all matching agents and selects the maximum health value, ensuring CM/LCM HP thresholds are correctly met." },
            { title: "Trimmed Fight Duration", desc: "Modified the local parser's fight duration estimation to identify the first actual combat event (is_statechange == 0) involving the boss, rather than using the generic log start timestamp. This trims pre-combat spawn delay and aligns the local estimate under 0.1 seconds of Elite Insights' combat duration, eliminating duration jumping between the upload phase and the resolved card." }
          ]
        },
        {
          category: "📊 Stepper & Active Uploads UI",
          items: [
            { title: "Real-time Metadata", desc: "Modified Svelte cards to display the actual boss icon, display name (e.g. Cardinal Adina Challenge Mode), and mode badges immediately after the local parse finishes (during the Parsing and Uploading stages). Previously, these details were hidden behind a generic cloud icon and the raw filename until dps.report resolved." }
          ]
        },
        {
          category: "⏱️ Fight Time Precision",
          items: [
            { title: "Duration Formatting", desc: "Changed duration rounding from nearest-second (Math.round) to truncation (Math.floor). This matches Elite Insights' duration reporting exactly (e.g. a fight lasting 05m 48s 628ms correctly shows as 5:48 instead of rounding up to 5:49)." }
          ]
        },
        {
          category: "🔁 Auto-Retry Queue Resumption",
          items: [
            { title: "Outage Recovery", desc: "Fixed a bug in the retry queue where paused manual retry uploads remained stuck after dps.report returned online. The app now restarts processing the upload queue immediately upon status recovery." }
          ]
        },
        {
          category: "🔄 Duplicate Upload Handling",
          items: [
            { title: "Stuck in Resolving State", desc: "Fixed a bug where duplicate uploads (422 status) from concurrent uploader programs got permanently stuck in the Duplicate — resolving... state. If dps.report detects a duplicate but the file is still actively processing (returning no permalink), the app now automatically retries the upload after a short backoff until the permalink becomes available." }
          ]
        },
        {
          category: "🧹 UI & Clears Tab Tweaks",
          items: [
            { title: "Clears Tab Dhuum Label", desc: "Renamed the label for Dhuum in the Clears tracking tab from Voice in the Void (Dhuum) to Dhuum for cleaner layout alignment." },
            { title: "Clears Tab Typography", desc: "Increased the font size of the boss names in the Clears tracking tab from 10px to 12px to improve scannability and legibility." }
          ]
        },
        {
          category: "🐉 Harvest Temple (The Dragonvoid) Dragon Council Fix",
          items: [
            { title: "Wrong Cleared Status on Failed Runs", desc: "Fixed a critical bug where dragons that were never actually defeated (e.g. Zhaitan and Giants on a failed run) were incorrectly displayed as Cleared with a checkmark in the Dragon Council timeline. The root cause was that dps.report often omits the failed field entirely (null) for phases on wipe logs, and the parser was treating a missing failed flag as false (= not failed = cleared). Since every dragon was marked as cleared from the start, the wipe-point detection logic could never find the failure point — so no correction was ever applied. The fix changes the initial state to a conservative false (not cleared) when failed is null or absent, allowing the wipe-policy block to correctly identify which dragons were cleared before the wipe and which were not." }
          ]
        }
      ]
    },
    {
      version: "0.5.8",
      date: "August 13, 2026",
      notes: [
        {
          category: "🔧 Bug Fixes",
          items: [
            { title: "Challenge Mode Parser Adjustment", desc: "Adjusted the Portal Protocol local log parser to read the active state of Challenge Mode and Legendary CM events. This resolves a bug where Normal Mode runs (like Keep Construct or Soulless Horror) were incorrectly flagged as CM. To fix any logs already showing incorrect badges, delete them from both the Uploads feed and History, and then re-upload them." }
          ]
        }
      ]
    },
    {
      version: "0.5.7",
      date: "August 12, 2026",
      notes: [
        {
          category: "🚀 New Features",
          items: [
            { title: "Clears Tracker Dashboard", desc: "Track your weekly Guild Wars 2 Raid and Strike Mission boss clears in real-time. Input your API key with progression permission under Clears tab to start tracking." },
            { title: "Cerus CM Empowered Stacks", desc: "Logs now display a dynamic stack count badge (showing 0-2 stacks) representing how many stacks Cerus had at the 50% HP split phase. Powered by local EVTC buff parsing." },
            { title: "Automatic Log History Repair", desc: "A background service checks older history entries on startup and auto-calculates stack counts for preexisting logs." }
          ]
        },
        {
          category: "🎨 UI/UX Redesign",
          items: [
            { title: "Sleek Inline Manual Upload Toolbar", desc: "Replaced the heavy card design for manual file queuing with a clean, low-profile inline toolbar. Press Enter or click Upload to queue a log." },
            { title: "Responsive Icon-Only Mode", desc: "The titlebar navigation tabs automatically collapse into clean icons at narrow window sizes (under 465px) instead of getting cut off." },
            { title: "Improved Vertical Alignment", desc: "Tightened the spacing gap on the uploads page and properly aligned status and timer badges inside wing headers." }
          ]
        },
        {
          category: "🔧 Bug Fixes & Improvements",
          items: [
            { title: "Sidebar State Memory", desc: "Your choice to hide or show the left sidebar is now permanently remembered across restarts." },
            { title: "Window State Restoration", desc: "Window coordinates, size, and maximize state are preserved correctly next time the app opens." },
            { title: "Clears Icon Visibility", desc: "Updated Clears tracker tab to use the universally supported FontAwesome checklist icon." }
          ]
        }
      ]
    },
    {
      version: "0.5.6",
      date: "August 8, 2026",
      notes: [
        {
          category: "🚀 New Features",
          items: [
            { title: "Filters Revamp", desc: "Completely redesigned search and filtering dropdowns for boss encounters." }
          ]
        },
        {
          category: "🔧 Improvements",
          items: [
            { title: "Card Action Buttons Revamp", desc: "Optimized click areas and hover micro-animations on log cards." }
          ]
        }
      ]
    }
  ];

  let showPatchNotesModal = $state(false);
  let selectedPatchNotesVersion = $state("0.5.8");
  let currentAppVersion = $state(""); // real running version, set at startup via getVersion()

  function normalizeBoss(name?: string): string {
    return (name ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");
  }
  function vlAvailableFor(log: UploadRecord): boolean {
    if (log.is_convergence === true) return false;
    const enc = vlEncounterFor(log);
    if (!enc) return false;
    if (enc.cm_only === true) return log.is_cm === true;
    if (enc.lcm_only === true) return log.is_lcm === true;
    return log.is_cm === true || log.is_lcm === true;
  }
  // Returns the list of awarded VL rank defs for a log (multi-rank aware).
  // `log.vl_rank` may be a single string (old data) or a string[] (new).
  function vlCurrentRanks(log: UploadRecord): VlRankDef[] {
    if (log.is_convergence === true) return []; // Convergences don't use raid-boss VL ranks
    const enc = vlEncounterFor(log);
    if (!enc || !log.vl_rank) return [];
    const ids = Array.isArray(log.vl_rank) ? log.vl_rank : [log.vl_rank];
    return enc.ranks.filter((r) => ids.includes(r.id));
  }

  // ── Unified folder-target picker (replaces all Move/Save dropdowns) ──
  // A single centered modal avoids every overflow/clip/positioning problem of
  // dropdowns nested inside `.content-area` (overflow-y:auto). One surface,
  // all three flows: folder Move (per-log + group), folder Save (per-log +
  // group), Feed Save to Session.
  type PickerModal = {
    title: string;
    // Which flow opened the modal — drives the header/footer extras.
    flow: "move" | "save" | "session";
    logs: UploadRecord[];
    sessionId: string | null;   // owning session for Move (subfolder list); null for Save
    excludeSubFolderId: string | null;
    onPick: (targetSubFolderId: string | null) => void;
  } | null;
  let pickerModal = $state<PickerModal>(null);

  function openMovePicker(log: UploadRecord, sessionId: string, excludeSubFolderId: string | null, onPick: (targetSubFolderId: string | null) => void) {
    pickerModal = {
      title: "Move Log To…",
      flow: "move",
      logs: [log],
      sessionId,
      excludeSubFolderId,
      onPick: (target) => { onPick(target); pickerModal = null; },
    };
  }

  function openMoveGroupPicker(logs: UploadRecord[], excludeSubFolderId: string | null, onPick: (targetSubFolderId: string | null) => void) {
    pickerModal = {
      title: "Move Group To…",
      flow: "move",
      logs,
      sessionId: activeSessionId,
      excludeSubFolderId,
      onPick: (target) => { onPick(target); pickerModal = null; },
    };
  }

  function openSavePicker(logs: UploadRecord[], onPick: (sessionId: string) => void) {
    pickerModal = {
      title: logs.length > 1 ? "Save Logs To…" : "Save Log To…",
      flow: "save",
      logs,
      sessionId: null,
      excludeSubFolderId: null,
      onPick: (target) => {
        // `target` here is the chosen *session id* (Save flow).
        onPick(target as unknown as string);
        pickerModal = null;
      },
    };
  }

  // VL rank modal (multi-select)
  let vlModal = $state<{ log: UploadRecord; encounter: VlEncounter } | null>(null);
  function openVlModal(log: UploadRecord) {
    const enc = vlEncounterFor(log);
    if (!enc) return;
    vlModal = { log, encounter: enc };
  }
  // Stats modal (per-player damage + boon breakdown from dps.report)
  let statsModal = $state<{ permalink: string; bossName: string; bossIcon: string; localPath?: string; external?: { id: string; source: string; url: string } } | null>(null);
  function openStats(log: UploadRecord) {
    if (!log.url && !log.local_fallback) return;
    statsModal = {
      permalink: log.url ?? "",
      bossName: log.boss_name ?? "",
      bossIcon: resolveBossIconSrc(log),
      localPath: log.file_path || undefined,
    };
  }

  function openExternalStats(log: { id: string; source: string; url: string; bossName: string; numPlayers: number }) {
    statsModal = {
      permalink: "",
      bossName: log.bossName ?? "",
      bossIcon: getBossIcon(log.bossName, log.numPlayers),
      external: { id: log.id, source: log.source, url: log.url },
    };
  }
  function vlRanksOf(log: UploadRecord | undefined): string[] {
    if (!log?.vl_rank) return [];
    return Array.isArray(log.vl_rank) ? log.vl_rank : [log.vl_rank];
  }
  async function setVlRanks(rankId: string, add: boolean) {
    if (!vlModal) return;
    const path = vlModal.log.file_path;
    vlModal = null;
    try {
      await invoke("set_vl_ranks", { filePath: path, rankId, add });
      // Refresh the badge in-place across every store the log can live in.
      // We must NOT rely on the `upload-status` event here: that channel adds
      // logs back into the Uploads Feed, which would re-surface a Folders/
      // Subfolder log (and then it couldn't be removed). So we patch the rank
      // directly wherever the log currently lives.
      const apply = (log: any) => {
        if (log && log.file_path === path) {
          const set = new Set(vlRanksOf(log as UploadRecord));
          if (add) set.add(rankId);
          else set.delete(rankId);
          (log as any).vl_rank = set.size ? Array.from(set) : null;
        }
      };
      uploads = uploads.map((u) => { const c = { ...u }; apply(c); return c; });
      allHistory = allHistory.map((h) => { const c = { ...h }; apply(c); return c; });
      sessions = sessions.map((s) => {
        const logs = s.logs.map((l) => { const c = { ...l }; apply(c); return c; });
        const subfolders = (s.subfolders ?? []).map((sf: any) => ({
          ...sf,
          logs: sf.logs.map((l: any) => { const c = { ...l }; apply(c); return c; }),
        }));
        return { ...s, logs, subfolders };
      });
      // set_vl_ranks already wrote the SQL/JSON folder mirror for the patched
      // sessions. This call refreshes the in-memory views and writes settings
      // only; includeFolders=false keeps that path from re-writing folders.
      await persistConfig();
    } catch (e) {
      console.error("set_vl_ranks failed:", e);
    }
  }

  let playerIconsLoaded = $state<Record<string, boolean>>({});

  // ─── Shared filter model (Feed / History / Folders) ───────────────────────
  // Single source of truth so all three views behave identically. `FilterBar.svelte`
    // mutates this object directly and asks for a change; replace the object so the
    // parent's derived filters re-run (mutating a prop in place is not reliably tracked).
    let filters = $state({
      result: "all" as "all" | "success" | "failure",
      type: "all" as "all" | "raid" | "strike" | "fractal" | "convergence",
      boss: "all" as string,        // "all" or normalized boss key
      vlRank: "all" as string,      // "all" | "none" | "any" | specific id
      cmMode: "all" as "all" | "cm" | "lcm" | "normal" | "quickplay",
      search: "" as string,
      datePreset: "all" as "all" | "today" | "7d" | "30d" | "month" | "custom",
      dateFrom: "" as string,       // "YYYY-MM-DD" (from custom range)
      dateTo: "" as string,         // "YYYY-MM-DD" (from custom range)
      timeFrom: "" as string,       // "HH:MM" optional time-of-day lower bound
      timeTo: "" as string,         // "HH:MM" optional time-of-day upper bound
      profession: "all" as string | number, // "all" or a PROFESSIONS key / elite_spec id
      professionKind: "all" as "all" | "core" | "spec",
      hasNotes: false as boolean, // true = only show logs with notes attached
      isFavorite: false as boolean, // true = only show favorited logs
    });

    function handleFilterChange() {
      filters = { ...filters };
    }
    let sound_notifications = $state(true);
    let sound_id = $state<SoundId>("chime");
    let sound_volume = $state(70);
    let custom_sound_path = $state<string | null>(null);
    let confirm_remove_custom = $state(false);
    let sound_message = $state("");
    let desktop_notifications = $state(true);
    let prefersReducedMotion = $state(false);

    function custom_sound_name(): string {
      return custom_sound_path?.split(/[\\/]/).pop() ?? "";
    }

    function sound_settings(): SoundSettings {
      return {
        enabled: sound_notifications,
        soundId: sound_id,
        volume: Math.max(0, Math.min(100, Math.round(sound_volume))),
        customSoundPath: custom_sound_path,
      };
    }

    const SOUND_IDS: SoundId[] = ["chime", "soft_bell", "rising_two_note", "success_arpeggio"];

    function normalize_sound_id(value: string | undefined | null): SoundId {
      return SOUND_IDS.includes(value as SoundId) ? (value as SoundId) : "chime";
    }

    function normalize_custom_path(value: string | undefined | null): string | null {
      const name = value?.split(/[\\/]/).pop();
      return name ? name : null;
    }
  onMount(() => {
      prefersReducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    });

    const CONVERGENCE_BOSSES = new Set([
    "sorrow", "demonknight", "dreadwing", "hellsister", "umbriel",
    "greer", "greerthebightbringer", "greertheblightbringer", "decima", "decimathestormsinger", "ura", "urathesteamshrieker",
    "convergenceouternayos", "convergencemountbalrior"
  ]);

  const RAID_BOSSES = new Set([
    // Wing 1 – Spirit Vale
    "valeguardian",
        "sparrow",
        "spiritrun", "spiritrace", "spiritwoods",          // pre-event variants
    "gorsevalthemultifarious", "gorseval",
    "sabethathesaboteur", "sabetha",
    // Wing 2 – Salvation Pass
    "slothasor",
    "bandittrio", "banditescort", "escort",             // Bandit Trio + pre-event name variants
    "matthiasgabrel", "matthias",
    // Wing 3 – Stronghold of the Faithful
    "siegethestronghold", "escorttw", "mcleod", "mcleodthesilent", // Escort/Siege pre-event/boss variants
    "keepconstruct",
    "twistedcastle",                                    // pre-event
    "xera",
    // Wing 4 – Bastion of the Penitent
    "cairntheindomitable", "cairn",
    "mursaatoverseer",
    "samarog",
    "deimos",
    // Wing 5 – Hall of Chains
    "soullesshorror", "desmina",
    "riverofsouls",                                     // pre-event
    "statuegrenth", "statueofgrenth", "statues",        // Statues of Grenth pre-event
    "eyeoffate", "eyesoffate", "eyesofjudgment", "eyesofjudgement", "eyes", // Statue of Darkness
    "brokenking", "statueofice",                        // Statue of Ice
    "souleater", "eaterofsouls", "statueofdeath",       // Statue of Death
    "dhuum",
    // Wing 6 – Mythwright Gambit
    "conjuredamalgamate",
    "largostwins", "twinlargos", "nikare", "nikarerenut", "nikareandkenut",
    "qadim",
    // Wing 7 – The Key of Ahdashim
    "cardinalsabir",
    "cardinaladina",
    "qadimthepeerless",
    "gate", "keyofahdashimgate", "keyofahdashim",       // Gate pre-event/escort
    // Wing 8 – Mount Balrior
    "greer", "greerthebightbringer", "greertheblightbringer",
    "decima", "decimathestormsinger",
    "ura", "urathesteamshrieker",
  ]);

  // Pre-events / non-boss encounters: no boss, so a "% HP Left" is meaningless.
  // Hide it on the card and in the Discord formatter (Success/Fail only). Keys
  // are clean(boss_name) — these already match the RAID_BOSSES entries above.
  const HPLESS_ENCOUNTERS = new Set([
    "spiritrun", "spiritrace", "spiritwoods",    // W1 — Spirit Run pre-event
    "twistedcastle",                             // W3 — Twisted Castle pre-event
    "riverofsouls",                             // W5 — River of Souls pre-event
    "gate", "keyofahdashimgate", "keyofahdashim" // W7 — Key of Ahdashim Gate pre-event/escort
  ]);
  // Personal Story instances (is_story flag or STRIKE_REGISTRY expansion) also
  // have no boss HP, so they're HP-less too.
  function shouldShowHpLeft(log: any): boolean {
    if (isStoryBoss(log.boss_name, log)) return false;
    return !HPLESS_ENCOUNTERS.has(clean(log.boss_name));
  }

  const FRACTAL_BOSSES = new Set([
    "mama", "siaxthecorrupted", "ensolyssoftheendlesstorment", "ensolyssofendlesstorment",
    "skorvaldtheshattered", "artsariiv", "arkk",
    "aikeeperofthepeak", "ai",
    "kanaxaiscytheofsouls", "kanaxai",
    "eparchthelonelyking", "eparch",
    "captainmaitrin", "maitrin", "horrik",
    "aetherbladelet", "frizz",
    "jellyfishbeast", "jellyfish",
    "archdiviner",
    "thevoice", "deepstonevoice",
    "moltenberserker", "moltenfirestorm", "moltenboss",
    "moltenfirestormberserker",
      "chaosanomaly",
      "captaincrowe",
      "crowe",
      "shamanlornarr",
      "elementalsource",
      "jademaw",
      "bloomhunger",
      "mossman",
      "thaumanovaanomaly",
      "thaumanovaboss",
      "highpriestessamala",
      "amala",
      "ravingasura",
      "giganicus",
      "imbuedshaman",
      "siegemasterdulfy",
      "dulfy",
      "rampagingiceelemental",
      "dredgepowersuit",
      "rabidiceelemental",
      "whisperingshadow",
      "solitarythrone"
    ]);
  // Authoritative set of boss icon keys = every PNG actually present in /static/bosses
  // (minus unknown.png). This guarantees getBossIcon resolves correctly for any boss that
  // has an asset, independent of which encounter-type Set it lives in.
  const BOSS_ICONS = new Set([
    "aetherbladehideout","bandittrio","boneskinner","brokenking","cairntheindomitable",
    "cardinaladina","cardinalsabir","conjuredamalgamate","cosmicobservatory","decima",
    "deimos","dhuum","dragonvoid","eaterofsouls","eyeoffate","eyes","eyesoffate",
    "fraenirofjormag","freezie","gorseval","gorsevalthemultifarious","greer","harvesttemple",
    "icebroodconstruct","kainengoverlook","keepconstruct","kela","largostwins",
    "maitrin","matthiasgabrel","mcleodthesilent","ministerli","mursaatoverseer",
    "oldlionscourt","prototypevermilion","qadim","qadimthepeerless","riverofsouls",
    "sabethathesaboteur","samarog","slothasor","souleater","soullesshorror","spiritrace",
    "standardkittygolem","templeoffebe","twinlargos","twistedcastle","ura","valeguardian",
    "variniastormsounder","voiceandclaw","whisperingshadow","whisperofjormag","xera",
    "xunlaijadejunkyard",
    "nexusofeternity",
    "solitarythrone"
  ]);
  interface WingDef { name: string; bosses: string[]; }
  const WINGS: WingDef[] = [
    { name: "Wing 1 · Spirit Vale",
          bosses: ["valeguardian", "sparrow", "spiritrun", "spiritrace", "spiritwoods", "gorsevalthemultifarious", "gorseval", "sabethathesaboteur", "sabetha"] },
    { name: "Wing 2 · Salvation Pass",
      bosses: ["slothasor","bandittrio","banditescort","escort","matthiasgabrel","matthias"] },
    { name: "Wing 3 · Stronghold of the Faithful",
      bosses: ["siegethestronghold","escorttw","mcleod","mcleodthesilent","keepconstruct","twistedcastle","xera"] },
    { name: "Wing 4 · Bastion of the Penitent",
      bosses: ["cairntheindomitable","cairn","mursaatoverseer","samarog","deimos"] },
    { name: "Wing 5 · Hall of Chains",
      bosses: ["soullesshorror","desmina","riverofsouls","statuegrenth","statueofgrenth","statues","eyeoffate","eyesoffate","eyesofjudgment","eyesofjudgement","eyes","brokenking","statueofice","souleater","eaterofsouls","statueofdeath","dhuum"] },
    { name: "Wing 6 · Mythwright Gambit",
      bosses: ["conjuredamalgamate","largostwins","twinlargos","nikare","nikarekenut","nikareandkenut","qadim"] },
    { name: "Wing 7 · The Key of Ahdashim",
      bosses: ["gate","keyofahdashimgate","keyofahdashim","cardinalsabir","cardinaladina","qadimthepeerless"] },
    { name: "Wing 8 · Mount Balrior",
      bosses: ["greer","greerthebightbringer","greertheblightbringer","decima","decimathestormsinger","ura","urathesteamshrieker"] },
  ];

  const BOSS_CATEGORIES: Record<string, string> = {
    // IBS Strikes
    "shiverpeakspass": "Icebrood Saga Strikes",
    "icebroodconstruct": "Icebrood Saga Strikes",
    "voiceofthefallen": "Icebrood Saga Strikes",
    "clawofthefallen": "Icebrood Saga Strikes",
    "voiceandclaw": "Icebrood Saga Strikes",
    "kodanbrothers": "Icebrood Saga Strikes",
    "fraenirofjormag": "Icebrood Saga Strikes",
    "fraenir": "Icebrood Saga Strikes",
    "boneskinner": "Icebrood Saga Strikes",
    "whisperofjormag": "Icebrood Saga Strikes",
    "whisper": "Icebrood Saga Strikes",
    "coldwar": "Icebrood Saga Strikes",
    "variniastormsounder": "Icebrood Saga Strikes",

    // EoD Strikes
    "maitrin": "End of Dragons Strikes",
    "aetherbladehideout": "End of Dragons Strikes",
    "ankka": "End of Dragons Strikes",
    "xunlaijadejunkyard": "End of Dragons Strikes",
    "ministerli": "End of Dragons Strikes",
    "kainengoverlook": "End of Dragons Strikes",
    "dragonvoid": "End of Dragons Strikes",
    "harvesttemple": "End of Dragons Strikes",
    "oldlionscourt": "End of Dragons Strikes",
    "prototypevermilion": "End of Dragons Strikes",

    // SotO Strikes
    "dagda": "Secrets of the Obscure Strikes",
    "cosmicobservatory": "Secrets of the Obscure Strikes",
    "cerus": "Secrets of the Obscure Strikes",
    "templeoffebe": "Secrets of the Obscure Strikes",

    // Wintersday
    "freezie": "Wintersday",
    "secretlairofthesnowmen": "Wintersday",

    // Janthir Wilds Strikes
    "kela": "Guardian's Glade",

    // Fractals
    "mama": "Fractals",
    "siaxthecorrupted": "Fractals",
    "ensolyssoftheendlesstorment": "Fractals",
    "ensolyssofendlesstorment": "Fractals",
    "skorvaldtheshattered": "Fractals",
    "artsariiv": "Fractals",
    "arkk": "Fractals",
    "aikeeperofthepeak": "Fractals",
    "ai": "Fractals",
    "kanaxaiscytheofsouls": "Fractals",
    "kanaxai": "Fractals",
    "eparchthelonelyking": "Fractals",
    "eparch": "Fractals",
    "captainmaitrin": "Fractals",
    "horrik": "Fractals",
    "aetherbladelet": "Fractals",
    "frizz": "Fractals",
    "jellyfishbeast": "Fractals",
    "jellyfish": "Fractals",
    "archdiviner": "Fractals",
    "thevoice": "Fractals",
    "deepstonevoice": "Fractals",
    "moltenberserker": "Fractals",
    "moltenfirestorm": "Fractals",
    "moltenboss": "Fractals",
    "moltenfirestormberserker": "Fractals",
    "chaosanomaly": "Fractals",
    "captaincrowe": "Fractals",
    "crowe": "Fractals",
    "shamanlornarr": "Fractals",
    "elementalsource": "Fractals",
    "jademaw": "Fractals",
    "bloomhunger": "Fractals",
    "mossman": "Fractals",
    "thaumanovaanomaly": "Fractals",
    "thaumanovaboss": "Fractals",
    "highpriestessamala": "Fractals",
    "amala": "Fractals",
    "ravingasura": "Fractals",
    "giganicus": "Fractals",
    "imbuedshaman": "Fractals",
    "siegemasterdulfy": "Fractals",
    "dulfy": "Fractals",
    "rampagingiceelemental": "Fractals",
    "dredgepowersuit": "Fractals",
    "rabidiceelemental": "Fractals",
    "whisperingshadow": "Fractals"
  };

  // Map clean-boss → wing index for O(1) lookup
  const BOSS_TO_WING: Record<string, number> = {};
  WINGS.forEach((w, i) => w.bosses.forEach(b => { BOSS_TO_WING[b] = i; }));


  // Map clean-boss → wing index for O(1) lookup

  function getFractalName(bossName: string | undefined, numPlayers?: number): string {
    if (!bossName) return "";
    const c = clean(bossName);
    if (c === "mama" || c === "siaxthecorrupted" || c === "ensolyssoftheendlesstorment" || c === "ensolyssofendlesstorment") return "Nightmare";
    if (c === "skorvaldtheshattered" || c === "artsariiv" || c === "arkk") return "Shattered Observatory";
    if (c === "aikeeperofthepeak" || c === "ai") return "Sunqua Peak";
    if (c === "kanaxaiscytheofsouls" || c === "kanaxai") return "Silent Surf";
    if (c === "eparchthelonelyking" || c === "eparch") return "Lonely Tower";
    if (c === "captainmaitrin" || c === "maitrin" || c === "horrik") {
      if (numPlayers && numPlayers > 5) return "";
      return "Mai Trin Boss";
    }
    if (c === "aetherbladelet" || c === "frizz") return "Aetherblade";
    if (c === "jellyfishbeast" || c === "jellyfish") return "Aquatic Ruins";
    if (c === "archdiviner") return "Cliffside";
    if (c === "thevoice" || c === "deepstonevoice") return "Deepstone";
    if (c === "moltenberserker" || c === "moltenfirestorm" || c === "moltenboss" || c === "moltenfirestormberserker") return "Molten Boss / Molten Furnace";
    if (c === "chaosanomaly") return "Chaos";
    if (c === "captaincrowe" || c === "crowe") return "Siren's Reef";
    if (c === "shamanlornarr" || c === "elementalsource") return "Snowblind";
    if (c === "jademaw") return "Solid Ocean";
    if (c === "bloomhunger" || c === "mossman") return "Swampland";
    if (c === "thaumanovaanomaly" || c === "thaumanovaboss") return "Thaumanova Reactor";
    if (c === "highpriestessamala" || c === "amala") return "Twilight Oasis";
    if (c === "ravingasura") return "Urban Battleground";
    if (c === "giganicus" || c === "imbuedshaman") return "Volcanic";
    if (c === "siegemasterdulfy" || c === "dulfy") return "Uncategorized";
    if (c === "rampagingiceelemental" || c === "dredgepowersuit" || c === "rabidiceelemental") return "Dredgehaunt Cliffs";
    if (c === "whisperingshadow") return "Kinfall Fractal";
    return "";
  }

  function getDiscordBossName(bossName: string | undefined, numPlayers?: number): string {
    if (!bossName) return "Unknown";
    const frac = getFractalName(bossName, numPlayers);
    if (frac) return `${frac} (Fractal)`;
    return getBossDisplayName(bossName);
  }

  function getLabelName(bossName: string | undefined): string {
    if (!bossName) return "Unknown";
    return getBossDisplayName(bossName);
  }

  function getEncounterType(bossName: string | undefined, numPlayers?: number, isConvergence?: boolean): "raid" | "strike" | "fractal" | "convergence" {
    if (!bossName) return "raid";
    if (isConvergence === true) return "convergence";
    const c = clean(bossName);
    if (["sorrow", "demonknight", "dreadwing", "hellsister", "umbriel", "convergenceouternayos"].includes(c)) {
      return "convergence";
    }
    if (["greer", "greerthebightbringer", "greertheblightbringer", "decima", "decimathestormsinger", "ura", "urathesteamshrieker", "convergencemountbalrior"].includes(c)) {
      if (c === "convergencemountbalrior" || (numPlayers ?? 0) > 10) {
        return "convergence";
      }
      return "raid";
    }
    if (RAID_BOSSES.has(c)) return "raid";
    if (["captainmaitrin", "maitrin", "horrik"].includes(c) && (numPlayers ?? 0) > 5) {
      return "strike";
    }
    if (FRACTAL_BOSSES.has(c)) return "fractal";
    return "strike";
  }

  // ─── Selection State ─────────────────────────────────────────────────
  let selectedLogs = $state<Set<string>>(new Set());
  let wingCollapsed = $state<Record<number, boolean>>({});
  let categoryCollapsed = $state<Record<string, boolean>>({});
  let showAllUploads = $state(false);
    let copyFeedback = $state("");
  let isOnline = $state(true);
  let uploads = $state<UploadRecord[]>([]);
  // Hard cap on in-memory Feed entries so the array can't grow unbounded

  // `filteredUploads`; this keeps the underlying source bounded too.
  const MAX_FEED_LOGS = 500;
  let deletedPaths = $state<Set<string>>(new Set()); // paths the user deleted from the feed (hidden, race-proof)
  let confirmTitle = $state("");
  let confirmMessage = $state("");
  let confirmCallback = $state<(() => void) | null>(null);
  let showConfirmModal = $state(false);

  function clean(s: string | undefined): string {
    let name = (s ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");
    if (name.includes("umbriel")) return "umbriel";
    if (name.includes("greer")) return "greer";
    if (name.includes("decima")) return "decima";
    if (name.includes("ura")) return "ura";
    if (name === "oldlion" || name === "oldlionscourt") return "oldlionscourt";
    if (name === "samaroq" || name === "samarog") return "samarog";
    if (name === "captainmaitrin" || name === "maitrin") return "captainmaitrin";
    if (name === "aetherbladehideout") return "aetherbladehideout";
    if (name === "ministerli" || name === "kainengoverlook") return "kainengoverlook";
    if (name === "ankka" || name === "xunlaijadejunkyard") return "xunlaijadejunkyard";
    if (name === "dragonvoid" || name === "harvesttemple" || name === "harvesttemplecm") return "harvesttemple";
    if (name === "thevoiceandtheclaw" || name === "voiceandclaw" || name === "voiceandclawofthefallen" || name === "voiceofthefallen" || name === "clawofthefallen") return "voiceandclaw";
    if (name === "dagda" || name === "cosmicobservatory") return "cosmicobservatory";
    if (name === "cerus" || name === "templeoffebe") return "templeoffebe";
    if (name === "desminaescort" || name === "riverofsouls") return "riverofsouls";
    return name;
  }

  // The Dragon Council timeline is ONLY valid for The Dragonvoid (Harvest
  // Temple). dps.report sends `phases[]` for every fight, and several contain a
  // dragon fragment ("jormag" appears in Whisper of Jormag / Fraenir of Jormag
  // too), so we must explicitly gate on the canonical Dragonvoid boss keys both
  // here and in the backend — otherwise non-Dragonvoid bosses render a spurious
  // Dragon Council strip (observed by a tester on Whisper of Jormag).
  function isDragonvoid(bossName: string | undefined): boolean {
    const c = (bossName ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");
    return c === "dragonvoid" || c === "harvesttemple" || c === "thedragonvoid";
  }
  function isKainengOverlook(bossName: string | undefined): boolean {
    if (!bossName) return false;
    const c = clean(bossName);
    return c === "kainengoverlook" || c === "ministerli";
  }

  // Canonical strike registry. dps.report sends EITHER the strike/map name
  // (e.g. "Temple of Febe") OR the boss NPC name (e.g. "Cerus") for the same
  // fight, so we key by cleaned boss_name and derive all three display strings
  // (expansion / strike / boss) from one source — they can never disagree.
  interface StrikeInfo { expansion: string; strike: string; boss: string; }
  const STRIKE_REGISTRY: Record<string, StrikeInfo> = {
    // Icebrood Saga
    shiverpeakspass: { expansion: "Icebrood Saga", strike: "Shiverpeak Pass", boss: "Whisper of Jormag" },
    variniastormsounder: { expansion: "Icebrood Saga", strike: "Cold War", boss: "Varinia Stormsounder" },
    icebroodconstruct: { expansion: "Icebrood Saga", strike: "Icebrood Construct", boss: "Icebrood Construct" },
    voiceofthefallen: { expansion: "Icebrood Saga", strike: "Voice of the Fallen", boss: "Voice and Claw of the Fallen" },
    clawofthefallen: { expansion: "Icebrood Saga", strike: "Claw of the Fallen", boss: "Voice and Claw of the Fallen" },
    voiceandclaw: { expansion: "Icebrood Saga", strike: "Voice and Claw of the Fallen", boss: "Voice and Claw of the Fallen" },
    kodanbrothers: { expansion: "Icebrood Saga", strike: "Kodan Brothers", boss: "Kodan Brothers" },
    fraenirofjormag: { expansion: "Icebrood Saga", strike: "Fraenir of Jormag", boss: "Fraenir of Jormag" },
    fraenir: { expansion: "Icebrood Saga", strike: "Fraenir of Jormag", boss: "Fraenir of Jormag" },
    boneskinner: { expansion: "Icebrood Saga", strike: "Boneskinner", boss: "Boneskinner" },
    whisperofjormag: { expansion: "Icebrood Saga", strike: "Whisper of Jormag", boss: "Whisper of Jormag" },
    whisper: { expansion: "Icebrood Saga", strike: "Whisper of Jormag", boss: "Whisper of Jormag" },
    coldwar: { expansion: "Icebrood Saga", strike: "Cold War", boss: "Cold War" },
    // End of Dragons
    captainmaitrin: { expansion: "End of Dragons", strike: "Aetherblade Hideout", boss: "Captain Mai Trin" },
    maitrin: { expansion: "End of Dragons", strike: "Aetherblade Hideout", boss: "Captain Mai Trin" },
    aetherbladehideout: { expansion: "End of Dragons", strike: "Aetherblade Hideout", boss: "Captain Mai Trin" },
    xunlaijadejunkyard: { expansion: "End of Dragons", strike: "Xunlai Jade Junkyard", boss: "Ankka" },
    ankka: { expansion: "End of Dragons", strike: "Xunlai Jade Junkyard", boss: "Ankka" },
    kainengoverlook: { expansion: "End of Dragons", strike: "Kaineng Overlook", boss: "Minister Li" },
    ministerli: { expansion: "End of Dragons", strike: "Kaineng Overlook", boss: "Minister Li" },
    thedragonvoid: { expansion: "End of Dragons", strike: "Harvest Temple", boss: "The Dragonvoid" },
    dragonvoid: { expansion: "End of Dragons", strike: "Harvest Temple", boss: "The Dragonvoid" },
    harvesttemple: { expansion: "End of Dragons", strike: "Harvest Temple", boss: "The Dragonvoid" },
    oldlionscourt: { expansion: "End of Dragons", strike: "Old Lion's Court", boss: "Prototype Watchknights" },
    oldlion: { expansion: "End of Dragons", strike: "Old Lion's Court", boss: "Prototype Watchknights" },
    prototypevermilion: { expansion: "End of Dragons", strike: "Old Lion's Court", boss: "Prototype Watchknights" },
    prototypeindigo: { expansion: "End of Dragons", strike: "Old Lion's Court", boss: "Prototype Watchknights" },
    prototypegold: { expansion: "End of Dragons", strike: "Old Lion's Court", boss: "Prototype Watchknights" },
    // Secrets of the Obscure
    cosmicobservatory: { expansion: "Secrets of the Obscure", strike: "Cosmic Observatory", boss: "Dagda" },
    dagda: { expansion: "Secrets of the Obscure", strike: "Cosmic Observatory", boss: "Dagda" },
    templeoffebe: { expansion: "Secrets of the Obscure", strike: "Temple of Febe", boss: "Cerus" },
    cerus: { expansion: "Secrets of the Obscure", strike: "Temple of Febe", boss: "Cerus" },
    // Visions of Eternity (Janthir-era strike rebrand; Kela lives here per user)
    kela: { expansion: "Visions of Eternity", strike: "Guardian's Glade", boss: "Kela, Seneschal of Waves" },
    kelaseneschalofwaves: { expansion: "Visions of Eternity", strike: "Guardian's Glade", boss: "Kela, Seneschal of Waves" },
    // Visions of Eternity: Nexus of Eternity (new strike encounter)
    vloxx: { expansion: "Visions of Eternity", strike: "Nexus of Eternity", boss: "Vloxx" },
    // Wintersday: Secret Lair of the Snowmen (seasonal strike)
    freezie: { expansion: "Wintersday", strike: "Secret Lair of the Snowmen", boss: "Freezie" },
    secretlairofthesnowmen: { expansion: "Wintersday", strike: "Secret Lair of the Snowmen", boss: "Freezie" },
    // Special Forces Training Area (golem / training dummies)
    standardkittygolem: { expansion: "Special Forces Training Area", strike: "Kitty Golem", boss: "Standard Kitty Golem" },
    kittygolem:        { expansion: "Special Forces Training Area", strike: "Kitty Golem", boss: "Kitty Golem" },
    golem:             { expansion: "Special Forces Training Area", strike: "Kitty Golem", boss: "Kitty Golem" },
    // Personal Story (asura lvl-10 arc). dps.report labels these by INSTANCE name.
    // Keyed on instance keywords so any boss-NPC name dps.report sends maps to the right
    // instance. Map IDs kept for future-proofing (option to parse map_id from EVTC later).
    //   The Snaff Prize (map 579), Taking Credit Back (584), A Sparkling Rescue (581),
    //   Stand By Your Krewe (594), Here/There/Everywhere (587)
    snaffprize:       { expansion: "Personal Story", strike: "The Snaff Prize", boss: "The Snaff Prize" },
    thesnaffprize:    { expansion: "Personal Story", strike: "The Snaff Prize", boss: "The Snaff Prize" },
    takingcreditback: { expansion: "Personal Story", strike: "Taking Credit Back", boss: "Taking Credit Back" },
    sparklingrescue:  { expansion: "Personal Story", strike: "A Sparkling Rescue", boss: "A Sparkling Rescue" },
    asparklingrescue: { expansion: "Personal Story", strike: "A Sparkling Rescue", boss: "A Sparkling Rescue" },
    standbyyourkrewe: { expansion: "Personal Story", strike: "Stand By Your Krewe", boss: "Stand By Your Krewe" },
    herethere:        { expansion: "Personal Story", strike: "Here, There, Everywhere", boss: "Here, There, Everywhere" },
    herethereeverywhere: { expansion: "Personal Story", strike: "Here, There, Everywhere", boss: "Here, There, Everywhere" },
  };
  function getStrikeInfo(bossName: string | undefined): StrikeInfo | undefined {
    if (!bossName) return undefined;
    return STRIKE_REGISTRY[clean(bossName)];
  }
  function getStrikeBossName(bossName: string | undefined): string {
    const si = getStrikeInfo(bossName);
    if (si) return si.boss;
    return getBossDisplayName(bossName);
  }


  function getStoryInstance(bossName: string | undefined, log?: any): string | undefined {
    // Prefer the authoritative flag the backend sets from the story map id.
    if (log?.is_story) return log.boss_name ?? (bossName ? STRIKE_REGISTRY[clean(bossName)]?.strike : undefined);
    if (!bossName) return undefined;
    const c = clean(bossName);
    // Only Personal Story instances belong under that header — a generic strike
    // (e.g. Cerus / Temple of Febe) must NOT be captured here or it gets bucketed
    // into Personal Story by the callers' `storyInst ? "Personal Story" : ...`.
    const si = STRIKE_REGISTRY[c];
    return si && si.expansion === "Personal Story" ? si.strike : undefined;
  }
  function isStoryBoss(bossName: string | undefined, log?: any): boolean {
    if (log?.is_story) return true;
    if (!bossName) return false;
    return clean(bossName) in STRIKE_REGISTRY && STRIKE_REGISTRY[clean(bossName)]?.expansion === "Personal Story";
  }
  // Story instances have no boss icon in /bosses — use the chapter art the user
  // dropped in /static/story_icons (filenames are clean(boss_name) stems).
  function getStoryIcon(bossName: string | undefined, log?: any): string | undefined {
    if (!isStoryBoss(bossName, log)) return undefined;
    return `/story_icons/${clean(bossName)}.png`;
  }
  function getBossDisplayName(bossName: string | undefined): string {
    if (!bossName) return "Unknown Encounter";
    const si = getStrikeInfo(bossName);
    if (si) return si.boss;
    const c = clean(bossName);
    if (c === "mama") return "M.A.M.A";
    if (c === "siaxthecorrupted") return "Siax the Corrupted";
    if (c === "ensolyssoftheendlesstorment" || c === "ensolyssofendlesstorment") return "Ensolyss of the Endless Torment";
    if (c === "skorvaldtheshattered") return "Skorvald the Shattered";
    if (c === "artsariiv") return "Artsariiv";
    if (c === "arkk") return "Arkk";
    if (c === "aikeeperofthepeak" || c === "ai") return "Ai, Keeper of the Peak";
    if (c === "kanaxaiscytheofsouls" || c === "kanaxai") return "Kanaxai, Scythe of Souls";
    if (c === "eparchthelonelyking" || c === "eparch") return "Eparch, The Lonely King";
    if (c === "captainmaitrin" || c === "maitrin") return "Captain Mai Trin";
    if (c === "horrik") return "Horrik";
    if (c === "aetherbladelet" || c === "frizz") return "Frizz (Aetherblade)";
    if (c === "jellyfishbeast" || c === "jellyfish") return "Jellyfish Beast";
    if (c === "archdiviner") return "Archdiviner";
    if (c === "thevoice" || c === "deepstonevoice") return "The Voice";
    if (c === "moltenberserker" || c === "moltenfirestorm" || c === "moltenboss" || c === "moltenfirestormberserker") return "Molten Alliance";
    if (c === "chaosanomaly") return "Chaos Anomaly";
    if (c === "captaincrowe" || c === "crowe") return "Captain Crowe";
    if (c === "shamanlornarr" || c === "elementalsource") return "Shaman Lornarr";
    if (c === "jademaw") return "Jade Maw";
    if (c === "bloomhunger") return "Bloomhunger";
    if (c === "mossman") return "Mossman";
    if (c === "thaumanovaanomaly" || c === "thaumanovaboss") return "Thaumanova Anomaly";
    if (c === "highpriestessamala" || c === "amala") return "High Priestess Amala";
    if (c === "ravingasura") return "Raving Asura";
    if (c === "giganicus" || c === "imbuedshaman") return "Imbued Shaman";
    if (c === "siegemasterdulfy" || c === "dulfy") return "Siege Master Dulfy";
    if (c === "rampagingiceelemental" || c === "dredgepowersuit" || c === "rabidiceelemental") return "Dredge Powersuit / Ice Elemental";
    if (c === "sorrow") return "Sorrow";
    if (c === "demonknight") return "Demon Knight";
    if (c === "dreadwing") return "Dreadwing";
    if (c === "hellsister") return "Hell Sister";
    if (c === "umbriel") return "Umbriel, Halberd of House Aurkus";
    if (c === "greer" || c === "greertheblightbringer" || c === "greerthebightbringer") return "Greer, the Blightbringer";
    if (c === "decima" || c === "decimathestormsinger") return "Decima, the Stormsinger";
    if (c === "ura" || c === "urathesteamshrieker") return "Ura, the Steamshrieker";
    if (c === "convergenceouternayos") return "Convergence: Outer Nayos";
    if (c === "convergencemountbalrior") return "Convergence: Mount Balrior";
    if (c === "vloxx") return "Vloxx";
    if (c === "mcleod" || c === "mcleodthesilent") return "McLeod the Silent";
    if (c === "gate" || c === "keyofahdashimgate" || c === "keyofahdashim") return "Key of Ahdashim Gate";
    if (c === "voiceandclaw") return "Voice and Claw of the Fallen";
    if (c === "oldlion" || c === "oldlionscourt" || c === "prototypevermilion" || c === "prototypeindigo" || c === "prototypegold") return "Old Lion's Court";
    if (c === "aetherbladehideout") return "Aetherblade Hideout";
    if (c === "kainengoverlook") return "Kaineng Overlook";
    if (c === "xunlaijadejunkyard") return "Xunlai Jade Junkyard";
    if (c === "harvesttemple") return "Harvest Temple";
    if (c === "cosmicobservatory") return "Cosmic Observatory";
    if (c === "templeoffebe") return "Temple of Febe";
    if (c === "riverofsouls") return "River of Souls";
    if (c === "brokenking" || c === "statueofice") return "Statue of Ice (Broken King)";
    if (c === "souleater" || c === "eaterofsouls" || c === "statueofdeath") return "Statue of Death (Eater of Souls)";
    if (c === "eyeoffate" || c === "eyesoffate" || c === "eyes" || c === "eyesofjudgment" || c === "eyesofjudgement") return "Statue of Darkness (Eyes)";
    if (c === "dhuum") return "Dhuum";
    if (c === "conjuredamalgamate") return "Conjured Amalgamate";
    if (c === "largostwins" || c === "twinlargos" || c === "nikare" || c === "nikarekenut") return "Twin Largos";
    if (c === "qadim") return "Qadim";
    if (c === "cardinalsabir") return "Cardinal Sabir";
    if (c === "cardinaladina") return "Cardinal Adina";
    if (c === "qadimthepeerless") return "Qadim the Peerless";
    if (c === "kela" || c === "kelaseneschalofwaves") return "Kela, Seneschal of Waves";
    return bossName;
  }

  function getModeBossDisplayName(bossName: string | undefined, log?: UploadRecord): string {
    const base = getBossDisplayName(bossName);
    if (!bossName || !log) return base;
    const c = clean(bossName);
    if ((c === "greer" || c === "greertheblightbringer" || c === "greerthebightbringer") && showChallengeMode(log)) {
      return "Godspoil Greer";
    }
    if ((c === "decima" || c === "decimathestormsinger") && showChallengeMode(log)) {
      return "Godsquall Decima";
    }
    if ((c === "ura" || c === "urathesteamshrieker") && (showChallengeMode(log) || showLegendaryCm(log))) {
      return "Godscream Ura";
    }
    return base;
  }

  function wvwBadgeColor(mapId?: number | null): string {
    switch (mapId) {
      case 1099: return "#fca59d"; // Red Borderlands
      case 95: return "#69dcaf"; // Green Borderlands
      case 96: return "#5fa3f8"; // Blue Borderlands
      case 38: return "#aaaaaa"; // Eternal Battlegrounds
      case 968: return "#aaaaaa"; // Edge of the Mists
      default: return "#aaaaaa";
    }
  }
  function wvwBadgeBg(mapId?: number | null): string {
    switch (mapId) {
      case 1099: return "#381e22"; // Red Borderlands
      case 95: return "#1e3630"; // Green Borderlands
      case 96: return "#1f2b43"; // Blue Borderlands
      case 38: return "#515960"; // Eternal Battlegrounds
      case 968: return "#515960"; // Edge of the Mists
      default: return "#515960";
    }
  }
  function wvwMapName(mapId: number): string {
    const names: Record<number, string> = {
      38: "Eternal Battlegrounds",
      95: "Green Borderlands",
      96: "Blue Borderlands",
      1099: "Red Borderlands",
      968: "Edge of the Mists",
      899: "Obsidian Sanctum"
    };
    return names[mapId] ?? `WvW (map ${mapId})`;
  }
  function formatDuration(seconds?: number | null): string {
    if (seconds == null || Number.isNaN(seconds)) return "0:00";
    const total = Math.max(0, Math.floor(seconds));
    const mins = Math.floor(total / 60);
    const secs = total % 60;
    return `${mins}:${secs.toString().padStart(2, "0")}`;
  }

  // Kitty Golem (Special Forces Training Area) test — reuse the same key the
  // Training badge uses so the DMG badge only shows for golem logs (for now).
  function isGolemLog(log: UploadRecord): boolean {
    return clean(log.boss_name).includes("golem");
  }

  // Honest pipeline stepper for in-flight cards (Queued -> Resolved).
  // `stage` is emitted on every upload-status event; `status` fills the tail.
  function uploadStageList(log: any): { label: string; state: "done" | "active" | "pending" }[] {
    const order = ["Queued", "Reading", "Parsing", "Uploading"];
    const idx = order.indexOf(log.stage ?? "");
    const stages =
      idx >= 0
        ? order.map((s, i) => ({
            label: s,
            state: (i < idx ? "done" : i === idx ? "active" : "pending") as "done" | "active" | "pending",
          }))
        : order.map((s) => ({ label: s, state: "pending" as "done" | "active" | "pending" }));
    const activeLabel = idx >= 0 ? order[idx] : log.stage ?? "";
    stages.forEach((s) => {
      const i = order.indexOf(s.label);
      if (i >= 0) s.state = i < order.indexOf(activeLabel) ? "done" : i === order.indexOf(activeLabel) ? "active" : "pending";
    });
    // "Resolved" is only done at a TERMINAL status — never mid-pipeline, even
    // though local metadata (and local_fallback) can be present earlier. This
    // prevents the stepper from showing a green Resolved check while still
    // Uploading/Parsing.
    const TERMINAL = ["Completed", "Failed", "On Hold", "Off Hold"];
    // Parallel pipeline: Parsing and Uploading can both be active simultaneously
    if (log.status !== "On Hold" && log.ei_done != null && log.upload_done != null) {
      if (log.ei_done === false && log.upload_done === false) {
        const parsingIdx = order.indexOf("Parsing");
        const uploadIdx = order.indexOf("Uploading");
        if (parsingIdx >= 0) stages[parsingIdx].state = "active";
        if (uploadIdx >= 0) stages[uploadIdx].state = "active";
      } else if (log.ei_done === true && log.upload_done === false) {
        const parsingIdx = order.indexOf("Parsing");
        const uploadIdx = order.indexOf("Uploading");
        if (parsingIdx >= 0) stages[parsingIdx].state = "done";
        if (uploadIdx >= 0) stages[uploadIdx].state = "active";
      } else if (log.ei_done === false && log.upload_done === true) {
        const parsingIdx = order.indexOf("Parsing");
        const uploadIdx = order.indexOf("Uploading");
        if (parsingIdx >= 0) stages[parsingIdx].state = "active";
        if (uploadIdx >= 0) stages[uploadIdx].state = "done";
      }
    } else if (log.status === "On Hold") {
      const parsingIdx = order.indexOf("Parsing");
      const uploadIdx = order.indexOf("Uploading");
      if (log.ei_done === true && parsingIdx >= 0) stages[parsingIdx].state = "done";
      if (uploadIdx >= 0) stages[uploadIdx].state = "pending";
    }
    stages.push({ label: "Resolved", state: (log.status === "On Hold" ? "pending" : (TERMINAL.includes(log.status) ? "done" : "pending")) });
    return stages;
  }

  // Statuses where the log is still working on the report and must not show
    // the full action row (Stats/Open/View Report/etc.). Completed/Failed/On Hold
    // are resolved and get the full actions.
    const RESOLVING_STATUSES = new Set([
      "Queued",
      "Reading",
      "Parsing",
      "Uploading",
      "Processing",
      "Duplicate",
    ]);

    function isResolvingLog(log: any): boolean {
      return RESOLVING_STATUSES.has(log.status);
    }

    // Show the cloud placeholder only while the EVTC hasn't been parsed yet
    // (i.e. boss_name is absent). Once the local parser emits boss_name at the
    // "Parsing" stage, switch to the real boss icon so the full card context
    // (icon + name + HP% + mode badge) is visible during the upload pipeline.
    function isReadingLog(log: any): boolean {
      return !log.boss_name;
    }

  // True kill: dps.report verdict OR local dead-boss scrape (0% boundary).
  function isKillParse(log: any): boolean {
    return log.success === true || (typeof log.boss_hp_left === "number" && log.boss_hp_left <= 0.005);
  }

  // Canonical Harvest Temple dragon order. The EVTC may only contain the dragons
  // actually spawned, so we fill the full council and mark unseen ones "not reached".
  const DRAGON_SEQUENCE = [
    { key: "jormag", name: "Jormag" },
    { key: "primordus", name: "Primordus" },
    { key: "kralkatorrik", name: "Kralkatorrik" },
    { key: "mordremoth", name: "Mordremoth" },
    { key: "zhaitan", name: "Zhaitan" },
    { key: "soowon", name: "Soo-Won" },
  ];
  // The Dragon Council is driven by dps.report phases (the EVTC has no per-dragon
  // HP). A dragon is `dead` when its phase came back cleared (failed:false); `alive`
  // when it was reached but the run wiped on it (failed:true); `unreached` when the
  // group never got that far (absent from phases[]). We mark a dragon "reached" as
  // soon as any earlier dragon in canonical order is dead/alive, so the council lays
  // out left→right as the fight actually progressed (this is a presentation cue only;
  // dps.report owns the authoritative per-dragon verdict).
  function dragonCouncil(hp: DragonHp[]): Array<{ key: string; name: string; state: "dead" | "alive" | "unreached"; pct: number; reached: boolean; hp_left: number }> {
    const byKey = new Map(hp.map((d) => [d.key, d]));
    let reachedAny = false;
    return DRAGON_SEQUENCE.map((seq) => {
      const d = byKey.get(seq.key);
      let state: "dead" | "alive" | "unreached";
      let pct = d && d.died ? 0 : 100;
      let reached = false;
      if (d) {
        reached = true;
        state = d.died ? "dead" : "alive";
      } else if (reachedAny) {
        // An earlier dragon was reached in this log: the fight progressed to this
        // one, but its phase never came back — treat as reached-but-not-cleared.
        reached = true;
        state = "alive";
      } else {
        state = "unreached";
      }
      if (d) reachedAny = true;
      return { key: seq.key, name: seq.name, state, pct, reached, hp_left: d ? d.hp_left : 100 };
    });
  }

  // Single merged Dragon Council for The Dragonvoid: one left→right row of
  // every fight element (dragons + Purification hearts + Void mini-bosses),
  // driven by `log.bosses_phases`. Each chip carries its clear/x mark AND — for
  // the 6 elder dragons — the HP bar/state pulled from `bosses_hp` (by key).
  // `kind` ("dragon" | "heart" | "miniboss") tints the chip; icons resolve to
  // /bosses/{icon}.png when present, else the default the{key}void.png.
  function orderForAdd(name: string): number {
    const orderMap: Record<string, number> = {
      timecaster: 0,
      giants: 1,
      saltspray: 2,
      obliterator: 3,
      goliath: 4,
    };
    return orderMap[name] ?? 99;
  }
  function dragonCouncilMerged(
    phases: DragonPhase[],
    hpByKey: Map<string, DragonHp>,
  ): Array<{
    key: string; name: string; icon: string; kind: string;
    cleared: boolean; hp: number | null; died: boolean; hpState: string;
  }> {
    const purification2 = phases.find((p) => p.key === "purification2");
    return phases.map((p) => {
      const hp = hpByKey.get(p.key);
      const hasHp = hp != null;
      // Time Caster is subordinate to Purification 2 — only show cleared when
      // Purification 2 itself was cleared, matching EI instance semantics.
      const effectiveCleared =
        p.key === "timecaster" && purification2 != null
          ? purification2.cleared
          : p.cleared;
      // For the 6 elder dragons the timeline `cleared` flag is the
      // authoritative source of truth for defeated state: cleared → 0% HP.
      // For non-cleared dragons, use the actual HP remaining from the
      // getJson `targets[]` array (extracted by the backend in
      // dragon_phase_state_with_success). This shows the real HP left when
      // you wiped on a dragon instead of the placeholder 100%. If no hp
      // data is available (e.g. the dragon was never reached), fall back
      // to 100%.
      const isDragon = p.kind === "dragon";
      const died = isDragon ? effectiveCleared : hasHp ? hp!.died : false;
      const hpLeft = isDragon
        ? effectiveCleared
          ? 0
          : hasHp
            ? hp!.hp_left
            : 100
        : hasHp
          ? hp!.hp_left
          : null;
      const hpState = isDragon
        ? effectiveCleared
          ? "dead"
          : hasHp
            ? hp!.died
              ? "dead"
              : "alive"
            : "alive"
        : hasHp
          ? hp!.died
            ? "dead"
            : "alive"
          : "dead";
      return {
        key: p.key,
        name: p.name,
        icon: p.icon ? `/bosses/${p.icon}.png` : `/bosses/the${p.key}void.png`,
        kind: p.kind,
        cleared: effectiveCleared,
        hp: hpLeft,
        died,
        hpState,
      };
    });
  }

  // Compact DPS formatting: 33163 -> "33.2k", 1234567 -> "1.23M".
  function formatDps(dps?: number | null): string {
    if (dps == null || Number.isNaN(dps)) return "";
    if (dps >= 1_000_000) return (dps / 1_000_000).toFixed(2) + "M";
    if (dps >= 1_000) return (dps / 1_000).toFixed(1) + "k";
    return Math.round(dps).toString();
  }

  // Complete (un-abbreviated) number with thousands separators: 31456 -> "31,456".
  // Used for the golem Damage Dealt badge so the full value is shown, not "31k".
  function formatComplete(dmg?: number | null): string {
    if (dmg == null || Number.isNaN(dmg)) return "";
    return Math.round(dmg).toLocaleString("en-US");
  }

  function formatTotalTime(seconds?: number | null): string {
    return formatDuration(seconds);
  }

  // Compact "Xh Ym" for the per-view stat strip (Total Time).

  function getBossIcon(bossName: string | undefined, numPlayers?: number): string {
    const c = clean(bossName);
    if (!c) return "/bosses/unknown.png";
    // dps.report sends EITHER the strike/map name (e.g. "Temple of Febe") OR the
    // boss NPC name (e.g. "Cerus") for the same encounter. Map both to the icon key.
    const key = BOSS_ICON_ALIASES[c] ?? c;
    // Convergences have their own subfolder (assets added separately)
    if (getEncounterType(bossName, numPlayers, undefined) === "convergence") {
      // Canonicalize the variant convergence names (arcDPS reports long forms like
      // "Ura, the Steamshriker" or "Decima, the Stormsinger") to their asset key so
      // each metrix shows its OWN icon — not Greer's.
      const CONV_ICON_KEY: Record<string, string> = {
        greer: "greer", greerthebightbringer: "greer", greertheblightbringer: "greer",
        decima: "decima", decimathestormsinger: "decima",
        ura: "ura", urathesteamshrieker: "ura",
        // Mount Balrior metrix has no dedicated asset; reuse Greer as before.
        convergencemountbalrior: "greer",
        vloxx: "vloxx",
      };
      const base = CONV_ICON_KEY[c] ?? (c === "convergenceouternayos" ? null : c);
      if (!base) return "/bosses/unknown.png"; // map-name guard with no asset -> catch-all
      return `/convergences/${base}.png`;
    }
    // Fractals have their own subfolder (assets added separately)
    if (FRACTAL_BOSSES.has(key)) return `/fractals/${key}.png`;
    // Authoritative: any boss that has an icon PNG in /static/bosses resolves here
    if (BOSS_ICONS.has(key)) return `/bosses/${key}.png`;
    return "/bosses/unknown.png";
  }

  // cleaned local parser name -> icon asset key (resolves to a real PNG)
  const BOSS_ICON_ALIASES: Record<string, string> = {
    // Strikes / raids where arcDPS uses a long or alternate name
    kelaseneschalofwaves: "kela",
    secretlairofthesnowmen: "freezie",
    vloxx: "nexusofeternity",
    cerus: "templeoffebe",
    greerthebightbringer: "greer",
    greertheblightbringer: "greer",
    decimathestormsinger: "decima",
    captainmaitrin: "maitrin",
    voiceofthefallen: "voiceandclaw",
    desmina: "riverofsouls",
    // Fractals: arcDPS name -> fractal asset key
    arkk: "arkk",
    artsariiv: "artsariiv",
    mama: "mama",
    skorvaldtheshattered: "skorvaldtheshattered",
    nightmareoratuss: "siaxthecorrupted",
    kanaxaiscytheofhouseaurkus: "kanaxai",
    ensolyssoftheendlesstorment: "ensolyssoftheendlesstorment",
    ensolyssofendlesstorment: "ensolyssoftheendlesstorment", // typo variant -> real asset
    aikeeperofthepeak: "ai", // arcdps name -> ai.png
    kanaxaiscytheofsouls: "kanaxai", // arcdps name -> kanaxai.png
    eparchthelonelyking: "eparch", // arcdps name -> eparch.png
    eparch: "eparch",
    sorrowfulspellcaster: "ai",
    whisperingshadow: "whisperingshadow",
    // Old Lion's Court watchknights: dps.report may report the individual
    // Prototype (Vermilion/Indigo/Gold) rather than the strike name. Only
    // Vermilion has its own asset; Indigo & Gold fall back to the court icon.
    prototypeindigo: "oldlionscourt",
    prototypegold: "oldlionscourt",
    // Twin Largos: arcDPS may report individual boss names (Nikare/Kenut) instead
    // of the encounter name; canonicalize to the twinlargos icon asset.
    nikare: "twinlargos",
    kenut: "twinlargos",
    // Harvest Temple: "The Dragonvoid" is the in-game NPC name from EVTC;
    // Wingman's trigger 24375 is reported as plain "Void".
    thedragonvoid: "dragonvoid",
    void: "dragonvoid",
    statueofdarkness: "eyes",
    voiceandclawofthefallen: "voiceandclaw",
    thevoiceandtheclaw: "voiceandclaw",
    siegethestronghold: "keepconstruct",
    elementalaikeeperofthepeak: "ai",
    darkaikeeperofthepeak: "ai",
    aifullencounter: "ai",
  };

  /** Return an external (dps.report / imgur / GW2 render) icon URL as-is.
   *  External URLs are handed directly to the <img> src attribute so the browser
   *  loads them from their origin — never re-routed through /bosses/ and never
   *  re-appended with ".png" (which creates broken /bosses/<url>.png.png requests). */
  function iconForExternal(url: string): string {
    return url;
  }

  /** Resolve the boss card icon with the correct priority:
   *    1. story-icon asset (if this is a story boss)
   *    2. LOCAL /static asset via getBossIcon (preferred — we ship these)
   *    3. external dps.report fightIcon URL (last-resort fallback only)
   *    4. /bosses/unknown.png
   *  The local folder wins over boss_icon because we intentionally ship our own
   *  icon set; the external URL is only used when no local asset matches. */
  function resolveBossIconSrc(log: any): string {
    const story = getStoryIcon(log.boss_name, log);
    if (story) return story;
    // WvW logs use the dedicated borderland icon.
    if (log.is_wvw || log.boss_icon === "wvw" || /world vs world|enemy players/i.test(log.boss_name ?? "")) {
      return "/wvw/eternal_battlegrounds.jpg";
    }
    const local = getBossIcon(log.boss_name, log.num_players);
    if (local !== "/bosses/unknown.png") return local;
    if (log.boss_icon) return iconForExternal(log.boss_icon);
    return "/bosses/unknown.png";
  }

  // Per-boss Challenge Mode / Legendary CM eligibility, per GW2 raid & strike design
  // (authoritative: GW2 Wiki). Keyed by cleaned boss name.
  const RAID_CM_INFO: Record<string, { cm: boolean; lcm: boolean }> = {
    // Wing 1-3: Normal mode only, except Keep Construct (Wing 3) which has CM
    "keepconstruct": { cm: true, lcm: false }, "kc": { cm: true, lcm: false },
    // xera / mcleod (escort) / stronghold → no CM
    // Wing 4: all bosses have CM
    "cairn": { cm: true, lcm: false }, "cairntheindomitable": { cm: true, lcm: false },
    "mursaatoverseer": { cm: true, lcm: false }, "samarog": { cm: true, lcm: false }, "deimos": { cm: true, lcm: false },
    // Wing 5: Soulless Horror + Dhuum have CM; River of Souls (pre-event) & Statues do not
    "soullesshorror": { cm: true, lcm: false }, "riverofsouls": { cm: false, lcm: false }, "dhuum": { cm: true, lcm: false },
    // Wing 6: all bosses have CM
    "conjuredamalgamate": { cm: true, lcm: false }, "largostwins": { cm: true, lcm: false }, "twinlargos": { cm: true, lcm: false }, "qadim": { cm: true, lcm: false },
    // Wing 7: all bosses have CM
    "cardinaladina": { cm: true, lcm: false }, "cardinalsabir": { cm: true, lcm: false }, "qadimthepeerless": { cm: true, lcm: false },
    // Wing 8: all bosses have CM; only Ura has LCM
    "greer": { cm: true, lcm: false }, "greertheblightbringer": { cm: true, lcm: false },
    "decima": { cm: true, lcm: false }, "decimathestormsinger": { cm: true, lcm: false },
    "ura": { cm: true, lcm: true }, "urathesteamshrieker": { cm: true, lcm: true },
    // Strikes with CM; only Temple of Febe has LCM
    "cosmicobservatory": { cm: true, lcm: false },
    // dps.report reports Temple of Febe as "Cerus" (boss in-game name); treat as same LCM fight
    "cerus": { cm: true, lcm: true }, "templeoffebe": { cm: true, lcm: true },
    "aetherbladehideout": { cm: true, lcm: false }, "xunlaijadejunkyard": { cm: true, lcm: false },
    "kainengoverlook": { cm: true, lcm: false }, "harvesttemple": { cm: true, lcm: false },
    "dragonvoid": { cm: true, lcm: false }, "thedragonvoid": { cm: true, lcm: false },
    "oldlionscourt": { cm: true, lcm: false }, "dagda": { cm: true, lcm: false },
    // Janthir Wilds strikes
    "kela": { cm: true, lcm: false }, "kelaseneschalofwaves": { cm: true, lcm: false },
    // Visions of Eternity: Nexus of Eternity (Vloxx) — CM detected via 70M HP
    // threshold, LCM via 85M HP threshold (matching Elite Insights v3.31).
    "vloxx": { cm: true, lcm: true },
  };
  function bossCmEligible(cleanName: string): boolean {
    if (FRACTAL_BOSSES.has(cleanName)) return true;
    return !!RAID_CM_INFO[cleanName]?.cm;
  }
  function bossLcmEligible(cleanName: string): boolean {
    if (FRACTAL_BOSSES.has(cleanName)) return false;
    return !!RAID_CM_INFO[cleanName]?.lcm;
  }
  function showChallengeMode(log: UploadRecord): boolean {
    if (log.is_convergence) return !!log.is_cm;
    const c = clean(log.boss_name);
    const enc = getEncounterType(log.boss_name, log.num_players, log.is_convergence);
    // Raids & strikes are gated by per-boss eligibility; fractals keep prior behavior.
    if (enc === "raid" || enc === "strike") return bossCmEligible(c) && !!log.is_cm;
    return !!log.is_cm;
  }
  function showLegendaryCm(log: UploadRecord): boolean {
    if (log.is_convergence) return !!log.is_lcm;
    const c = clean(log.boss_name);
    const enc = getEncounterType(log.boss_name, log.num_players, log.is_convergence);
    if (enc === "raid" || enc === "strike") return bossLcmEligible(c) && !!log.is_lcm;
    return false;
  }

  // Profession data (PROFESSIONS, ELITE_SPEC_ICONS, SPEC_CORE, PROFESSION_GROUPS)
  // is now imported from ../lib/professionData so there is a single source of truth
  // shared with AnalyticsDashboard.svelte and analyticsEngine.ts.
  // Base-profession choices for the shared Profession filter (icon + name).
  const PROFESSION_OPTIONS: { value: number; name: string; icon: string }[] = Object.entries(PROFESSIONS).map(
    ([id, p]) => ({ value: Number(id), name: p.name, icon: p.icon })
  );

  function getProfIcon(player: PlayerInfo): string {
    if (player.elite_spec && ELITE_SPEC_ICONS[player.elite_spec]) {
      return ELITE_SPEC_ICONS[player.elite_spec];
    }
    return PROFESSIONS[player.profession]?.icon ?? "/professions/guardian.png";
  }

  function getSpecName(player: PlayerInfo): string {
    const base = PROFESSIONS[player.profession]?.name ?? "Unknown";
    if (!player.elite_spec) return base;
    const fn = ELITE_SPEC_ICONS[player.elite_spec]?.split("/").pop()?.replace(".png", "");
    return fn ? fn.charAt(0).toUpperCase() + fn.slice(1) : base;
  }

  function getSpecAbbr(player: PlayerInfo): string {
    if (player.elite_spec && ELITE_SPEC_ICONS[player.elite_spec]) {
      const fn = ELITE_SPEC_ICONS[player.elite_spec].split("/").pop()!.replace(".png", "");
      return fn.slice(0, 2).charAt(0).toUpperCase() + fn.slice(1, 2);
    }
    return PROFESSIONS[player.profession]?.abbr ?? "??";
  }

  function getProfColor(profession: number): string {
    return PROFESSIONS[profession]?.color ?? "#64748b";
  }

  function getEliteSpecName(elite: number | undefined, prof: number | undefined): string {
    const base = PROFESSIONS[prof ?? 0]?.name ?? "Unknown";
    if (!elite) return base;
    const fn = ELITE_SPEC_ICONS[elite]?.split("/").pop()?.replace(".png", "");
    return fn ? fn.charAt(0).toUpperCase() + fn.slice(1) : base;
  }

  function groupBySubgroup(players: PlayerInfo[]): Record<number, PlayerInfo[]> {
    const grouped: Record<number, PlayerInfo[]> = {};
    for (const p of players) {
      const sg = p.subgroup || 1;
      if (!grouped[sg]) grouped[sg] = [];
      grouped[sg].push(p);
    }
    return grouped;
  }

  function sortedSubgroups(players: PlayerInfo[]): number[] {
    return Object.keys(groupBySubgroup(players)).map(Number).sort((a, b) => a - b);
  }

  function isCommander(player: PlayerInfo): boolean {
    return player.role?.toLowerCase() === "tank" || player.role?.toLowerCase() === "commander";
  }

  // ─── Discord Formatter ───────────────────────────────────────────────
  function getExpansionNameForWing(wingIndex: number): string {
    if (wingIndex >= 0 && wingIndex <= 3) return "Heart of Thorns";
    if (wingIndex >= 4 && wingIndex <= 6) return "Path of Fire";
    if (wingIndex === 7) return "Janthir Wilds";
    return "";
  }

  function getNonRaidCategory(bossName: string, isConvergence?: boolean, isCm?: boolean): { exp: string, cat: string } {
    const c = clean(bossName);
    if (isConvergence === true) {
      const isJanthir = ["greer", "greertheblightbringer", "greerthebightbringer", "decima", "decimathestormsinger", "ura", "urathesteamshrieker", "convergencemountbalrior"].includes(c);
      const mapPart = isJanthir ? "Janthir Wild" : "SoTo";
      const modePart = isCm ? "CM" : "NM";
      return {
        exp: `${mapPart} ${modePart} Convergences`,
        cat: `${mapPart} ${modePart} Convergences`
      };
    }
    // Strikes: derive expansion header from the canonical registry so the
    // grouping header is consistent regardless of dps.report's raw boss string.
    const si = STRIKE_REGISTRY[c];
    if (si) return { exp: si.expansion, cat: si.expansion };
    if (["shiverpeakspass", "icebroodconstruct", "voiceofthefallen", "clawofthefallen", "voiceandclaw", "kodanbrothers", "fraenirofjormag", "fraenir", "boneskinner", "whisperofjormag", "whisper", "coldwar", "variniastormsounder"].includes(c)) {
      return { exp: "Icebrood Saga Strikes", cat: "Icebrood Saga Strikes" };
    }
    // EoD Strikes
    if (["maitrin", "captainmaitrin", "aetherbladehideout", "ankka", "xunlaijadejunkyard", "ministerli", "kainengoverlook", "dragonvoid", "harvesttemple", "oldlionscourt", "prototypevermilion", "prototypeindigo", "prototypegold"].includes(c)) {
      return { exp: "End of Dragons Strikes", cat: "End of Dragons Strikes" };
    }
    // SotO Strikes
    if (["dagda", "cosmicobservatory", "cerus", "templeoffebe"].includes(c)) {
      return { exp: "Secrets of the Obscure Strikes", cat: "Secrets of the Obscure Strikes" };
    }
    return { exp: "Other Encounters", cat: "Miscellaneous Logs" };
  }

  // Human label for a VL rank id within an encounter (catalog keyed by normalized boss name).
  function vlRankLabel(bossName: string | undefined, rankId: string[] | string | null | undefined): string | null {
    if (!rankId) return null;
    const ids = Array.isArray(rankId) ? rankId : [rankId];
    const key = (bossName ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");
    const enc = vlCatalog.find((e) => e.key === key || (e.aliases ?? []).includes(key));
    const labels = ids.map((id) => enc?.ranks.find((r) => r.id === id)?.label).filter(Boolean) as string[];
    return labels.length ? labels.join(" + ") : null;
  }

  // Resolve a strike's canonical instance (strike) name from the registry, used to
  // render the 3-tier formatter header (Expansion / Instance / Boss) for non-raids.
  function strikeInstanceFor(bossName: string | undefined): string | null {
    const key = (bossName ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");
    return STRIKE_REGISTRY[key]?.strike ?? null;
  }

  // Copies every available upload URL in `logs` (the current view's scope),
  // newline-joined. Used by the per-view "Copy All Links" buttons.
  async function copyAllLinks(logs: UploadRecord[]) {
    const urls = logs.map(l => l.url).filter((u): u is string => !!u);
    if (urls.length === 0) { showToast("No upload links in this view yet."); return; }
    try {
      await navigator.clipboard.writeText(urls.join("\n"));
      showToast(`Copied ${urls.length} link${urls.length > 1 ? "s" : ""} to clipboard`, "success");
    } catch {
      showToast("⚠ Failed to copy links to clipboard.");
    }
  }

  // ── Harvest Temple (The Dragonvoid) wipe-tally ──────────────────────────
  // The phase where an attempt ended: the highest-order phase that was reached
  // but not cleared (the wipe point). If every phase is cleared the attempt was
  // a full clear (grouped under Soo-Won ✅). Returns null when the log carries
  // no Dragon Council data (e.g. pre-feature EVTC-only uploads).
  function dragonvoidWipePoint(log: any): { name: string; order: number; key: string } | null {
    const phases: any[] = log?.bosses_phases;
    if (!phases || phases.length === 0) return null;
    const uncleared = phases.filter((p) => p.cleared === false);
    if (uncleared.length === 0) {
      return { name: "Soo-Won", order: 9999, key: "kill" };
    }
    uncleared.sort((a, b) => (a.order ?? 0) - (b.order ?? 0));
    const wp = uncleared[uncleared.length - 1];
    return { name: wp.name ?? wp.key ?? "Unknown", order: wp.order ?? 0, key: wp.key ?? "unknown" };
  }

  // Returns structured list for rendering: wing buckets for raids, boss-groups for others
  interface WingGroup { kind: "wing"; wingIdx: number; wingName: string; bossBuckets: { bossKey: string; bossName: string; logs: UploadRecord[] }[] }
  interface BossGroup { kind: "group"; bossName: string; bossBuckets: { bossKey: string; bossName: string; logs: UploadRecord[] }[]; logs: UploadRecord[] }
  type FeedItem = WingGroup | BossGroup;

  let filteredUploads = $derived((() => {
    // Hide anything the user has deleted from the feed. arcdps keeps re-touching
    // the source .zevtc, which makes the watcher re-emit the same path; a client
    // filter catches that re-emission regardless of Rust-side timing races.
    const deleted = deletedPaths;
    const list = uploads.filter((log) => {
      if (deleted.has(log.file_path)) return false;
      return passesFilters(log);
    });

    const active = list.filter(l => l.status === "Uploading" || !l.boss_name);
    const finished = list.filter(l => l.status !== "Uploading" && l.boss_name);

    if (finished.length > 50) {
      return [...active, ...finished.slice(0, 50)];
    }
    return list;
  })());

  // Returns the inclusive [from, to] "YYYY-MM-DD" bounds implied by the date
  // filter, or null when no date restriction is active. Timestamps are stored as
  // "%Y-%m-%d %H:%M:%S" strings, so the date prefix sorts lexicographically.
  function localYMD(d: Date): string {
    const y = d.getFullYear();
    const m = String(d.getMonth() + 1).padStart(2, "0");
    const day = String(d.getDate()).padStart(2, "0");
    return `${y}-${m}-${day}`;
  }
  function dateRange(f: typeof filters): { from: string; to: string } | null {
    const now = new Date();
    const today = localYMD(now);
    switch (f.datePreset) {
      case "all": return null;
      case "today": return { from: today, to: today };
      case "7d": { const d = new Date(now); d.setDate(d.getDate() - 6); return { from: localYMD(d), to: today }; }
      case "30d": { const d = new Date(now); d.setDate(d.getDate() - 29); return { from: localYMD(d), to: today }; }
      case "month": { const d = new Date(now.getFullYear(), now.getMonth(), 1); return { from: localYMD(d), to: today }; }
      case "custom": {
        const from = f.dateFrom || "";
        const to = f.dateTo || "";
        if (!from && !to) return null;
        return { from: from || "0000-01-01", to: to || "9999-12-31" };
      }
    }
    return null;
  }

  // ─── Shared multi-view filter predicate ────────────────────────────────
  // Applies the shared `filters` object to any log list (Feed, History, or a
  // Folder/Subfolder). Active uploads (status Uploading or no boss yet) are
  // always shown so they aren't hidden while a filter is active.
  function passesFilters(log: UploadRecord): boolean {
    const f = filters;
    if (log.status === "Uploading" || !log.boss_name) return true;

    if (f.result === "success" && log.success !== true) return false;
    if (f.result === "failure" && log.success !== false) return false;

    const enc = getEncounterType(log.boss_name, log.num_players, log.is_convergence);
    if (f.type !== "all" && enc !== f.type) return false;

    if (f.boss !== "all") {
      const key = clean(log.boss_name);
      if (key !== f.boss) return false;
    }

    if (f.cmMode !== "all") {
      if (f.cmMode === "cm" && (log.is_cm !== true || log.is_lcm === true)) return false;
      if (f.cmMode === "lcm" && log.is_lcm !== true) return false;
      if (f.cmMode === "normal" && (log.is_cm === true || log.is_lcm === true || log.is_quick_play === true)) return false;
      if (f.cmMode === "quickplay" && log.is_quick_play !== true) return false;
    }

    // Profession filter. `professionKind` disambiguates the value:
    //  - "core": a base PROFESSIONS id (1-9) → match a squad member's base profession
    //  - "spec": an elite_spec id (5-81) → match a squad member's elite_spec exactly
    // This avoids the base-id/elite-id collision (e.g. 5 = Druid spec vs Thief core).
    if (f.profession !== "all") {
      const want = Number(f.profession);
      const has = (log.players ?? []).some(p =>
        f.professionKind === "spec" ? p.elite_spec === want : p.profession === want
      );
      if (!has) return false;
    }

    // Has notes filter
    if (f.hasNotes && (!log.notes || log.notes.length === 0)) return false;

    // Favorite filter
    if (f.isFavorite && log.is_favorite !== true) return false;

    if (f.vlRank !== "all") {
      const ranks = vlRanksOf(log);
      if (f.vlRank === "none" && ranks.length > 0) return false;
      if (f.vlRank === "any" && ranks.length === 0) return false;
      if (f.vlRank !== "none" && f.vlRank !== "any" && !ranks.includes(f.vlRank)) return false;
    }
    // Date filter: compare the log's "YYYY-MM-DD" prefix against the active range.
    if (f.datePreset !== "all") {
      const range = dateRange(f);
      if (range) {
        const d = log.timestamp ? log.timestamp.slice(0, 10) : "";
        if (!d) return false; // no timestamp -> can't satisfy a date window
        if (d < range.from || d > range.to) return false;
      }
    }

    // Time-of-day filter: narrow by the "HH:MM" portion of the timestamp. Works
    // with OR without a date preset. Leave both empty for no time restriction
    // (a range, not an exact-minute match — e.g. From 21:00 / To 21:59).
    if (f.timeFrom || f.timeTo) {
      const t = log.timestamp ? log.timestamp.slice(11, 16) : "";
      if (!t) return false; // no timestamp -> can't satisfy a time window
      if (f.timeFrom && t < f.timeFrom) return false;
      if (f.timeTo && t > f.timeTo) return false;
    }

    const q = f.search.trim().toLowerCase();
    if (q) {
      const bossMatch =
        (log.boss_name || "").toLowerCase().includes(q) ||
        getBossDisplayName(log.boss_name).toLowerCase().includes(q) ||
        getFractalName(log.boss_name).toLowerCase().includes(q);
      const playerMatch = log.players?.some(p =>
        p.display_name.toLowerCase().includes(q) ||
        p.account.toLowerCase().includes(q) ||
        getSpecName(p).toLowerCase().includes(q)
      ) || false;
      if (!bossMatch && !playerMatch) return false;
    }
    return true;
  }

  function filterLogs(logs: UploadRecord[]): UploadRecord[] {
    const out: UploadRecord[] = [];
    for (const l of logs) if (passesFilters(l)) out.push(l);
    return out;
  }

  // Distinct bosses present in a log set -> options for the boss dropdown.
  // Returns [{ key: normalized, label: display }] sorted by label.
  function distinctBossOptions(logs: UploadRecord[]): { key: string; label: string }[] {
    const seen = new Map<string, string>(); // key -> label
    for (const l of logs) {
      if (!l.boss_name) continue;
      const key = clean(l.boss_name);
      if (!seen.has(key)) seen.set(key, getBossDisplayName(l.boss_name) || l.boss_name);
    }
    return [...seen.entries()]
      .map(([key, label]) => ({ key, label }))
      .sort((a, b) => a.label.localeCompare(b.label));
  }

  function setBossFilter(log: UploadRecord) {
    if (!log.boss_name) return;
    filters.boss = clean(log.boss_name);
    filters.search = "";
  }
  function setVlRankFilter(rankId: string) {
    filters.vlRank = rankId;
  }
  function clearBossFilter() {
    filters.boss = "all";
  }

  // ─── Capture Session (live "raid night" collector, distinct from Folders) ──
  // A Capture Session tags every NEW Feed log while active, then on End files
  // them into a Folder subfolder. Persisted to localStorage so it survives an
  // app restart mid-session. Fully separate from config.sessions.
  type CaptureSession = {
    id: string;
    name: string;
    state: "collecting" | "paused"; // 'collecting' tags incoming logs; 'paused' freezes
    logPaths: string[];             // file_paths captured so far (for End move)
  } | null;
  let captureSession = $state<CaptureSession>(null);
  let sessionColor = $state("var(--accent)");
  // Draft shown/edited in the end modal; only applied when the session is filed.
  let sessionDraftName = $state("");
  // Element to restore focus to after the end modal closes.
  let sessionReturnFocus: HTMLElement | null = null;
  let showConfirmDelete = $state(false)
  let pendingDeleteSubFolder = $state<{ sessionId: string; subFolderId: string; name: string } | null>(null)
  let pendingDeleteWh = $state<string | null>(null)
  const FOLDER_PALETTE = [
    { name: "Teal", hex: "#14b8a6" }, { name: "Cyan", hex: "#06b6d4" },
    { name: "Sky", hex: "#0ea5e9" }, { name: "Blue", hex: "#3b82f6" },
    { name: "Indigo", hex: "#6366f1" }, { name: "Violet", hex: "#8b5cf6" },
    { name: "Purple", hex: "#a855f7" }, { name: "Fuchsia", hex: "#d946ef" },
    { name: "Pink", hex: "#ec4899" }, { name: "Rose", hex: "#f43f5e" },
    { name: "Red", hex: "#ef4444" }, { name: "Orange", hex: "#f97316" },
    { name: "Amber", hex: "#f59e0b" }, { name: "Yellow", hex: "#eab308" },
    { name: "Lime", hex: "#84cc16" }, { name: "Green", hex: "#22c55e" },
    { name: "Emerald", hex: "#10b981" }, { name: "Slate", hex: "#64748b" },
    { name: "Zinc", hex: "#71717a" }, { name: "Stone", hex: "#a8a29e" },
    { name: "Brown", hex: "#b45309" }, { name: "Neutral", hex: "#737373" },
    { name: "Slate-600", hex: "#475569" }, { name: "Slate-800", hex: "#1e293b" }
  ];
  function loadCaptureSession() {
    try {
      const raw = localStorage.getItem("capture_session");
      if (!raw) return;
      const parsed = JSON.parse(raw);
      // Only adopt a well-formed session; a corrupt/old payload is discarded.
      if (
        parsed && typeof parsed.id === "string" && typeof parsed.name === "string" &&
        (parsed.state === "collecting" || parsed.state === "paused") &&
        Array.isArray(parsed.logPaths)
      ) {
        captureSession = parsed;
      }
    } catch { /* ignore corrupt */ }
  }
  function persistCaptureSession() {
    try {
      if (captureSession) localStorage.setItem("capture_session", JSON.stringify(captureSession));
      else localStorage.removeItem("capture_session");
    } catch { /* ignore */ }
  }
  function startCaptureSession() {
    const d = new Date();
    const pad = (n: number) => String(n).padStart(2, "0");
    const name = `Session ${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
    captureSession = { id: crypto.randomUUID(), name, state: "collecting", logPaths: [] };
    // Default the subfolder color to the current accent (falls back to indigo
    // when the accent is still the unresolved "var(--accent)" placeholder).
    sessionColor = accent.startsWith("#") ? accent : "#6366f1";
    persistCaptureSession();
  }
  function pauseCaptureSession() {
    if (captureSession) { captureSession = { ...captureSession, state: "paused" }; persistCaptureSession(); }
  }
  function resumeCaptureSession() {
    if (captureSession) { captureSession = { ...captureSession, state: "collecting" }; persistCaptureSession(); }
  }
  function capturedLogs(): UploadRecord[] {
    if (!captureSession) return [];
    const set = new Set(captureSession.logPaths);
    // Union of History and the Feed, de-duped by path. The Feed is capped/pruned
    // and History can lag a just-captured log, so either source alone can be
    // incomplete — merging both is what makes filing lossless.
    const out: UploadRecord[] = [];
    const seen = new Set<string>();
    for (const h of allHistory) if (set.has(h.file_path) && !seen.has(h.file_path)) { seen.add(h.file_path); out.push(h); }
    for (const u of uploads)    if (set.has(u.file_path) && !seen.has(u.file_path)) { seen.add(u.file_path); out.push(u); }
    return out;
  }
  // Distinct boss names for the "what will be filed" summary in the end modal.
  function distinctBossNames(logs: UploadRecord[]): string[] {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const l of logs) {
      const n = l.boss_name?.trim();
      if (n && !seen.has(n)) { seen.add(n); out.push(n); }
    }
    return out;
  }
  function restoreSessionFocus() {
    const el = sessionReturnFocus;
    sessionReturnFocus = null;
    try { el?.focus?.(); } catch { /* element may be gone */ }
  }
  function closePickerModal() {
    pickerModal = null;
    creatingNewFolderInPicker = false;
    restoreSessionFocus();
  }
  // Arrow-key navigation through the folder/subfolder list in the picker modal.
  function pickerKeydown(e: KeyboardEvent) {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    const items = Array.from(document.querySelectorAll<HTMLElement>('.picker-modal .picker-item'));
    if (items.length === 0) return;
    e.preventDefault();
    const idx = items.indexOf(document.activeElement as HTMLElement);
    const next = e.key === 'ArrowDown'
      ? (idx + 1) % items.length
      : (idx <= 0 ? items.length - 1 : idx - 1);
    items[next]?.focus();
  }
  // End a Capture Session: file captured logs into a Folder as a new subfolder
  // (Option A). Reuses the existing unified PickerModal + createSubFolder +
  // addWingLogsToSession so behaviour matches the Folders feature exactly.
  function endCaptureSession() {
    if (!captureSession) return;
    const logs = capturedLogs();
    if (logs.length === 0) {
      captureSession = null;
      persistCaptureSession();
      showToast("No logs were captured — session ended.");
      return;
    }
    sessionDraftName = captureSession.name;
    sessionReturnFocus = (document.activeElement as HTMLElement | null) ?? null;
    pickerModal = {
      title: "File Session To…",
      flow: "session",
      logs,
      sessionId: null,
      excludeSubFolderId: null,
      onPick: (targetFolderId) => {
        // `target` is the chosen Folder (session) id. Create a subfolder named
        // after this capture session (editable in the modal), with the chosen
        // color, then drop the logs into it.
        const folder = sessions.find(s => s.id === targetFolderId);
        const name = sessionDraftName.trim() || captureSession!.name;
        // Duplicate guard: don't silently create two subfolders with one name.
        if (folder?.subfolders?.some(sf => sf.name.toLowerCase() === name.toLowerCase())) {
          showToast(`"${name}" already exists in ${folder.name} — pick another name.`);
          return;
        }
        createSubFolder(targetFolderId as unknown as string, name, sessionColor, false);
        const sub = folder?.subfolders?.find(sf => sf.name === name);
        if (sub) addWingLogsToSession(folder!.id, logs, sub.id);
        // Logs now live in the Folder — drop them from the Feed view.
        const paths = new Set(captureSession!.logPaths);
        uploads = uploads.filter(u => !paths.has(u.file_path));
        persistFeed();
        captureSession = null;
        persistCaptureSession();
        closePickerModal();
        showToast(
          `Filed ${logs.length} log${logs.length > 1 ? "s" : ""} into ${folder?.name ?? "a folder"} / ${name}.`,
          "success",
        );
      },
    };
  }
  // End the session WITHOUT filing: keep the collected logs in the Feed and
  // just stop capturing. Lets the user stop a session without being forced to
  // file it somewhere.
  function discardCaptureSession() {
    captureSession = null;
    persistCaptureSession();
    closePickerModal();
    showToast("Capture session ended — logs left in the Feed.", "success");
  }

  // ─── Session / History State ─────────────────────────────────────────
  let sessions = $state<SavedSession[]>([]);
    let activeSessionId = $state<string | null>(null);
  let sessionTip = $state<{ show: boolean; name: string; top: number; left: number }>({ show: false, name: '', top: 0, left: 0 });
  let subFolderId = $state<string | null>(null);

  // ─── Squad Planner ──────────────────────────────────────────────────────
  // This flag gates both nav entries and the view. The tab is implemented but
  // hidden until it is reviewed and released; set it to true to show it again.
  const SHOW_SQUAD_PLANNER = false;

  // Full history (all logs, unfiltered) loaded once when the app opens. Filtering
  // + pagination happen client-side via `filteredHistory` / `pagedHistory` so the
  // shared FilterBar works over the ENTIRE history, not just the visible page.
  // (Single source of truth — avoids duplicating the boss-classification logic in
  // Rust, which only the frontend has.)
  let allHistory = $state.raw<UploadRecord[]>([]);
  // Category source: History plus saved Folder/Subfolder logs, deduplicated by
  // path. History wins when a path exists in both. Feed-only Deleted/Failed
  // entries are excluded because they carry no parsed encounter metadata.
  let categoryLogs = $derived.by<UploadRecord[]>(() => {
      const byPath = new Map<string, UploadRecord>();
      const add = (log: UploadRecord) => {
        if (!log?.file_path) return;
        if (log.status === "Deleted") return;
        byPath.set(normalizeManageLogPath(log.file_path), log);
      };
      for (const session of sessions) {
        for (const log of session.logs ?? []) add(log);
        for (const subfolder of session.subfolders ?? []) {
          for (const log of subfolder.logs ?? []) add(log);
        }
      }
      for (const log of allHistory) add(log);
      return [...byPath.values()];
    });
  let categoryTree = $derived.by<CategoryNode[]>(() => {
    void categoryRefreshToken;
    return buildCategoryTree(categoryLogs);
  });
  // Auto-retry On Hold logs on startup if dps.report is already online
  $effect(() => {
    if (allHistory.length > 0 && dpsReportStatus === "online") {
      const onHold = allHistory.filter((h) => h.status === "On Hold");
      if (onHold.length > 0) {
        retryOnHoldLogs();
      }
    }
  });
  $effect(() => {
    if (allHistory.length > 0) {
      const pending = allHistory.filter((h) => h.wingman_status === "in_progress");
      for (const h of pending) {
        if (!wingmanQueue.includes(h.file_path)) {
          const now = Date.now();
          if (verifyCooldown[h.file_path] && now - verifyCooldown[h.file_path] < 120000) continue;
          verifyCooldown[h.file_path] = now;
          wingmanUi[h.file_path] = "verifying";
          invoke("verify_wingman_status", { filePath: h.file_path })
            .catch((e) => console.error("verify failed:", e))
            .finally(() => { wingmanUi[h.file_path] = null; });
        }
      }
      const pendingFailed = allHistory.filter((h) => h.status === "On Hold" && (!h.wingman_status || h.wingman_status === "failed") && !h.is_convergence && !h.is_story);
      for (const h of pendingFailed) {
        if (!wingmanQueue.includes(h.file_path)) enqueueWingmanRetry(h.file_path);
      }
    }
  });
  let isHistoryLoading = $state(false);
  let migrationToast = $state("");
  let historyPage = $state(0);
  let historyLimit = $state(25);
  let filteredHistory = $state<UploadRecord[]>([]); // server-filtered page
  let historyFilteredTotal = $state(0);
  let historyReloadTick = $state(0);
  // Count of logs whose Wingman import failed — drives the sidebar "Retry all failed" button.
  let failedWingmanCount = $derived(
    allHistory.filter((h) => h.wingman_status === "failed").length,
  );
  // Count of logs currently parked as On Hold (dps.report down) — drives the
  // "Retry on Hold" button + resume counter below the dps.report API status.
  let onHoldCount = $derived(
    new Set([...uploads, ...allHistory].filter((h) => h.status === "On Hold").map((h) => h.file_path)).size,
  );
  let historyLogs = $derived(filteredHistory);             // alias for code that expected the full list
  let historyTotalCount = $derived(historyFilteredTotal); // drives the pager
  // Server-side filtered + paginated history for the History tab.
  let historyFetchSeq = 0;
  $effect(() => {
    const f = filters;
    const page = historyPage;
    const limit = historyLimit;
    const seq = ++historyFetchSeq;
    const _reload = historyReloadTick;
    (async () => {
      try {
        const range = f.datePreset !== "all" ? dateRange(f) : null;
        const res = await invoke<{ rows: UploadRecord[]; total: number }>("get_history_page_filtered", {
          filters: {
            result: f.result,
            cm_mode: f.cmMode,
            boss: f.boss,
            profession: f.profession === "all" ? null : Number(f.profession),
            profession_kind: f.professionKind,
            has_notes: f.hasNotes || null,
            is_favorite: f.isFavorite || null,
            vl_rank: f.vlRank,
            date_from: range?.from ?? null,
            date_to: range?.to ?? null,
            time_from: f.timeFrom || null,
            time_to: f.timeTo || null,
            search: f.search || null,
            encounter_type: f.type === "all" ? null : f.type,
          },
          page,
          limit,
        });
        if (seq !== historyFetchSeq) return;
        filteredHistory = res.rows;
        historyFilteredTotal = res.total;
      } catch (e) {
        console.error("filtered history failed:", e);
      }
    })();
  });
  // Launch-time CM/LCM Mode-flag self-heal progress (Rust emits `repair_progress`).
  // repairProgress removed - repair badge feature deprecated
  // repairHideTimer removed - repair badge feature deprecated
  // One-time notice shown when the user's machine lacks the .NET 10 Desktop
  // Runtime the bundled Elite Insights needs. Without it, local parsing falls
  // back to dps.report (uploads still work, but cards aren't from EI).
  let eiRuntimeNotice = $state<{ url: string } | null>(null);
  let vloxxLcmNotice = $state(false);
  let pagedHistory = $derived.by(() => {
    return filteredHistory;
  });
  // Reset to page 1 whenever any filter changes so a now-shorter list never
  // leaves the user stranded on a blank page 3.
  $effect(() => { filters.boss; filters.result; filters.cmMode; filters.profession; filters.professionKind; filters.type; filters.vlRank; filters.search; filters.datePreset; filters.hasNotes; filters.isFavorite; filters.timeFrom; filters.timeTo; historyPage = 0; });
  let pendingManualTargets: Record<string, { sessionId: string; subFolderId: string | null }> = {};
  let deletingLogPaths = $state<Set<string>>(new Set());
  let toastMsg = $state<string | null>(null);
  let toastType = $state<"default" | "offline" | "online" | "success">("default");
  let toastIcon = $state<string>("⚠️");
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  function showToast(msg: string, type: "default" | "offline" | "online" | "success" = "default") {
    toastMsg = msg;
    toastType = type;
    toastIcon = type === "offline" ? "📡" : type === "online" ? "✅" : type === "success" ? "✅" : "⚠️";
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { toastMsg = null; }, 3200);
  }

  // ─── Auto-updater ────────────────────────────────────────────────────────
  let updateAvailable = $state<Update | null>(null);
  let updateChecking = $state(false);
  // Full-screen modal takeover so a download/install is never "invisible".
  let updateModalOpen = $state(false);
  let updatePhase = $state<"downloading" | "ready" | "installing" | "restarting">("downloading");
  let updateDownloaded = $state(false); // true once bytes are fully downloaded
  let downloadPct = $state(0); // 0..100; -1 = indeterminate (server omitted size)
  let downloadLabel = $state("Starting update…");

  function showUpdateModal() {
    updateModalOpen = true;
    // Bring the window to the front so the prompt can't be missed behind another app.
    getCurrentWindow().unminimize().catch(() => {});
    getCurrentWindow().show().catch(() => {});
    getCurrentWindow().setFocus().catch(() => {});
  }

  async function checkForUpdate(silent = false) {
    if (updateChecking) return;
    updateChecking = true;
    try {
      const u = await check();
      if (u) {
        // The persistent banner communicates the update; a toast would only
        // duplicate it (and, being the default style, show up red).
        updateAvailable = u;
      } else if (!silent) {
        showToast("You're on the latest version");
      }
    } catch (e) {
      const err = e as unknown as { message?: string };
      const msg = err?.message ?? (typeof e === "string" ? e : JSON.stringify(e));
      if (!silent) showToast("Update check failed: " + msg);
      console.error("update check failed:", e);
    } finally {
      updateChecking = false;
    }
  }

  async function applyUpdate() {
    const u = updateAvailable;
    if (!u) return;
    // Open the modal immediately so the click visibly "does something".
    showUpdateModal();
    updatePhase = "downloading";
    updateDownloaded = false;
    downloadPct = 0;
    downloadLabel = "Downloading update…";
    try {
      let total = 0;
      let received = 0;
      // Download only — no auto-install. User clicks "Install & Restart".
      await u.download((event) => {
        if (event.event === "Started") {
          total = event.data.contentLength ?? 0;
          downloadPct = total > 0 ? 0 : -1; // -1 = indeterminate
        } else if (event.event === "Progress") {
          received += event.data.chunkLength;
          downloadPct = total > 0 ? Math.min(100, Math.round((received / total) * 100)) : -1;
          downloadLabel = total > 0
            ? `Downloading update… ${downloadPct}%`
            : "Downloading update…";
        } else if (event.event === "Finished") {
          downloadPct = 100;
          downloadLabel = "Download complete";
        }
      });
      updateDownloaded = true;
      updatePhase = "ready"; // wait for the user's explicit Install click
      downloadLabel = "Ready to install";
    } catch (e) {
      updateModalOpen = false; // let the user try again from the banner
      showToast("Update download failed");
      console.error("update download failed:", e);
    }
  }

  // Triggered only by the user's "Install & Restart" click.
  async function installUpdate() {
    const u = updateAvailable;
    if (!u || !updateDownloaded) return;
    updatePhase = "installing";
    downloadLabel = "Installing update…";
    try {
      await u.install();
      updatePhase = "restarting";
      downloadLabel = "Restarting…";
      await relaunch();
    } catch (e) {
      updateModalOpen = false;
      showToast("Update install failed");
      console.error("update install failed:", e);
    }
  }

  // ─── UI State ────────────────────────────────────────────────────────
  let activeReplayUrl = $state<string | null>(null);
  let isIframeLoading = $state(false);
  let zoomLevel = $state(1.0);
  let isFullscreen = $state(false);
  let dpsReportStatus = $state<string>("unknown");
  let dpsBannerDismissed = $state(false);
  $effect(() => {
    if (dpsReportStatus !== "offline") dpsBannerDismissed = false;
  });
  let bDpsReportStatus = $state<string>("unknown");
  let wingmanStatus = $state<"online" | "offline" | "degraded" | "unknown">("unknown");
  let newSessionName = $state("");
  let newSessionColor = $state("#14b8a6");
  // Folders-tab modal state (New Folder + Edit Folder share the same modal shell).
  let newFolderModalOpen = $state(false);
  let editFolderId = $state<string | null>(null);
  let editFolderName = $state("");
  let editFolderColor = $state("#14b8a6");
  let creatingNewFolderInPicker = $state(false);
  let isCreatingSubFolder = $state(false);
  let newSubFolderName = $state("");
  let newSubFolderColor = $state("#14b8a6");
  let creatingSubFolderId = $state<string | null>(null);
  let deletingSubFolderId = $state<string | null>(null);
  let subFolderMenuId = $state<string | null>(null);
  let renamingSubFolderId = $state<string | null>(null);
  let renameSubFolderValue = $state("");
  let recoloringSubFolderId = $state<string | null>(null);
  let confirmDialog = $state<{ title: string; message: string; onConfirm: () => void } | null>(null);
  function openConfirm(title: string, message: string, onConfirm: () => void) {
    confirmDialog = { title, message, onConfirm };
  }
  function closeConfirm() {
    confirmDialog = null;
  }
  // Autofocus action for the subfolder-name input when the modal opens.
  function focusOnMount(node: HTMLInputElement) {
    node.focus();
    return {};
  }
  let showUploadTargetDropdown = $state(false);
  let copiedLogPath = $state<string | null>(null);

  // ─── Context menu ─────────────────────────────────────────────────────
  let ctxMenu = $state<{ x: number; y: number; items: { label: string; icon?: string; danger?: boolean; onSelect: () => void }[] } | null>(null);
  function openContextMenu(x: number, y: number, items: { label: string; icon?: string; danger?: boolean; onSelect: () => void }[]) {
    ctxMenu = { x, y, items };
  }
  function closeContextMenu() { ctxMenu = null; }
  function handleLogContextMenu(e: MouseEvent, log: any, isSession: boolean, sessionId?: string, onDelete?: () => void) {
    e.preventDefault();
    const items: { label: string; icon: string; danger?: boolean; onSelect: () => void; }[] = [
      { label: 'Stats', icon: 'fa-chart-bar', onSelect: () => { openStats(log); } },
      { label: 'Open log link', icon: 'fa-arrow-up-right-from-square', onSelect: () => { if (isOnline && log.url) openExternalUrl(log.url); } },
      { label: 'Copy log link', icon: 'fa-copy', onSelect: () => { if (isOnline && log.url) copySingleLink(log.url, log.file_path); } },
      { label: 'View EI Report', icon: 'fa-file-import', onSelect: () => { openEiHtmlReport(log); } },
      { label: '2D Replay', icon: 'fa-gamepad', onSelect: () => { if (isOnline && log.url) openReplayModal(log.url); } },
      { label: 'Notes', icon: 'fa-note-sticky', onSelect: () => { toggleNotes(cardId(log)); } },
      { label: 'Save to Session…', icon: 'fa-folder-open', onSelect: () => openSavePicker([log], (sid) => addLogToSession(log.file_path, sid)) }
    ];

    if (vlAvailableFor(log)) {
      items.push({ label: 'VL Rank', icon: 'fa-medal', onSelect: () => { openVlModal(log); } });
    }

    if (log.status === "Failed" && log.diagnostics) {
      items.push({ label: 'Troubleshoot', icon: 'fa-circle-question', onSelect: () => { showTroubleshoot[log.file_path] = !showTroubleshoot[log.file_path]; } });
    }

    if (isSession && sessionId) {
      items.push({ 
        label: 'Move to subfolder…', 
        icon: 'fa-folder', 
        onSelect: () => openMovePicker(log, sessionId, null, (target) => moveLogToSubFolder(sessionId, log.file_path, target)) 
      });
    }

    if (log.status === "Failed" || log.status === "On Hold" || log.status === "Duplicate") {
      items.push({ label: 'Retry upload', icon: 'fa-rotate-right', onSelect: () => retryLog(log.file_path) });
    }

    items.push({
      label: 'Delete',
      icon: 'fa-trash-can',
      danger: true,
      onSelect: () => {
        if (onDelete) {
          onDelete();
        } else if (isSession) {
          deleteLogRecord(log.file_path);
        } else {
          deleteHistoryLog(log.file_path);
        }
      }
    });

    openContextMenu(e.clientX, e.clientY, items);
  }

  // ─── Computed ────────────────────────────────────────────────────────
  let activeSession = $derived(sessions.find(s => s.id === activeSessionId) ?? null);

  // ─── UI Helpers ──────────────────────────────────────────────────────
  function toggleExpand(id: string) {
    expanded[id] = !expanded[id];
  }

  function toggleSelectLog(filePath: string) {
    const next = new Set(selectedLogs);
    if (next.has(filePath)) {
      next.delete(filePath);
    } else {
      next.add(filePath);
    }
    selectedLogs = next;
  }

  function isWingFullySelected(logs: UploadRecord[]): boolean {
    return logs.every(l => selectedLogs.has(l.file_path));
  }

  function toggleSelectWing(logs: UploadRecord[]) {
    // Toggle the whole group: if every log is already selected, deselect all;
    // otherwise select all. Fixes "unchecking the group box does nothing" — the
    // old default (select=true) could only ever add, never remove.
    const select = !logs.every((l) => selectedLogs.has(l.file_path));
    const next = new Set(selectedLogs);
    for (const l of logs) {
      if (select) {
        next.add(l.file_path);
      } else {
        next.delete(l.file_path);
      }
    }
    selectedLogs = next;
  }

  // ─── Selected-logs bulk actions (Copy Links / Move to Folder) ───
  // Reuse the existing PickerModal + clipboard flows; just scope to the checkbox
  // selection instead of "all logs in this view".
  function selectedInList(list: UploadRecord[]): UploadRecord[] {
    return list.filter((l) => selectedLogs.has(l.file_path));
  }

  async function copySelectedLinks(candidates: UploadRecord[]) {
    await copyAllLinks(selectedInList(candidates));
  }

  function moveSelectedToFolder(candidates: UploadRecord[]) {
    const selected = selectedInList(candidates);
    if (selected.length === 0) return;
    if (activeTab === "session" && activeSessionId) {
      // Already inside a Folder — move selection into a subfolder of THIS folder.
      const sid = activeSessionId;
      openMoveGroupPicker(selected, null, (target) => {
        for (const l of selected) moveLogToSubFolder(sid, l.file_path, target);
      });
    } else {
      // Feed / History: logs aren't in a session yet — "Move to Folder" means
      // save the selection into a chosen Folder.
      openSavePicker(selected, (sid) => {
        for (const l of selected) addLogToSession(l.file_path, sid);
      });
    }
  }

  function addLogToSession(filePath: string, sessionId: string) {
    const session = sessions.find(s => s.id === sessionId);
    const log = uploads.find(u => u.file_path === filePath) ?? allHistory.find(h => h.file_path === filePath);
    if (session && log) {
      if (!session.logs.some(l => l.file_path === filePath)) {
        session.logs = [...session.logs, log];
        sessions = [...sessions];
        persistConfig(true);
      }
    }
  }

  function removeLogFromSession(sessionId: string, filePath: string) {
    const session = sessions.find((s) => s.id === sessionId);
    if (session) {
      session.logs = session.logs.filter((l) => l.file_path !== filePath);
      if (session.subfolders) {
        for (const sf of session.subfolders) {
          sf.logs = sf.logs.filter((l) => l.file_path !== filePath);
        }
      }
      sessions = [...sessions];
      persistConfig(true);
    }
  }

  function fadeRemoveFromSession(sessionId: string, filePath: string) {
    deletingLogPaths.add(filePath);
    deletingLogPaths = new Set(deletingLogPaths);
    setTimeout(() => {
      removeLogFromSession(sessionId, filePath);
      deletingLogPaths.delete(filePath);
      deletingLogPaths = new Set(deletingLogPaths);
    }, 280);
  }

  function removeLogFromSubFolder(sessionId: string, subFolderIdParam: string, filePath: string) {
    const session = sessions.find((s) => s.id === sessionId);
    if (session?.subfolders) {
      const sf = session.subfolders.find((sf) => sf.id === subFolderIdParam);
      if (sf) {
        sf.logs = sf.logs.filter((l) => l.file_path !== filePath);
        sessions = [...sessions];
        persistConfig(true);
      }
    }
  }

  function fadeRemoveFromSubFolder(sessionId: string, subFolderIdParam: string, filePath: string) {
    deletingLogPaths.add(filePath);
    deletingLogPaths = new Set(deletingLogPaths);
    setTimeout(() => {
      removeLogFromSubFolder(sessionId, subFolderIdParam, filePath);
      deletingLogPaths.delete(filePath);
      deletingLogPaths = new Set(deletingLogPaths);
    }, 280);
  }

  async function deleteLogGroup(filePaths: string[]) {
    if (filePaths.length === 0) return;
    // FEED-ONLY group delete: remove from the Uploads Feed and suppress the watcher
    // re-queue (deleted_paths.json). Never touches History or Folders.
    uploads = uploads.filter(u => !filePaths.includes(u.file_path));
    persistFeed();
    for (const p of filePaths) deletedPaths.add(p);
    deletedPaths = new Set(deletedPaths);
    try {
      for (const p of filePaths) await invoke("mark_log_deleted", { filePath: p });
    } catch (err) {
      console.error("Failed to mark group logs as deleted from feed:", err);
    }
  }

  function removeGroupFromSession(sessionId: string, logs: UploadRecord[]) {
    for (const log of logs) {
      removeLogFromSession(sessionId, log.file_path);
    }
  }

  function removeGroupFromSubFolder(sessionId: string, subFolderIdParam: string, logs: UploadRecord[]) {
    for (const log of logs) {
      removeLogFromSubFolder(sessionId, subFolderIdParam, log.file_path);
    }
  }

  function addWingLogsToSession(sessionId: string, logs: UploadRecord[], targetSubFolderId: string | null = null) {
    const session = sessions.find(s => s.id === sessionId);
    if (!session) return;
    for (const log of logs) {
      if (targetSubFolderId) {
        const target = session.subfolders?.find(sf => sf.id === targetSubFolderId);
        if (target && !target.logs.some(l => l.file_path === log.file_path)) {
          target.logs = [...target.logs, log];
        }
      } else if (!session.logs.some(l => l.file_path === log.file_path)) {
        session.logs = [...session.logs, log];
      }
    }
    sessions = [...sessions];
    persistConfig(true);
  }

  function moveGroupLogsToSubFolder(sessionId: string, logs: UploadRecord[], subFolderIdParam: string | null) {
    for (const log of logs) {
      moveLogToSubFolder(sessionId, log.file_path, subFolderIdParam);
    }
  }

  // Create a new Folder from the Folders-tab modal, then close the modal.
    // If the in-memory list is empty but disk has folders, reload before writing
    // so a failed/stale hydration cannot replace the folder list with one entry.
    async function createSession(): Promise<string | null> {
      if (!newSessionName.trim()) return null;
      if (sessions.length === 0) {
        const cfg: any = await invoke("get_config");
        const diskSessions: any[] = Array.isArray(cfg?.sessions) ? cfg.sessions : [];
        if (diskSessions.length > 0) {
          await loadConfig(true);
          if (sessions.length === 0) {
            showToast("Could not load existing folders. Nothing was created.", "default");
            return null;
          }
        }
      }
      const newSession: SavedSession = {
        id: crypto.randomUUID(),
        name: newSessionName.trim().substring(0, 32),
        color: newSessionColor,
        logs: []
      };
      sessions = [...sessions, newSession];
      newSessionName = "";
      persistConfig(true);
      newFolderModalOpen = false;
      return newSession.id;
    }

  function deleteSession(id: string) {
    sessions = sessions.filter(s => s.id !== id);
    if (activeSessionId === id) activeSessionId = null;
    persistConfig(true);
  }

  // Rename a Folder (used by the in-card rename in the Folders tab gallery).
  // Apply an Edit Folder modal: rename + recolor a Folder, persisting to config.
  function applyEditFolder() {
    const s = sessions.find(x => x.id === editFolderId);
    if (s && editFolderName.trim()) {
      s.name = editFolderName.trim().substring(0, 32);
      s.color = editFolderColor;
      sessions = [...sessions];
      persistConfig(true);
    }
    newFolderModalOpen = false;
    editFolderId = null;
    editFolderName = "";
    editFolderColor = "#14b8a6";
  }

  // Open the Edit Folder modal pre-filled with the folder's current name + color.
  function openEditFolder(id: string) {
    const s = sessions.find(x => x.id === id);
    if (!s) return;
    editFolderId = id;
    editFolderName = s.name;
    editFolderColor = swatchHex(s.color);
    newFolderModalOpen = true;
  }

  // Total logs across a Folder's Main Folder + every subfolder (for the gallery count).
  function sessionTotalLogs(s: SavedSession): number {
    const subs = s.subfolders ?? [];
    return (s.logs?.length ?? 0) + subs.reduce((n, sf) => n + (sf.logs?.length ?? 0), 0);
  }

  // Most-recent log timestamp across root + subfolders, for the gallery "last log" line.
  function sessionLastLog(s: SavedSession): string {
    const all = [...(s.logs ?? [])];
    for (const sf of (s.subfolders ?? [])) all.push(...(sf.logs ?? []));
    let latest = "";
    for (const l of all) {
      if (l.timestamp && l.timestamp > latest) latest = l.timestamp;
    }
    return latest;
  }

  // Human "last log" label from an ISO timestamp (e.g. "Jul 27, 17:24").
  function formatSessionLast(ts: string): string {
    if (!ts) return "No logs yet";
    const d = new Date(ts);
    if (isNaN(d.getTime())) return "No logs yet";
    const date = d.toLocaleDateString(undefined, { month: "short", day: "numeric" });
    const time = d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
    return `${date}, ${time}`;
  }

  function groupLogsForSession(sessionLogs: UploadRecord[]): FeedItem[] {
    const items: FeedItem[] = [];
    const resolvedLogs = sessionLogs.filter(l => l.boss_name);
    const onHoldLogs = resolvedLogs.filter(l => l.status === "On Hold");
    const otherLogs = resolvedLogs.filter(l => l.status !== "On Hold");
    if (onHoldLogs.length > 0) {
      items.push({ kind: "wing", wingIdx: -1, wingName: "On Hold uploads", bossBuckets: [{ bossKey: "on-hold", bossName: "On Hold", logs: onHoldLogs }] });
    }

    const wingBuckets = new Map<number, Map<string, { bossName: string; logs: UploadRecord[] }>>();
    for (const log of otherLogs) {
      if (getEncounterType(log.boss_name, log.num_players, log.is_convergence) !== "raid") continue;
      const c = clean(log.boss_name);
      const wi = BOSS_TO_WING[c] ?? 999;
      if (!wingBuckets.has(wi)) wingBuckets.set(wi, new Map());
      const bm = wingBuckets.get(wi)!;
      if (!bm.has(c)) bm.set(c, { bossName: log.boss_name ?? c, logs: [] });
      bm.get(c)!.logs.push(log);
    }

    const sortedWings = [...wingBuckets.keys()].sort((a, b) => a - b);
    for (const wi of sortedWings) {
      const bm = wingBuckets.get(wi)!;
      const bossBuckets = [...bm.keys()].map(bk => ({
        bossKey: bk,
        bossName: bm.get(bk)!.bossName,
        logs: bm.get(bk)!.logs
      }));
      items.push({ kind: "wing", wingIdx: wi, wingName: wi < WINGS.length ? WINGS[wi].name : `Wing ${wi + 1}`, bossBuckets });
    }

    const catBuckets = new Map<string, Map<string, { bossName: string; logs: UploadRecord[] }>>();
    for (const log of otherLogs) {
      if (getEncounterType(log.boss_name, log.num_players, log.is_convergence) === "raid") continue;
      const c = clean(log.boss_name);
      const frac = getFractalName(log.boss_name, log.num_players);
      // STRIKE_REGISTRY is authoritative for grouping so strikes whose boss name
      // collides with a fractal (e.g. Captain Mai Trin / "Mai Trin Boss") still
      // nest under their expansion instead of a phantom fractal category.
      const storyInst = getStoryInstance(log.boss_name, log);
      const catName = storyInst ? "Personal Story" : (STRIKE_REGISTRY[c]?.expansion ?? (frac ? frac : (BOSS_CATEGORIES[c] ?? (log.is_wvw ? "World vs World" : "Other Strikes"))));
      if (!catBuckets.has(catName)) catBuckets.set(catName, new Map());
      const bm = catBuckets.get(catName)!;
      // sub-bucket key = canonical strike name (so dps.report's map vs NPC aliases collapse together,
      // and multiple attempts of the same strike stack under one strike sub-header)
      const strikeKey = storyInst ?? (STRIKE_REGISTRY[c]?.strike ?? (frac ? c : getBossDisplayName(log.boss_name)));
      // Sub-header = canonical strike name (e.g. "Aetherblade Hideout"), never the
      // fractal/boss alias (e.g. "Mai Trin Boss") that dps.report sometimes sends.
      const headerName = storyInst || frac || (STRIKE_REGISTRY[c]?.strike ?? getBossDisplayName(log.boss_name));
      if (!bm.has(strikeKey)) bm.set(strikeKey, { bossName: headerName, logs: [] });
      bm.get(strikeKey)!.logs.push(log);
    }

    for (const [catName, bm] of catBuckets) {
      const bossBuckets = [...bm.entries()].map(([bk, v]): { bossKey: string; bossName: string; logs: UploadRecord[] } => ({ bossKey: bk, bossName: v.bossName, logs: v.logs }));
      items.push({ kind: "group", bossName: catName, bossBuckets, logs: bossBuckets.flatMap((b) => b.logs) });
    }

    return items;
  }

  function cardId(log: any): string {
    return log.file_path;
  }

  function toggleNotes(id: string) {
    notesOpen[id] = !notesOpen[id];
  }

  let noteDraft = $state<Record<string, string>>({});
    async function toggleFavorite(filePath: string) {
    const currentVal = allHistory.find((l: any) => l.file_path === filePath)?.is_favorite === true;
    const newVal = !currentVal;
    suppressDirty = true;
    suppressDirtyToast = true;
    updateLogInUploads(filePath, (l: any) => ({ ...l, is_favorite: newVal }));
    await invoke("toggle_favorite", { filePath });
  }

  function updateLogInUploads(filePath: string, updater: (log: any) => any) {
    const idx = uploads.findIndex((u: any) => u.file_path === filePath);
    if (idx >= 0) {
      const newUploads = [...uploads];
      newUploads[idx] = updater(newUploads[idx]);
      uploads = newUploads;
    }
    const hIdx = allHistory.findIndex((h: any) => h.file_path === filePath);
    if (hIdx >= 0) {
      const newHistory = [...allHistory];
      newHistory[hIdx] = updater(newHistory[hIdx]);
      allHistory = newHistory;
    }
    // Keep filteredHistory in sync (rendered page) so favorite/note changes
    // show immediately without needing a filter change or reload.
    const fIdx = filteredHistory.findIndex((h: any) => h.file_path === filePath);
    if (fIdx >= 0) {
      const newFiltered = [...filteredHistory];
      newFiltered[fIdx] = updater(newFiltered[fIdx]);
      filteredHistory = newFiltered;
    }
    // Also update in sessions/folders/subfolders
    const newSessions = sessions.map((s: any) => {
      let changed = false;
      const newLogs = s.logs.map((l: any) => {
        if (l.file_path === filePath) { changed = true; return updater(l); }
        return l;
      });
      let newSubfolders = s.subfolders;
      if (s.subfolders) {
        newSubfolders = s.subfolders.map((sf: any) => {
          const sfLogs = sf.logs.map((l: any) => {
            if (l.file_path === filePath) { changed = true; return updater(l); }
            return l;
          });
          return { ...sf, logs: sfLogs };
        });
      }
      if (changed) return { ...s, logs: newLogs, subfolders: newSubfolders };
      return s;
    });
    sessions = newSessions;
  }
  function addNote(log: any) {
    const id = cardId(log);
    const text = (noteDraft[id] ?? "").trim();
    if (!text) return;
    const newNote = { id: `tmp${Date.now()}`, text, created_at: new Date().toISOString() };
    invoke("add_log_note", { filePath: log.file_path, text }).catch(console.error);
    suppressDirty = true;
    suppressDirtyToast = true;
    updateLogInUploads(log.file_path, (l: any) => ({ ...l, notes: [...(l.notes ?? []), newNote] }));
    noteDraft[id] = "";
  }
  function removeNote(log: any, noteId: string) {
    const id = cardId(log);
    invoke("delete_log_note", { filePath: log.file_path, noteId }).catch(console.error);
    suppressDirty = true;
    suppressDirtyToast = true;
    updateLogInUploads(log.file_path, (l: any) => ({ ...l, notes: (l.notes ?? []).filter((n: any) => n.id !== noteId) }));
  }

  function triggerCustomConfirm(title: string, message: string, onConfirm: () => void) {
    confirmTitle = title;
    confirmMessage = message;
    confirmCallback = onConfirm;
    showConfirmModal = true;
  }

  // In Main Folder view (subFolderId === null), the pool is the deduplicated union
  // of session logs + every subfolder's logs, so filters/search span ALL logs.
  // In a specific subfolder, the pool is just that subfolder's logs.
  function sessionLogPool(s: SavedSession | null): UploadRecord[] {
    if (!s) return [];
    if (subFolderId !== null) return s.subfolders?.find((x) => x.id === subFolderId)?.logs ?? [];
    const seen = new Set<string>();
    const out: UploadRecord[] = [];
    const push = (l: UploadRecord) => {
      if (!l?.file_path || seen.has(l.file_path)) return;
      seen.add(l.file_path);
      out.push(l);
    };
    for (const l of s.logs ?? []) push(l);
    for (const sf of s.subfolders ?? []) for (const l of sf.logs ?? []) push(l);
    return out;
  }

  function hasActiveFilter(): boolean {
    const f = filters;
    return (
      f.search.trim() !== "" ||
      f.result !== "all" ||
      f.type !== "all" ||
      f.cmMode !== "all" ||
      f.datePreset !== "all" ||
      f.boss !== "all" ||
      f.vlRank !== "all" ||
      f.profession !== "all" ||
      f.timeFrom !== "" ||
      f.timeTo !== ""
    );
  }

  // What the Main Folder / subfolder actually RENDERS.
  //  - specific subfolder        -> just that subfolder's logs
  //  - Main Folder + filter active -> aggregate (search spans ALL subfolders)
  //  - Main Folder idle (no filter) -> root logs only (stays empty until you search)
  function sessionDisplayPool(s: SavedSession | null): UploadRecord[] {
    if (!s) return [];
    if (subFolderId !== null) return sessionLogPool(s);
    if (hasActiveFilter()) return sessionLogPool(s);
    return s.logs ?? [];
  }

  function getFilteredSessionLogs(activeSession: SavedSession | null): UploadRecord[] {
    if (!activeSession) return [];
    // Apply the shared FilterBar predicate so Folders filters identically to the
    // Feed / History. In Main Folder the aggregate spans every subfolder's logs
    // ONLY while a filter is active; idle Main Folder stays at root scope (empty
    // until you search). Active uploads (status Uploading / no boss yet) are kept.
    return filterLogs(sessionDisplayPool(activeSession));
  }

  function retryOnHoldLogs() {
    // Don't interfere with an in-flight recovery drain — the safety net will
    // pick up any still-On-Hold logs on the next tick.
    if (dpsQueueRunning) return;
    const paths = new Set<string>();
    for (const u of uploads) if (u.status === "On Hold") paths.add(u.file_path);
    for (const h of allHistory) if (h.status === "On Hold") paths.add(h.file_path);
    for (const fp of paths) enqueueDpsRetry(fp);
  }

  // A Failed log is a safe file+History deletion only when it has no dps.report
  // URL (no valid report to keep) and the error says EI or dps.report could not
  // parse/reject the file. Rate limits, server outages, offline/network errors,
  // locked files and auth failures are retryable and stay in History.
  //
  // "Could not read file (locked or empty)" is different: the upload never
  // reached the server, so there is no report link and nothing to retry. The
  // file may still be locked or permission-denied, but delete_history_logs_and_files
  // restores the History entry if the file cannot be removed.
  function isUnparseableFailedLog(log: UploadRecord): boolean {
    if (log.status !== "Failed") return false;
    if (log.url) return false;

    const diag = log.diagnostics ?? {};
    const status = diag.upload_response_status;
    if (typeof status === "number") {
      if (status === 400 || status === 413 || status === 422) return true;
      if (status === 401 || status === 403 || status === 408 || status === 429 || status >= 500) return false;
      return false;
    }

    const text = `${log.error_msg ?? ""} ${diag.likely_cause ?? ""} ${diag.file_read_error ?? ""}`.toLowerCase();

    if (/could not read file|file could not be read|locked or empty/i.test(text)) return true;

    if (/rate\s*limit|too many requests|server (is )?down|service (is )?unavailable|network error|offline|timeout|timed out|temporarily|try again|connection (refused|reset)|locked|in use|permission denied|access denied/i.test(text)) {
      return false;
    }
    return /parse|truncated|invalid file|not a valid evtc|rejected file|too small|suspiciously small|no targets|no active players|bad request|file too large|no html|empty log|no log data|corrupt|elite insights|ei (could not|failed|error)/i.test(text);
  }

  let unparseableFailedLogs = $derived(allHistory.filter(isUnparseableFailedLog));

  async function deleteHistoryLog(filePath: string) {
      deletingLogPaths.add(filePath);
      deletingLogPaths = new Set(deletingLogPaths);
      // HISTORY-ONLY delete: drop from History stores immediately; Svelte's
      // out:slide animates the card removal. Must NOT touch Uploads Feed/Folders.
      allHistory = allHistory.filter(u => u.file_path !== filePath);
      filteredHistory = filteredHistory.filter(u => u.file_path !== filePath);
      if (historyFilteredTotal > 0) historyFilteredTotal--;
      const nextSelected = new Set(selectedLogs);
      nextSelected.delete(filePath);
      selectedLogs = nextSelected;
      try {
        await invoke("delete_history_log", { filePath });
      } catch (err) {
        console.error("Failed to delete log from history:", err);
      }
      deletingLogPaths.delete(filePath);
            deletingLogPaths = new Set(deletingLogPaths);
          }

        // Delete a Failed log plus its source file. Only offered for logs that
        // EI/dps.report could not parse or reject and that have no report link.
        async function deleteHistoryLogAndFile(log: UploadRecord) {
          if (!isUnparseableFailedLog(log)) return;
          deletingLogPaths.add(log.file_path);
          deletingLogPaths = new Set(deletingLogPaths);
          try {
            const result = await invoke("delete_history_logs_and_files", {
              filePaths: [log.file_path],
            }) as any;
            if (result.historyRemoved > 0) {
              // History + file delete is History-scoped: leave the Upload Feed
              // snapshot (and any Folder entry) intact. The Feed entry stays
              // visible and can be deleted separately if the user wants it gone.
              allHistory = allHistory.filter(u => u.file_path !== log.file_path);
              filteredHistory = filteredHistory.filter(u => u.file_path !== log.file_path);
              if (historyFilteredTotal > 0) historyFilteredTotal--;
              const nextSelected = new Set(selectedLogs);
              nextSelected.delete(log.file_path);
              selectedLogs = nextSelected;
              showToast(`Deleted "${log.file_name}" and its log file.`, "success");
            } else {
              showToast("Nothing was deleted; the log was not found in History.", "default");
            }
            if (result.errors?.length) {
              showToast(`Some cleanup steps failed: ${result.errors.join(" ")}`, "default");
            }
          } catch (err) {
            console.error("Failed to delete log and file:", err);
            showToast(`Delete failed: ${err}`, "default");
          }
          deletingLogPaths.delete(log.file_path);
          deletingLogPaths = new Set(deletingLogPaths);
        }

        async function deleteUnparseableFailedLogs() {
          const targets = unparseableFailedLogs;
          if (targets.length === 0) return;
          const paths = targets.map((t) => t.file_path);
          openConfirm(
            "Delete unparseable failed logs?",
            `${targets.length} failed log(s) that EI/dps.report could not parse or reject will be removed from History and their log files deleted from disk. This includes logs that could not be read because they were locked, empty, or permission denied. Logs with report links or other retryable errors are not included. This cannot be undone.`,
            async () => {
              try {
                const result = await invoke("delete_history_logs_and_files", {
                  filePaths: paths,
                }) as any;
                if (result.historyRemoved > 0) {
                  // Same independence rule as the single delete: remove History
                  // + file only; Feed snapshots and Folder entries stay.
                  allHistory = allHistory.filter(u => !paths.includes(u.file_path));
                  filteredHistory = filteredHistory.filter(u => !paths.includes(u.file_path));
                  if (historyFilteredTotal > 0) {
                    historyFilteredTotal = Math.max(0, historyFilteredTotal - result.historyRemoved);
                  }
                  const nextSelected = new Set(selectedLogs);
                  paths.forEach((p) => nextSelected.delete(p));
                  selectedLogs = nextSelected;
                }
                const message =
                  result.historyRemoved > 0
                    ? `Deleted ${result.historyRemoved} unparseable log(s).${result.errors?.length ? ` Warnings: ${result.errors.join(" ")}` : ""}`
                    : "Nothing was deleted.";
                showToast(message, result.historyRemoved > 0 && !result.errors?.length ? "success" : "default");
              } catch (err) {
                console.error("Failed to delete unparseable logs:", err);
                showToast(`Delete failed: ${err}`, "default");
              }
            }
          );
        }

  // Caps the in-RAM working set so a huge history can't blow up memory or make
  // every filter change an O(n) sweep over tens of thousands of records. For
  // normal history sizes (hundreds–low thousands) this is invisible — we still
  // load everything. Only when history exceeds the cap do we keep the most
  // recent HISTORY_CAP records and surface a "+" indicator. Filtering/paging
  // stay client-side (FilterBar needs the full filtered set + distinct bosses).
  const HISTORY_CAP = 100000; // DB-backed loads are fast; no artificial cap.
  let historyHasMore = $state(false);
  // Loads history into memory. Filtering + pagination stay client-side via
  // `filteredHistory` / `pagedHistory`. Data now comes from SQLite (fast).
  async function loadFullHistory() {
    isHistoryLoading = true;
    try {
      const count = await invoke("get_history_count") as number;
      if (count === 0) { allHistory = []; historyHasMore = false; return; }
      const limit = count; // load all; DB reads are fast
      historyHasMore = false;
      allHistory = await invoke("get_history_page", { page: 0, limit }) as UploadRecord[];
    } catch (err) {
      console.error("Failed to load full history:", err);
    } finally {
      isHistoryLoading = false;
    }
  }

  // ── Uploads Feed persistence (Option B) ────────────────────────────────
    // The Feed is in-memory; each entry carries its own full UploadRecord snapshot.
    // `save_feed_entries` writes the ordered snapshots to SQL and keeps the path
    // list in feed.json for old-app rollback — so a restart restores the exact
    // cards without consulting History, and a missing snapshot is explicit.
  let feedSaveTimer: ReturnType<typeof setTimeout> | null = null;
  function persistFeed() {
      // Debounced: the listener fires rapidly during live uploads.
      if (feedSaveTimer) clearTimeout(feedSaveTimer);
      feedSaveTimer = setTimeout(() => {
        const entries = uploads.map((u) => ({
          filePath: u.file_path,
          record: u.missing_from_history ? null : u,
        }));
        invoke("save_feed_entries", { entries }).catch((err) =>
          console.error("Failed to persist feed:", err)
        );
      }, 600);
    }

    function canonicalPath(path: string): string {
      return path.trim().replace(/\//g, "\\").toLowerCase();
    }

    function missingFeedRecord(filePath: string): UploadRecord {
              const name = filePath.split(/[\\/]/).pop() || filePath;
              return {
                file_name: name,
                file_path: filePath,
                timestamp: "",
                status: "Missing",
                missing_from_history: true,
              };
            }

            async function reseedFeed() {
              let entries: FeedEntry[] = [];
              try {
                entries = (await invoke("get_feed_entries")) as FeedEntry[];
              } catch (err) {
                console.error("Failed to load feed order:", err);
                return;
              }
              if (entries.length === 0) return;
              const reseeded = entries
                .map((entry) => entry.record ?? missingFeedRecord(entry.filePath))
                .filter((log) => !!log.file_path);
              uploads = reseeded.slice(0, MAX_FEED_LOGS);
            }

        // ─── Manage Logs / Category tree ───────────────────────────────────────
        // The tree is built from History + Folder logs using the app's existing
        // encounter classifiers. Counts are subtree-inclusive; the CategoryTree
        // component only handles expansion state and rendering.
        interface CategoryAccum {
                  node: CategoryNode;
                  kind: CategoryNode["kind"];
                  name: string;
                  section?: string;
                  expansion?: string;
                  children: Map<string, CategoryAccum>;
                  logs: UploadRecord[];
                  order: number;
                }

        const CATEGORY_SECTION_ORDER: Record<string, number> = {
          "Raids": 0,
          "Strikes": 1,
          "Fractals": 2,
          "Special Forces Training Area": 3,
          "World vs World": 4,
          "Wintersday": 5,
          "Personal Story": 6,
          "Convergences": 7,
          "Other Encounters": 8,
        };

        const CATEGORY_EXPANSION_ORDER: Record<string, number> = {
                  "Icebrood Saga": 0,
                  "End of Dragons": 1,
                  "Secrets of the Obscure": 2,
                  "Visions of Eternity": 3,
                  "Heart of Thorns": 4,
                  "Path of Fire": 5,
                  "Other Encounters": 6,
                  "Janthir Wild": 7,
                };

        const FRACTAL_ENCOUNTER_ORDER: Record<string, number> = {
          "Nightmare": 0,
          "Shattered Observatory": 1,
          "Sunqua Peak": 2,
          "Silent Surf": 3,
          "Lonely Tower": 4,
          "Mai Trin Boss": 5,
          "Aetherblade": 6,
          "Aquatic Ruins": 7,
          "Cliffside": 8,
          "Deepstone": 9,
          "Molten Boss / Molten Furnace": 10,
          "Chaos": 11,
          "Siren's Reef": 12,
          "Snowblind": 13,
          "Solid Ocean": 14,
          "Swampland": 15,
          "Thaumanova Reactor": 16,
          "Twilight Oasis": 17,
          "Urban Battleground": 18,
          "Volcanic": 19,
          "Uncategorized": 20,
          "Dredgehaunt Cliffs": 21,
          "Kinfall Fractal": 22,
        };

        const STORY_ENCOUNTER_ORDER: Record<string, number> = {
          "The Snaff Prize": 0,
          "Taking Credit Back": 1,
          "A Sparkling Rescue": 2,
          "Stand By Your Krewe": 3,
          "Here, There, Everywhere": 4,
        };

        const STRIKE_ENCOUNTER_ORDER: Record<string, number> = {
          "Shiverpeak Pass": 0,
          "Cold War": 1,
          "Icebrood Construct": 2,
          "Voice of the Fallen": 3,
          "Claw of the Fallen": 4,
          "Voice and Claw of the Fallen": 5,
          "Kodan Brothers": 6,
          "Fraenir of Jormag": 7,
          "Boneskinner": 8,
          "Whisper of Jormag": 9,
          "Aetherblade Hideout": 10,
          "Xunlai Jade Junkyard": 11,
          "Kaineng Overlook": 12,
          "Harvest Temple": 13,
          "Old Lion's Court": 14,
          "Cosmic Observatory": 15,
          "Temple of Febe": 16,
          "Guardian's Glade": 17,
          "Nexus of Eternity": 18,
        };

        const STRIKE_BOSS_ORDER: Record<string, string[]> = {
          "Aetherblade Hideout": ["captainmaitrin"],
          "Xunlai Jade Junkyard": ["ankka"],
          "Kaineng Overlook": ["ministerli"],
          "Harvest Temple": ["dragonvoid"],
          "Old Lion's Court": ["oldlionscourt"],
          "Cosmic Observatory": ["dagda"],
          "Temple of Febe": ["cerus"],
          "Guardian's Glade": ["kela"],
          "Nexus of Eternity": ["vloxx"],
          "Secret Lair of the Snowmen": ["freezie"],
          "Kitty Golem": ["standardkittygolem", "kittygolem", "golem"],
        };

        function categorySectionChildKind(section: string): "expansion" | "encounter" {
          return section === "Raids" || section === "Strikes" || section === "Convergences"
            ? "expansion"
            : "encounter";
        }

        function categoryEncounterOrder(parent: CategoryAccum, name: string): number {
          if (parent.kind === "section") {
            switch (parent.name) {
              case "Fractals":
                return FRACTAL_ENCOUNTER_ORDER[name] ?? 99;
              case "Special Forces Training Area":
                return name === "Kitty Golem" ? 0 : 99;
              case "World vs World":
                return name === "World vs World" ? 0 : 99;
              case "Wintersday":
                return name === "Secret Lair of the Snowmen" ? 0 : 99;
              case "Personal Story":
                return STORY_ENCOUNTER_ORDER[name] ?? 99;
              default:
                return 99;
            }
          }
          if (parent.kind === "expansion") {
            if (parent.section === "Raids") {
              const wingIndex = WINGS.findIndex((w) => w.name === name);
              return wingIndex >= 0 ? wingIndex : 99;
            }
            if (parent.section === "Strikes") {
              return STRIKE_ENCOUNTER_ORDER[name] ?? 99;
            }
            if (parent.section === "Convergences") {
              const isJanthir = name.startsWith("Janthir");
              const isCm = name.includes("CM");
              return (isJanthir ? 0 : 1) * 10 + (isCm ? 1 : 0);
            }
          }
          return 99;
        }

        function categoryBossOrder(
          parent: CategoryAccum,
          aName: string,
          bName: string,
          aOrder: number,
          bOrder: number,
        ): number {
          if (parent.kind !== "encounter") return aOrder - bOrder;
          if (parent.section === "Raids") {
            const wingIndex = WINGS.findIndex((w) => w.name === parent.name);
            if (wingIndex >= 0) {
              const bosses = WINGS[wingIndex].bosses;
              const ia = bosses.indexOf(clean(aName));
              const ib = bosses.indexOf(clean(bName));
              if (ia >= 0 && ib >= 0) return ia - ib;
              if (ia >= 0) return -1;
              if (ib >= 0) return 1;
            }
          }
          if (parent.section === "Strikes") {
            const order = STRIKE_BOSS_ORDER[parent.name];
            if (order) {
              const ia = order.indexOf(clean(aName));
              const ib = order.indexOf(clean(bName));
              if (ia >= 0 && ib >= 0) return ia - ib;
              if (ia >= 0) return -1;
              if (ib >= 0) return 1;
            }
          }
          return aOrder - bOrder;
        }

        function wingSortIndex(name: string): number {
            const exact = WINGS.findIndex((w) => w.name === name);
            if (exact >= 0) return exact;
            const match = /^Wing\s+(\d+)/i.exec(name);
            return match ? Number(match[1]) - 1 : 99;
          }

          function compareCategoryNodes(
            a: CategoryNode,
            b: CategoryNode,
            parent: CategoryAccum,
          ): number {
            if (parent.kind === "section") {
              if (parent.name === "Raids") {
                const ia = wingSortIndex(a.name);
                const ib = wingSortIndex(b.name);
                return ia - ib || a.order - b.order;
              }
                    if (categorySectionChildKind(parent.name) === "expansion") {
              const ea = CATEGORY_EXPANSION_ORDER[a.expansion ?? a.name] ?? 99;
              const eb = CATEGORY_EXPANSION_ORDER[b.expansion ?? b.name] ?? 99;
              return ea - eb || a.order - b.order;
            }
            const oa = categoryEncounterOrder(parent, a.name);
            const ob = categoryEncounterOrder(parent, b.name);
            return oa - ob || a.order - b.order;
          }
          if (parent.kind === "expansion") {
            const oa = categoryEncounterOrder(parent, a.name);
            const ob = categoryEncounterOrder(parent, b.name);
            return oa - ob || a.order - b.order;
          }
          if (parent.kind === "encounter") {
            return categoryBossOrder(parent, a.name, b.name, a.order, b.order);
          }
          return a.order - b.order;
        }

        function sortCategoryAccum(acc: CategoryAccum): void {
          const children = [...acc.children.values()];
          children.sort((a, b) => compareCategoryNodes(a.node, b.node, acc));
          for (const child of children) sortCategoryAccum(child);
          acc.node.children = children.map((child) => child.node);
        }

        function finalizeCategoryAccum(acc: CategoryAccum): CategoryNode {
                  sortCategoryAccum(acc);
                  const children = Array.from(acc.children.values());
                  children.forEach(finalizeCategoryAccum);
                  acc.node.children = children.map((child) => child.node);
                  acc.node.directCount = acc.logs.length;
                  acc.node.count = acc.node.directCount + children.reduce((sum, child: CategoryAccum) => sum + child.node.count, 0);
                  if (acc.node.kind === "boss") acc.node.logs = acc.logs as CategoryLog[];
                  else acc.node.logs = undefined;
                  return acc.node;
                }

                function categoryLogPlace(log: UploadRecord): {
                  section: string;
                  expansion: string;
                  encounter: string;
                  boss: string;
                } {
                  const boss = log.boss_name?.trim() || "Unknown";
                  const c = clean(boss);
                  const type = getEncounterType(log.boss_name, log.num_players, log.is_convergence);
                  const wing = WINGS[BOSS_TO_WING[c]]?.name ?? "Raids";
                                    if (type === "raid") {
                                      return { section: "Raids", expansion: wing, encounter: "", boss };
                                    }

          if (type === "fractal") {
            const fractal = getFractalName(log.boss_name, log.num_players) || "Fractal";
            return { section: "Fractals", expansion: "", encounter: fractal, boss };
          }

          if (log.is_convergence) {
            const nonRaid = getNonRaidCategory(log.boss_name ?? "", true, log.is_cm);
            const isJanthir = nonRaid.exp.startsWith("Janthir");
            const expansion = isJanthir ? "Janthir Wild" : "Secrets of the Obscure";
            const mode = nonRaid.exp.includes("CM") ? "CM" : "NM";
            return {
              section: "Convergences",
              expansion,
              encounter: `${expansion} ${mode} Convergences`,
              boss,
            };
          }

          if (log.is_wvw) {
            return { section: "World vs World", expansion: "", encounter: "World vs World", boss };
          }

          const strike = STRIKE_REGISTRY[c];
          if (strike) {
            if (strike.expansion === "Special Forces Training Area") {
              return { section: "Special Forces Training Area", expansion: "", encounter: strike.strike, boss: strike.boss };
            }
            if (strike.expansion === "Wintersday") {
              return { section: "Wintersday", expansion: "", encounter: strike.strike, boss: strike.boss };
            }
            if (strike.expansion === "Personal Story" || log.is_story) {
              return { section: "Personal Story", expansion: "", encounter: strike.strike, boss: strike.boss };
            }
            return { section: "Strikes", expansion: strike.expansion, encounter: strike.strike, boss: strike.boss };
          }

          if (log.is_story) {
            const instance = getStoryInstance(log.boss_name ?? "", log) ?? boss;
            return { section: "Personal Story", expansion: "", encounter: instance, boss };
          }

          const nonRaid = getNonRaidCategory(log.boss_name ?? "", false, log.is_cm);
          return {
            section: "Strikes",
            expansion: nonRaid.exp,
            encounter: nonRaid.cat,
            boss,
          };
        }

function buildCategoryTree(logs: UploadRecord[]): CategoryNode[] {
  const roots = new Map<string, CategoryAccum>();
  let orderCounter = 0;

  const getAccum = (
    nodes: Map<string, CategoryAccum>,
    key: string,
    name: string,
    kind: CategoryNode["kind"],
    section?: string,
    expansion?: string,
    icon?: string,
  ): CategoryAccum => {
    let acc = nodes.get(key);
    if (!acc) {
      const order = ++orderCounter;
      acc = {
        kind,
        name,
        section,
        expansion,
        node: {
          key,
          name,
          kind,
          section,
          expansion,
          icon,
          count: 0,
          directCount: 0,
          children: [],
          order,
        },
        children: new Map(),
        logs: [],
        order,
      };
      nodes.set(key, acc);
    }
    return acc;
  };

  const addLog = (log: UploadRecord) => {
    const place = categoryLogPlace(log);
    const sectionAcc = getAccum(
      roots,
      `section:${place.section}`,
      place.section,
      "section",
      place.section,
      undefined,
      iconForSection(place.section),
    );
    let nodes = sectionAcc.children;

                if (place.expansion) {
                  const expansionAcc = getAccum(
                    nodes,
                    `expansion:${place.expansion}`,
                    place.expansion,
                    "expansion",
                    place.section,
                    place.expansion,
                    iconForExpansion(place.expansion),
                  );
                  nodes = expansionAcc.children;
                                    if (place.section === "Raids" && place.expansion) {
                                      const wingIndex = wingSortIndex(place.expansion);
                                      if (wingIndex < 99) expansionAcc.order = wingIndex;
                                    }
                                  }

                if (place.encounter) {
                  const encounterAcc = getAccum(
                    nodes,
                    `encounter:${place.encounter}`,
                    place.encounter,
                    "encounter",
                    place.section,
                    place.expansion,
                  );
                  nodes = encounterAcc.children;
                }

                const bossAcc = getAccum(
      nodes,
      `boss:${place.boss}`,
      place.boss,
      "boss",
      place.section,
      place.expansion,
    );
    bossAcc.logs.push(log);
  };

  for (const log of logs) addLog(log);
  const rootAccs = [...roots.values()];
  rootAccs.sort(
    (a, b) =>
      (CATEGORY_SECTION_ORDER[a.name] ?? 99) - (CATEGORY_SECTION_ORDER[b.name] ?? 99) ||
      a.order - b.order,
  );
  rootAccs.forEach(sortCategoryAccum);
  return rootAccs.map(finalizeCategoryAccum);
}

let groupedFeed = $derived.by(() => {
  const items: FeedItem[] = [];
  const resolvedLogs = filteredUploads.filter((l) => !isResolvingLog(l) && l.boss_name);
  const onHoldLogs = resolvedLogs.filter((l) => l.status === "On Hold");
  const otherLogs = resolvedLogs.filter((l) => l.status !== "On Hold");
  if (onHoldLogs.length > 0) {
    items.push({ kind: "wing", wingIdx: -1, wingName: "On Hold uploads", bossBuckets: [{ bossKey: "on-hold", bossName: "On Hold", logs: onHoldLogs }] });
  }
  const wingBuckets = new Map<number, Map<string, { bossName: string; logs: UploadRecord[] }>>();
  for (const log of otherLogs) {
    if (getEncounterType(log.boss_name, log.num_players, log.is_convergence) !== "raid") continue;
    const c = clean(log.boss_name);
    const wi = BOSS_TO_WING[c] ?? 999;
    if (!wingBuckets.has(wi)) wingBuckets.set(wi, new Map());
    const bm = wingBuckets.get(wi)!;
    if (!bm.has(c)) bm.set(c, { bossName: log.boss_name ?? c, logs: [] });
    bm.get(c)!.logs.push(log);
  }
  const sortedWings = [...wingBuckets.keys()].sort((a, b) => a - b);
  for (const wi of sortedWings) {
    const bm = wingBuckets.get(wi)!;
    const wingName = wi < WINGS.length ? WINGS[wi].name : `Wing ${wi + 1}`;
    const orderedBossKeys = wi < WINGS.length
      ? WINGS[wi].bosses.filter((b) => bm.has(b))
      : [...bm.keys()];
    for (const k of bm.keys()) {
      if (!orderedBossKeys.includes(k)) orderedBossKeys.push(k);
    }
    const bossBuckets = orderedBossKeys.map((bk) => ({ bossKey: bk, bossName: bm.get(bk)!.bossName, logs: bm.get(bk)!.logs }));
    items.push({ kind: "wing", wingIdx: wi, wingName, bossBuckets });
  }
  const catBuckets = new Map<string, Map<string, { bossName: string; logs: UploadRecord[] }>>();
  for (const log of otherLogs) {
    if (getEncounterType(log.boss_name, log.num_players, log.is_convergence) === "raid") continue;
    const c = clean(log.boss_name);
    const frac = getFractalName(log.boss_name, log.num_players);
    const storyInst = getStoryInstance(log.boss_name, log);
    let catName = storyInst
      ? "Personal Story"
      : (STRIKE_REGISTRY[c]?.expansion ?? (frac ? frac : (BOSS_CATEGORIES[c] ?? (log.is_wvw ? "World vs World" : "Other Strikes"))));
    if (getEncounterType(log.boss_name, log.num_players, log.is_convergence) === "convergence") {
      if (["greer", "greerthebightbringer", "greertheblightbringer", "decima", "decimathestormsinger", "ura", "urathesteamshrieker"].includes(c)) {
        catName = "Convergence: Mount Balrior";
      } else if (c === "vloxx") {
        catName = "Nexus of Eternity Convergence CM";
      } else {
        catName = "Convergence: Outer Nayos";
      }
    }
    if (!catBuckets.has(catName)) catBuckets.set(catName, new Map());
    const bm = catBuckets.get(catName)!;
    const strikeKey = storyInst ?? (STRIKE_REGISTRY[c]?.strike ?? getBossDisplayName(log.boss_name));
    const headerName = storyInst || frac || (STRIKE_REGISTRY[c]?.strike ?? getBossDisplayName(log.boss_name));
    if (!bm.has(strikeKey)) bm.set(strikeKey, { bossName: headerName, logs: [] });
    bm.get(strikeKey)!.logs.push(log);
  }
  for (const [catName, bm] of catBuckets) {
    const bossBuckets = [...bm.entries()].map(([bk, v]): { bossKey: string; bossName: string; logs: UploadRecord[] } => ({ bossKey: bk, bossName: v.bossName, logs: v.logs }));
    items.push({ kind: "group", bossName: catName, bossBuckets, logs: bossBuckets.flatMap((b) => b.logs) });
  }
  return items;
});

  // Only genuinely resolving logs belong in the floating stepper. Completed
  // logs must leave the stepper immediately; keeping them here (with full
  // action buttons) is what made finished logs pile up in the stepper view.
  let uploadingLogs = $derived(filteredUploads.filter((l) => isResolvingLog(l)));
  let visibleUploads = $derived(showAllUploads ? uploadingLogs : uploadingLogs.slice(0, 2));
  let hiddenUploadCount = $derived(uploadingLogs.length > 2 ? uploadingLogs.length - 2 : 0);
    let showTroubleshoot = $state<Record<string, boolean>>({});
    let modalWingCollapsed = $state<Record<number, boolean>>({});
    let modalBossCollapsed = $state<Record<string, boolean>>({});
  let modalCategoryCollapsed = $state<Record<string, boolean>>({});
  let copiedDiagPath = $state<string | null>(null);
  let savedDiagPath = $state<string | null>(null);

  function toggleModalWingCollapsed(wi: number) {
    modalWingCollapsed[wi] = !modalWingCollapsed[wi];
    modalWingCollapsed = { ...modalWingCollapsed };
  }

  function toggleModalBossCollapsed(bossKey: string) {
    modalBossCollapsed[bossKey] = !modalBossCollapsed[bossKey];
    modalBossCollapsed = { ...modalBossCollapsed };
  }

  function toggleModalCategoryCollapsed(cat: string) {
    modalCategoryCollapsed[cat] = !modalCategoryCollapsed[cat];
    modalCategoryCollapsed = { ...modalCategoryCollapsed };
  }

  // In-flight manual retries (Failed or Duplicate re-queue). Guards against a
  // double-click re-queuing the same file twice before its status flips.
  let retryingPaths = $state<Set<string>>(new Set());
  async function retryLog(filePath: string) {
    if (retryingPaths.has(filePath)) return;
    retryingPaths.add(filePath);
    retryingPaths = new Set(retryingPaths);
    try {
      await invoke("trigger_manual_upload", { filePath });
    } catch (err) {
      console.error("Failed to retry log:", err);
    } finally {
      retryingPaths.delete(filePath);
      retryingPaths = new Set(retryingPaths);
    }
  }

  async function deleteLogRecord(filePath: string) {
    // FEED-ONLY delete. Fade the card out first, then drop it from the feed store
    // and suppress the watcher re-queue of the re-touched .zevtc (deleted_paths.json).
    // Must NOT touch History or Folders — those are independent stores.
    deletingLogPaths.add(filePath);
    deletingLogPaths = new Set(deletingLogPaths);
    try {
      await invoke("mark_log_deleted", { filePath });
    } catch (err) {
      console.error("[deleteLogRecord] Failed to mark log as deleted from feed:", err);
    }
    // Invalidate cached dps.report JSON for this permalink so a later re-upload
    // fetches fresh phase/HP data instead of reusing stale cleared flags.
    try {
      const rec = uploads.find(u => u.file_path === filePath);
      if (rec?.url) {
        await invoke("invalidate_log_cache", { permalink: rec.url });
      }
    } catch (err) {
      console.error("[deleteLogRecord] Failed to invalidate log cache:", err);
    }
    setTimeout(() => {
      uploads = uploads.filter(u => u.file_path !== filePath);
      deletedPaths.add(filePath);
      deletedPaths = new Set(deletedPaths);
      persistFeed();
      deletingLogPaths.delete(filePath);
      deletingLogPaths = new Set(deletingLogPaths);
    }, 280);
  }

  async function copyDiagnostics(log: any) {
    const diag = log.diagnostics ?? log.error_msg ?? "No diagnostics available";
    await navigator.clipboard.writeText(diag);
    copiedDiagPath = log.file_path;
    setTimeout(() => { copiedDiagPath = null; }, 2000);
  }

  async function saveDiagnosticsToFile(log: any) {
    try {
      const diag = log.diagnostics ?? log.error_msg ?? "No diagnostics available";
      await invoke("save_diagnostics", { content: diag, fileName: log.file_name + ".diag.txt" });
      savedDiagPath = log.file_path;
      setTimeout(() => { savedDiagPath = null; }, 3000);
    } catch (err) {
      console.error("Failed to save diagnostics:", err);
    }
  }

  // Surface the offending log in the OS file manager so the user can inspect/delete it.
  // Reuses the existing open_in_explorer Tauri command (also used by the Save Logs flow).
  let openExplorerErr: string | null = null;
  async function openLogInExplorer(log: any) {
    openExplorerErr = null;
    try {
      await invoke("open_in_explorer", { path: log.file_path });
    } catch (e) {
      const msg = (e as unknown as { message?: string })?.message ?? String(e);
      openExplorerErr = msg;
      showToast(`Couldn't open file location: ${msg}`, "default");
    }
  }

  function copySingleLink(url: string, filePath?: string) {
    navigator.clipboard.writeText(url).then(() => {
      copiedLogPath = filePath || url;
      showToast("Link copied!", "success");
      setTimeout(() => { copiedLogPath = null; }, 2000);
    });
  }



  function handleDocumentClick(event: MouseEvent) {
    const target = event.target as HTMLElement;
    if (!target.closest(".split-btn-container")) {
      showUploadTargetDropdown = false;
    }
    if (!target.closest(".subfolder-tab")) {
      subFolderMenuId = null;
    }
    if (target && !target.closest(".ctx-menu")) {
      closeContextMenu();
    }
    if (target && !target.closest(".card-menu-container")) {
      activeMenuCard = null;
    }
  }

  function handleOnline() {
    isOnline = true;
    // Guard: don't re-trigger recovery while a drain is already in flight —
    // overlapping triggers re-enqueue logs that were just resolved, causing a
    // resolve→stepper→resolve loop (both for service outages and internet drops).
    if (dpsQueueRunning) return;
    retryOnHoldLogs();
    processDpsQueue();
    showToast("Back online — uploads resumed", "online");
  }

  function dismissEiNotice() {
    eiRuntimeNotice = null;
    localStorage.setItem("ei_runtime_notice_dotnet10_dismissed", "1");
  }

  $effect(() => {
    if (activeMenuCard) {
      const menu = document.querySelector<HTMLElement>(`[data-menu-dropdown="${activeMenuCard}"]`);
      const btn = document.querySelector<HTMLElement>(`[data-menu-btn="${activeMenuCard}"]`);
      if (menu && btn) {
        const btnRect = btn.getBoundingClientRect();
        const menuRect = menu.getBoundingClientRect();
        const gap = 6;
        let top = btnRect.bottom + gap;
        let right = window.innerWidth - btnRect.right;
        // Flip left if menu would overflow right edge
        if (btnRect.right + menuRect.width > window.innerWidth) {
          right = window.innerWidth - (btnRect.left + menuRect.width);
        }
        menu.style.setProperty("--menu-top", `${top}px`);
        menu.style.setProperty("--menu-right", `${right}px`);
        menu.dataset.positioned = "true";
        // Keep positioned when scrolling / resizing while menu is open
        const reposition = () => {
          if (!activeMenuCard) return;
          const btn2 = document.querySelector<HTMLElement>(`[data-menu-btn="${activeMenuCard}"]`);
          const menu2 = document.querySelector<HTMLElement>(`[data-menu-dropdown="${activeMenuCard}"]`);
          if (btn2 && menu2) {
            const r = btn2.getBoundingClientRect();
            const m = menu2.getBoundingClientRect();
            let t2 = r.bottom + gap;
            let rt2 = window.innerWidth - r.right;
            if (r.right + m.width > window.innerWidth) {
              rt2 = window.innerWidth - (r.left + m.width);
            }
            menu2.style.setProperty("--menu-top", `${t2}px`);
            menu2.style.setProperty("--menu-right", `${rt2}px`);
          }
        };
        window.addEventListener("scroll", reposition, true);
        window.addEventListener("resize", reposition);
        return () => {
          window.removeEventListener("scroll", reposition, true);
          window.removeEventListener("resize", reposition);
        };
      }
    }
  });

  async function runCloseBackup() {
      if (closeBackupRetrying) return;
      closeBackupRetrying = true;
      closeBackupDone = false;
      closeBackupError = null;
      closeBackupEmpty = false;
      showCloseBackupModal = true;
      try {
        const timeout = new Promise<never>((_, reject) => {
          closeBackupTimer = setTimeout(
            () => reject(new Error("Backup timed out after 5 seconds.")),
            5000,
          );
        });
        const result = await Promise.race([
          invoke<[boolean, string]>("auto_backup_if_stale", {
            days: 0,
            keep: 7,
            force: true,
          }),
          timeout,
        ]);
        if (closeBackupTimer) {
          clearTimeout(closeBackupTimer);
          closeBackupTimer = null;
        }
        if (result[0]) {
          closeBackupDone = true;
        } else if (result[1] === "no history.db") {
          closeBackupDone = true;
          closeBackupEmpty = true;
        } else {
          closeBackupError = result[1] || "Backup did not complete.";
        }
      } catch (e) {
        if (closeBackupTimer) {
          clearTimeout(closeBackupTimer);
          closeBackupTimer = null;
        }
        console.error("[close] backup failed/timed out", e);
        closeBackupError = e instanceof Error ? e.message : String(e);
      } finally {
        closeBackupRetrying = false;
      }
    }

    function cancelCloseBackup() {
      if (closeBackupRetrying) return;
      if (closeBackupTimer) {
        clearTimeout(closeBackupTimer);
        closeBackupTimer = null;
      }
      showCloseBackupModal = false;
      closeBackupDone = false;
      closeBackupError = null;
      closeBackupEmpty = false;
      isClosing = false;
    }

    async function finishClose() {
      try {
        await invoke("force_close_window");
      } catch (e) {
        console.error("[close] force_close_window failed", e);
        closeBackupError = "Could not close the app. Try again.";
        closeBackupDone = false;
      }
    }

    onMount(() => {
      try {
        const saved = JSON.parse(localStorage.getItem("wingmanQueue") || "[]");
        if (Array.isArray(saved) && saved.length) wingmanQueue = saved;
      } catch {}
      invoke("check_bundled_ei").catch((e) => {
        console.error("Bundled EI check failed:", e);
      });
      // Back up before closing and keep the backup modal open until it succeeds.
      try {
        const appWindow = getCurrentWindow();
        appWindow.onCloseRequested(async (event) => {
          if (isClosing) {
            event.preventDefault();
            return;
          }
          event.preventDefault();
          isClosing = true;
          await runCloseBackup();
        });
      } catch (e) { console.error("close handler failed", e); }
      // Show migration toast if a history.json → SQLite migration ran this launch.
      invoke<number>("get_migration_count").then((n) => {
        if (n > 0) {
          migrationToast = `Migrated ${n} logs into the new database`;
          setTimeout(() => (migrationToast = ""), 4000);
        }
      }).catch(() => {});
    let lastHealthCheck = 0;
    let lastSweepAt = 0;
    const statusInterval = setInterval(() => {
      const tickAt = Date.now();
      const busy =
              dpsQueue.length > 0 ||
              wingmanQueue.length > 0 ||
              onHoldCount > 0 ||
              failedWingmanCount > 0 ||
              allHistory.some((h) => h.wingman_status === "queued");
      const intervalMs = busy ? 20000 : 60000;
      if (tickAt - lastHealthCheck >= intervalMs) {
        lastHealthCheck = tickAt;
        checkDpsReportStatus();
        checkBackupDpsStatus();
        checkWingmanStatus();
      }
      if (tickAt - lastSweepAt < intervalMs) return;
      lastSweepAt = tickAt;
      const pendingOnHold = allHistory.filter((h) => h.status === "On Hold" && !dpsQueue.includes(h.file_path));
      for (const h of pendingOnHold) enqueueDpsRetry(h.file_path);
      if (dpsQueue.length > 0) processDpsQueue();
      // Wingman safety net: verify orphaned in_progress logs and stale queued
            // logs (no EI re-run). Queued logs are auto-checked a few times a minute
            // so badges flip to Imported without a manual click.
            const pendingWingman = allHistory.filter((h) =>
              (h.wingman_status === "in_progress" || h.wingman_status === "queued") &&
              !wingmanQueue.includes(h.file_path) &&
              wingmanUi[h.file_path] !== "verifying"
            );
            const now = Date.now();
                  const dueWingman = pendingWingman.filter((h) => {
                    const last = verifyCooldown[h.file_path];
                    return !last || now - last >= WM_AUTO_VERIFY_COOLDOWN_MS;
                  });
                  // Oldest unchecked/least-recently-checked first, so a large queued batch
                  // doesn't let the same first logs cycle while newer ones starve.
                  const queuedToCheck = dueWingman
                    .filter((h) => h.wingman_status === "queued")
                    .sort((a, b) => (verifyCooldown[a.file_path] ?? 0) - (verifyCooldown[b.file_path] ?? 0))
                    .slice(0, WM_AUTO_VERIFY_MAX_PER_SWEEP);
                  const inProgressToCheck = dueWingman.filter((h) => h.wingman_status === "in_progress");
                  for (const h of [...queuedToCheck, ...inProgressToCheck]) {
                    verifyWingmanLog(h.file_path, false);
                  }
      // On Hold failed logs: re-enqueue
      const pendingFailed = allHistory.filter((h) => h.status === "On Hold" && (!h.wingman_status || h.wingman_status === "failed") && !h.is_convergence && !h.is_story && !wingmanQueue.includes(h.file_path));
      for (const h of pendingFailed) enqueueWingmanRetry(h.file_path);
    }, 20000);
    // Hourly update-poll handle (declared here so the onMount cleanup can clear it).
    let updatePollInterval: number | null = null;

    const preventDragDefault = (e: DragEvent) => { e.preventDefault(); };
    window.addEventListener("dragover", preventDragDefault, false);
    window.addEventListener("drop", preventDragDefault, false);

    isOnline = navigator.onLine;
    const handleOffline = () => {
      isOnline = false;
      showToast("You're offline — uploads paused until connection returns", "offline");
    };
    window.addEventListener("online", handleOnline, false);
    window.addEventListener("offline", handleOffline, false);
    window.addEventListener("click", handleDocumentClick, false);

    let unlistenUpload: (() => void) | null = null;
    let unlistenDrag: (() => void) | null = null;
    // unlistenRepair removed - repair badge feature deprecated
    let unlistenQueue: (() => void) | null = null;
    let unlistenVloxx: (() => void) | null = null;
    let unlistenModeBackfill: (() => void) | null = null;
    let disposed = false;

    const refreshMissingDebounced = () => {
          // Don't rescan the whole log folder on every queue event. Only do it while
          // the Missed logs modal is open and the batch is not actively draining;
          // otherwise a large batch can trigger a disk scan every ~1.2s and stall the UI.
          if (!missingModalOpen || missingStarting || missingBatchActive) return;
          if (missingRefreshTimer) clearTimeout(missingRefreshTimer);
          missingRefreshTimer = setTimeout(() => {
            void refreshMissingLogs({ showLoading: false });
          }, 1200);
        };
    const handleMissingFocus = () => refreshMissingDebounced();

    window.addEventListener("focus", handleMissingFocus, false);
    window.addEventListener("keydown", handleMissingKeydown, false);

    // Live progress for the launch-time CM/LCM Mode-flag self-heal. Shows a banner
    // above the History feed while dps.report is re-checked, then auto-hides.

    void (async () => {
          await loadConfig(true);
          try { await getCurrentWindow().show(); } catch {}
      // the installed version (not a hard-coded string). This makes the modal

      try {
        currentAppVersion = await getVersion();
      } catch {
        currentAppVersion = "";
      }
      // Open the manual Version History viewer on the current release.
      if (currentAppVersion) selectedPatchNotesVersion = currentAppVersion;
      // Show only when: a real version is known, the user hasn't dismissed THIS
      // version yet, AND we actually have notes for it (prevents an empty modal
      // on versions that don't ship notes yet).
      if (
        currentAppVersion &&
        localStorage.getItem("last_seen_patch_notes") !== currentAppVersion &&
        PATCH_NOTES_DATA.some(p => p.version === currentAppVersion)
      ) {
        showPatchNotesModal = true;
      }
      // One-time notice: if the bundled Elite Insights can't run (missing .NET 10
      // Desktop Runtime), uploads still work but fall back to dps.report. Only
      // show when not already dismissed this app version.
      if (localStorage.getItem("ei_runtime_notice_dotnet10_dismissed") !== "1") {
        invoke<{ available: boolean; download_url: string }>("check_ei_runtime")
          .then((s) => { if (!s.available) eiRuntimeNotice = { url: s.download_url }; })
          .catch(() => {});
      }
      checkDpsReportStatus();
      checkBackupDpsStatus();
      checkWingmanStatus();
      checkForUpdate(true); // silent: only raises the banner if an update is found

      // Hourly poll so a freshly-shipped GitHub update surfaces the banner
      // without the user relaunching; skipped while the install modal is open.
      updatePollInterval = setInterval(() => {
        if (!updateModalOpen && !updateChecking) checkForUpdate(true);
      }, 60 * 60 * 1000);

      await loadFullHistory();
      await refreshModeBackfillStatus();
      // Restore the persisted Feed ordering from feed.json (resolved against history).
      await reseedFeed();
      loadCaptureSession();

      // Prewarm the compact Stats payload immediately after EI finishes parsing, one
      // log at a time. The queue keeps a burst of large EI JSONs from saturating
      // the UI while a batch uploads.
      const statsPrewarmQueue = new Set<string>();
      const statsPrewarmed = new Set<string>();
      let statsPrewarmDraining = false;

      async function prewarmStatsCache(filePath: string) {
        if (statsPrewarmed.has(filePath) || deletedPaths.has(filePath)) return;
        try {
          const res = await invoke("get_local_log_full", { filePath }) as any;
          if (!res?.raw || !res?.stats) return;
          const cache = buildStatsCache(res.stats, res.raw);
          // Local logs with Revealed events need the local source merge that
          // the modal performs after loading raw EI; skip the prewarm so the
          // cached payload isn't served without that enrichment.
          if (cache.mechanics && cache.mechanics.revealedBreakers.length > 0) return;
          await invoke("store_stats_cache", { filePath, data: cache });
          statsPrewarmed.add(filePath);
        } catch (e) {
          console.warn("Stats cache prewarm failed", filePath, e);
        }
      }

      async function drainStatsPrewarmQueue() {
        if (statsPrewarmDraining) return;
        statsPrewarmDraining = true;
        try {
          while (statsPrewarmQueue.size > 0) {
            const filePath = statsPrewarmQueue.values().next().value as string;
            statsPrewarmQueue.delete(filePath);
            await prewarmStatsCache(filePath);
          }
        } finally {
          statsPrewarmDraining = false;
          void refreshCacheSize();
        }
      }

      function queueStatsPrewarm(filePath: string) {
        if (!filePath || statsPrewarmed.has(filePath) || statsPrewarmQueue.has(filePath)) return;
        statsPrewarmQueue.add(filePath);
        void drainStatsPrewarmQueue();
      }

      unlistenUpload = await listen<UploadRecord>("upload-status", (event) => {
              const r = event.payload;
                      // Ignore re-emissions of paths the user deleted from the feed.
                      if (deletedPaths.has(r.file_path)) return;

                      // EI finished parsing: build the compact Stats payload now so
                      // the next Stats open is instant. Queued one at a time.
                      if ((r as any).ei_done === true && r.file_path && r.status !== "Skipped") {
                        queueStatsPrewarm(r.file_path);
                      }


                      // Keep the queue drawer's skip reason in sync with the
                      // upload-status detail (e.g. "Min fight: 7.0s (limit 10s)").
                      if (r.status === "Skipped" && r.error_msg) {
                        const qIdx = uploadQueue.findIndex((q) => q.file_path === r.file_path);
                        if (qIdx !== -1) {
                          const nextQueue = [...uploadQueue];
                          nextQueue[qIdx] = { ...nextQueue[qIdx], reason: r.error_msg };
                          uploadQueue = nextQueue;
                        }
                      }

                // ── Missing-log batch live status ───────────────────────────────
                // The backend keeps a snapshot of the batch and returns it on Start;
                // these events are the live source of truth for each row. Terminal
                // statuses never move backwards; queued/active only fill in before a
                // row reaches a terminal state.
                if (r.status === "Completed" || r.status === "Duplicate") {
                  updateMissingBatchStatus(r.file_path, "completed");
                } else if (r.status === "Failed") {
                  updateMissingBatchStatus(r.file_path, "failed", r.error_msg ?? null);
                } else if (r.status === "On Hold") {
                  updateMissingBatchStatus(r.file_path, "onHold", r.error_msg ?? null);
                } else if (r.status === "Processing") {
                  updateMissingBatchStatus(r.file_path, "uploading");
                } else if (r.status === "Uploading") {
                  updateMissingBatchStatus(r.file_path, "uploading");
                } else if (r.status === "Queued") {
                  updateMissingBatchStatus(r.file_path, "queued");
                } else if (r.status === "Deleted") {
                                  updateMissingBatchStatus(r.file_path, "deleted", r.error_msg ?? null);
                                } else if (r.status === "Skipped") {
                                  updateMissingBatchStatus(r.file_path, "excluded", r.error_msg ?? null);
                                }

        // ── Store isolation (Feed / History / Folders operate independently) ──
        // A record only belongs in the Uploads Feed if it is NOT already housed in
        // a Session / Folder / Subfolder. If it lives in a folder, any re-emission
        // (VL rank change, Wingman retry, self-heal) must patch it in place *there*
        // and never re-surface it into the feed — otherwise it becomes a phantom
        // that can't be removed. (The Rust side no longer emits upload-status for
        // rank changes, but this guard makes the listener correct regardless.)
        const livesInFolder = sessions.some((s) =>
          s.logs.some((l) => l.file_path === r.file_path) ||
          (s.subfolders ?? []).some((sf: any) => sf.logs.some((l: any) => l.file_path === r.file_path))
        );
        if (livesInFolder) {
          // Refresh the record wherever it currently lives (badge, status, url).
          const apply = (log: any) => { if (log && log.file_path === r.file_path) Object.assign(log, r); };
          sessions = sessions.map((s) => {
            const logs = s.logs.map((l) => { const c = { ...l }; apply(c); return c; });
            const subfolders = (s.subfolders ?? []).map((sf: any) => ({
              ...sf,
              logs: sf.logs.map((l: any) => { const c = { ...l }; apply(c); return c; }),
            }));
            return { ...s, logs, subfolders };
          });
          // Patch in place (indexed) instead of cloning the whole history array —
          // avoids O(n) churn on every foldered re-emission.
          const hIdx = allHistory.findIndex((h) => h.file_path === r.file_path);
          if (hIdx !== -1) {
            const c = { ...allHistory[hIdx] };
            apply(c);
            allHistory[hIdx] = c;
            allHistory = [...allHistory];
            historyReloadTick++;
          }
          return;
        }

        // Skipped records only belong in the queue drawer, not the uploads feed.
        if (r.status === "Skipped") return;

        // ── Keep the History in sync with live uploads ──
        // Patching allHistory keeps the API Tracker tab in sync in real time.
        const hIdx = allHistory.findIndex((h) => h.file_path === r.file_path);
        if (hIdx !== -1) {
          allHistory[hIdx] = r;
          allHistory = [...allHistory];
          historyReloadTick++;
        } else if (
          // Patch live into History for any terminal/settled state. `Processing`
          // (a log parked while dps.report's Elite Insights runs) MUST be included
          // too — otherwise it never appears until the app is restarted and
          // re-reads history.json from disk.
          r.status === "Completed" || r.status === "Failed" ||
          r.status === "Duplicate" || r.status === "Processing"
        ) {
          allHistory = [r, ...allHistory];
          historyReloadTick++;
          historyPage = 0;
        }

        // Auto-enqueue On Hold logs (no dps.report link) for Wingman raw upload
        if (r.status === "On Hold" && (!r.wingman_status || r.wingman_status === "failed" || r.wingman_status === "in_progress") && !r.is_convergence && !r.is_story) {
          enqueueWingmanRetry(r.file_path);
        }

        const idx = uploads.findIndex((u) => u.file_path === r.file_path);
        let wasCompleted = false;
        if (idx !== -1) {
          wasCompleted = uploads[idx].status === "Completed";
          uploads[idx] = r;
          uploads = [...uploads];
        } else {
          uploads = [r, ...uploads];
          // Capture Session: tag this NEW Feed log while actively collecting.
          if (captureSession && captureSession.state === "collecting") {
            const set = new Set(captureSession.logPaths);
            set.add(r.file_path);
            captureSession = { ...captureSession, logPaths: [...set] };
            persistCaptureSession();
          }
          if (uploads.length > MAX_FEED_LOGS) {
            // Keep any still-active uploads, then the most recent, up to the cap.
            const active = uploads.filter((u) => u.status === "Uploading" || !u.boss_name);
            const done = uploads.filter((u) => u.status !== "Uploading" && u.boss_name);
            uploads = [...active, ...done.slice(0, MAX_FEED_LOGS - active.length)];
          }
        }
        // Persist the (new) Feed ordering to feed.json.
        persistFeed();
        // Duplicate uploads are now resolved server-side by Rust: the backend
        // captures the existing dps.report permalink and schedules a one-shot
        // deferred EI check that flips the record to Completed (emitting
        // upload-status again). No frontend countdown is needed.
        if (r.status === "Completed") {
          const target = pendingManualTargets[r.file_path];
          if (target) {
            addLogToSession(r.file_path, target.sessionId);
            if (target.subFolderId) {
              moveLogToSubFolder(target.sessionId, r.file_path, target.subFolderId);
            }
            delete pendingManualTargets[r.file_path];
          }
        }
        if (r.status === "Completed" && !wasCompleted) {
                  void soundEngine.playUpload(sound_settings());
                  showDesktopNotification(r);
                }
              });

      const appWindow = getCurrentWindow();
      unlistenDrag = await appWindow.onDragDropEvent((event) => {
        const payload = event.payload as any;
        if (payload.type === "enter" || payload.type === "over") {
          isDragging = true;
        } else if (payload.type === "leave") {
          isDragging = false;
        } else if (payload.type === "drop") {
          isDragging = false;
          const paths: string[] = payload.paths ?? [];
          let rejected = 0;
          for (const p of paths) {
            const lower = p.toLowerCase();
            if (lower.endsWith(".evtc") || lower.endsWith(".zevtc")) {
              queueFile(p);
            } else {
              rejected++;
            }
          }
          if (rejected > 0) {
            showToast(`Only .evtc / .zevtc files are accepted (${rejected} rejected).`);
          }
          // Drag-in cascade: animate the queue bar as logs land.
          if (paths.length > rejected) pulseQueue();
        }
      });

      // Live upload-queue snapshot from Rust (queued + active logs).
      unlistenQueue = await listen<{ paused: boolean; items: QueueEntry[] }>("queue-status", (event) => {
        const newItems = event.payload.items ?? [];
        const prevByPath = new Map(uploadQueue.map((q) => [q.file_path, q.state]));

        let queuedAdded = 0;
        let skippedAdded = 0;
        const skippedNames: string[] = [];
        const queuedPaths: string[] = [];
        for (const item of newItems) {
          const oldState = prevByPath.get(item.file_path);
          const wasLive = oldState === "queued" || oldState === "active";
          const wasSkipped = oldState === "skipped";
          if (item.state === "skipped" && !wasSkipped) {
            skippedAdded++;
            skippedNames.push(item.file_name);
            pendingQueuedPaths.delete(item.file_path);
          } else if ((item.state === "queued" || item.state === "active") && !wasLive && !wasSkipped) {
            queuedAdded++;
            queuedPaths.push(item.file_path);
          }
        }

        if (queuedAdded > 0 || skippedAdded > 0) {
          for (const path of queuedPaths) pendingQueuedPaths.add(path);
          pendingSkipped += skippedAdded;
          if (skippedNames.length > 0) pendingSkippedNames.push(...skippedNames);
          if (queueToastTimer) clearTimeout(queueToastTimer);
          queueToastTimer = setTimeout(() => {
            const parts: string[] = [];
            if (pendingQueuedPaths.size > 0) {
              parts.push(`Queued ${pendingQueuedPaths.size} log${pendingQueuedPaths.size === 1 ? "" : "s"}`);
            }
            if (pendingSkipped > 0) {
              const name = pendingSkippedNames[0];
              const msg =
                              pendingSkipped === 1
                                ? name && name.length <= 60
                                  ? `Skipped: ${name} — see queue`
                                  : "Skipped 1 log — see queue"
                                : `Skipped ${pendingSkipped} logs — see queue`;
              parts.push(msg);
            }
            showToast(parts.join(" · "), pendingSkipped > 0 ? "default" : "success");
            pendingQueuedPaths.clear();
            pendingSkipped = 0;
            pendingSkippedNames = [];
          }, 500);
        }

        // Mirror the live queue onto the missing-batch rows. Only queued/active rows
        // move; terminal rows are left alone by updateMissingBatchStatus semantics.
        const queueByPath = new Map(newItems.map((q) => [q.file_path, q.state]));
                const originalBatchItems = missingBatchItems;
                        let batchChanged = false;
                        const nextBatchItems: MissingBatchItem[] = originalBatchItems.map((item): MissingBatchItem => {
                  const state = queueByPath.get(item.path);
                  if (!state) return item;
                  if (item.status === "queued" || item.status === "uploading") {
                    batchChanged = true;
                    return { ...item, status: state === "active" ? "uploading" : "queued" };
                  }
                  return item;
                });
                if (batchChanged) missingBatchItems = nextBatchItems;

        uploadQueue = newItems;
                        syncMissingBatchWithLiveState();
                        uploadPaused = event.payload.paused ?? false;
                refreshMissingDebounced();
              });

      // Seed the queue from Rust on mount (covers logs already queued before the UI opened).
      try {
        const q = await invoke<{ paused: boolean; items: QueueEntry[] }>("get_upload_queue");
        uploadQueue = q.items ?? [];
        uploadPaused = q.paused ?? false;
      } catch (e) { /* command may not exist on older builds */ }
            void refreshMissingLogs({ showLoading: false });

            unlistenVloxx = await listen<number>("vloxx_lcm_repaired", () => {
        vloxxLcmNotice = true;
      });

      unlistenModeBackfill = await listen<ModeBackfillProgress>("mode_backfill_progress", (event) => {
        modeBackfillProgress = event.payload;
      });

      if (disposed) {
        unlistenUpload?.();
        unlistenDrag?.();
        unlistenQueue?.();
        unlistenVloxx?.();
        unlistenModeBackfill?.();
      }

      })();

      return () => {
        disposed = true;
        window.removeEventListener("dragover", preventDragDefault);
        window.removeEventListener("drop", preventDragDefault);
        window.removeEventListener("online", handleOnline);
                window.removeEventListener("offline", handleOffline);
                window.removeEventListener("click", handleDocumentClick);
                window.removeEventListener("focus", handleMissingFocus, false);
                window.removeEventListener("keydown", handleMissingKeydown, false);
                if (missingRefreshTimer) clearTimeout(missingRefreshTimer);
                unlistenUpload?.();
        unlistenDrag?.();
        unlistenQueue?.();
        unlistenVloxx?.();
        unlistenModeBackfill?.();

        if (updatePollInterval !== null) clearInterval(updatePollInterval);
        if (statusInterval) clearInterval(statusInterval);
        if (toastTimer) clearTimeout(toastTimer);
        if (feedSaveTimer) clearTimeout(feedSaveTimer);
        if (configSaveTimer) clearTimeout(configSaveTimer);
        if (queuePulseTimer) clearTimeout(queuePulseTimer);
        if (queueToastTimer) clearTimeout(queueToastTimer);
        if (accentRaf !== null) cancelAnimationFrame(accentRaf);
      };
    });

  async function triggerFolderUpload() {
    try {
      const paths = await invoke<string[]>("pick_log_files");
      for (const path of paths) {
        await queueFile(path);
      }
    } catch (err) {
      console.error("Failed to pick log files:", err);
    }
  }

  async function openPathInExplorer(path: string) {
    if (!path) return;
    try {
      await invoke("open_in_explorer", { path });
    } catch (err) {
      console.error("Failed to open path in explorer:", err);
    }
  }

  // ─── Actions ────────────────────────────────────────────────────────
  async function queueFile(path: string) {
    // A deliberate re-upload must surface even if this path was previously deleted
    // (the client deletedPaths set hides deleted cards, so clear it here).
    deletedPaths.delete(path);
    deletedPaths = new Set(deletedPaths);
    try {
      await invoke("trigger_manual_upload", { filePath: path });
    } catch (err) {
      console.error("Failed to queue file:", err);
    }
  }

  async function test_sound(): Promise<void> {
    sound_message = "";
    const result = await soundEngine.playPreview(sound_settings());
    if (!result.ok) {
      sound_message = result.error ?? "The selected sound could not be played.";
    }
  }

  function stop_sound(): void {
    soundEngine.stop();
    sound_message = "";
  }

  async function import_custom_sound(): Promise<void> {
    sound_message = "";
    confirm_remove_custom = false;
    const previous = custom_sound_path;
    try {
      const info = await invoke<{ fileName: string; sizeBytes: number }>("pick_custom_sound");
      custom_sound_path = info.fileName;
      await persistConfig();

      const result = await soundEngine.playPreview(sound_settings());
      if (!result.ok) {
        custom_sound_path = previous;
        await persistConfig();
        try {
          await invoke("delete_custom_sound", { fileName: info.fileName });
        } catch {
          // The setting was reverted; a leftover file is harmless.
        }
        sound_message = result.error ?? "That file could not be used as a sound.";
        return;
      }

      if (previous && previous !== info.fileName) {
        try {
          await invoke("delete_custom_sound", { fileName: previous });
        } catch {
          // The new sound is active; an old orphan will not be used.
        }
      }
      sound_message = `Custom sound imported: ${info.fileName}`;
    } catch (e) {
      sound_message = `Could not import the custom sound: ${e instanceof Error ? e.message : String(e)}`;
    }
  }

  async function remove_custom_sound(): Promise<void> {
    if (!custom_sound_path) return;
    if (!confirm_remove_custom) {
      confirm_remove_custom = true;
      sound_message = "Click Yes, remove to delete the custom sound.";
      return;
    }
    confirm_remove_custom = false;
    const fileName = custom_sound_path;
    custom_sound_path = null;
    await persistConfig();
    try {
      await invoke("delete_custom_sound", { fileName });
      sound_message = "Custom sound removed.";
    } catch (e) {
      sound_message = `Custom sound removed from settings, but the file could not be deleted: ${e instanceof Error ? e.message : String(e)}`;
    }
  }

  async function showDesktopNotification(log: UploadRecord) {
    if (!desktop_notifications) return;
    try {
      // Native Windows toast via tauri-plugin-notification (the web Notification API
      // is a no-op in Tauri's WebView2). Request permission on first use, then send.
      let granted = await isPermissionGranted();
      if (!granted) {
        const perm = await requestPermission();
        granted = perm === "granted";
      }
      if (!granted) return;
      const message = `${getBossDisplayName(log.boss_name)}: ${log.success ? "Success" : "Failed"} (${formatDuration(log.duration_seconds ?? log.duration ?? 0)})`;
      sendNotification({ title: "Log Upload Status", body: message });
    } catch (err) {
      console.error("Desktop notification error:", err);
    }
  }

  // Literal hex for a folder color — used by swatches + previews so the color shows
  // without depending on (currently undefined) --<name> CSS variables. Passes custom
  // hex values through unchanged; falls back to a legacy preset-name map.
  function swatchHex(c: string): string {
    if (!c) return "#6366f1";
    if (c.startsWith("#")) return c; // custom color stored as hex
    const m: Record<string, string> = {
      teal: "#14b8a6", indigo: "#6366f1", purple: "#8b5cf6", fuchsia: "#ec4899",
      red: "#ef4444", orange: "#f59e0b", emerald: "#10b981"
    };
    return m[c] ?? "#6366f1";
  }

  // Smart Log Formatter states
  let showFormatterPanel = $state(false);
  // When the last selected log is unchecked, drop the formatter panel too —
  // otherwise the "Log Formatter" banner lingers with nothing to format.
  $effect(() => {
    if (selectedLogs.size === 0) showFormatterPanel = false;
  });
  // Formatter composer context and the selected-log list the modal consumes.
  const formatterContext = $derived({
    wings: WINGS,
    bossToWing: BOSS_TO_WING,
    clean,
    getEncounterType,
    getExpansionNameForWing,
    getDiscordBossName,
    getEliteSpecName,
    vlRankLabel,
    shouldShowHpLeft,
    getNonRaidCategory,
    strikeInstanceFor,
    strikeBossName: getStrikeBossName,
    formatDuration,
    dragonvoidWipePoint,
  });

  // Selected logs resolved from every source the feed can show, for the composer.
  let selectedLogsList = $derived.by(() => {
    const allKnownLogsMap = new Map();
    for (const log of uploads) allKnownLogsMap.set(log.file_path, log);
    for (const log of allHistory) allKnownLogsMap.set(log.file_path, log);
    for (const s of sessions) {
      for (const log of s.logs ?? []) allKnownLogsMap.set(log.file_path, log);
      for (const sf of s.subfolders ?? []) for (const log of sf.logs ?? []) allKnownLogsMap.set(log.file_path, log);
    }
    for (const log of filteredUploads) allKnownLogsMap.set(log.file_path, log);

    const selected: UploadRecord[] = [];
    for (const path of selectedLogs) {
      const found = allKnownLogsMap.get(path);
      if (found) selected.push(found);
    }
    return selected;
  });



  async function clearAllHistory() {
    openConfirm(
      "Clear Upload History",
      "Are you sure you want to clear your entire upload history? This cannot be undone.",
      async () => {
        try {
          await invoke("clear_history");
          allHistory = [];
          historyPage = 0;
        } catch (err) {
          console.error("Failed to clear history:", err);
        }
      }
    );
  }

  // Minimum gap between recovery cascades so a flapping connection can't
  // re-trigger sweeps/retries in a loop. Set whenever a recovery actually fires.
  const RECOVERY_COOLDOWN_MS = 60000;
  let lastRecoveryAt = 0;

  async function checkDpsReportStatus() {
    const prev = dpsReportStatus;
    try {
      const statusStr = (await invoke("check_dps_report_status")) as string;
      dpsReportStatus =
        (statusStr === "online" ||
        statusStr === "offline" ||
        statusStr === "outage_dps" ||
        statusStr.startsWith("degraded_"))
          ? statusStr
          : "unknown";
    } catch {
      dpsReportStatus = "unknown";
    }

    const wasDown = prev === "offline" || prev === "outage_dps" || prev === "unknown";
    const nowUp = dpsReportStatus === "online";
    if (wasDown && nowUp) {
      if (Date.now() - lastRecoveryAt < RECOVERY_COOLDOWN_MS) return;
      lastRecoveryAt = Date.now();
      const jitter = Math.floor(Math.random() * 15000);
      setTimeout(() => {
        invoke("sweep_dps_processing").catch((e) =>
          console.error("dps.report recovery sweep failed:", e)
        );
      }, jitter);
    }
  }

  async function checkBackupDpsStatus() {
    try {
      const statusStr = (await invoke("check_backup_dps_status")) as string;
      bDpsReportStatus =
        statusStr === "online" ||
        statusStr === "offline" ||
        statusStr.startsWith("degraded_")
          ? statusStr
          : "unknown";
    } catch {
      bDpsReportStatus = "unknown";
    }
  }

  async function checkWingmanStatus() {
    const prev = wingmanStatus;
    try {
          const statusStr = await invoke("check_wingman_status") as string;
          wingmanStatus =
            statusStr === "online"
              ? "online"
              : statusStr.startsWith("degraded_")
                ? "degraded"
                : "offline";
        } catch {
          wingmanStatus = "offline";
        }
    // Recovery detected: sweep failed logs into the retry queue (jittered).
    // Fire on offline→online AND unknown→online: the latter covers app startup
    // (status begins "unknown"), where pre-existing failed logs would otherwise
    // never auto-retry because there was no live offline→online transition.
    if ((prev === "offline" || prev === "unknown") && wingmanStatus === "online") {
      if (Date.now() - lastRecoveryAt >= RECOVERY_COOLDOWN_MS) {
        lastRecoveryAt = Date.now();
        enqueueAllFailedOnRecovery();
      }
    } else if (wingmanStatus === "online") {
      // Woke already-online: if a queue was paused, resume draining.
      processWingmanQueue();
    }
  }

  function openReplayModal(url: string | undefined) {
    if (!url) return;
    activeReplayUrl = url;
    zoomLevel = 1.0;
    isFullscreen = false;
    isIframeLoading = true;
  }

  function closeReplayModal() {
    activeReplayUrl = null;
  }

  async function persistConfig(includeFolders = false) {
    try {
      await invoke("save_config", {
        newConfig: {
          logs_directory,
          dps_report_token,
          discord_webhook,
          discord_webhooks: $state.snapshot(discord_webhooks),
          auto_upload,
          autostart,
          sound_notifications,
          upload_sound_id: sound_id,
          upload_sound_volume: sound_volume,
          upload_custom_sound_path: custom_sound_path,
          desktop_notifications,
          wingman_enabled,
          wingman_account: wingman_accounts.length ? wingman_accounts[0] : wingman_account,
          wingman_accounts: $state.snapshot(wingman_accounts),
          use_backup_dps,
          max_concurrent_uploads,
          watch_stability_delay_ms,
          watch_poll_interval_ms,
          max_upload_retries,
          min_log_seconds,
          log_cache_max_files,
          stats_cache_max_logs,
          html_cache_max_files,
          reduce_motion,
          hide_on_startup,
          wvw_enabled,
          sessions,
          accent,
          app_font,
          app_sidebar_open: sidebarOpen,
          gw2_accounts: $state.snapshot(gw2_accounts),
        },
        includeFolders,
      });
    } catch (err) {
      console.error("Failed to save config:", err);
    }
  }

  async function openExternalUrl(url: string) {
    try {
      const { openUrl } = await import("@tauri-apps/plugin-opener");
      await openUrl(url);
    } catch (err) {
      console.error("Failed to open URL via plugin-opener:", err);
      window.open(url, "_blank");
    }
  }

  // ─── Phase 2B: webhook ping test + audit log ──────────────────────────────
  let webhookLogOpen = $state(false);
  let webhookLogRows = $state<any[]>([]);
  let webhookLogLoading = $state(false);

  function whUrlValid(url: string | null | undefined): boolean {
    return /^https:\/\/discord\.com\/api\/webhooks\/.+/.test((url ?? "").trim());
  }

  // ─── Tier D: structured role pings ──────────────────────────────────────────
  // Transient per-webhook draft for the "add role" row (label + raw id typed).
  let whRoleDraft = $state<Record<string, { label: string; raw: string }>>({});
  // Roles currently in inline-edit mode, keyed by `${wh.id}:${index}`.
  let whRoleEdit = $state<Record<string, { label: string; raw: string }>>({});

  // Normalize a user-typed ping into a Discord token:
  //  - @everyone / @here  -> verbatim
  //  - <@&id> / <@id>     -> verbatim (already correct)
  //  - 123 or "name 123"  -> <@&123>  (numeric id, optional leading name)
  //  - anything else      -> kept as-is (raw text)
  function wrapToken(raw: string): string {
    const t = (raw ?? "").trim();
    if (!t) return "";
    if (t === "@everyone" || t === "@here") return t;
    if (/^<@&?\d+>$/.test(t)) return t;
    const m = t.match(/(\d+)\s*$/);
    if (m) return `<@&${m[1]}>`;
    return t;
  }

  function insertMention(wh: any, token: string) {
    if (!Array.isArray(wh.mention_roles)) wh.mention_roles = [];
    if (!wh.mention_roles.some((r: any) => r.token === token)) {
      wh.mention_roles.push({ label: token, token });
    }
    discord_webhooks = [...discord_webhooks];
  }

  /**
 * Add a role ping from the draft inputs.
 * Closes the form after adding. Validates raw token before saving.
 */
function addRole(wh: any) {
    const draft = whRoleDraft[wh.id] ?? { label: "", raw: "" };
    const token = wrapToken(draft.raw);
    if (!token) return;
    if (!Array.isArray(wh.mention_roles)) wh.mention_roles = [];
    if (!wh.mention_roles.some((r: any) => r.token === token)) {
      wh.mention_roles.push({ label: draft.label.trim() || "Ping", token });
    }
    wh._roleFormOpen = false;
    whRoleDraft = { ...whRoleDraft, [wh.id]: { label: "", raw: "" } };
    discord_webhooks = [...discord_webhooks];
  }

  /** Save inline-edited role ping. Validates raw token before saving. */
function saveRoleEdit(wh: any, idx: number) {
    const key = `${wh.id}:${idx}`;
    const draft = whRoleEdit[key];
    if (!draft) return;
    const token = wrapToken(draft.raw);
    if (!token) return;
    if (Array.isArray(wh.mention_roles) && wh.mention_roles[idx]) {
      wh.mention_roles[idx] = { label: draft.label.trim() || "Ping", token };
    }
    whRoleEdit = { ...whRoleEdit };
    delete whRoleEdit[key];
    whRoleEdit = { ...whRoleEdit };
    discord_webhooks = [...discord_webhooks];
  }

  function duplicateRole(wh: any, idx: number) {
    if (!Array.isArray(wh.mention_roles) || !wh.mention_roles[idx]) return;
    const src = wh.mention_roles[idx];
    wh.mention_roles.splice(idx + 1, 0, { label: src.label, token: src.token });
    discord_webhooks = [...discord_webhooks];
  }

  /** Remove a role ping by index. */
function deleteRole(wh: any, idx: number) {
    if (Array.isArray(wh.mention_roles)) wh.mention_roles.splice(idx, 1);
    discord_webhooks = [...discord_webhooks];
  }

  function duplicateWebhook(wh: any, idx: number) {
    const clone = {
      id: `wh_${Date.now()}_${Math.random().toString(36).slice(2, 7)}`,
      label: ((wh.label ?? "").trim() || "Webhook") + " (copy)",
      url: wh.url ?? "",
      enabled: true,
      mention_roles: Array.isArray(wh.mention_roles) ? wh.mention_roles.map((r: any) => ({ label: r.label, token: r.token })) : [],
      thread_id: null,
      filters: JSON.parse(JSON.stringify(wh.filters ?? { kinds: [], outcomes: [], only_cm: null, only_lcm: null, bosses: [] })),
      _collapsed: false,
    };
    const next = [...discord_webhooks];
    next.splice(idx + 1, 0, clone);
    discord_webhooks = next;
  }

  /** Extract just the filename from a full file path (Windows + Unix separators). */
  function basename(filePath: string): string {
    if (!filePath) return "";
    const parts = filePath.split(/[\/\\]+/);
    return parts[parts.length - 1];
  }

  // ════════════════════════════════════════════════════════════════════════════════
  // WEBHOOK FUNCTIONS — role management, testing, mention handling
  // ════════════════════════════════════════════════════════════════════════════════

/**
 * Test a webhook by sending a sample embed.
 * Builds mention string from mention_roles, appends thread_id to URL.
 * Result shown inline next to the Test button.
 */
async function testWebhook(wh: any) {
    if (!wh.url || !wh.url.trim()) {
      whTest = { ...whTest, [wh.id]: { status: "err", msg: "Webhook URL is empty" } };
      showToast("Webhook URL is empty — enter a URL first.", "default");
      return;
    }
    whTest = { ...whTest, [wh.id]: { status: "testing", msg: "" } };
    try {
      const res = await invoke("test_webhook", {
        webhook: {
          id: wh.id,
          label: wh.label ?? "",
          url: wh.url,
          enabled: wh.enabled ?? true,
          filters: wh.filters ?? { kinds: [], outcomes: [], only_cm: null, only_lcm: null, bosses: [] },
          mention_roles: Array.isArray(wh.mention_roles) ? wh.mention_roles : [],
          thread_id: typeof wh.thread_id === "string" ? wh.thread_id : null,
        },
      });
      whTest = { ...whTest, [wh.id]: { status: "ok", msg: String(res) } };
      showToast(String(res), "success");
    } catch (err) {
      const msg = (err as unknown as { message?: string })?.message ?? String(err);
      whTest = { ...whTest, [wh.id]: { status: "err", msg } };
      showToast("Test failed: " + msg);
    }
  }

  async function openWebhookLog() {
    webhookLogOpen = true;
    webhookLogLoading = true;
    webhookLogRows = [];
    try {
      const rows = await invoke("read_webhook_log", { limit: 200 }) as any[];
      webhookLogRows = Array.isArray(rows) ? rows : [];
    } catch (err) {
      const msg = (err as unknown as { message?: string })?.message ?? String(err);
      showToast("Could not read webhook log: " + msg);
    } finally {
      webhookLogLoading = false;
    }
  }

  let resendingWebhooks = $state(false);
  async function resendFailedWebhooks() {
    if (resendingWebhooks) return;
    resendingWebhooks = true;
    try {
      const summary = await invoke("resend_failed_webhooks") as string;
      showToast(summary, "default");
      // Refresh the log so the user sees the resent rows immediately.
      if (webhookLogOpen) await openWebhookLog();
    } catch (err) {
      const msg = (err as unknown as { message?: string })?.message ?? String(err);
      showToast("Resend failed: " + msg, "default");
    } finally {
      resendingWebhooks = false;
    }
  }

  // Create a subfolder. Returns false (without creating) when the name is empty
  // or the folder already has a subfolder with that name.
  function createSubFolder(sessionId: string, name: string, color: string, highlight = true): boolean {
    const trimmed = name.trim();
    if (!trimmed) return false;
    const session = sessions.find(s => s.id === sessionId);
    if (!session) return false;
    if (!session.subfolders) session.subfolders = [];
    if (session.subfolders.some(sf => sf.name.toLowerCase() === trimmed.toLowerCase())) return false;
    const newSub = {
      id: crypto.randomUUID(),
      name: trimmed.substring(0, 60),
      color,
      logs: []
    };
    session.subfolders = [...session.subfolders, newSub];
    sessions = [...sessions];
    persistConfig(true);
    if (highlight) {
      creatingSubFolderId = newSub.id;
      setTimeout(() => { if (creatingSubFolderId === newSub.id) creatingSubFolderId = null; }, 900);
    }
    newSubFolderName = "";
    isCreatingSubFolder = false;
    return true;
  }

  function deleteSubFolder(sessionId: string, subFolderId: string) {
    const session = sessions.find(s => s.id === sessionId);
    if (session && session.subfolders) {
      const sub = session.subfolders.find(sf => sf.id === subFolderId);
      if (sub) {
        for (const log of sub.logs) {
          if (!session.logs.some(l => l.file_path === log.file_path)) {
            session.logs = [...session.logs, log];
          }
        }
        session.subfolders = session.subfolders.filter(sf => sf.id !== subFolderId);
        sessions = [...sessions];
        persistConfig(true);
      }
    }
  }

  function renameSubFolder(sessionId: string, subFolderId: string, name: string) {
    const session = sessions.find(s => s.id === sessionId);
    if (session?.subfolders) {
      const sf = session.subfolders.find(s => s.id === subFolderId);
      if (sf && name.trim()) {
        sf.name = name.trim().substring(0, 60);
        sessions = [...sessions];
        persistConfig(true);
      }
    }
    renamingSubFolderId = null;
    renameSubFolderValue = "";
  }

  function recolorSubFolder(sessionId: string, subFolderId: string, color: string) {
    const session = sessions.find(s => s.id === sessionId);
    if (session?.subfolders) {
      const sf = session.subfolders.find(s => s.id === subFolderId);
      if (sf) {
        sf.color = color;
        sessions = [...sessions];
        persistConfig(true);
      }
    }
    recoloringSubFolderId = null;
  }

  function getLogSession(filePath: string): SavedSession | null {
    return sessions.find((s) =>
      s.logs.some((l) => l.file_path === filePath) ||
      (s.subfolders ?? []).some((sf) => sf.logs.some((l) => l.file_path === filePath))
    ) ?? null;
  }

  function moveLogToSubFolder(sessionId: string, filePath: string, targetSubFolderId: string | null) {
    const session = sessions.find(s => s.id === sessionId);
    if (!session) return;
    
    // Find the log object
    let logObj: UploadRecord | undefined;
    
    // Check main parent folder
    const mainIndex = session.logs.findIndex(l => l.file_path === filePath);
    if (mainIndex !== -1) {
      logObj = session.logs[mainIndex];
      if (targetSubFolderId) {
        session.logs.splice(mainIndex, 1);
      }
    } else if (session.subfolders) {
      // Check other subfolders
      for (const sf of session.subfolders) {
        const subIndex = sf.logs.findIndex(l => l.file_path === filePath);
        if (subIndex !== -1) {
          logObj = sf.logs[subIndex];
          if (sf.id !== targetSubFolderId) {
            sf.logs.splice(subIndex, 1);
          }
          break;
        }
      }
    }
    
    if (logObj) {
      if (targetSubFolderId && session.subfolders) {
        const targetSf = session.subfolders.find(sf => sf.id === targetSubFolderId);
        if (targetSf) {
          if (!targetSf.logs.some(l => l.file_path === filePath)) {
            targetSf.logs = [...targetSf.logs, logObj];
          }
        }
      } else {
        // Move back to parent folder root
        if (!session.logs.some(l => l.file_path === filePath)) {
          session.logs = [...session.logs, logObj];
        }
      }
      sessions = [...sessions];
      persistConfig(true);
    }
  }

  async function loadConfig(silentHydrate = false) {
    try {
      const config: any = await invoke("get_config");
      logs_directory = config.logs_directory;
      dps_report_token = config.dps_report_token;
      discord_webhook = config.discord_webhook ?? "";
      discord_webhooks = (config.discord_webhooks ?? []).map((w: any) => ({
        id: w.id || `wh_${Math.random().toString(36).slice(2)}`,
        label: w.label ?? "",
        url: w.url ?? "",
        enabled: w.enabled ?? true,
        filters: {
          kinds: Array.isArray(w.filters?.kinds) ? w.filters.kinds : [],
          outcomes: Array.isArray(w.filters?.outcomes) ? w.filters.outcomes : [],
          only_cm: typeof w.filters?.only_cm === "boolean" ? w.filters.only_cm : null,
          only_lcm: typeof w.filters?.only_lcm === "boolean" ? w.filters.only_lcm : null,
          bosses: Array.isArray(w.filters?.bosses) ? w.filters.bosses : [],
        },
        mention: null,
        mention_roles: Array.isArray(w.mention_roles) ? w.mention_roles : (typeof w.mention === "string" && w.mention.trim() ? [{ label: "Mention", token: w.mention.trim() }] : []),
        thread_id: typeof w.thread_id === "string" ? w.thread_id : null,
        _collapsed: true,
        _showFilters: false,
        _showAdvanced: false,
        _roleFormOpen: false,
        }));
      auto_upload = config.auto_upload;
      autostart = config.autostart;
      sound_notifications = config.sound_notifications ?? true;
            sound_id = normalize_sound_id(config.upload_sound_id);
            sound_volume = Number.isFinite(Number(config.upload_sound_volume))
              ? Math.max(0, Math.min(100, Math.round(Number(config.upload_sound_volume))))
              : 70;
            custom_sound_path = normalize_custom_path(config.upload_custom_sound_path);
            desktop_notifications = config.desktop_notifications ?? true;
      wingman_enabled = config.wingman_enabled ?? false;
      if (!wingman_enabled) { wingmanQueue = []; wingmanQueueRunning = false; wingmanDrawerOpen = false; }
      wingman_account = config.wingman_account ?? "";
      wingman_accounts = config.wingman_accounts ?? [];
      if (wingman_accounts.length === 0 && wingman_account) {
        wingman_accounts = [wingman_account];
      }
      wingmanAccountsText = wingman_accounts.join("\n");
      wvw_enabled = config.wvw_enabled ?? false;
      use_backup_dps = config.use_backup_dps ?? true;
      max_concurrent_uploads = config.max_concurrent_uploads ?? 2;
      watch_stability_delay_ms = config.watch_stability_delay_ms ?? 500;
      watch_poll_interval_ms = config.watch_poll_interval_ms ?? 5000;
      max_upload_retries = config.max_upload_retries ?? 3;
      min_log_seconds = config.min_log_seconds ?? 0;
      log_cache_max_files = config.log_cache_max_files ?? 50;
      stats_cache_max_logs = config.stats_cache_max_logs ?? 50;
      html_cache_max_files = config.html_cache_max_files ?? 50;
      reduce_motion = config.reduce_motion ?? false;
      hide_on_startup = config.hide_on_startup ?? false;
      compact_mode = config.compact_mode ?? false;
      applyCompactMode(compact_mode);
      accent = config.accent || "var(--accent)";
      applyAccent(accent);
      app_font = APP_FONTS.some((f) => f.id === config.app_font) ? (config.app_font as string) : DEFAULT_FONT_ID;
      ensureGoogleFontsLink();
      applyFont(app_font);
      sidebarOpen = config.app_sidebar_open ?? true;
      sessions = (config.sessions ?? []).map((s: any) => ({
              ...s,
              subfolders: s.subfolders ?? []
            }));

      gw2_accounts = config.gw2_accounts ?? [];
      if (silentHydrate) {
        // Hydration writes many settings that are already on disk, so swallow
        // the autosave run that configLoaded triggers instead of marking the
        // settings dirty and rewriting the config on every launch.
        suppressDirty = true;
        suppressDirtyToast = true;
      }
      configLoaded = true;
      refreshCacheSize();
      // Daily rolling backup of history.db (keeps last 7).
            invoke("auto_backup_if_stale", { days: 1, keep: 7, force: false })
              .then((res: any) => { if (res && res[0]) showToast(`Database backed up: ${res[1]}`, "success"); })
              .catch((e) => console.error("[mount] auto backup failed:", e));
    } catch (e) {
      console.error("Failed to load config:", e);
      // Don't set configLoaded = true on failure, otherwise autosave will
      // overwrite the config with empty default values
      configLoaded = false;
      // Show error to user
      saveMessage = "Failed to load settings: " + (e instanceof Error ? e.message : String(e));
    }
  }

  // Autosave ALL settings on any change (Behavior, Appearance, Upload/Network,
  // Data portability toggles). Debounced so typing a numeric field fires one write,
  // not one per keystroke. Guarded by configLoaded so we don't rewrite disk with
  // startup defaults before loadConfig() has hydrated state. This is the silent
  // autosave; the explicit Save button (saveConfig) still works and writes the same
  // payload synchronously for an immediate confirmation.
  let lastWebhooksHash = '';

  $effect(() => {
    // touch every persisted setting so the effect re-runs on any change.
    logs_directory; dps_report_token; discord_webhook;
    auto_upload; autostart; sound_notifications; sound_id; sound_volume;
    custom_sound_path; desktop_notifications;
    wingman_enabled; wingman_account; use_backup_dps; max_concurrent_uploads;
    watch_stability_delay_ms; watch_poll_interval_ms; max_upload_retries; min_log_seconds;
    reduce_motion; hide_on_startup; wvw_enabled; accent; compact_mode;
    // Sessions/folders and the font are excluded from the autosave watcher:
    // folder operations call persistConfig(true), settings autosave uses
    // persistConfig(false), and the font persists directly. Watching them here
    // would fire the autosave effect/toast for changes that are already saved.
    JSON.stringify(gw2_accounts);
    JSON.stringify(discord_webhooks);
    if (!configLoaded) return;
    if (isSaving) return;
    if (suppressDirty) { suppressDirty = false; suppressDirtyToast = false; return; }

    if (configSaveTimer) clearTimeout(configSaveTimer);
    if (!suppressDirtyToast) settingsDirty = true;
    suppressDirtyToast = false;
    configSaveTimer = setTimeout(() => { persistConfig(); }, 400);
  });

  async function saveConfig() {
    suppressDirty = true;
    isSaving = true;
    saveMessage = "";
    try {
      await invoke("save_config", {
        newConfig: {
          logs_directory,
          dps_report_token,
          discord_webhook,
          discord_webhooks: $state.snapshot(discord_webhooks),
          auto_upload,
          autostart,
          sound_notifications,
          upload_sound_id: sound_id,
          upload_sound_volume: sound_volume,
          upload_custom_sound_path: custom_sound_path,
          desktop_notifications,
          sessions: $state.snapshot(sessions),
          wingman_enabled,
          wingman_account: wingman_accounts.length ? wingman_accounts[0] : wingman_account,
          wingman_accounts: $state.snapshot(wingman_accounts),
          wvw_enabled,
          max_concurrent_uploads,
          watch_stability_delay_ms,
          watch_poll_interval_ms,
          max_upload_retries,
          min_log_seconds,
          log_cache_max_files,
          stats_cache_max_logs,
          html_cache_max_files,
          reduce_motion,
          hide_on_startup,
          accent,
          compact_mode,
          use_backup_dps,
          app_font,
          app_sidebar_open: sidebarOpen,
          gw2_accounts: $state.snapshot(gw2_accounts),
        },
        includeFolders: false,
      });
      saveMessage = "Settings saved and watcher updated!";
      settingsDirty = false;
      setTimeout(() => { saveMessage = ""; }, 3000);
    } catch (e: any) {
      saveMessage = `Error: ${e}`;
    } finally {
      isSaving = false;
    }
  }

  function applyReduceMotion(on: boolean) {
    if (typeof document === "undefined") return;
    document.documentElement.classList.toggle("reduce-motion", !!on);
  }

  function applyCompactMode(on: boolean) {
    if (typeof document === "undefined") return;
    document.documentElement.classList.toggle("mode-compact", !!on);
    void document.documentElement.offsetHeight;
  }

  function applyFont(fontName: string) {
    if (typeof document === "undefined") return;
    document.documentElement.style.setProperty("--font", fontStack(fontName));
  }

  function formatSize(bytes: number): string {
    if (bytes < 1000) return `${bytes} Bytes`;
    const units = ["KB", "MB", "GB", "TB"];
    let value = bytes / 1000;
    let unit = 0;
    while (value >= 1000 && unit < units.length - 1) {
      value /= 1000;
      unit += 1;
    }
    return `${value.toFixed(1)} ${units[unit]}`;
  }

  async function refreshCacheSize() {
    try {
      const res = await invoke("get_stats_cache_size") as [number, number];
      if (Array.isArray(res)) {
        statsCacheSize = res[0] ?? 0;
        statsCacheCount = res[1] ?? 0;
      }
    } catch (e) {
      console.error("Failed to query stats cache size:", e);
    }
    try {
      const res = await invoke("get_history_cache_size") as [number, number];
      if (Array.isArray(res)) {
        historyCacheSize = res[0] ?? 0;
        historyCacheCount = res[1] ?? 0;
      }
    } catch (e) {
      console.error("Failed to query history cache size:", e);
    }
    try {
      const res = await invoke("get_history_db_stats") as [number, number, number];
      if (Array.isArray(res)) {
        historyDbBytes = res[0] ?? 0;
        historyDbReclaimable = res[1] ?? 0;
      }
    } catch (e) {
      console.error("Failed to query history db stats:", e);
    }
    try {
      const res = await invoke("get_ei_html_cache_info") as [number, number];
      if (Array.isArray(res)) {
        htmlCacheSize = res[0] ?? 0;
        htmlCacheCount = res[1] ?? 0;
      }
    } catch (e) {
      console.error("Failed to query EI HTML cache size:", e);
    }
  }

  async function refreshModeBackfillStatus() {
    try {
      modeBackfillStatus = await invoke<ModeBackfillResult>("get_mode_backfill_status");
    } catch (e) {
      console.error("Failed to query mode backfill status:", e);
    }
  }

  function beginModeBackfill(kind: "dry" | "apply") {
      modeBackfillBusy = kind;
      modeBackfillProgress = null;
      modeBackfillStartedAt = Date.now();
      modeBackfillStuck = false;
      modeBackfillResetArmed = false;
      if (modeBackfillStuckTimer) clearTimeout(modeBackfillStuckTimer);
      modeBackfillStuckTimer = setTimeout(() => {
        if (modeBackfillBusy === kind && !modeBackfillProgress) {
          modeBackfillStuck = true;
        }
      }, 8000);
    }

    function endModeBackfillWatch() {
      if (modeBackfillStuckTimer) {
        clearTimeout(modeBackfillStuckTimer);
        modeBackfillStuckTimer = null;
      }
      modeBackfillStuck = false;
      modeBackfillResetArmed = false;
    }

    async function resetModeBackfill() {
      if (!modeBackfillResetArmed) {
        modeBackfillResetArmed = true;
        showToast("Click again to reset the stuck backfill lock.");
        return;
      }
      modeBackfillResetArmed = false;
            try {
              await invoke("reset_mode_backfill_guard");
              modeBackfillBusy = "";
              modeBackfillProgress = null;
              modeBackfillDryRun = null;
              modeBackfillBackupPath = null;
              modeBackfillBackupError = "";
              modeBackfillBackendStuck = false;
              await refreshModeBackfillStatus();
              showToast("Stuck backfill state reset. Run a dry run again.", "success");
            } catch (e) {
              showToast(`Reset failed: ${e}`);
            }
    }

    async function runModeBackfillDryRun() {
      if (modeBackfillBusy !== "") return;
      beginModeBackfill("dry");
      modeBackfillDryRun = null;
      modeBackfillBackupPath = null;
      modeBackfillBackupError = "";
      try {
        modeBackfillDryRun = await invoke<ModeBackfillResult>("backfill_mode_history", {
          args: {
            allowEi: false,
            dryRun: true,
            force: false,
          },
        });
        await refreshModeBackfillStatus();
      } catch (e) {
              const message = String(e);
              if (message.includes("already running")) {
                modeBackfillBackendStuck = true;
                showToast(
                  "A previous backfill is still marked active. Use Reset stuck state, then run a dry run again.",
                  "default",
                );
              } else {
                showToast(`Dry run failed: ${e}`);
              }
            } finally {
        endModeBackfillWatch();
        modeBackfillBusy = "";
      }
    }

  function openModeBackfillConfirm() {
    if (!modeBackfillDryRun || modeBackfillDryRun.fixed === 0) {
      showToast("Run a dry run first, or there are no changes to apply.");
      return;
    }
    modeBackfillBackupPath = null;
    modeBackfillBackupError = "";
    showModeBackfillConfirm = true;
  }

  async function backupForModeBackfill() {
    try {
      modeBackfillBackupPath = await invoke<string>("backup_history_db");
      modeBackfillBackupError = "";
      showToast("Backup saved. You can apply the changes.", "success");
    } catch (e) {
      modeBackfillBackupError = String(e);
      showToast(`Backup failed: ${e}`);
    }
  }

  async function startModeBackfillApply() {
      if (!modeBackfillDryRun || !modeBackfillBackupPath) return;
      showModeBackfillConfirm = false;
      beginModeBackfill("apply");
      try {
        const res = await invoke<ModeBackfillResult>("backfill_mode_history", {
          args: {
            allowEi: false,
            dryRun: false,
            force: true,
          },
        });
        modeBackfillDryRun = null;
        if (res.canceled) {
          showToast(
            `Stopped after ${res.processed} records; ${res.fixed} updated. ${res.remaining_ei} EI record(s) remain.`,
            "default",
          );
        } else {
          showToast(
            `Safe pass complete: ${res.fixed} record(s) updated. ${res.remaining_ei} EI record(s) need the optional EI pass.`,
            "success",
          );
        }
        await refreshModeBackfillStatus();
      } catch (e) {
              const message = String(e);
              if (message.includes("already running")) {
                modeBackfillBackendStuck = true;
                showToast(
                  "A previous backfill is still marked active. Use Reset stuck state, then run a dry run again.",
                  "default",
                );
              } else {
                showToast(`Apply failed: ${e}`);
              }
            } finally {
        endModeBackfillWatch();
        modeBackfillBusy = "";
      }
    }

  async function cancelModeBackfill() {
    try {
      await invoke("cancel_mode_backfill");
      modeBackfillBusy = "canceling";
    } catch (e) {
      showToast(`Could not cancel: ${e}`);
    }
  }

  function openClearCacheModal() {
    if (statsCacheCount > 0) {
      showClearCacheModal = true;
    }
  }

  async function confirmPurgeStatsCache() {
    showClearCacheModal = false;
    try {
      await invoke("clear_stats_cache");
      await refreshCacheSize();
      showToast("Stats cache cleared successfully!", "success");
    } catch (e) {
      showToast(`Failed to clear cache: ${e}`);
    }
  }

  function openClearHistoryModal() {
      if (historyCacheCount > 0) {
        clearHistoryError = null;
        showClearHistoryModal = true;
      }
    }

    async function confirmPurgeHistoryCache() {
      clearHistoryError = null;
      let backupPath: string;
      try {
        backupPath = await invoke<string>("backup_history_db");
      } catch (e) {
        clearHistoryError = `Backup failed — history was not cleared: ${e}`;
        return;
      }

      showClearHistoryModal = false;
      try {
        await invoke("clear_history_cache");
        await loadFullHistory();
        await refreshCacheSize();
        showToast(`History cleared. Backup saved: ${backupPath}`, "success");
      } catch (e) {
        showToast(`History purge failed after backup: ${e}. Backup: ${backupPath}`, "default");
      }
    }

  function openClearHtmlCacheModal() {
    if (htmlCacheCount > 0) {
      showClearHtmlCacheModal = true;
    }
  }

  async function confirmPurgeHtmlCache() {
    showClearHtmlCacheModal = false;
    try {
      const count = await invoke("clear_ei_html_cache") as number;
      await refreshCacheSize();
      showToast(`EI HTML report cache cleared (${count} files removed)!`, "success");
    } catch (e) {
      showToast(`Failed to clear HTML cache: ${e}`);
    }
  }

  async function openEiHtmlReport(log: UploadRecord) {
    if (!log.file_path) return;
    eiReportParsing = log.file_path;
    try {
      await invoke("open_ei_html_report", { filePath: log.file_path });
      showToast("EI HTML report opened in browser.", "success");
    } catch (e) {
      showToast(`Failed to generate EI report: ${e}`);
    } finally {
      eiReportParsing = null;
    }
  }

  // Sets the UI accent by deriving --accent (base) + --accent-h (hover/darker).
  // Dragging the color picker fires `input` continuously; repainting the WHOLE
  // app on every frame is what made the picker lag. So we scope the live preview
  // to just one element (the Settings panel) during the drag, then commit to
  // :root once on release. `writeAccent(scope)` is the coalesced writer.
  let accentRaf: number | null = null;
  let accentPending: string | null = null;
  let accentScope: HTMLElement | null = null;
  function writeAccent(scope: HTMLElement | null) {
    const base = accentPending!;
    const target = scope ?? document.documentElement;
    target.style.setProperty("--accent", base);
    target.style.setProperty("--accent-h", darken(base, 0.12));
  }
  function applyAccent(hex: string, scope?: HTMLElement | null) {
    if (typeof document === "undefined") return;
    accentPending = hex.startsWith("#") ? hex : `#${hex}`;
    accentScope = scope ?? null;
    if (accentRaf !== null) return;
    accentRaf = requestAnimationFrame(() => {
      accentRaf = null;
      writeAccent(accentScope);
    });
  }

  // ─── Accent Picker Modal ─────────────────────────────────────────────
  // A custom modal replaces the janky native <input type="color">. During a
  // drag only a tiny in-modal preview chip repaints, so the app never lags.
  let accentPickerOpen = $state(false);
  let pickerDraft = $state("#6366f1"); // working color inside the modal

  function openAccentPicker() {
    pickerDraft = accent.startsWith("#") ? accent : "#6366f1";
    accentPickerOpen = true;
  }
  function closeAccentPicker() {
    accentPickerOpen = false;
  }
  function applyAccentFromPicker() {
    accent = pickerDraft;
    applyAccent(pickerDraft); // commit to :root once
    accentPickerOpen = false;
  }
  function pickPreset(c: string) {
    pickerDraft = c;
  }

  // HSL <-> HEX helpers for the custom hue/SV picker.
  function hexToHsl(hex: string): { h: number; s: number; l: number } {
    const h = hex.replace("#", "");
    const r = parseInt(h.slice(0, 2), 16) / 255;
    const g = parseInt(h.slice(2, 4), 16) / 255;
    const b = parseInt(h.slice(4, 6), 16) / 255;
    const max = Math.max(r, g, b), min = Math.min(r, g, b);
    let hue = 0, sat = 0; const light = (max + min) / 2;
    const d = max - min;
    if (d !== 0) {
      sat = light > 0.5 ? d / (2 - max - min) : d / (max + min);
      if (max === r) hue = ((g - b) / d + (g < b ? 6 : 0)) * 60;
      else if (max === g) hue = ((b - r) / d + 2) * 60;
      else hue = ((r - g) / d + 4) * 60;
    }
    return { h: hue, s: sat * 100, l: light * 100 };
  }
  function hslToHex(h: number, s: number, l: number): string {
    s /= 100; l /= 100;
    const k = (n: number) => (n + h / 30) % 12;
    const a = s * Math.min(l, 1 - l);
    const f = (n: number) => {
      const c = l - a * Math.max(-1, Math.min(k(n) - 3, Math.min(9 - k(n), 1)));
      return Math.round(255 * c).toString(16).padStart(2, "0");
    };
    return `#${f(0)}${f(8)}${f(4)}`;
  }
  let pickerHue = $derived(hexToHsl(pickerDraft).h);
  let pickerSat = $derived(hexToHsl(pickerDraft).s);
  let pickerLight = $derived(hexToHsl(pickerDraft).l);
  function setHue(e: Event) {
    const v = (e.currentTarget as HTMLInputElement).valueAsNumber;
    pickerDraft = hslToHex(v, pickerSat, pickerLight);
  }

  // Lighten/darken a hex color by amt (positive = darker). Returns #rrggbb.
  function darken(hex: string, amt: number): string {
    const h = hex.replace("#", "");
    if (h.length !== 6) return hex;
    const num = parseInt(h, 16);
    const r = Math.max(0, Math.min(255, Math.round(((num >> 16) & 255) * (1 - amt))));
    const g = Math.max(0, Math.min(255, Math.round(((num >> 8) & 255) * (1 - amt))));
    const b = Math.max(0, Math.min(255, Math.round((num & 255) * (1 - amt))));
    return `#${((1 << 24) + (r << 16) + (g << 8) + b).toString(16).slice(1)}`;
  }

  async function handleManualUpload(sessionId?: string, subFolderId?: string | null) {
    manualUploadError = "";
    manualUploadSuccess = "";
    if (!manualFilePath.trim()) {
      manualUploadError = "Please enter a valid file path.";
      return;
    }
    const path = manualFilePath.trim();
    if (sessionId) {
      pendingManualTargets[path] = { sessionId, subFolderId: subFolderId ?? null };
    }
    try {
      await invoke("trigger_manual_upload", { filePath: path });
      manualUploadSuccess = "File queued for upload!";
      manualFilePath = "";
    } catch (err) {
      manualUploadError = "Failed to upload: " + err;
    }
  }

</script>

{#snippet logHeaderLeft(log: any)}
<div class="log-header-left">
  {#if log.status === "Failed"}
    <div class="failed-icon-container" style="display: flex; align-items: center; justify-content: center; width: 36px; height: 36px; background: rgba(239, 68, 68, 0.12); border: 1px solid rgba(239, 68, 68, 0.25); border-radius: 6px; font-size: 15px; color: #f87171; flex-shrink: 0; font-family: sans-serif; font-weight: bold;">⚠</div>
    <div class="boss-details" style="min-width: 0;">
      <div class="boss-title-row" style="display: flex; align-items: center; gap: 8px;">
        <span class="boss-name" style="color: #f87171; max-width: 320px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">Upload Failed: {log.file_name}</span>
        <span class="badge badge-error" style="background: rgba(239,68,68,0.15); color: #fca5a5; border: 1px solid rgba(239,68,68,0.3); font-size: 9px; padding: 2px 6px;">Error</span>
      </div>
      <div class="log-meta">
        <span class="meta-item">🕒 {log.timestamp}</span>
      </div>
    </div>
  {:else}
    <div class="boss-icon-container">
      {#if isReadingLog(log)}
        <div class="upload-icon-placeholder">
          <i class="fa-solid fa-cloud-arrow-up"></i>
        </div>
      {:else}
        <img src={resolveBossIconSrc(log)} alt="" class="boss-icon-img" onerror={(e) => { const el = e.currentTarget as HTMLImageElement; // Cascade: local -> external fallback -> unknown. Never loop.
          if (!el.src.endsWith('/bosses/unknown.png')) {
            if (log.boss_icon && el.src !== iconForExternal(log.boss_icon)) { el.src = iconForExternal(log.boss_icon); }
            else { el.src = '/bosses/unknown.png'; }
          }
        }} />
      {/if}
    </div>
    <div class="boss-details" style="min-width: 0;">
      <div class="boss-title-row">
        <span class="boss-name" role={log.boss_name ? "button" : undefined} style="cursor: {log.boss_name ? 'pointer' : 'default'};" title={log.boss_name ? "Filter to this boss" : ""} onclick={(e) => { e.stopPropagation(); if (log.boss_name) setBossFilter(log); }} onkeydown={(e) => { if ((e.key === "Enter" || e.key === " ") && log.boss_name) { e.preventDefault(); e.stopPropagation(); setBossFilter(log); } }}>{log.boss_name ? getModeBossDisplayName(log.boss_name, log) : (log.file_name ?? "")}</span>
        {#if log.status === "Processing"}
          <span class="status-pill sp-processing">⏳ Processing…</span>
        {:else if clean(log.boss_name).includes("golem")}
          <span class="cm-badge training-badge">Training</span>
        {:else if log.is_quick_play}
          <span class="cm-badge quickplay-badge">Quick Play</span>
        {:else if showLegendaryCm(log)}
          <span class="cm-badge lcm-badge">Legendary CM</span>
        {:else if showChallengeMode(log)}
          <span class="cm-badge">Challenge Mode</span>
        {:else if isStoryBoss(log.boss_name, log)}
          <span class="cm-badge story-badge">Personal Story</span>
        {:else if log.is_wvw || log.boss_icon === "wvw" || /enemy players|world vs world/i.test(log.boss_name ?? "")}
          <span class="cm-badge wvw-badge" style="background-color: {wvwBadgeBg(log.map_id)}; color: {wvwBadgeColor(log.map_id)}; border-color: {wvwBadgeBg(log.map_id)};">{log.map_id != null ? wvwMapName(log.map_id) : (log.boss_name ?? "World vs World")}</span>
        {:else if log.boss_name}
          <span class="cm-badge nm-badge">Normal Mode</span>
        {:else if log.status === "Skipped"}
          <span class="status-pill sp-skipped">Skipped</span>
        {/if}
        {#each vlCurrentRanks(log) as rk}
          <span class="vl-badge" role="button" tabindex="0" style="color: {rk.text_color}; background: {rk.bg_color}; border: 1px solid color-mix(in srgb, {rk.text_color} 45%, transparent); cursor: pointer;" title="Filter to {rk.label} logs" onclick={(e) => { e.stopPropagation(); setVlRankFilter(rk.id); }} onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); e.stopPropagation(); setVlRankFilter(rk.id); } }}><img src={rk.icon} alt="" class="vl-badge-icon" />{rk.label}</span>
        {/each}
        {#if log.status === "On Hold"}
          <span class="status-pill sp-onhold">⧖ On Hold</span>
        {:else if log.status === "Duplicate"}
          <span class="status-pill sp-duplicate">Duplicate — resolving…</span>
        {:else if log.status === "Completed"}
          {#if isStoryBoss(log.boss_name, log)}
            <span class="status-pill sp-done">✓ Completed</span>
          {:else if log.is_wvw || log.boss_icon === "wvw" || /enemy players|world vs world/i.test(log.boss_name ?? "")}
            <!-- no success/fail badge for WvW logs -->
          {:else if log.success === true}
            <span class="status-pill sp-success">✓ Success</span>
          {:else if log.success === false}
            <span class="status-pill sp-failed">✗ Failed</span>
          {:else}
            <span class="status-pill sp-unknown">? Unknown</span>
          {/if}
        {:else if log.status === "Processing"}
          <span class="status-pill sp-processing">⧗ Elite Insights processing</span>
        {/if}
        {#if log.wingman_account && wingman_accounts.length > 1 && log.wingman_account !== wingman_accounts[0]}
          <span class="wm-chip wm-imported" title={`Alt account: ${log.wingman_account}`} style="max-width: 120px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">
            Alt
          </span>
        {/if}
        {#if wingman_enabled && wingmanQueue.includes(log.file_path) && !log.is_wvw}
          <span class="wm-chip wm-sending" title="Queued for Wingman import — will be processed shortly.">
            <img src="/wingman_icon.png" alt="" class="wm-spin" style="width:14px;height:14px;vertical-align:middle;" /> Queued
          </span>
        {/if}
        {#if uploadPaused && (wingmanQueue.includes(log.file_path) || dpsQueue.includes(log.file_path))}
          <span class="wm-chip wm-paused custom-tooltip-container">
            <img src="/wingman_icon.png" alt="" style="width:14px;height:14px;vertical-align:middle;" /> Paused
            <span class="custom-tooltip">Uploads paused — resume in settings.</span>
          </span>
        {/if}
        {#if wingman_enabled && (log.wingman_status === "failed" || log.wingman_status === "imported" || log.wingman_status === "queued" || wingmanUi[log.file_path] === "sending" || wingmanUi[log.file_path] === "verifying" || log.wingman_status === "done" || log.wingman_status === "in_progress") && !log.is_wvw && !log.is_convergence && !log.is_story}
          {@const isActive = wingmanUi[log.file_path] === "sending" || wingmanQueue.includes(log.file_path)}
          {@const isVerifying = wingmanUi[log.file_path] === "verifying"}
          {@const wmState = isVerifying ? "verifying" : (isActive ? "sending" : (log.wingman_status === "queued" ? "queued" : (log.wingman_status === "in_progress" ? "pending" : (log.wingman_status ?? "failed"))))}
          {#if wmState === "imported"}
            <span class="wm-chip wm-imported custom-tooltip-container">
              <img src="/wingman_icon.png" alt="" style="width:14px;height:14px;vertical-align:middle;" /> Imported
              <span class="custom-tooltip">Already in Wingman's database — no further action needed.</span>
            </span>
          {/if}
          {#if wmState === "failed"}
            {#if wingmanStatus === "offline"}
              <span class="wm-chip wm-offline custom-tooltip-container">
                <img src="/wingman_icon.png" alt="" style="width:14px;height:14px;vertical-align:middle;" /> Wingman offline
                <span class="custom-tooltip">Wingman is offline — this log will retry automatically when the service recovers.</span>
              </span>
            {:else}
              <button class="wm-chip wm-failed custom-tooltip-container" onclick={(e) => { e.stopPropagation(); sendToWingman(log.file_path); }}>
                <img src="/wingman_icon.png" alt="" style="width:14px;height:14px;vertical-align:middle;" /> Send to Wingman
                <span class="custom-tooltip">Wingman import failed — click to retry sending this log.</span>
              </button>
              {#if wingmanRetryAt[log.file_path] && wingmanRetryAt[log.file_path] > Date.now()}
                <span class="wm-retry-in">Retrying in {Math.ceil((wingmanRetryAt[log.file_path] - Date.now()) / 1000)}s</span>
              {/if}
              {#if likelyCause(log)}
                <span class="wm-cause">{likelyCause(log)}</span>
              {/if}
            {/if}
          {:else if wmState === "sending"}
            <span class="wm-chip wm-sending custom-tooltip-container"><img src="/wingman_icon.png" alt="" class="wm-spin" style="width:14px;height:14px;vertical-align:middle;" /> Uploading…<span class="custom-tooltip">Uploading to Wingman — Elite Insights is running and the bundle is being sent, or the import is still in progress.</span></span>
            {#if wingmanQueue.includes(log.file_path)}
              <button class="wm-cancel" onclick={(e) => { e.stopPropagation(); wingmanQueue = wingmanQueue.filter((p) => p !== log.file_path); }} title="Cancel queued retry">✕</button>
            {/if}
          {:else if wmState === "verifying"}
            <span class="wm-chip wm-verifying custom-tooltip-container">
              <img src="/wingman_icon.png" alt="" class="wm-spin" style="width:14px;height:14px;vertical-align:middle;" /> Verifying…
              <span class="custom-tooltip">Re-checking Wingman's database for this log.</span>
            </span>
          {:else if wmState === "queued"}
                      <button class="wm-chip wm-queued custom-tooltip-container" onclick={(e) => { e.stopPropagation(); verifyAndRecoverWingman(log.file_path); }}>
                        <img src="/wingman_icon.png" alt="" class="wm-spin" style="width:14px;height:14px;vertical-align:middle;" /> Queued in Wingman
                        <span class="custom-tooltip">Wingman has this log queued; it is not in the database yet. Auto-checked about every 2 minutes. Click to check now.</span>
                      </button>
                    {:else if wmState === "pending"}
                      <button class="wm-chip wm-pending custom-tooltip-container" onclick={(e) => { e.stopPropagation(); verifyAndRecoverWingman(log.file_path); }}>
                        <img src="/wingman_icon.png" alt="" class="wm-spin" style="width:14px;height:14px;vertical-align:middle;" /> Pending
                        <span class="custom-tooltip">Upload started; waiting for Wingman. Auto-checked about every 2 minutes. Click to check now.</span>
                      </button>
                      <button class="wm-cancel" onclick={(e) => { e.stopPropagation(); invoke("update_log_status", { filePath: log.file_path, status: "failed" }); wingmanQueue = wingmanQueue.filter((p) => p !== log.file_path); }} title="Cancel">✕</button>
                    {:else if wmState === "done"}
            <span class="wm-chip wm-done custom-tooltip-container">
              <img src="/wingman_icon.png" alt="" style="width:14px;height:14px;vertical-align:middle;" /> Completed
              <span class="custom-tooltip">Successfully imported into Wingman.</span>
            </span>
        {/if}
        {/if}
        {#if discord_webhooks.length > 0 && log.discord_pending === true}
          <span class="wm-chip wm-offline" title="A Discord webhook post failed when this log uploaded. It will be retried automatically the next time this log uploads successfully (e.g. on a dps.report recovery sweep).">
            <i class="fa-brands fa-discord"></i> Discord pending
          </span>
        {/if}
      </div>

      {#if (log.old_lions_court && log.success !== true) || isDragonvoid(log.boss_name)}
        <div class="log-meta">
          {#if log.duration != null}
            <span class="meta-item"><i class="fa-solid fa-stopwatch" style="margin-right: 4px; font-size: 11px;"></i> {formatDuration(log.duration)}</span>
          {:else}
            <span class="meta-item"><i class="fa-solid fa-stopwatch fa-spin" style="margin-right: 4px; font-size: 11px;"></i></span>
          {/if}
          {#if log.num_players != null}
            <span class="meta-item"><i class="fa-solid fa-users" style="margin-right: 4px; font-size: 11px;"></i> {log.num_players} Players</span>
          {/if}
          {#if log.is_wvw && log.map_id != null}
            <span class="meta-item"><i class="fa-solid fa-map" style="margin-right: 4px; font-size: 11px;"></i> {wvwMapName(log.map_id)}</span>
          {/if}
          {#if log.is_wvw && log.wvw_enemy_count != null}
            <span class="meta-item"><i class="fa-solid fa-skull" style="margin-right: 4px; font-size: 11px;"></i> {log.wvw_enemy_count} Enemies</span>
          {/if}
          <span class="meta-item"><i class="fa-solid fa-calendar-days" style="margin-right: 4px; font-size: 11px;"></i> {log.timestamp}</span>
        </div>
      {/if}
      <!-- Harvest Temple "Dragon Council" strip: one chip per elder dragon.
           Only valid for The Dragonvoid — never render it for other bosses
           (e.g. Whisper/Fraenir of Jormag also carry "jormag" phases on the
           backend, so we gate on the canonical Dragonvoid boss keys here too).
           The EVTC itself carries no per-dragon HP; dps.report supplies it. -->
      {#if isDragonvoid(log.boss_name) && log.bosses_phases && log.bosses_phases.length}
        {@const hpByKey = new Map<string, DragonHp>((log.bosses_hp ?? []).map((d: DragonHp): [string, DragonHp] => [d.key, d]))}
        {@const council = dragonCouncilMerged(log.bosses_phases, hpByKey)}
        <div class="dragon-council merged" aria-label="Dragon Council">
          {#each council as p, i (p.key)}
            <div
              class="dragon-chip tk-{p.kind}"
              class:cleared={p.cleared}
              class:wiped={!p.cleared}
              style="--i:{i}"
              title="{p.name}: {p.cleared ? 'Cleared' : 'Not cleared'}{p.hp != null ? ' · ' + (p.died ? 'Defeated' : p.hp!.toFixed(1) + '% HP left') : ''}"
            >
              <img class="dragon-icon" src={p.icon} alt={p.name} onerror={(e) => { (e.currentTarget as HTMLImageElement).style.visibility = 'hidden'; }} />
              {#if p.hp != null}
                <span class="dragon-hp-text">{p.died ? 'Defeated' : p.hp!.toFixed(1) + '% left'}</span>
              {/if}
              <span class="dragon-name">{p.name}</span>
              <span class="phase-mark"><i class="fa-solid {p.cleared ? 'fa-check' : 'fa-xmark'}"></i></span>
            </div>
          {/each}
        </div>
      {:else if isDragonvoid(log.boss_name) && log.bosses_hp && log.bosses_hp.length}
        {@const hasPhases = log.bosses_phases && log.bosses_phases.length}
        {@const purification2 =
          hasPhases
            ? log.bosses_phases.find((p: any) => p.key === "purification2")
            : null}
        {@const council = dragonCouncil(log.bosses_hp)}
        <div class="dragon-council" aria-label="Dragon Council HP">
          {#each council as d, i (d.key)}
            {@const tcGate = d.key === "timecaster" && purification2 != null}
            {@const tcCleared = tcGate ? purification2.cleared : d.reached}
            <div
              class="dragon-chip dstate-{d.state}"
              class:reached={d.reached}
              class:cleared={tcCleared}
              style="--i:{i}"
              title="{d.name}: {d.state === 'dead' ? 'Defeated' : d.state === 'alive' ? d.hp_left.toFixed(1) + '% HP left' : 'Not reached'}"
            >
              <img class="dragon-icon" src="/bosses/the{d.key}void.png" alt={d.name} onerror={(e) => { (e.currentTarget as HTMLImageElement).style.visibility = 'hidden'; }} />
              {#if d.state !== 'unreached'}
                <span class="dragon-hp-text">{d.state === 'dead' ? 'Defeated' : d.hp_left.toFixed(1) + '% left'}</span>
              {/if}
              <span class="dragon-name">{d.name}</span>
            </div>
          {/each}
        </div>
      {/if}
      {#if log.bosses_phases && log.bosses_phases.length && log.dragonvoid_add_evidence}
        {@const addRows = Object.entries(log.dragonvoid_add_evidence.hp_left)}
        {@const addSet = new Set(Object.keys(log.dragonvoid_add_evidence.died ?? {}))}
        <div class="add-council" aria-label="Dragonvoid Add Evidence">
          {#each addRows as [addName, hp]}
            {@const addOrder = orderForAdd(addName)}
            {@const hpValue = typeof hp === 'number' ? hp : 0}
            {@const died = addSet.has(addName) && log.dragonvoid_add_evidence!.died![addName]}
            <div
              class="dragon-chip tk-miniboss add-chip"
              class:cleared={died}
              title="{addName}: {died ? 'Defeated' : 'Survived'} · {hpValue.toFixed(1)}% HP"
              style="order: {addOrder}"
            >
              <img
                class="dragon-icon"
                src="/bosses/{addName}.png"
                alt={addName}
                onerror={(e) => { (e.currentTarget as HTMLImageElement).style.visibility = 'hidden'; }}
              />
              <span class="dragon-name">{addName}</span>
              <span class="phase-mark"><i class="fa-solid {died ? 'fa-check' : 'fa-xmark'}"></i></span>
            </div>
          {/each}
        </div>
      {/if}
      {#if isKainengOverlook(log.boss_name) && log.kaineng_phases && log.kaineng_phases.length}
        {@const kaiPhases = log.kaineng_phases}
        <div class="kaineng-phases" aria-label="Kaineng Overlook Phases">
          <button type="button" class="kai-phases-header" onclick={() => kaiPhasesCollapsed = !kaiPhasesCollapsed}>
            <span class="kai-phases-title">Phases</span>
            <span class="kai-phases-toggle"><i class="fa-solid {kaiPhasesCollapsed ? 'fa-chevron-down' : 'fa-chevron-up'}"></i></span>
          </button>
          {#if !kaiPhasesCollapsed}
            {#each kaiPhases as phase, i}
              <div class="kai-phase" class:boss-phase={phase.phase_type === 'boss'} class:split-phase={phase.phase_type === 'split'} class:wiped={phase.success === false}>
                <div class="kai-phase-header">
                  <span class="kai-phase-name">{phase.name}</span>
                  {#if phase.success === true}
                    <span class="kai-phase-status cleared">✓ Cleared</span>
                  {:else if phase.success === false}
                    <span class="kai-phase-status wiped">✗ Wiped</span>
                  {/if}
                </div>
                <div class="kai-phase-targets">
                  {#each phase.targets as target}
                    <div class="kai-target" class:killed={target.killed}>
                      <img class="kai-target-icon" src="/bosses/{target.icon}.png" alt={target.name} onerror={(e) => { (e.currentTarget as HTMLImageElement).style.visibility = 'hidden'; }} />
                      <span class="kai-target-name">{target.name}</span>
                      {#if target.killed}
                        <span class="kai-target-badge killed">Killed</span>
                      {:else if target.hp_left != null}
                        <span class="kai-target-badge hp">{target.hp_left.toFixed(1)}% HP</span>
                      {/if}
                    </div>
                  {/each}
                </div>
              </div>
            {/each}
          {/if}
        </div>
      {/if}
      <div class="log-meta">
        {#if isResolvingLog(log)}
          <!-- Stage stepper: one honest indicator of pipeline position -->
          <div class="stage-stepper">
            {#each uploadStageList(log) as st, i}
              {#if i > 0}<span class="stage-connector" class:filled={uploadStageList(log)[i-1].state === "done"}></span>{/if}
              <span class="stage-step stage-{st.state}">
                {#if st.state === "done"}<i class="fa-solid fa-check"></i>
                {:else if st.state === "active"}<span class="stage-dot"></span>
                {:else if st.label === "Queued"}<i class="fa-solid fa-hourglass-start"></i>
                {:else if st.label === "Reading"}<i class="fa-solid fa-file"></i>
                {:else if st.label === "Parsing"}<i class="fa-solid fa-gear"></i>
                {:else if st.label === "Uploading"}<i class="fa-solid fa-cloud-arrow-up"></i>
                {/if}
                {st.label}
              </span>
            {/each}
          </div>
        {/if}
        <div class="meta-line">
          {#if log.boss_hp_left != null && shouldShowHpLeft(log) && !(log.twin_largos && log.success !== true) && !(log.eyes && log.success !== true) && !(log.voice_claw && log.success !== true) && !(log.aetherblade && log.success !== true) && !(log.old_lions_court && log.success !== true) && !isDragonvoid(log.boss_name)}
            {#if log.ura_health_regen === "AHR"}
              <span class="custom-tooltip-container">
                <span class="ura-ahr-badge">AHR</span>
                <span class="custom-tooltip">After Health Regen</span>
              </span>
            {/if}
            <span class="meta-item" style="color:#f87171; font-weight:700;"><i class="fa-solid fa-heart-crack" style="margin-right: 4px; font-size: 11px;"></i> {log.boss_hp_left.toFixed(2)}% HP Left</span>
          {/if}
          {#if log.twin_largos && log.success !== true}
            <div style="display:flex; flex-direction:column; gap:2px; margin-top:2px;">
              {#if log.twin_largos.nikare_hp_left != null}
                {#if log.twin_largos.nikare_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Nikare <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Nikare <span style="color:#f87171; margin-left:6px;">{log.twin_largos.nikare_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
              {#if log.twin_largos.kenut_hp_left != null}
                {#if log.twin_largos.kenut_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Kenut <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Kenut <span style="color:#f87171; margin-left:6px;">{log.twin_largos.kenut_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
            </div>
          {/if}
          {#if log.eyes && log.success !== true}
            <div style="display:flex; flex-direction:column; gap:2px; margin-top:2px;">
              {#if log.eyes.darkness_hp_left != null}
                {#if log.eyes.darkness_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-eye" style="margin-right:4px; font-size:11px;"></i> Eye of Darkness <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-eye" style="margin-right:4px; font-size:11px;"></i> Eye of Darkness <span style="color:#f87171; margin-left:6px;">{log.eyes.darkness_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
              {#if log.eyes.despair_hp_left != null}
                {#if log.eyes.despair_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-eye" style="margin-right:4px; font-size:11px;"></i> Eye of Despair <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-eye" style="margin-right:4px; font-size:11px;"></i> Eye of Despair <span style="color:#f87171; margin-left:6px;">{log.eyes.despair_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
            </div>
          {/if}
          {#if log.voice_claw && log.success !== true}
            <div style="display:flex; flex-direction:column; gap:2px; margin-top:2px;">
              {#if log.voice_claw.voice_hp_left != null}
                {#if log.voice_claw.voice_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Voice <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Voice <span style="color:#f87171; margin-left:6px;">{log.voice_claw.voice_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
              {#if log.voice_claw.claw_hp_left != null}
                {#if log.voice_claw.claw_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Claw <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Claw <span style="color:#f87171; margin-left:6px;">{log.voice_claw.claw_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
            </div>
          {/if}
          {#if log.old_lions_court && log.success !== true}
            <div style="display:flex; flex-direction:column; gap:2px; margin-top:2px;">
              {#if log.old_lions_court.phase != null}
                <span class="meta-item" style="color:#cbd5e1; font-weight:700;"><i class="fa-solid fa-tower-observation" style="margin-right:4px; font-size:11px;"></i> Phase {log.old_lions_court.phase}</span>
              {/if}
              {#if log.old_lions_court.cc_wipe}
                <span class="meta-item" style="color:#fbbf24; font-weight:700;"><i class="fa-solid fa-puzzle-piece" style="margin-right:4px; font-size:11px;"></i> CC Wipe</span>
              {/if}
              {#if log.old_lions_court.vermilion_hp_left != null}
                {#if log.old_lions_court.vermilion_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-robot" style="margin-right:4px; font-size:11px; color:#ef4444;"></i> Prototype Vermilion <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-robot" style="margin-right:4px; font-size:11px; color:#ef4444;"></i> Prototype Vermilion <span style="color:#f87171; margin-left:6px;">{log.old_lions_court.vermilion_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
              {#if log.old_lions_court.arsenite_hp_left != null}
                {#if log.old_lions_court.arsenite_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-robot" style="margin-right:4px; font-size:11px; color:#22c55e;"></i> Prototype Arsenite <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-robot" style="margin-right:4px; font-size:11px; color:#22c55e;"></i> Prototype Arsenite <span style="color:#f87171; margin-left:6px;">{log.old_lions_court.arsenite_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
              {#if log.old_lions_court.indigo_hp_left != null}
                {#if log.old_lions_court.indigo_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-robot" style="margin-right:4px; font-size:11px; color:#3b82f6;"></i> Prototype Indigo <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-robot" style="margin-right:4px; font-size:11px; color:#3b82f6;"></i> Prototype Indigo <span style="color:#f87171; margin-left:6px;">{log.old_lions_court.indigo_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
            </div>
          {/if}
          {#if log.aetherblade && log.success === false}
            <div style="display:flex; flex-direction:column; gap:2px; margin-top:2px;">
              {#if log.aetherblade.maitrin_hp_left != null}
                {#if log.aetherblade.maitrin_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-skull" style="margin-right:4px; font-size:11px;"></i> Mai Trin <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-skull" style="margin-right:4px; font-size:11px;"></i> Mai Trin <span style="color:#f87171; margin-left:6px;">{log.aetherblade.maitrin_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
              {#if log.aetherblade.scarlet_hp_left != null}
                {#if log.aetherblade.scarlet_hp_left <= 1.0}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Echo of Scarlet <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
                {:else}
                  <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-person" style="margin-right:4px; font-size:11px;"></i> Echo of Scarlet <span style="color:#f87171; margin-left:6px;">{log.aetherblade.scarlet_hp_left.toFixed(2)}% HP Left</span></span>
                {/if}
              {/if}
            </div>
          {/if}
          {#if log.ca_arms && log.success === false}
            <div style="display:flex; flex-direction:column; gap:2px; margin-top:2px;">
              {#if log.ca_arms.right_arm_hp_left <= 1.0}
                <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-hand-fist" style="margin-right:4px; font-size:11px;"></i> Right Arm <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
              {:else}
                <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-hand-fist" style="margin-right:4px; font-size:11px;"></i> Right Arm <span style="color:#f87171; margin-left:6px;">{log.ca_arms.right_arm_hp_left.toFixed(2)}% HP Left</span></span>
              {/if}
              {#if log.ca_arms.left_arm_hp_left <= 1.0}
                <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-hand-fist" style="margin-right:4px; font-size:11px;"></i> Left Arm <span style="color:#4ade80; margin-left:6px;">Killed</span></span>
              {:else}
                <span class="meta-item" style="color:#d1d5db; font-weight:700;"><i class="fa-solid fa-hand-fist" style="margin-right:4px; font-size:11px;"></i> Left Arm <span style="color:#f87171; margin-left:6px;">{log.ca_arms.left_arm_hp_left.toFixed(2)}% HP Left</span></span>
              {/if}
            </div>
          {/if}
          {#if log.cerus_empowered_stacks != null}
            <span class="cerus-stacks-badge" title={log.boss_hp_left != null && log.boss_hp_left > 50.0 ? `Cerus Empowered Stacks at Wipe (${log.boss_hp_left.toFixed(1)}% HP Left)` : 'Cerus Empowered Stacks at 50% HP Left'}>
              <img src="/mechanics/enraged.png" alt="" style="width: 12px; height: 12px; margin-right: 4px; object-fit: contain; vertical-align: middle;" />
              {log.cerus_empowered_stacks} Stacks
            </span>
          {/if}
          {#if !(log.old_lions_court && log.success !== true) && !isDragonvoid(log.boss_name)}
            {#if log.duration != null}
              {#if isGolemLog(log) && log.group_dps != null}
                {@const profIconSrc = (log.players && log.players[0]) ? getProfIcon(log.players[0]) : "/professions/guardian.png"}
                <span class="dmg-dealt-badge" title="Total damage dealt by the squad (golem log)">
                  <img src={profIconSrc} alt="" style="width: 20px; height: 20px; margin-right: 4px; object-fit: contain; vertical-align: middle;" />{formatComplete(log.group_dps)} DPS
                </span>
              {/if}
              <span class="meta-item custom-tooltip-container">
                <span class="custom-tooltip">{log.is_convergence && log.is_cm ? 'Total Convergence Time' : 'Duration'}</span>
                {#if log.duration != null}
                  <i class="fa-solid fa-stopwatch" style="margin-right: 4px; font-size: 11px;"></i> {formatDuration(log.duration)}
                {:else}
                  <i class="fa-solid fa-stopwatch fa-spin" style="margin-right: 4px; font-size: 11px;"></i>
                {/if}
              </span>
              {#if log.is_convergence && log.is_cm && log.boss_duration != null && Math.abs((log.boss_duration ?? 0) - (log.duration ?? 0)) > 1}
                {#if isGolemLog(log) && log.group_dps != null}
                  <span class="dmg-badge" title="Group DPS (total squad damage output)">
                    <i class="fa-solid fa-bolt" style="margin-right: 3px; font-size: 10px;"></i>{formatDps(log.group_dps)} DPS
                  </span>
                {/if}
                <span class="meta-item custom-tooltip-container" style="margin-left:4px;">
                  <span class="custom-tooltip">Total Boss Time</span>
                  <i class="fa-solid fa-crosshairs" style="margin-right: 4px; font-size: 11px;"></i> {formatDuration(log.boss_duration)}
                </span>
              {/if}
              <span class="meta-divider">|</span>
            {/if}
            {#if log.num_players != null}
              <span class="meta-item"><i class="fa-solid fa-users" style="margin-right: 4px; font-size: 11px;"></i> {log.num_players} Players</span>
              <span class="meta-divider">|</span>
            {/if}
            <span class="meta-item"><i class="fa-solid fa-calendar-days" style="margin-right: 4px; font-size: 11px;"></i> {log.timestamp}</span>
          {/if}
        </div>
      </div>
    </div>
  {/if}
</div>
{/snippet}



{#snippet logFooter(log: any, onDelete: () => void)}
<div class="log-footer">
  {#if isResolvingLog(log)}
    <div class="cancel-btn-row">
      <div class="custom-tooltip-container">
        <button class="action-btn secondary-action-btn" title="Cancel upload" onclick={(e) => { e.stopPropagation(); deleteLogRecord(log.file_path); }}>
          <i class="fa-solid fa-square-xmark"></i> Cancel
        </button>
        <div class="custom-tooltip">Cancel this upload</div>
      </div>
    </div>
  {/if}
  {#if !isResolvingLog(log)}
  <div class="log-actions-row">
    <!-- Primary Action 1: Stats Modal -->
    <div class="custom-tooltip-container">
      <button class="action-btn primary-action-btn" class:disabled-resolving={!log.url && !log.local_fallback} disabled={!log.url && !log.local_fallback} onclick={(e) => { e.stopPropagation(); openStats(log); }}>
        <i class="fa-solid fa-chart-bar"></i> <span class="btn-text">Stats</span>
      </button>
      <div class="custom-tooltip custom-tooltip-box">{log.url || log.local_fallback ? "Combat stats — DPS, cleave & boon uptime per player" : "No report link available yet"}</div>
    </div>

    <!-- Primary Action 2: Open Log in Browser (if online) -->
    <div class="custom-tooltip-container">
      <button class="action-btn primary-action-btn" class:disabled-offline={!isOnline && log.url} class:disabled-resolving={!log.url} class:disabled-uploading={log.status === "Uploading"} disabled={!log.url || !isOnline} onclick={(e) => { e.stopPropagation(); if (isOnline && log.url) openExternalUrl(log.url); }}>
        {#if log.url}
          <i class="fa-solid fa-globe"></i> <span class="btn-text">Open Log</span>
        {:else if log.status === "Duplicate"}
          <i class="fa-solid fa-spinner fa-spin"></i> <span class="btn-text">Resolving...</span>
        {:else}
          <span style="opacity: 0.5;">🔗 <span class="btn-text">No Link</span></span>
        {/if}
      </button>
      <div class="custom-tooltip">
        {#if log.url}
          {isOnline ? log.url : "You are offline. Requires internet."}
        {:else if log.status === "Duplicate"}
          Log is processing on dps.report. Link will appear shortly.
        {:else}
          No report link yet.
        {/if}
      </div>
    </div>

    <!-- View EI HTML Report (re-parse local log with HTML config) -->
    <div class="custom-tooltip-container">
      <button class="action-btn secondary-action-btn quick-action-desktop-only" disabled={!log.file_path} onclick={(e) => { e.stopPropagation(); openEiHtmlReport(log); }}>
        {#if eiReportParsing === log.file_path}
          <i class="fa-solid fa-spinner fa-spin"></i> <span class="btn-text">Parsing...</span>
        {:else}
          <i class="fa-solid fa-file-import"></i> <span class="btn-text">View Report</span>
        {/if}
      </button>
      <div class="custom-tooltip">
        View EI HTML report in browser (cached or re-parse on click)
      </div>
    </div>

    <!-- Direct Quick Actions (responsive: hide/collapse on small screens) -->
    <div class="custom-tooltip-container quick-action-desktop-only">
      <button class="action-btn secondary-action-btn" disabled={!log.url || !isOnline || log.status === "On Hold"} onclick={(e) => { e.stopPropagation(); if (isOnline && log.url && log.status !== "On Hold") copySingleLink(log.url, log.file_path); }}>
        {#if copiedLogPath === log.file_path}
          <i class="fa-solid fa-check" style="color: var(--success); animation: copied-pop 0.3s cubic-bezier(0.34, 1.56, 0.64, 1);"></i>
        {:else}
          <i class="fa-solid fa-copy"></i>
        {/if}
        <span class="btn-text">Copy</span>
      </button>
      <div class="custom-tooltip">Copy dps.report URL</div>
    </div>

    <div class="custom-tooltip-container quick-action-desktop-only">
      <button class="action-btn secondary-action-btn" disabled={!log.url || !isOnline || log.status === "On Hold"} onclick={(e) => { e.stopPropagation(); if (isOnline && log.url && log.status !== "On Hold") openReplayModal(log.url); }}>
        <i class="fa-solid fa-gamepad"></i> <span class="btn-text">Replay</span>
      </button>
      <div class="custom-tooltip">Open 2D Fight Replay</div>
    </div>

    <div class="custom-tooltip-container quick-action-desktop-only">
      <button class="action-btn secondary-action-btn quick-action-desktop-only btn-notes" class:active-toggle={notesOpen[cardId(log)]} class:has-notes={log.notes && log.notes.length > 0} title={log.notes && log.notes.length > 0 ? `Notes (${log.notes.length})` : "Notes"} disabled={log.status === "On Hold"} onclick={(e) => { e.stopPropagation(); if (log.status !== "On Hold") toggleNotes(cardId(log)); }}>
        <i class="fa-solid fa-note-sticky"></i> <span class="btn-text">Notes</span> {#if log.notes && log.notes.length > 0}<span class="badge-count">{log.notes.length}</span>{/if}
      </button>
      <div class="custom-tooltip">Notes</div>
    </div>

    {#if vlAvailableFor(log)}
      <button class="action-btn secondary-action-btn quick-action-desktop-only" title="VL Rank" onclick={(e) => { e.stopPropagation(); openVlModal(log); }}>
        <i class="fa-solid fa-medal"></i> <span class="btn-text">VL Rank</span> {#if vlRanksOf(log).length > 0}<span class="badge-count">{vlRanksOf(log).length}</span>{/if}
      </button>
    {/if}

    {#if getLogSession(log.file_path) != null}
      {@const logSession = getLogSession(log.file_path)!}
      <button class="action-btn secondary-action-btn quick-action-desktop-only" title="Move To" onclick={(e) => { e.stopPropagation(); openMovePicker(log, logSession.id, null, (target) => moveLogToSubFolder(logSession.id, log.file_path, target)); }}>
        <i class="fa-solid fa-arrow-right-arrow-left"></i> <span class="btn-text">Move</span>
      </button>
    {:else}
      <div class="custom-tooltip-container quick-action-desktop-only">
        <button class="action-btn secondary-action-btn quick-action-desktop-only" disabled={log.status === "On Hold"} onclick={(e) => { e.stopPropagation(); if (log.status !== "On Hold") openSavePicker([log], (sid) => addLogToSession(log.file_path, sid)); }}>
          <i class="fa-solid fa-folder-open"></i> <span class="btn-text">Save</span>
        </button>
        <div class="custom-tooltip">Save to Session</div>
      </div>
    {/if}

    <!-- Troubleshooting (direct quick action for failed logs) -->
    {#if log.status === "Failed" && log.diagnostics}
      <button class="action-btn secondary-action-btn troubleshoot-btn quick-action-desktop-only" title="Troubleshoot" onclick={(e) => { e.stopPropagation(); showTroubleshoot[log.file_path] = !showTroubleshoot[log.file_path]; }}>
        <i class="fa-solid fa-circle-question"></i> <span class="btn-text">Troubleshoot</span>
      </button>
    {/if}

    <!-- More Actions Dropdown Menu (Overflow) -->
    <div class="card-menu-container">
      <button class="card-menu-btn" data-menu-btn={cardId(log)} onclick={(e) => { e.stopPropagation(); activeMenuCard = activeMenuCard === cardId(log) ? null : cardId(log); }} title="More Actions" aria-label="More actions" aria-haspopup="menu" aria-expanded={activeMenuCard === cardId(log)}>
        <i class="fa-solid fa-ellipsis"></i>
      </button>
      {#if activeMenuCard === cardId(log)}
        <div class="card-dropdown-menu" data-menu-dropdown={cardId(log)} onclick={(e) => e.stopPropagation()} onkeydown={(e) => { if (e.key === "Escape" || e.key === "Enter" || e.key === " ") { e.stopPropagation(); } }} role="menu" aria-label="More actions" tabindex="-1">
          <!-- Items shown in overflow menu (always available or revealed on narrow screens) -->
          <button class="card-dropdown-item" disabled={!log.url && !log.local_fallback} onclick={() => { activeMenuCard = null; openStats(log); }}>
            <i class="fa-solid fa-chart-bar"></i> Stats
          </button>
          <button class="card-dropdown-item" disabled={!log.url || !isOnline} onclick={() => { activeMenuCard = null; if (isOnline && log.url) openExternalUrl(log.url); }}>
            <i class="fa-solid fa-globe"></i> Open Log
          </button>
          <button class="card-dropdown-item" disabled={!log.file_path} onclick={() => { activeMenuCard = null; openEiHtmlReport(log); }}>
            <i class="fa-solid fa-file-import"></i> View Report
          </button>
          <button class="card-dropdown-item overflow-item-mobile" disabled={!log.url || !isOnline || log.status === "On Hold"} onclick={() => { activeMenuCard = null; if (isOnline && log.url && log.status !== "On Hold") copySingleLink(log.url, log.file_path); }}>
            <i class="fa-solid fa-copy"></i> Copy Link
          </button>
          
          <button class="card-dropdown-item overflow-item-mobile" disabled={!log.url || !isOnline || log.status === "On Hold"} onclick={() => { activeMenuCard = null; if (isOnline && log.url && log.status !== "On Hold") openReplayModal(log.url); }}>
            <i class="fa-solid fa-gamepad"></i> 2D Replay
          </button>

          <button class="card-dropdown-item overflow-item-mobile" disabled={log.status === "On Hold"} onclick={() => { activeMenuCard = null; if (log.status !== "On Hold") toggleNotes(cardId(log)); }}>
            <i class="fa-solid fa-note-sticky"></i> Notes {#if log.notes && log.notes.length > 0}<span class="notes-count">({log.notes.length})</span>{/if}
          </button>

          {#if vlAvailableFor(log)}
            <button class="card-dropdown-item overflow-item-mobile" onclick={() => { activeMenuCard = null; openVlModal(log); }}>
              <i class="fa-solid fa-medal"></i> VL Rank {#if vlRanksOf(log).length > 0}({vlRanksOf(log).length}){/if}
            </button>
          {/if}

          <button class="card-dropdown-item overflow-item-mobile" disabled={log.status === "On Hold"} onclick={() => { activeMenuCard = null; if (log.status !== "On Hold") openSavePicker([log], (sid) => addLogToSession(log.file_path, sid)); }}>
            <i class="fa-solid fa-folder-open"></i> Save to Session
          </button>

          {#if getLogSession(log.file_path) != null}
            {@const logSession = getLogSession(log.file_path)!}
            <button class="card-dropdown-item overflow-item-mobile" onclick={() => { activeMenuCard = null; openMovePicker(log, logSession.id, null, (target) => moveLogToSubFolder(logSession.id, log.file_path, target)); }}>
              <i class="fa-solid fa-arrow-right-arrow-left"></i> Move To
            </button>
          {/if}

          {#if log.status === "Failed" && log.diagnostics}
            <button class="card-dropdown-item" onclick={() => { activeMenuCard = null; showTroubleshoot[log.file_path] = !showTroubleshoot[log.file_path]; }}>
              <i class="fa-solid fa-circle-question"></i> Troubleshoot
            </button>
          {/if}

          {#if log.status === "Failed" || log.status === "On Hold"}
            <button class="card-dropdown-item" disabled={retryingPaths.has(log.file_path)} onclick={() => { activeMenuCard = null; if (!retryingPaths.has(log.file_path)) retryLog(log.file_path); }}>
              <i class="fa-solid fa-rotate-right"></i> {retryingPaths.has(log.file_path) ? "Retrying…" : "Retry Upload"}
            </button>
          {/if}
          {#if log.status === "Duplicate"}
            <button class="card-dropdown-item" onclick={() => { activeMenuCard = null; retryLog(log.file_path); }}>
              <i class="fa-solid fa-rotate-right"></i> Retry Upload
            </button>
          {/if}

          <div class="card-dropdown-divider"></div>

          {#if log.status === "Failed" && isUnparseableFailedLog(log)}
                      <button class="card-dropdown-item danger" title="Delete log from history and delete its file" onclick={() => { activeMenuCard = null; deleteHistoryLogAndFile(log); }}>
                        <i class="fa-solid fa-trash-can"></i> Delete Log &amp; File
                      </button>
                    {/if}

                    <button class="card-dropdown-item danger" title="Delete log from history" onclick={() => { activeMenuCard = null; onDelete(); }}>
                      <i class="fa-solid fa-trash-can"></i> Delete Log
                    </button>
        </div>
      {/if}
    </div>
  </div>
  {/if}
  <div class="file-name-bar">
    <span class="file-name">{basename(log.file_path)}</span>
    {#if log.status === "On Hold"}
      <div class="on-hold-footer-banner" style="margin-left: auto;">
        <i class="fa-solid fa-pause"></i> On Hold — dps.report is down; uploading to Wingman via local EI
      </div>
    {/if}
  </div>
  {#if notesOpen[cardId(log)]}
    <div class="notes-section">
      <div class="notes-title">
        <i class="fa-solid fa-note-sticky"></i> Notes
        {#if log.notes && log.notes.length > 0}<span class="notes-count">({log.notes.length})</span>{/if}
      </div>
      {#if log.notes && log.notes.length > 0}
        <div class="notes-list">
          {#each log.notes as note (note.id)}
            <div class="note-item">
              <span class="note-text">{note.text}</span>
              <button class="note-delete" title="Delete Note" onclick={(e) => { e.stopPropagation(); removeNote(log, note.id); }}>✕</button>
            </div>
          {/each}
        </div>
      {/if}
      <div class="notes-compose">
        <input
          class="notes-input"
          type="text"
          placeholder="Write a note…"
          value={noteDraft[cardId(log)] ?? ""}
          oninput={(e) => { noteDraft[cardId(log)] = (e.currentTarget as HTMLInputElement).value; }}
          onkeydown={(e) => { if (e.key === "Enter") { e.preventDefault(); addNote(log); } }}
        />
        <button class="notes-add-btn" onclick={(e) => { e.stopPropagation(); addNote(log); }}>New</button>
      </div>
    </div>
  {/if}

  {#if log.error_msg && !retryingPaths.has(log.file_path) && log.status !== "Skipped" && log.status !== "On Hold"}
    <div class="error-msg-row">
      {#if log.status === "On Hold"}
        <span class="onhold-reason"><i class="fa-solid fa-pause" style="margin-right: 5px;"></i>{log.error_msg}</span>
      {:else}
        <span class="error-text">{log.status === "Duplicate" ? "⧖" : "❌"} {log.error_msg}</span>
      {/if}
    </div>
  {/if}

  {#if log.status === "Failed" && log.diagnostics && showTroubleshoot[log.file_path]}
    {@const d = log.diagnostics}
    {@const catClass = (d.cause_category === "locked" || d.cause_category === "corrupt") ? "cat-bad"
      : d.cause_category === "server" ? "cat-server"
      : d.cause_category === "duplicate" ? "cat-dup"
      : "cat-unknown"}
    {@const catLabel = d.cause_category === "locked" ? "FILE LOCKED"
      : d.cause_category === "corrupt" ? "CORRUPT"
      : d.cause_category === "server" ? "SERVER"
      : d.cause_category === "duplicate" ? "DUPLICATE"
      : "UNKNOWN"}
    <div class="diagnostics-panel" style="margin-top: 10px; background: rgba(15, 15, 25, 0.6); border: 1px solid rgba(255,255,255,0.06); padding: 14px; border-radius: 6px; font-family: monospace; font-size: 11px;">
      <div style="font-weight: 700; color: #a78bfa; margin-bottom: 8px; font-size: 12px; display: flex; justify-content: space-between; align-items: center; gap: 8px; flex-wrap: wrap;">
        <span style="display:flex; align-items:center; gap:8px;">
          <span class="cause-pill {catClass}">{catLabel}</span>
          DIAGNOSTIC ANALYSIS
        </span>
        <div style="display: flex; gap: 6px;">
          <button class="action-btn" style="padding: 2px 8px; font-size: 10px;" onclick={() => openLogInExplorer(log)} title="Open the log file in Explorer">
            📂 Open
          </button>
          <button class="action-btn" style="padding: 2px 8px; font-size: 10px;" onclick={() => copyDiagnostics(log)}>
            {copiedDiagPath === log.file_path ? "✓ Copied!" : "📋 Copy"}
          </button>
          <button class="action-btn" style="padding: 2px 8px; font-size: 10px; background: rgba(16, 185, 129, 0.15); border: 1px solid rgba(16, 185, 129, 0.3); color: #34d399;" onclick={() => saveDiagnosticsToFile(log)}>
            {savedDiagPath === log.file_path ? "✓ Saved to Desktop!" : "💾 Save as .txt"}
          </button>
        </div>
      </div>
      {#if d.concurrent_uploaders && d.concurrent_uploaders.length > 0}
        <div style="margin-bottom: 10px; background: rgba(239, 68, 68, 0.1); border: 1px solid rgba(239, 68, 68, 0.25); color: #f87171; padding: 8px; border-radius: 4px; font-size: 10px; line-height: 1.4;">
          ⚠️ <strong>File Access Lock:</strong> The log file is currently locked/opened by: <strong>{d.concurrent_uploaders.join(", ")}</strong>. This lock prevents other applications from cleanly reading and uploading the file.
        </div>
      {/if}
      <div style="display: grid; grid-template-columns: 140px 1fr; gap: 4px 12px; color: #e2e8f0; line-height: 1.4;">
        <span style="color: #64748b;">File Name:</span>
        <span style="word-break: break-all;">{d.file_name}</span>
        <span style="color: #64748b;">File Size:</span>
        <span>{(d.file_size / 1024).toFixed(2)} KB ({d.file_size} bytes)</span>
        <span style="color: #64748b;">Format:</span>
        <span>{d.is_zevtc ? "ZEVTC (Compressed)" : "EVTC (Raw)"}</span>
        <span style="color: #64748b;">Header Magic:</span>
        <span style={d.header_valid ? "color: #10b981;" : "color: #ef4444;"}>{d.header_valid ? "Valid (EVTC)" : `Invalid (Magic: ${d.magic_bytes})`}</span>
        <span style="color: #64748b;">Revision:</span>
        <span>{d.revision}</span>
        <span style="color: #64748b;">Local Agent Count:</span>
        <span>{d.agent_count !== null ? d.agent_count : "Failed to parse"}</span>
        <span style="color: #64748b;">Local Parser:</span>
        <span style={d.parse_players_error ? "color: #ef4444;" : "color: #10b981;"}>{d.parse_players_error ? `Failed (${d.parse_players_error})` : "Success"}</span>
        <span style="color: #64748b;">Server Response:</span>
        <span>{d.upload_response_status !== null ? `HTTP ${d.upload_response_status}` : "No response"}</span>
        <span style="color: #64748b; font-weight: bold;">Likely Cause:</span>
        <span style="color: #fca5a5; font-weight: bold; background: rgba(239, 68, 68, 0.1); padding: 2px 6px; border-radius: 4px;">{d.likely_cause || "Unknown"}</span>
        <span style="color: #64748b; font-weight: bold; align-self: start;">What to do:</span>
        <span style="color: #cbd5e1; background: rgba(99,102,241,0.08); border-left: 2px solid rgba(139,92,246,0.5); padding: 4px 8px; border-radius: 4px;">{d.remediation || "No guidance available."}</span>
      </div>
      {#if d.upload_response_body}
        <div style="margin-top: 10px; border-top: 1px solid rgba(255,255,255,0.06); padding-top: 8px;">
          <div style="color: #64748b; margin-bottom: 4px;">Server Error Payload:</div>
          <pre style="margin: 0; background: rgba(0,0,0,0.3); padding: 6px; border-radius: 4px; overflow-x: auto; color: #cbd5e1; max-height: 80px; font-size: 10px;">{d.upload_response_body}</pre>
        </div>
      {/if}
    </div>
  {/if}
</div>
{/snippet}

{#snippet recordsListRenderer(groupedLogs: any, subFolderIdParam: any, sessionParam: any)}
<div class="records-list">
  {#each groupedLogs as item}
    {#if item.kind === "wing"}
      {@const wingLogs: UploadRecord[] = item.bossBuckets.flatMap((b: { logs: UploadRecord[] }) => b.logs)}
      {@const isCollapsed = modalWingCollapsed[item.wingIdx] !== false}
      {@const wingAllSelected = isWingFullySelected(wingLogs)}
      {@const wingDuration = wingLogs.reduce((sum: number, l: UploadRecord) => sum + (l.duration ?? 0), 0)}
      <div class="wing-block" style="background: rgba(255, 255, 255, 0.01); border: 1px solid rgba(255,255,255,0.03); margin-bottom: 12px; border-radius: 8px; position: relative;">
        <div class="wing-header">
          <input type="checkbox" class="log-select-check" checked={wingAllSelected} onclick={(e) => { e.stopPropagation(); toggleSelectWing(wingLogs); }} />
          <button class="wing-title-btn" onclick={() => toggleModalWingCollapsed(item.wingIdx)}>
            <span class="wing-chevron" class:open={!isCollapsed}>›</span>
            <span class="wing-name">{item.wingName}</span>
            <span class="wing-count">{wingLogs.length} log{wingLogs.length > 1 ? 's' : ''}</span>
            {#if wingDuration > 0}
              <span class="wing-count" style="margin-left: 6px;">⏱️ {formatTotalTime(wingDuration)}</span>
            {/if}
          </button>
          
          <button class="action-btn" onclick={(e) => { e.stopPropagation(); openMoveGroupPicker(wingLogs, subFolderIdParam, (target) => moveGroupLogsToSubFolder(sessionParam.id, wingLogs, target)); }}>
            <i class="fa-solid fa-folder-open" style="margin-right: 4px;"></i> Move Logs
          </button>
            <button class="action-btn btn-delete" title="Remove all logs in this group" onclick={() => openConfirm(`Remove "${item.wingName}"?`, `Remove all ${wingLogs.length} log(s) in this group from ${subFolderIdParam != null ? "this subfolder" : "this folder"}?`, () => { if (subFolderIdParam != null) removeGroupFromSubFolder(sessionParam.id, subFolderIdParam, wingLogs); else removeGroupFromSession(sessionParam.id, wingLogs); })}>
              <i class="fa-solid fa-trash-can"></i>
            </button>
          </div>
        {#if !isCollapsed}
          <div class="wing-body" transition:slide={{ duration: prefersReducedMotion ? 0 : 200 }}>
            {#each item.bossBuckets as bucket}
              {@const isBossCollapsed = modalBossCollapsed[bucket.bossKey] === true}
              <div class="wing-boss-header" role="button" tabindex="0" onclick={() => toggleModalBossCollapsed(bucket.bossKey)} onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); toggleModalBossCollapsed(bucket.bossKey); } }} style="cursor: pointer; display: flex; justify-content: flex-start; align-items: center; gap: 6px;">
                <span class="wing-chevron" class:open={!isBossCollapsed}>›</span>
                <span class="wing-boss-label">{bucket.bossName}</span>
              </div>
              {#if !isBossCollapsed}
              {#each bucket.logs as log (log.file_path)}
                {@const id = cardId(log)}
                {@const isExpanded = !!expanded[id]}
                {@const isSelected = selectedLogs.has(log.file_path)}
                <div class="log-card card {isExpanded ? 'is-expanded' : ''}" class:is-favorite={log.is_favorite === true} class:menu-open={activeMenuCard === id} style="margin-bottom: 12px; position: relative; cursor: context-menu;" role="button" tabindex="0" oncontextmenu={(e) => handleLogContextMenu(e, log, true, sessionParam.id, () => { if (subFolderIdParam != null) fadeRemoveFromSubFolder(sessionParam.id, subFolderIdParam, log.file_path); else fadeRemoveFromSession(sessionParam.id, log.file_path); })}>
                  <button class="log-header" onclick={() => toggleExpand(id)}>
                    <div
                    class="favorite-btn"
                    class:favorited={log.is_favorite === true}
                    role="button"
                    tabindex="0"
                    onclick={(e) => { e.stopPropagation(); toggleFavorite(log.file_path); }}
                    onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.stopPropagation(); toggleFavorite(log.file_path); } }}
                    title={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                    aria-label={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                    >
                    <i class={log.is_favorite === true ? "fa-solid fa-star" : "fa-regular fa-star"}></i>
                    </div>
                    <input type="checkbox" class="log-select-check" checked={isSelected} onclick={(e) => { e.stopPropagation(); toggleSelectLog(log.file_path); }} />
                    {@render logHeaderLeft(log)}
                    <div class="log-right">
                      <span class="chevron" class:open={isExpanded}>›</span>
                    </div>
                  </button>
                  
                  {@render logFooter(log, () => { if (subFolderIdParam != null) fadeRemoveFromSubFolder(sessionParam.id, subFolderIdParam, log.file_path); else fadeRemoveFromSession(sessionParam.id, log.file_path); })}

                  {#if isExpanded}
                    {@const groups = log.players ? groupBySubgroup(log.players) : {}}
                    {@const subgroupNums = log.players ? sortedSubgroups(log.players) : []}
                    <div class="squad-section" style="background: rgba(0,0,0,0.15);">
                      <div class="squad-title">Squad Composition</div>
                      {#if !log.players || log.players.length === 0}
                        <p class="no-players">No player data available for this log.</p>
                      {:else}
                        <div class="subgroups-grid">
                          {#each subgroupNums as sgNum}
                            <div class="subgroup-col">
                              <div class="subgroup-label">Sub {sgNum}</div>
                              {#each groups[sgNum] as player}
                                <div class="player-row">
                                  <div class="prof-badge" class:img-loaded={playerIconsLoaded[player.display_name]} style="background-color: {getProfColor(player.profession)};" title="{getSpecName(player)}">
                        <img src={getProfIcon(player)} alt="" class="prof-icon-img" onload={() => { playerIconsLoaded[player.display_name] = true; }} onerror={(e) => { (e.currentTarget as HTMLImageElement).style.display = 'none'; }} />
                                    <span class="prof-abbr-fallback">{getSpecAbbr(player)}</span>
                                  </div>
                                  <div class="player-info">
                                    <span class="player-name">{#if isCommander(player)}<span class="commander-crown" title="Tank / Commander">👑</span>{/if}{player.display_name}</span>
                                    <span class="player-spec">{player.account}</span>
                                  </div>
                                  {#if player.role}<span class="role-chip role-{player.role.toLowerCase()}">{player.role}</span>{/if}
                                </div>
                              {/each}
                            </div>
                          {/each}
                        </div>
                      {/if}
                    </div>
                  {/if}
                </div>
              {/each}
                         {/if}
 {/each}
          </div>
        {/if}
      </div>
    {:else if item.kind === "group"}
      {@const catLogs = item.logs}
      {@const isCollapsed = modalCategoryCollapsed[item.bossName] !== false}
      {@const catAllSelected = isWingFullySelected(catLogs)}
      {@const catDuration = catLogs.reduce((sum: number, l: UploadRecord) => sum + (l.duration ?? 0), 0)}
      <div class="wing-block category-block" class:fractal-block={item.kind === 'group' && item.logs.some((l: UploadRecord) => getEncounterType(l.boss_name, l.num_players, l.is_convergence) === 'fractal')} style="background: rgba(255, 255, 255, 0.01); border: 1px solid rgba(255,255,255,0.03); margin-bottom: 12px; border-radius: 8px; position: relative;">
        <div class="wing-header">
          <input type="checkbox" class="log-select-check" checked={catAllSelected} onclick={(e) => { e.stopPropagation(); toggleSelectWing(catLogs); }} />
          <button class="wing-title-btn" onclick={() => toggleModalCategoryCollapsed(item.bossName)}>
            <span class="wing-chevron" class:open={!isCollapsed}>›</span>
            <span class="wing-name">{item.bossName}</span>
            <span class="wing-count">{catLogs.length} log{catLogs.length > 1 ? 's' : ''}</span>
            {#if catDuration > 0}
              <span class="wing-count" style="margin-left: 6px;">⏱️ {formatTotalTime(catDuration)}</span>
            {/if}
          </button>
          
          <div style="position: relative; margin-left: auto;">
            <button class="action-btn" onclick={(e) => { e.stopPropagation(); openMoveGroupPicker(catLogs, subFolderIdParam, (target) => moveGroupLogsToSubFolder(sessionParam.id, catLogs, target)); }}>
              <i class="fa-solid fa-folder-open" style="margin-right: 4px;"></i> Move Logs
            </button>
            <button class="action-btn btn-delete" title="Remove all logs in this group" onclick={() => openConfirm(`Remove "${item.bossName}"?`, `Remove all ${catLogs.length} log(s) in this group from ${subFolderIdParam != null ? "this subfolder" : "this folder"}?`, () => { if (subFolderIdParam != null) removeGroupFromSubFolder(sessionParam.id, subFolderIdParam, catLogs); else removeGroupFromSession(sessionParam.id, catLogs); })}>
              <i class="fa-solid fa-trash-can"></i>
            </button>
          </div>
        </div>

        {#if !isCollapsed}
          <div class="wing-body" transition:slide={{ duration: prefersReducedMotion ? 0 : 200 }}>
            {#each item.bossBuckets as bucket}
              {@const isBossCollapsed = modalBossCollapsed[bucket.bossKey] === true}
              <div class="wing-boss-header" role="button" tabindex="0" onclick={() => toggleModalBossCollapsed(bucket.bossKey)} onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); toggleModalBossCollapsed(bucket.bossKey); } }} style="cursor: pointer; display: flex; justify-content: flex-start; align-items: center; gap: 6px;">
                <span class="wing-chevron" class:open={!isBossCollapsed}>›</span>
                <span class="wing-boss-label">{bucket.bossName}</span>
              </div>
              {#if !isBossCollapsed}
            {#each bucket.logs as log (log.file_path)}
                {@const id = cardId(log)}
                {@const isExpanded = !!expanded[id]}
                {@const isSelected = selectedLogs.has(log.file_path)}
                <div class="log-card card {isExpanded ? 'is-expanded' : ''}" class:is-favorite={log.is_favorite === true} class:menu-open={activeMenuCard === id} style="margin-bottom: 12px; position: relative; cursor: context-menu;" role="button" tabindex="0" oncontextmenu={(e) => handleLogContextMenu(e, log, true, sessionParam.id, () => { if (subFolderIdParam != null) fadeRemoveFromSubFolder(sessionParam.id, subFolderIdParam, log.file_path); else fadeRemoveFromSession(sessionParam.id, log.file_path); })}>
                  <button class="log-header" onclick={() => toggleExpand(id)}>
                    <div
                    class="favorite-btn"
                    class:favorited={log.is_favorite === true}
                    role="button"
                    tabindex="0"
                    onclick={(e) => { e.stopPropagation(); toggleFavorite(log.file_path); }}
                    onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.stopPropagation(); toggleFavorite(log.file_path); } }}
                    title={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                    aria-label={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                    >
                    <i class={log.is_favorite === true ? "fa-solid fa-star" : "fa-regular fa-star"}></i>
                    </div>
                    <input type="checkbox" class="log-select-check" checked={isSelected} onclick={(e) => { e.stopPropagation(); toggleSelectLog(log.file_path); }} />
                    {@render logHeaderLeft(log)}
                    <div class="log-right">
                      <span class="chevron" class:open={isExpanded}>›</span>
                    </div>
                  </button>
                  
                  {@render logFooter(log, () => { if (subFolderIdParam != null) fadeRemoveFromSubFolder(sessionParam.id, subFolderIdParam, log.file_path); else fadeRemoveFromSession(sessionParam.id, log.file_path); })}

                  {#if isExpanded}
                    {@const groups = log.players ? groupBySubgroup(log.players) : {}}
                    {@const subgroupNums = log.players ? sortedSubgroups(log.players) : []}
                    <div class="squad-section" style="background: rgba(0,0,0,0.15);">
                      <div class="squad-title">Squad Composition</div>
                      {#if !log.players || log.players.length === 0}
                        <p class="no-players">No player data available for this log.</p>
                      {:else}
                        <div class="subgroups-grid">
                          {#each subgroupNums as sgNum}
                            <div class="subgroup-col">
                              <div class="subgroup-label">Sub {sgNum}</div>
                              {#each groups[sgNum] as player}
                                <div class="player-row">
                                  <div class="prof-badge" class:img-loaded={playerIconsLoaded[player.display_name]} style="background-color: {getProfColor(player.profession)};" title="{getSpecName(player)}">
                                    <img src={getProfIcon(player)} alt="" class="prof-icon-img" onload={() => { playerIconsLoaded[player.display_name] = true; }} onerror={(e) => { (e.currentTarget as HTMLImageElement).style.display = 'none'; }} />
                                    <span class="prof-abbr-fallback">{getSpecAbbr(player)}</span>
                                  </div>
                                  <div class="player-info">
                                    <span class="player-name">{#if isCommander(player)}<span class="commander-crown" title="Tank / Commander">👑</span>{/if}{player.display_name}</span>
                                    <span class="player-spec">{player.account}</span>
                                  </div>
                                  {#if player.role}<span class="role-chip role-{player.role.toLowerCase()}">{player.role}</span>{/if}
                                </div>
                              {/each}
                            </div>
                          {/each}
                        </div>
                      {/if}
                    </div>
                  {/if}
                </div>
              {/each}
                           {/if}
 {/each}
            </div>
          {/if}
        </div>
      {/if}
    {/each}
  </div>
{/snippet}

{#if migrationToast}
  <div class="migration-toast">{migrationToast}</div>
{/if}
{#if !configLoaded}
  <div class="app-splash" transition:fade={{ duration: 250 }}>
    <div class="app-splash-inner">
      <div class="app-splash-logo">Portal Protocol</div>
      <div class="app-splash-spinner"></div>
      <div class="app-splash-sub">Loading your settings…</div>
    </div>
  </div>
{/if}
<main class="app-container" class:sidebar-collapsed={!sidebarOpen}>
  {#if vloxxLcmNotice}
    <div style="position: sticky; top: 0; z-index: 50; background: var(--card); border-bottom: 1px solid var(--border); padding: 8px 12px; display: flex; align-items: center; gap: 8px;">
      <span style="flex: 1; font-size: 12px; color: var(--foreground);">Vloxx LCM logs now display the correct badge instead of CM.</span>
      <button onclick={() => (vloxxLcmNotice = false)} style="padding: 4px 8px; font-size: 11px; border-radius: 4px; border: 1px solid var(--border); background: var(--card); color: var(--foreground); cursor: pointer;">Dismiss</button>
    </div>
  {/if}
  <!-- ─── In-body titlebar strip (Option A: native OS decorations kept) ─── -->
  <div class="app-titlebar" data-tauri-drag-region>
    <!-- Toggle responds on pointerdown for instant visual feedback -->
    <button
      class="sidebar-toggle-btn"
      data-tauri-drag-region="false"
      onpointerdown={(e) => { e.preventDefault(); sidebarOpen = !sidebarOpen; persistConfig(); }}
      title={sidebarOpen ? 'Collapse sidebar' : 'Expand sidebar'}
      aria-label={sidebarOpen ? 'Collapse sidebar' : 'Expand sidebar'}
    >
      <i class="fa-solid {sidebarOpen ? 'fa-angles-left' : 'fa-angles-right'}"></i>
    </button>

    <!-- Tab pills — slide in from left when sidebar is collapsed -->
    <nav class="titlebar-tabs" aria-label="Main navigation" data-tauri-drag-region="false">
      <button class="tb-tab {activeTab === 'feed' ? 'active' : ''}" onclick={() => activeTab = 'feed'}>
        <i class="fa-solid fa-cloud-arrow-up"></i><span>Uploads</span>
      </button>
      <button class="tb-tab {activeTab === 'folders' ? 'active' : ''}" onclick={() => { activeSessionId = null; activeTab = 'folders'; }}>
        <i class="fa-solid fa-folder"></i><span>Folders</span>
      </button>
      <button class="tb-tab {activeTab === 'tracker' ? 'active' : ''}" onclick={() => activeTab = 'tracker'}>
        <i class="fa-solid fa-list-check"></i><span>Clears</span>
      </button>
      <button class="tb-tab {activeTab === 'analytics' ? 'active' : ''}" onclick={() => { activeTab = 'analytics'; loadFullHistory(); }}>
        <i class="fa-solid fa-chart-line"></i><span>Analytics</span>
      </button>
      <button class="tb-tab {activeTab === 'history' ? 'active' : ''}" onclick={() => { activeTab = 'history'; historyPage = 0; loadFullHistory(); }}>
        <i class="fa-solid fa-clock-rotate-left"></i><span>History</span>
      </button>
      <button class="tb-tab {activeTab === 'external' ? 'active' : ''}" onclick={() => activeTab = 'external'}>
        <i class="fa-solid fa-link"></i><span>External</span>
      </button>
      {#if SHOW_SQUAD_PLANNER}
      <button class="tb-tab {activeTab === 'squad' ? 'active' : ''}" onclick={() => activeTab = 'squad'}>
        <i class="fa-solid fa-users"></i><span>Planner</span>
      </button>
      {/if}
      <button class="tb-tab {activeTab === 'settings' ? 'active' : ''}" onclick={() => activeTab = 'settings'}>
        <i class="fa-solid fa-gear"></i><span>Settings</span>
      </button>
    </nav>

    <!-- Center wordmark — fades out when tab pills are showing -->
    <div class="titlebar-wordmark" class:hidden={!sidebarOpen} data-tauri-drag-region aria-hidden="true">
      Portal Protocol <span class="titlebar-version">v{appVersion}</span>
    </div>
  </div>
  <!-- Fixed overlay stack: transient toasts + persistent banners share one
       column so they stack instead of painting over each other. -->
  <div class="overlay-stack">
    {#if !isOnline}
      <div class="pp-status-pill pp-status-offline" role="status" aria-live="polite">
        <span class="pp-status-dot"></span>
        <span>Offline Mode · Uploads Paused</span>
      </div>
    {/if}

    {#if toastMsg}
      <div class="pp-status-pill" class:pp-status-online={toastType === "online"} class:pp-status-offline={toastType === "offline"} class:pp-status-success={toastType === "success"} role="status" aria-live="polite" transition:fade={{ duration: prefersReducedMotion ? 0 : 220 }}>
        <span class="pp-status-dot"></span>
        <span class="pp-status-icon">{toastIcon}</span>
        <span>{toastMsg}</span>
        <button class="toast-close-btn" onclick={() => { toastMsg = null; if (toastTimer) clearTimeout(toastTimer); }} aria-label="Close notification">×</button>
      </div>
    {/if}

    {#if updateAvailable}
      <div class="app-toast app-update-banner">
        <span class="app-toast-icon"><i class="fa-solid fa-arrow-up-from-bracket"></i></span>
        <span>Update {updateAvailable.version} ready</span>
        <button class="app-update-btn" onclick={() => applyUpdate()} disabled={updateModalOpen}>
          {updateDownloaded ? "Restart to apply" : "Click to Download"}
        </button>
      </div>
    {/if}

    {#if settingsDirty}
      <div class="app-toast app-settings-save-banner" transition:fade={{ duration: prefersReducedMotion ? 0 : 220 }}>
        <span class="app-toast-icon"><i class="fa-solid fa-floppy-disk"></i></span>
        <span>Unsaved settings changes</span>
        <button class="app-update-btn" onclick={() => { settingsDirty = false; if (configSaveTimer) { clearTimeout(configSaveTimer); configSaveTimer = null; } saveConfig(); }}>Save Settings</button>
      </div>
    {/if}

    {#if dpsReportStatus === "offline" && !dpsBannerDismissed}
      <div class="app-toast app-dps-down-banner" role="status" aria-live="polite" transition:fade={{ duration: prefersReducedMotion ? 0 : 220 }}>
        <span class="app-toast-icon"><i class="fa-solid fa-triangle-exclamation"></i></span>
        {#if bDpsReportStatus === "online" && use_backup_dps}
          <span>dps.report is unreachable — uploads are auto-routing to <strong>b.dps.report</strong> until it recovers.</span>
        {:else}
          <span>dps.report is unreachable — uploads are paused and will resume automatically when it comes back.</span>
        {/if}
        <button class="toast-close-btn" onclick={() => (dpsBannerDismissed = true)} aria-label="Close notification">×</button>
      </div>
    {/if}
  </div>

  {#if updateModalOpen}
    <div class="update-overlay" transition:fade={{ duration: prefersReducedMotion ? 0 : 160 }}>
      <div class="update-modal" transition:scale={{ duration: prefersReducedMotion ? 0 : 200, start: 0.92 }}>
        <div class="update-icon"><i class="fa-solid fa-arrow-up-from-bracket"></i></div>
        <h3 class="update-title">Updating to v{updateAvailable?.version ?? ""}</h3>
        <p class="update-sub">{downloadLabel}</p>
        <div class="update-bar" class:indeterminate={downloadPct === -1}>
          {#if downloadPct === -1}
            <div class="update-bar-fill indeterminate"></div>
          {:else}
            <div class="update-bar-fill" style="width: {downloadPct}%"></div>
          {/if}
        </div>
        {#if downloadPct > 0 && downloadPct < 100}
          <div class="update-pct">{downloadPct}%</div>
        {/if}
        <div class="update-steps">
          <span class="update-step" class:active={updatePhase === "downloading"} class:done={updatePhase !== "downloading"}>Download</span>
          <span class="update-step" class:active={updatePhase === "installing" || updatePhase === "ready"} class:done={updatePhase === "restarting"}>Install</span>
          <span class="update-step" class:active={updatePhase === "restarting"}>Restart</span>
        </div>
        {#if updatePhase === "ready"}
          <button class="update-install-btn" onclick={() => installUpdate()}>Install &amp; Restart</button>
        {/if}
      </div>
    </div>
  {/if}

  <aside class="sidebar">
    <div class="brand">
      <img class="logo-img" src="/app-icon.png" alt="Portal Logo"/>
      <div class="brand-text">
        <h2>Portal Protocol</h2>
        <span>dps.report Log Uploader</span>
      </div>
    </div>
    <nav class="nav-links" bind:this={navLinksEl}>
      <span class="nav-tab-indicator" class:visible={tabIndicator.visible} style="left: {tabIndicator.left}px; top: {tabIndicator.top}px; width: {tabIndicator.width}px; height: {tabIndicator.height}px;"></span>
      <button class="nav-btn {activeTab === 'feed' ? 'active' : ''}" onclick={() => activeTab = "feed"}>
        <span class="nav-icon"><i class="fa-solid fa-cloud-arrow-up"></i></span> Uploads Feed
      </button>
      <button class="nav-btn {activeTab === 'folders' ? 'active' : ''}" onclick={() => { activeSessionId = null; activeTab = "folders"; }}>
        <span class="nav-icon"><i class="fa-solid fa-folder"></i></span> Folders
      </button>
      <button class="nav-btn {activeTab === 'tracker' ? 'active' : ''}" onclick={() => activeTab = "tracker"}>
        <span class="nav-icon"><i class="fa-solid fa-list-check"></i></span> Clears
      </button>
      <button class="nav-btn {activeTab === 'analytics' ? 'active' : ''}" onclick={() => { activeTab = "analytics"; loadFullHistory(); }}>
        <span class="nav-icon"><i class="fa-solid fa-chart-line"></i></span> Analytics
      </button>
      <button class="nav-btn {activeTab === 'history' ? 'active' : ''}" onclick={() => { activeTab = "history"; historyPage = 0; loadFullHistory(); }}>
        <span class="nav-icon"><i class="fa-solid fa-clock-rotate-left"></i></span> History Log
      </button>
      <button class="nav-btn {activeTab === 'external' ? 'active' : ''}" onclick={() => activeTab = "external"}>
        <span class="nav-icon"><i class="fa-solid fa-link"></i></span> External Logs
      </button>
      {#if SHOW_SQUAD_PLANNER}
      <button class="nav-btn {activeTab === 'squad' ? 'active' : ''}" onclick={() => activeTab = "squad"}>
        <span class="nav-icon"><i class="fa-solid fa-users"></i></span> Squad Planner
      </button>
      {/if}
    </nav>
    <div class="sidebar-section-divider"></div>
      <div class="sidebar-footer" style="margin-top: auto; display: flex; flex-direction: column; gap: 16px;">
      <nav class="nav-links" style="gap: 0;" bind:this={footerNavEl}>
        <span class="nav-tab-indicator" class:visible={footerIndicator.visible} style="left: {footerIndicator.left}px; top: {footerIndicator.top}px; width: {footerIndicator.width}px; height: {footerIndicator.height}px;"></span>
        <button class="nav-btn {activeTab === 'settings' ? 'active' : ''}" onclick={() => activeTab = "settings"}>
          <span class="nav-icon"><i class="fa-solid fa-gear"></i></span> Settings
        </button>
      </nav>
      <div class="quick-links-section" style="border-top: 1px solid rgba(255, 255, 255, 0.05); padding-top: 8px; margin-top: 0px;">
          <div style="font-size: 10px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--text-muted); font-weight: 700; margin-bottom: 6px;">Quick Links</div>
          <div style="display: flex; flex-direction: column; gap: 6px;">
            <button class="sidebar-quick-link" onclick={() => openExternalUrl('https://dps.report')}>
              <img src="/dpsreport_icon.png" alt="dps.report" /> Visit dps.report
            </button>
            <button class="sidebar-quick-link" onclick={() => openExternalUrl('https://gw2wingman.nevermindcreations.de/')}>
              <img src="/wingman_icon.png" alt="Wingman" /> Wingman Dashboard
            </button>
          </div>
        </div>
    </div>
  </aside>

    <section class="content-area">
    {#if eiRuntimeNotice}
      <div style="display:flex; align-items:center; gap:10px; padding:9px 12px; margin-bottom:10px; background:rgba(245,158,11,0.12); border:1px solid rgba(245,158,11,0.4); border-radius:8px; font-size:12px; color:rgba(255,255,255,0.9);">
        <i class="fa-solid fa-triangle-exclamation" style="color:#f59e0b; font-size:14px;"></i>
        <span style="flex:1;">
          Local combat-log parsing (Elite Insights) needs the free <strong>.NET 10 Desktop Runtime</strong>. Without it, logs still upload but use dps.report instead of full local parsing.
        </span>
        <a href={eiRuntimeNotice.url} target="_blank" rel="noopener noreferrer" style="color:#fbbf24; font-weight:700; text-decoration:none; white-space:nowrap;">Get .NET 10 ↗</a>
        <button type="button" onclick={dismissEiNotice} aria-label="Understood" style="background:rgba(245,158,11,0.25); border:1px solid rgba(245,158,11,0.5); color:#fbbf24; font-size:12px; font-weight:600; padding:4px 10px; border-radius:6px; cursor:pointer; white-space:nowrap;">Understood</button>
      </div>
    {/if}
    <div class="view-stage">
    {#if activeTab === "feed"}
      <div class="view-panel" style="display: flex; flex-direction: column; gap: 20px; height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
        <div class="feed-header-row">
        <div>
          <h2 class="feed-title">Uploads Feed</h2>
          <p class="feed-subtitle">Drag .evtc/.zevtc files here or configure a watch folder in Settings</p>
        </div>
        <FilterBar
                {filters}
                onchange={handleFilterChange}
                bosses={distinctBossOptions(uploads)}
          vlRanks={vlDropdownRanks(filters.cmMode)}
          professions={PROFESSION_OPTIONS}
          professionGroups={PROFESSION_GROUPS}
          showCounts={true}
          resultCount={filteredUploads.length}
          totalCount={uploads.filter(u => !deletedPaths.has(u.file_path)).length}
        />
        <div style="display:inline-flex; align-items:center; gap:8px; flex-wrap:wrap;">
                  <button
                    bind:this={missingScanButton}
                                        class="action-btn missing-scan-btn"
                                        onclick={() => openManageLogs("category")}
                                        title="Manage logs and folders"
                                      >
                                        <i class="fa-solid fa-layer-group" style="margin-right: 4px;"></i>
                                        Manage Logs
                                        {#if missingBadgeVisible}
                                                              <span class="missing-count-badge">{missingBadgeLabel}</span>
                                                            {/if}
                  </button>
                  <button class="action-btn btn-delete" onclick={() => copyAllLinks(filteredUploads)} title="Copy every uploaded link in this view">
            <i class="fa-solid fa-copy" style="margin-right: 4px;"></i> Copy All Links
          </button>
          {#if uploads.length > 0}
            <button class="action-btn btn-delete" style="margin-left: 8px;" onclick={() => openConfirm(
              "Clear Uploads Feed",
              "Remove all logs from the Uploads Feed view? They stay in Uploads History and can be re-added.",
              () => { uploads = []; persistFeed(); }
            )} title="Empty the Feed view (logs remain in History)">
              <i class="fa-solid fa-broom" style="margin-right: 4px;"></i> Clear Feed
            </button>
          {/if}
          {#if !captureSession}
            <button class="action-btn session-start" onclick={startCaptureSession} title="Start a Capture Session — new logs get collected for filing">
              <i class="fa-solid fa-circle-dot" style="margin-right: 4px;"></i> Start Session
            </button>
          {:else}
            <div class="session-pill" class:paused={captureSession.state === "paused"} style={`--session-color: ${sessionColor}`}>
              <span class="session-shimmer"></span>
              <i class="fa-solid {captureSession.state === 'paused' ? 'fa-pause' : 'fa-record-vinyl'}"></i>
              <span class="session-name">{captureSession.name}</span>
              <span class="session-count">{captureSession.logPaths.length}</span>
            </div>
            {#if captureSession.state === "collecting"}
              <button class="action-btn session-pause" onclick={pauseCaptureSession} title="Pause collecting (new logs won't be tagged)">
                <i class="fa-solid fa-pause" style="margin-right: 4px;"></i> Pause
              </button>
            {:else}
              <button class="action-btn session-resume" onclick={resumeCaptureSession} title="Resume collecting">
                <i class="fa-solid fa-play" style="margin-right: 4px;"></i> Resume
              </button>
            {/if}
            <button class="action-btn session-end" onclick={endCaptureSession} title="File collected logs into a Folder">
              <i class="fa-solid fa-folder-plus" style="margin-right: 4px;"></i> End Session
            </button>
          {/if}
        </div>
      </div>

      <div class="manual-bar-inline">
        <span class="manual-bar-label"><i class="fa-solid fa-file-arrow-up"></i> Queue Log</span>
        <div class="manual-bar-input-row">
          <input
            class="manual-bar-input"
            type="text"
            placeholder="Absolute path to .evtc or .zevtc file…"
            bind:value={manualFilePath}
            onkeydown={(e) => {
              if (e.key === 'Enter') {
                const fp = manualFilePath.trim();
                const lower = fp.toLowerCase();
                if (!fp || !(lower.endsWith('.evtc') || lower.endsWith('.zevtc'))) { showToast('Enter a valid .evtc or .zevtc file path.'); return; }
                queueFile(fp);
              }
            }}
          />
          <button class="manual-bar-btn" onclick={() => {
            const fp = manualFilePath.trim();
            const lower = fp.toLowerCase();
            if (!fp || !(lower.endsWith('.evtc') || lower.endsWith('.zevtc'))) { showToast('Enter a valid .evtc or .zevtc file path.'); return; }
            queueFile(fp);
          }} title="Queue this log for upload"><i class="fa-solid fa-upload"></i> Upload</button>
          <button class="manual-bar-browse" onclick={(e) => { e.stopPropagation(); triggerFolderUpload(); }} title="Browse for .evtc / .zevtc files"><i class="fa-solid fa-folder-open"></i></button>
        </div>
      </div>

      {#if selectedLogs.size > 0}
        <div class="copy-toolbar">
          <span class="copy-count">{selectedLogs.size} log{selectedLogs.size > 1 ? 's' : ''} selected</span>
          <button class="btn btn-copy" onclick={() => copySelectedLinks(filteredUploads)} title="Copy links for the selected logs">
            <i class="fa-solid fa-copy" style="margin-right: 4px;"></i> Copy Selected Links
          </button>
          <button class="btn btn-move" onclick={() => moveSelectedToFolder(filteredUploads)} title="Save selected logs into a Folder">
            <i class="fa-solid fa-folder-plus" style="margin-right: 4px;"></i> Move to Folder
          </button>
          <button class="btn btn-discord" onclick={() => showFormatterPanel = !showFormatterPanel}>
            <i class="fa-solid fa-wand-magic-sparkles" style="margin-right: 4px;"></i> Log Formatter
          </button>
          <button class="btn btn-clear" onclick={() => { selectedLogs = new Set(); showFormatterPanel = false; }}>
            <i class="fa-solid fa-xmark" style="margin-right: 4px;"></i> Close
          </button>
        </div>
      {/if}

      <div style="display: flex; gap: 20px; align-items: flex-start; width: 100%;">
        <div style="flex: 1 1 100%; min-width: 0;">
          {#if uploadingLogs.length > 0}
            <div class="active-uploads-float">
              {#each visibleUploads as log (log.file_path)}
                {@const id = cardId(log)}
                {@const isExpanded = !!expanded[id]}
                <div class="float-card card uploading" style="position: relative;" in:fade={{ duration: prefersReducedMotion ? 0 : 200 }}>
                  <div class="upload-progress-top"></div>
                  <button class="log-header" onclick={() => toggleExpand(id)}>
                    <div
                      class="favorite-btn"
                      class:favorited={log.is_favorite === true}
                      role="button"
                      tabindex="0"
                      onclick={(e) => { e.stopPropagation(); toggleFavorite(log.file_path); }}
                      onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.stopPropagation(); toggleFavorite(log.file_path); } }}
                      title={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                      aria-label={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                    >
                      <i class={log.is_favorite === true ? "fa-solid fa-star" : "fa-regular fa-star"}></i>
                    </div>
                    {@render logHeaderLeft(log)}
                    <div class="log-right">
                      <span class="chevron" class:open={isExpanded}>›</span>
                    </div>
                  </button>
                  {@render logFooter(log, () => deleteLogRecord(log.file_path))}
                </div>
              {/each}
              {#if hiddenUploadCount > 0 && !showAllUploads}
                <button class="expand-uploads" onclick={() => showAllUploads = true}>
                  <span>Show {hiddenUploadCount} more</span>
                  <i>↕</i>
                </button>
              {:else if uploadingLogs.length > 2 && showAllUploads}
                <button class="expand-uploads expanded" onclick={() => showAllUploads = false}>
                  <span>Collapse</span>
                  <i>↑</i>
                </button>
              {/if}
            </div>
          {/if}
          {#if filteredUploads.length === 0}
            <div class="empty-state">
              <span class="empty-icon"><i class="fa-solid fa-folder-open"></i></span>
              <h3>No logs match the current filters</h3>
              <p>Try clearing your active filters or drag a new log onto the window.</p>
            </div>
          {:else}
                      {#if filteredUploads.some((log) => log.missing_from_history)}
                        <div class="feed-missing-panel">
                          <div class="feed-missing-title">Missing from History</div>
                          {#each filteredUploads.filter((log) => log.missing_from_history) as log (log.file_path)}
                            <div class="feed-missing-row">
                              <div>
                                <strong>{log.file_name || log.file_path}</strong>
                                <div class="feed-missing-path">{log.file_path}</div>
                              </div>
                              <button
                                class="action-btn btn-delete"
                                onclick={() => deleteLogGroup([log.file_path])}
                                title="Remove this missing entry from the Feed"
                              >
                                <i class="fa-solid fa-trash-can"></i>
                              </button>
                            </div>
                          {/each}
                        </div>
                      {/if}
                      <div class="records-list">
                        {#each groupedFeed as item}
                {#if item.kind === "wing"}
                  {@const wingLogs: UploadRecord[] = item.bossBuckets.flatMap((b: { logs: UploadRecord[] }) => b.logs)}
                  {@const isCollapsed = wingCollapsed[item.wingIdx] !== false}
                  {@const wingAllSelected = isWingFullySelected(wingLogs)}
                  {@const wingDuration = wingLogs.reduce((sum: number, l: UploadRecord) => sum + (l.duration ?? 0), 0)}
                  <div class="wing-block">
                    <div class="wing-header">
                      <input type="checkbox" class="log-select-check" checked={wingAllSelected} onclick={(e) => { e.stopPropagation(); toggleSelectWing(wingLogs); }} title="Select all logs in this wing" />
                      <button class="wing-title-btn" onclick={() => wingCollapsed[item.wingIdx] = !isCollapsed}>
                        <span class="wing-chevron" class:open={!isCollapsed}>›</span>
                        <span class="wing-name">{item.wingName}</span>
                        <span class="wing-count">{wingLogs.length} log{wingLogs.length > 1 ? 's' : ''}</span>
                        {#if wingDuration > 0}
                          <span class="wing-count" style="margin-left: 6px;">⏱️ {formatTotalTime(wingDuration)}</span>
                        {/if}
                      </button>
                        <button class="btn-remove-wing" title="Remove all logs in this group" onclick={() => openConfirm(`Remove "${item.wingName}"?`, `Remove all ${wingLogs.length} log(s) in this group from the Uploads Feed view? They stay in Uploads History.`, () => deleteLogGroup(wingLogs.map((l) => l.file_path)))}>
                          <i class="fa-solid fa-trash-can"></i>
                        </button>
                    </div>

                    {#if !isCollapsed}
                      <div class="wing-body" transition:slide={{ duration: prefersReducedMotion ? 0 : 200 }}>
                        {#each item.bossBuckets as bucket}
                          {@const isBossCollapsed = modalBossCollapsed[bucket.bossKey] === true}
              <div class="wing-boss-header" role="button" tabindex="0" onclick={() => toggleModalBossCollapsed(bucket.bossKey)} onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); toggleModalBossCollapsed(bucket.bossKey); } }} style="cursor: pointer; display: flex; justify-content: flex-start; align-items: center; gap: 6px;">
                <span class="wing-chevron" class:open={!isBossCollapsed}>›</span>
                <span class="wing-boss-label">{bucket.bossName}</span>
              </div>
              {#if !isBossCollapsed}
                          {#each bucket.logs as log (log.file_path)}
                            {@const id = cardId(log)}
                            {@const isExpanded = !!expanded[id]}
                            {@const isSelected = selectedLogs.has(log.file_path)}
                            {@const isCaptured = !!captureSession && captureSession.logPaths.includes(log.file_path)}
                            <div class="log-card card" class:is-favorite={log.is_favorite === true} class:menu-open={activeMenuCard === id} class:is-expanded={isExpanded} class:uploading={log.status === "Uploading"} class:is-selected={isSelected} class:deleting={deletingLogPaths.has(log.file_path)} class:session-captured={isCaptured} class:is-on-hold={log.status === "On Hold"} style="position: relative; cursor: context-menu;" oncontextmenu={(e) => handleLogContextMenu(e, log, false, undefined, () => deleteLogRecord(log.file_path))} role="button" tabindex="0">
                              {#if log.status === "Uploading"}
                                <div class="upload-progress-top"></div>
                              {/if}
                              <button class="log-header" onclick={() => toggleExpand(id)}>
                                <div
                                class="favorite-btn"
                                class:favorited={log.is_favorite === true}
                                role="button"
                                tabindex="0"
                                onclick={(e) => { e.stopPropagation(); toggleFavorite(log.file_path); }}
                                onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.stopPropagation(); toggleFavorite(log.file_path); } }}
                                title={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                                aria-label={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                    >
                                <i class={log.is_favorite === true ? "fa-solid fa-star" : "fa-regular fa-star"}></i>
                    </div>
                    <input type="checkbox" class="log-select-check" checked={isSelected} onclick={(e) => { e.stopPropagation(); toggleSelectLog(log.file_path); }} />
                                {@render logHeaderLeft(log)}
                                <div class="log-right">
                                  <span class="chevron" class:open={isExpanded}>›</span>
                                </div>
                              </button>
                              {@render logFooter(log, () => deleteLogRecord(log.file_path))}
                              {#if isExpanded}
                                {@const groups = log.players ? groupBySubgroup(log.players) : {}}
                                {@const subgroupNums = log.players ? sortedSubgroups(log.players) : []}
                                <div class="squad-section">
                                  <div class="squad-title">Squad Composition</div>
                                  {#if !log.players || log.players.length === 0}
                                    <p class="no-players">No player data available for this log.</p>
                                  {:else}
                                    <div class="subgroups-grid">
                                      {#each subgroupNums as sgNum}
                                        <div class="subgroup-col">
                                          <div class="subgroup-label">Sub {sgNum}</div>
                                          {#each groups[sgNum] as player}
                                            <div class="player-row">
                                  <div class="prof-badge" class:img-loaded={playerIconsLoaded[player.display_name]} style="background-color: {getProfColor(player.profession)};" title="{getSpecName(player)}">
                                    <img src={getProfIcon(player)} alt="" class="prof-icon-img" onload={() => { playerIconsLoaded[player.display_name] = true; }} onerror={(e) => { (e.currentTarget as HTMLImageElement).style.display = 'none'; }} />
                                                <span class="prof-abbr-fallback">{getSpecAbbr(player)}</span>
                                              </div>
                                              <div class="player-info">
                                                <span class="player-name">{#if isCommander(player)}<span class="commander-crown" title="Tank / Commander">👑</span>{/if}{player.display_name}</span>
                                                <span class="player-spec">{player.account}</span>
                                              </div>
                                              {#if player.role}<span class="role-chip role-{player.role.toLowerCase()}">{player.role}</span>{/if}
                                            </div>
                                          {/each}
                                        </div>
                                      {/each}
                                    </div>
                                  {/if}
                                </div>
                              {/if}
                            </div>
                          {/each}
                                     {/if}
 {/each}
                      </div>
                    {/if}
                  </div>
                {:else if item.kind === "group"}
                  {@const catLogs = item.logs}
                  {@const isCollapsed = categoryCollapsed[item.bossName] !== false}
                  {@const catAllSelected = isWingFullySelected(catLogs)}
                  {@const catDuration = catLogs.reduce((sum: number, l: UploadRecord) => sum + (l.duration ?? 0), 0)}
                  <div class="wing-block category-block" class:fractal-block={item.kind === 'group' && item.logs.some((l: UploadRecord) => getEncounterType(l.boss_name, l.num_players, l.is_convergence) === 'fractal')}>
                    <div class="wing-header">
                      <input type="checkbox" class="log-select-check" checked={catAllSelected} onclick={(e) => { e.stopPropagation(); toggleSelectWing(catLogs); }} title="Select all logs in this category" />
                      <button class="wing-title-btn" onclick={() => categoryCollapsed[item.bossName] = !isCollapsed}>
                        <span class="wing-chevron" class:open={!isCollapsed}>›</span>
                        <span class="wing-name">{item.bossName}</span>
                        <span class="wing-count">{catLogs.length} log{catLogs.length > 1 ? 's' : ''}</span>
                        {#if catDuration > 0}
                          <span class="wing-count" style="margin-left: 6px;">⏱️ {formatTotalTime(catDuration)}</span>
                        {/if}
                      </button>
                        <button class="btn-remove-wing" title="Remove all logs in this group" onclick={() => openConfirm(`Remove "${item.bossName}"?`, `Remove all ${catLogs.length} log(s) in this group from the Uploads Feed view? They stay in Uploads History.`, () => deleteLogGroup(catLogs.map((l) => l.file_path)))}>
                          <i class="fa-solid fa-trash-can"></i>
                        </button>
                    </div>

                    {#if !isCollapsed}
                      <div class="wing-body" transition:slide={{ duration: prefersReducedMotion ? 0 : 200 }}>
                        {#each item.bossBuckets as bucket}
                          {@const isBossCollapsed = modalBossCollapsed[bucket.bossKey] === true}
              <div class="wing-boss-header" role="button" tabindex="0" onclick={() => toggleModalBossCollapsed(bucket.bossKey)} onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); toggleModalBossCollapsed(bucket.bossKey); } }} style="cursor: pointer; display: flex; justify-content: flex-start; align-items: center; gap: 6px;">
                <span class="wing-chevron" class:open={!isBossCollapsed}>›</span>
                <span class="wing-boss-label">{bucket.bossName}</span>
              </div>
              {#if !isBossCollapsed}
                        {#each bucket.logs as log (log.file_path)}
                          {@const id = cardId(log)}
                          {@const isExpanded = !!expanded[id]}
                          {@const isSelected = selectedLogs.has(log.file_path)}
                          <div class="log-card card" class:is-favorite={log.is_favorite === true} class:menu-open={activeMenuCard === id} class:is-expanded={isExpanded} class:uploading={log.status === "Uploading"} class:is-selected={isSelected} style="position: relative; cursor: context-menu;" oncontextmenu={(e) => handleLogContextMenu(e, log, false, undefined, () => deleteLogRecord(log.file_path))} role="button" tabindex="0" out:slide={{ duration: prefersReducedMotion ? 0 : 280 }}>
                            {#if log.status === "Uploading"}
                              <div class="upload-progress-top"></div>
                            {/if}
                            <button class="log-header" onclick={() => toggleExpand(id)}>
                              <input type="checkbox" class="log-select-check" checked={isSelected} onclick={(e) => { e.stopPropagation(); toggleSelectLog(log.file_path); }} />
                              {@render logHeaderLeft(log)}
                              <div class="log-right">
                                <span class="chevron" class:open={isExpanded}>›</span>
                              </div>
                            </button>
                            {@render logFooter(log, () => deleteLogRecord(log.file_path))}
                            {#if isExpanded}
                              {@const groups = log.players ? groupBySubgroup(log.players) : {}}
                              {@const subgroupNums = log.players ? sortedSubgroups(log.players) : []}
                              <div class="squad-section">
                                <div class="squad-title">Squad Composition</div>
                                {#if !log.players || log.players.length === 0}
                                  <p class="no-players">No player data available for this log.</p>
                                {:else}
                                  <div class="subgroups-grid">
                                    {#each subgroupNums as sgNum}
                                      <div class="subgroup-col">
                                        <div class="subgroup-label">Sub {sgNum}</div>
                                        {#each groups[sgNum] as player}
                                          <div class="player-row">
                                            <div class="prof-badge" class:img-loaded={playerIconsLoaded[player.display_name]} style="background-color: {getProfColor(player.profession)};" title="{getSpecName(player)}">
                                            <img src={getProfIcon(player)} alt="" class="prof-icon-img" onload={() => { playerIconsLoaded[player.display_name] = true; }} onerror={(e) => { (e.currentTarget as HTMLImageElement).style.display = 'none'; }} />
                                              <span class="prof-abbr-fallback">{getSpecAbbr(player)}</span>
                                            </div>
                                            <div class="player-info">
                                              <span class="player-name">{#if isCommander(player)}<span class="commander-crown" title="Tank / Commander">👑</span>{/if}{player.display_name}</span>
                                              <span class="player-spec">{player.account}</span>
                                            </div>
                                            {#if player.role}<span class="role-chip role-{player.role.toLowerCase()}">{player.role}</span>{/if}
                                          </div>
                                        {/each}
                                      </div>
                                    {/each}
                                  </div>
                                {/if}
                              </div>
                            {/if}
                          </div>
                        {/each}
                                     {/if}
 {/each}
                      </div>
                    {/if}
                  </div>
                {/if}
              {/each}
            </div>
          {/if}
        </div>
      </div>
      </div>
    {:else if activeTab === "analytics"}
      <div class="view-panel" style="display: flex; flex-direction: column; gap: 20px; height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
        <AnalyticsDashboard logs={allHistory} onRefreshHistory={loadFullHistory} isLoading={isHistoryLoading} />
      </div>
    {:else if activeTab === "external"}
      <div class="view-panel" style="display: flex; flex-direction: column; gap: 20px; height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
        <ExternalTab onCheckStats={openExternalStats} onToast={showToast} bossIcon={getBossIcon} />
      </div>
    {:else if activeTab === "tracker"}
      <div class="view-panel" style="display: flex; flex-direction: column; gap: 20px; height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
        <ApiTracker accounts={gw2_accounts} onSaveAccounts={(val) => { gw2_accounts = val; }} uploadedLogs={allHistory} />
      </div>
    {:else if activeTab === "history"}
      <div class="view-panel history-view-panel" style="height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
        {#if selectedLogs.size > 0}
          <div class="copy-toolbar history-selection-toolbar">
            <span class="copy-count">{selectedLogs.size} log{selectedLogs.size > 1 ? 's' : ''} selected</span>
            <button class="btn btn-copy" onclick={() => copySelectedLinks(filteredHistory)} title="Copy links for the selected logs">
              <i class="fa-solid fa-copy" style="margin-right: 4px;"></i> Copy Selected Links
            </button>
            <button class="btn btn-move" onclick={() => moveSelectedToFolder(filteredHistory)} title="Save selected logs into a Folder">
              <i class="fa-solid fa-folder-plus" style="margin-right: 4px;"></i> Move to Folder
            </button>
            <button class="btn btn-discord" onclick={() => showFormatterPanel = !showFormatterPanel}>
              <i class="fa-solid fa-wand-magic-sparkles" style="margin-right: 4px;"></i> Log Formatter
            </button>
            <button class="btn btn-clear" onclick={() => selectedLogs = new Set()}>
              <i class="fa-solid fa-xmark" style="margin-right: 4px;"></i> Clear Selection
            </button>
          </div>
        {/if}


        <div class="history-view-content">
        <!-- repair badge UI removed -->
        <div class="feed-header-row">
        <div>
          <h2 class="feed-title">Uploads History</h2>
        </div>
        <FilterBar
                {filters}
                onchange={handleFilterChange}
                bosses={distinctBossOptions(allHistory)}
          vlRanks={vlDropdownRanks(filters.cmMode)}
          professions={PROFESSION_OPTIONS}
          professionGroups={PROFESSION_GROUPS}
          showCounts={true}
                    resultCount={historyFilteredTotal}
                    totalCount={allHistory.length}
        />
        <div>
          <button class="action-btn btn-delete" onclick={() => copyAllLinks(filteredHistory)} title="Copy every uploaded link in history">
                      <i class="fa-solid fa-copy" style="margin-right: 4px;"></i> Copy All Links
                    </button>
                    <button class="action-btn btn-delete" style="font-size: 11px; padding: 6px 12px; margin-left: 8px;" disabled={unparseableFailedLogs.length === 0} onclick={deleteUnparseableFailedLogs} title="Delete failed logs that EI/dps.report cannot parse or reject, including their files">
                      <i class="fa-solid fa-trash-can" style="margin-right: 4px;"></i> Delete Unparseable Failed Logs ({unparseableFailedLogs.length})
                    </button>
                    <button class="action-btn btn-delete" style="font-size: 11px; padding: 6px 12px; margin-left: 8px;" onclick={clearAllHistory}>
            <i class="fa-solid fa-trash-can" style="margin-right: 4px;"></i> Clear All History
          </button>
        </div>
      </div>



      {#if filteredHistory.length === 0}
        <div class="empty-state card">
          <div class="empty-icon"><i class="fa-solid fa-clock-rotate-left"></i></div>
          {#if allHistory.length === 0}
            <h3>History is empty</h3>
            <p>Successful and failed uploads will show up here permanently across app launches.</p>
          {:else}
            <h3>No logs match the current filters</h3>
            <p>Adjust or clear the filters above to see more results.</p>
          {/if}
        </div>
      {:else}
        <div class="records-list">
          {#each pagedHistory as log (log.file_path)}
          {@const id = cardId(log)}
          {@const isExpanded = !!expanded[id]}
          {@const isSelected = selectedLogs.has(log.file_path)}
          <div class="log-card card" class:is-favorite={log.is_favorite === true} class:menu-open={activeMenuCard === id} class:is-expanded={isExpanded} class:uploading={log.status === "Uploading"} class:is-selected={isSelected} style="position: relative; cursor: context-menu;" oncontextmenu={(e) => handleLogContextMenu(e, log, false, undefined, () => deleteLogRecord(log.file_path))} role="button" tabindex="0" out:slide={{ duration: prefersReducedMotion ? 0 : 280 }}>
            {#if log.status === "Uploading"}
              <div class="upload-progress-top"></div>
            {/if}
              <button class="log-header" onclick={() => toggleExpand(id)}>
                <div
                class="favorite-btn"
                class:favorited={log.is_favorite === true}
                role="button"
                tabindex="0"
                onclick={(e) => { e.stopPropagation(); toggleFavorite(log.file_path); }}
                onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.stopPropagation(); toggleFavorite(log.file_path); } }}
                title={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                aria-label={log.is_favorite === true ? "Remove from favorites" : "Add to favorites"}
                    >
                <i class={log.is_favorite === true ? "fa-solid fa-star" : "fa-regular fa-star"}></i>
                    </div>
                    <input type="checkbox" class="log-select-check" checked={isSelected} onclick={(e) => { e.stopPropagation(); toggleSelectLog(log.file_path); }} />
                {@render logHeaderLeft(log)}
                <div class="log-right">
                  {#if getEncounterType(log.boss_name, log.num_players, log.is_convergence) !== 'convergence'}
                    <span class="chevron" class:open={isExpanded}>›</span>
                  {/if}
                </div>
              </button>
              {@render logFooter(log, () => deleteHistoryLog(log.file_path))}
              {#if isExpanded && getEncounterType(log.boss_name, log.num_players, log.is_convergence) !== 'convergence'}
                {@const groups = log.players ? groupBySubgroup(log.players) : {}}
                {@const subgroupNums = log.players ? sortedSubgroups(log.players) : []}
                <div class="squad-section">
                  <div class="squad-title">Squad Composition</div>
                  {#if !log.players || log.players.length === 0}
                    <p class="no-players">No player data available for this log.</p>
                  {:else}
                    <div class="subgroups-grid">
                      {#each subgroupNums as sgNum}
                        <div class="subgroup-col">
                          <div class="subgroup-label">Sub {sgNum}</div>
                          {#each groups[sgNum] as player}
                            <div class="player-row">
                              <div class="prof-badge" class:img-loaded={playerIconsLoaded[player.display_name]} style="background-color: {getProfColor(player.profession)};" title="{getSpecName(player)}">
                                <img src={getProfIcon(player)} alt="" class="prof-icon-img" onload={() => { playerIconsLoaded[player.display_name] = true; }} onerror={(e) => { (e.currentTarget as HTMLImageElement).style.display = 'none'; }} />
                                <span class="prof-abbr-fallback">{getSpecAbbr(player)}</span>
                              </div>
                              <div class="player-info">
                                <span class="player-name">{#if isCommander(player)}<span class="commander-crown" title="Tank / Commander">👑</span>{/if}{player.display_name}</span>
                                <span class="player-spec">{player.account}</span>
                              </div>
                              {#if player.role}<span class="role-chip role-{player.role.toLowerCase()}">{player.role}</span>{/if}
                            </div>
                          {/each}
                        </div>
                      {/each}
                    </div>
                  {/if}
                </div>
              {/if}
            </div>
          {/each}
        </div>
        <div class="pagination-container" style="position: sticky; bottom: 0; z-index: 5; display: flex; align-items: center; justify-content: center; gap: 12px; margin-top: 20px; padding: 14px; background: rgba(15, 16, 28, 0.95); backdrop-filter: blur(8px); border: 1px solid rgba(99, 102, 241, 0.2); border-radius: 8px; box-shadow: 0 -4px 20px rgba(0, 0, 0, 0.4);">
          <button class="action-btn" onclick={() => historyPage = 0} disabled={historyPage === 0}>« First</button>
          <button class="action-btn" onclick={() => historyPage = Math.max(0, historyPage - 1)} disabled={historyPage === 0}>‹ Prev</button>
          <span style="font-size: 12px; color: rgba(255,255,255,0.7); font-weight: 500;">
            Page {historyPage + 1} of {Math.max(1, Math.ceil(historyTotalCount / historyLimit))} ({historyTotalCount}{historyHasMore ? "+" : ""} total logs)
          </span>
          <button class="action-btn" onclick={() => historyPage = historyPage + 1} disabled={(historyPage + 1) * historyLimit >= historyTotalCount}>Next ›</button>
          <button class="action-btn" onclick={() => historyPage = Math.max(0, Math.ceil(historyTotalCount / historyLimit) - 1)} disabled={(historyPage + 1) * historyLimit >= historyTotalCount}>Last »</button>
        </div>
      {/if}
        </div>
      </div>
    {:else if SHOW_SQUAD_PLANNER && activeTab === "squad"}
      <PlannerTab prefersReducedMotion={prefersReducedMotion} />
    {:else if activeTab === "tracker"}
      <div class="view-panel" style="display: flex; flex-direction: column; gap: 20px; height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
        <AnalyticsDashboard logs={allHistory} onRefreshHistory={loadFullHistory} isLoading={isHistoryLoading} />
      </div>
    {:else if activeTab === "settings"}
      <div class="view-panel" style="display: flex; flex-direction: column; gap: 20px; height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
        <div class="page-header">
        <h1>Configuration</h1>
        <p>Manage watch folder, tokens, and integrations</p>
      </div>
      <div class="settings-stack">
        <!-- keep empty -->

        <!-- ─── CARD: Logs & Sources ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-folder-tree"></i></span>
            <div class="settings-card-titles">
              <h3>Logs &amp; Sources</h3>
              <p>Where logs come from and where they go.</p>
            </div>
          </header>
          <div class="settings-card-body">
            <div class="form-group">
              <label for="logs-dir">ArcDPS Logs Directory</label>
              <div style="display: flex; gap: 8px;">
                <input id="logs-dir" type="text" placeholder="e.g. C:\\Users\\...\\Documents\\Guild Wars 2\\addons\\arcdps\\arcdps.cbtlogs" bind:value={logs_directory} style="flex: 1;"/>
                <button class="action-btn" onclick={() => triggerFolderUpload()} style="padding: 0 16px;"><i class="fa-solid fa-folder-open"></i> Browse</button>
              </div>
              <span class="help">The folder where ArcDPS saves <code>.evtc</code> or <code>.zevtc</code> combat logs.</span>
            </div>
            <div class="form-group">
              <label for="dps-token">dps.report User Token <span class="optional">(optional)</span></label>
              <div style="display: flex; gap: 8px;">
                <input id="dps-token" type={showDpsToken ? "text" : "password"} placeholder="Your dps.report token..." bind:value={dps_report_token} style="flex: 1;"/>
                <button class="action-btn" type="button" onclick={() => (showDpsToken = !showDpsToken)} style="padding: 0 12px;" title={showDpsToken ? "Hide token" : "Show token"}>
                  <i class="fa-solid {showDpsToken ? 'fa-eye-slash' : 'fa-eye'}"></i>
                </button>
              </div>
              <span class="help">Links uploads to your dps.report account for persistent storage.</span>
            </div>

            <div class="form-checkbox" style="margin-top: 12px;">
              <input id="wvw-watch" type="checkbox" bind:checked={wvw_enabled}/>
              <label for="wvw-watch">Show World vs World (WvW) Logs</label>
              <span class="help" style="display: block; margin-top: 2px;">When off (default), WvW logs are ignored entirely. When on, they appear as a separate "World vs World" group and are excluded from Wingman uploads.</span>
            </div>

          </div>
        </section>



        <!-- ─── CARD: Integrations ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-plug"></i></span>
            <div class="settings-card-titles">
              <h3>Integrations</h3>
              <p>Connect Portal Protocol to external services.</p>
            </div>
          </header>
          <div class="settings-card-body">

            <div class="form-group" style="border-top: 1px solid rgba(255,255,255,0.05); padding-top: 16px; margin-top: 8px;">
              <div class="form-checkbox" style="margin-bottom: 8px;">
                <button type="button" class="action-btn" title={wingman_enabled ? "Disable Wingman uploads" : "Enable Wingman uploads"} style="display: inline-flex; align-items: center; gap: 6px; min-width: 240px; justify-content: center; background: {wingman_enabled ? 'var(--accent)' : 'rgba(255,255,255,0.08)'}; color: {wingman_enabled ? '#fff' : 'var(--foreground)'}; border: 1px solid {wingman_enabled ? 'var(--accent)' : 'var(--border)'}; box-shadow: {wingman_enabled ? '0 0 12px color-mix(in srgb, var(--accent) 45%, transparent)' : 'none'}; transition: background 0.15s ease, box-shadow 0.15s ease, transform 0.1s ease; border-radius: 8px;" onclick={() => { wingman_enabled = !wingman_enabled; if (!wingman_enabled) { wingmanQueue = []; wingmanQueueRunning = false; wingmanDrawerOpen = false; } }}>
                  <span style="position: relative; display: inline-flex; align-items: center;">
                    <img src="/wingman_icon.png" alt="" style="width: 16px; height: 16px; vertical-align: middle;" />
                  </span>
                  {wingman_enabled ? "Disable" : "Enable"} Uploads to GW2 Wingman
                </button>
                {#if wingman_enabled && wingman_accounts.length > 1}
                  <span style="display: block; margin-top: 4px; font-size: 11px; color: var(--text-muted);">Linked: {wingman_accounts[0]}</span>
                {/if}
              </div>
              {#if wingman_enabled}
                <div style="padding-left: 24px; margin-top: 8px; animation: slideDown 0.15s ease-out;">
                  <label for="wingman-acc" style="display: block; font-size: 11px; color: var(--text-muted); margin-bottom: 4px;">GW2 Account Name</label>
                  <input id="wingman-acc" type="text" placeholder="e.g. Username.1234" bind:value={wingman_account} style="width: 100%; max-width: 320px; background: rgba(0,0,0,0.2); border: 1px solid rgba(255,255,255,0.1); padding: 6px; border-radius: 4px; color: white; font-size: 11px; outline: none;"/>
                  <span class="help" style="display: block; margin-top: 4px;">Required by Wingman to link combat uploads directly to your account dashboard.</span>
                  <div style="margin-top: 8px;">
                    <span style="display: block; font-size: 11px; color: var(--text-muted); margin-bottom: 4px;">Alt accounts (primary on top)</span>
                    {#if wingman_accounts.length > 0}
                      {@const connectedCount = wingman_accounts.filter(a => gw2_accounts.some(g => g.name.toLowerCase().includes(a.toLowerCase()))).length}
                      <div style="display: inline-flex; align-items: center; gap: 6px; margin-bottom: 6px; padding: 2px 8px; border-radius: 10px; background: rgba(255,255,255,0.06); border: 1px solid var(--border); font-size: 10px; color: var(--text-muted);">
                        <i class="fa-solid fa-circle-check" style="color: #34d399;"></i>
                        {connectedCount} of {wingman_accounts.length} connected to Clears
                      </div>
                    {/if}
                    <div style="display: flex; gap: 6px; margin-bottom: 6px;">
                      <input type="text" placeholder="e.g. Username.1234" bind:value={newWingmanAccount} style="flex: 1; max-width: 320px; background: rgba(0,0,0,0.2); border: 1px solid rgba(255,255,255,0.1); padding: 6px; border-radius: 4px; color: white; font-size: 11px; outline: none;"/>
                      <button onclick={() => { if (newWingmanAccount.trim()) { const v = newWingmanAccount.trim(); if (!wingman_accounts.includes(v)) { wingman_accounts = [...wingman_accounts, v]; newWingmanAccount = ""; } } }} style="padding: 6px 12px; font-size: 11px; border-radius: 4px; border: 1px solid var(--border); background: var(--card); color: var(--foreground); cursor: pointer;">Add</button>
                    </div>
                    {#if newWingmanAccount.trim() && !gw2_accounts.some(g => g.name.toLowerCase().includes(newWingmanAccount.trim().toLowerCase()))}
                      <span style="display: block; font-size: 10px; color: #fbbf24; margin-bottom: 6px;">Not found in Clears tab — add it there to enable clear tracking.</span>
                    {/if}
                    {#if wingman_accounts.length === 0}
                      <div style="display: flex; align-items: center; gap: 8px; padding: 8px 10px; background: rgba(255,255,255,0.04); border: 1px dashed var(--border); border-radius: 6px; margin-bottom: 6px;">
                        <img src="/wingman_icon.png" alt="" style="width: 16px; height: 16px; opacity: 0.6;" />
                        <span style="font-size: 11px; color: var(--text-muted);">Add your main GW2 account to enable Wingman uploads.</span>
                      </div>
                    {/if}
                    {#each wingman_accounts as acc, i}
                      <div style="display: flex; align-items: center; gap: 6px; margin-bottom: 4px;">
                        <span style="display: inline-flex; align-items: center; justify-content: center; width: 16px; height: 16px; flex-shrink: 0;" title={gw2_accounts.some(a => a.name.toLowerCase().includes(acc.toLowerCase())) ? "Connected to Clears tab" : "Not in Clears tab"}>
                          <i class="fa-solid {gw2_accounts.some(a => a.name.toLowerCase().includes(acc.toLowerCase())) ? 'fa-circle-check' : 'fa-circle-xmark'}" style="font-size: 12px; color: {gw2_accounts.some(a => a.name.toLowerCase().includes(acc.toLowerCase())) ? '#34d399' : '#f87171'};"></i>
                        </span>
                        <span style="flex: 1; max-width: 260px; font-size: 11px; color: white; overflow: hidden; text-overflow: ellipsis; white-space: nowrap;">{i === 0 ? "★ Primary: " : ""}{acc}</span>
                        <button onclick={() => { if (i > 0) { const a = [...wingman_accounts]; [a[i-1], a[i]] = [a[i], a[i-1]]; wingman_accounts = a; } }} disabled={i === 0} style="font-size: 10px; padding: 2px 8px; border-radius: 4px; border: 1px solid var(--border); background: var(--card); color: var(--foreground); cursor: pointer; opacity: {i === 0 ? 0.4 : 1};">↑</button>
                        <button onclick={() => { if (i < wingman_accounts.length - 1) { const a = [...wingman_accounts]; [a[i], a[i+1]] = [a[i+1], a[i]]; wingman_accounts = a; } }} disabled={i === wingman_accounts.length - 1} style="font-size: 10px; padding: 2px 8px; border-radius: 4px; border: 1px solid var(--border); background: var(--card); color: var(--foreground); cursor: pointer; opacity: {i === wingman_accounts.length - 1 ? 0.4 : 1};">↓</button>
                        <button onclick={() => { if (i > 0) { wingman_accounts = wingman_accounts.filter((_, idx) => idx !== i); } }} disabled={i === 0} style="font-size: 10px; padding: 2px 8px; border-radius: 4px; border: 1px solid var(--border); background: var(--card); color: var(--accent); cursor: pointer; opacity: {i === 0 ? 0.4 : 1};">✕</button>
                      </div>
                    {/each}
                    <span class="help" style="display: block; margin-top: 4px;">First account is primary. Use arrows to reorder.</span>
                  </div>
                </div>
              {/if}
            </div>
          </div>

            <div class="form-group wh-group">
              <span class="group-label" style="margin-left: 12px;">Discord Webhooks <span class="optional">(optional)</span></span>
              <div class="wh-top-actions" style="margin-left: 12px;">
                <button class="wh-add" onclick={() => { discord_webhooks = [...discord_webhooks, { id: `wh_${Date.now()}_${Math.random().toString(36).slice(2,7)}`, label: "", url: "", enabled: true, mention_roles: [], thread_id: null, filters: { kinds: [], outcomes: [], only_cm: null, only_lcm: null, bosses: [] }, _collapsed: false, _showAdvanced: false }]; }}>
                  <i class="fa-solid fa-plus"></i> Add Webhook
                </button>
                <button class="wh-log-btn" title="View the webhook delivery audit log" onclick={() => openWebhookLog()}>
                  <i class="fa-solid fa-clipboard-list"></i> Webhook Log
                </button>
                <button class="wh-resend-btn" title="Re-fire any queued (outage) posts and history records still pending delivery" onclick={() => resendFailedWebhooks()} disabled={resendingWebhooks}>
                  <i class="fa-solid fa-rotate-right"></i> {resendingWebhooks ? "Resending…" : "Resend failed"}
                </button>
              </div>
              <div class="wh-list">
                {#if discord_webhooks.length === 0}
                  <div class="wh-empty">
                    <i class="fa-solid fa-bell-slash"></i>
                    <p class="wh-empty-title">No webhooks yet</p>
                    <span class="wh-empty-sub">Add one to post upload embeds to Discord. Use “+ Add Webhook” above.</span>
                  </div>
                {:else}

                <!-- ═══════════════════════════════════════════════════════════════════════
                     WEBHOOK CARDS — each card = one Discord destination
                     State: wh._collapsed, wh._showFilters, wh._roleFormOpen, wh.enabled
                     Mentions: mention_roles[] → joined into Discord `content` payload
                     Thread:   wh.thread_id → appended as ?thread_id=<id> to POST URL
                     ═══════════════════════════════════════════════════════════════════════ -->
                {#each discord_webhooks as wh, i (wh.id)}
                  <div class="wh-card" class:collapsed={wh._collapsed}>
                    <div class="wh-card-head">
                      <button class="wh-chev" class:collapsed={wh._collapsed} title={wh._collapsed ? "Expand" : "Collapse"} onclick={() => { suppressDirty = true; wh._collapsed = !wh._collapsed; discord_webhooks = [...discord_webhooks]; }} aria-label="Collapse or expand">
                        <i class="fa-solid fa-chevron-down"></i>
                      </button>
                      <button class="wh-toggle" class:on={wh.enabled} title={wh.enabled ? "Enabled" : "Disabled"} onclick={(e) => { e.stopPropagation(); wh.enabled = !wh.enabled; discord_webhooks = [...discord_webhooks]; }} aria-label="Toggle webhook">
                        {wh.enabled ? "ON" : "OFF"}
                      </button>
                      {#if wh._collapsed}
                      <span class="wh-card-name">{wh.label?.trim() || "Unnamed webhook"}</span>
                      <span class="wh-collapsed-chips">
                        {#if wh.thread_id}<span class="wh-chip wh-chip-thread">Thread</span>{/if}
                        {#if !wh.thread_id && wh.url?.trim()}<span class="wh-chip wh-chip-channel">Channel</span>{/if}
                        {#if !wh.url?.trim()}<span class="wh-chip wh-chip-empty">No link</span>{/if}
                        {#if wh.filters.kinds.length && wh.filters.kinds.length < 5}{#each wh.filters.kinds as k}<span class="wh-chip wh-chip-type">{k.charAt(0).toUpperCase() + k.slice(1)}</span>{/each}{/if}
                        {#if wh.filters.outcomes.length === 1}<span class="wh-chip wh-chip-outcome">{wh.filters.outcomes[0].charAt(0).toUpperCase() + wh.filters.outcomes[0].slice(1)}</span>{/if}
                        {#if wh.mention_roles?.length}<span class="wh-chip wh-chip-ping">{wh.mention_roles.length} ping{wh.mention_roles.length > 1 ? "s" : ""}</span>{/if}
                        {#if wh.filters?.only_cm === true}<span class="wh-chip wh-chip-cm">CM</span>{/if}
                        {#if wh.filters?.only_cm === false}<span class="wh-chip wh-chip-nocm">non-CM</span>{/if}
                        {#if wh.filters?.only_lcm === true}<span class="wh-chip wh-chip-lcm">LCM</span>{/if}
                      </span>
                      {:else}
                      <input class="wh-label" type="text" placeholder="Webhook Name" bind:value={wh.label} />
                      {/if}

                      <div class="wh-head-actions">

                        <button class="wh-dup" title="Duplicate this webhook (same filters/mention, blank thread)" onclick={() => duplicateWebhook(wh, i)}>
                          <i class="fa-solid fa-copy"></i>
                        </button>
                        <button class="wh-del" title="Remove webhook" onclick={() => { pendingDeleteWh = wh.id; }} aria-label="Remove webhook">
                          <i class="fa-solid fa-xmark"></i>
                        </button>
                      </div>
                    </div>
                    {#if pendingDeleteWh === wh.id}
                    <div class="wh-delete-confirm">
                      <span>Delete this webhook?</span>
                      <div class="wh-delete-confirm-actions">
                        <button class="wh-delete-cancel" onclick={() => { pendingDeleteWh = null; }}>Cancel</button>
                        <button class="wh-delete-confirm-btn" onclick={() => { discord_webhooks = discord_webhooks.filter((w) => w.id !== wh.id); pendingDeleteWh = null; }}>Delete</button>
                      </div>
                    </div>
                    {/if}
                    {#if !wh._collapsed}
                    <div class="wh-card-body">
                      <div class="wh-row wh-fields">
                        <div class="wh-field wh-field-url">
                          <label for="webhook-url">Webhook link</label>
                          <input id="webhook-url" class="wh-url" class:invalid={!!wh.url?.trim() && !whUrlValid(wh.url)} type="text" placeholder="https://discord.com/api/webhooks/..." bind:value={wh.url} />
                          <div class="wh-url-actions">
                            <button class="wh-test" title="Send a test embed to verify this webhook" onclick={async (e) => { e.stopPropagation(); await testWebhook(wh); }}><i class="fa-solid fa-paper-plane"></i> Test</button>
                            {#if whTest[wh.id]?.status === 'testing'}<span class="wh-status-inline">Testing…</span>{/if}
                            {#if whTest[wh.id]?.status === 'ok'}<span class="wh-status-inline wh-status-ok">✓ {whTest[wh.id].msg}</span>{/if}
                            {#if whTest[wh.id]?.status === 'err'}<span class="wh-status-inline wh-status-err">✗ {whTest[wh.id].msg}</span>{/if}
                          </div>
                          <div class="wh-field wh-field-thread">
                      <div class="wh-thread-label">
                        <span class="wh-thread-name">Thread ID</span>
                        <span class="wh-thread-badge">Optional</span>
                      </div>
                      <div class="wh-thread-input">
                        <input class="wh-thread" type="text" placeholder="optional e.g. 1234567890" bind:value={wh.thread_id} title="Optional Discord thread ID. When set, posts land inside that thread instead of the channel root. Append ?thread_id=<id> to the webhook URL." />
                        <button class="wh-help-btn" type="button" title="How do I get a Thread ID?" onclick={() => { whThreadHelp = { ...whThreadHelp, [wh.id]: !whThreadHelp[wh.id] }; }}><i class="fa-solid fa-question"></i></button>
                      </div>
                    </div>

                        </div>
                        <div class="wh-field wh-field-mention">
                          <div class="wh-field-label">Ping Roles
                            <span class="wh-subtle">— named Discord role pings (optional)</span>
                          </div>
                          {#if Array.isArray(wh.mention_roles) && wh.mention_roles.length}
                            <div class="wh-roles-list">
                              {#each wh.mention_roles as role, ri (wh.id + ":" + ri)}
                                {@const editKey = wh.id + ":" + ri}
                                <span class="wh-role-tag" title={role.token}>
                                  <span class="wh-role-name" role="button" tabindex="0" onclick={() => { whRoleEdit = { ...whRoleEdit, [editKey]: { label: role.label ?? "", raw: role.token ?? "" } }; }} onkeydown={(e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); whRoleEdit = { ...whRoleEdit, [editKey]: { label: role.label ?? "", raw: role.token ?? "" } }; } }}>{role.label}</span>
                                  <button class="wh-role-del" type="button" title="Delete" onclick={() => deleteRole(wh, ri)}>×</button>
                                </span>
                              {/each}
                              <button class="wh-role-add-toggle" type="button" onclick={() => { wh._roleFormOpen = true; whRoleDraft = { ...whRoleDraft, [wh.id]: { label: "", raw: "" } }; }}>+ Add ping role</button>
                            </div>
                          {:else}
                            <button class="wh-role-add-toggle" type="button" onclick={() => { wh._roleFormOpen = true; whRoleDraft = { ...whRoleDraft, [wh.id]: { label: "", raw: "" } }; }}>+ Add ping role</button>
                          {/if}
                          {#if wh._roleFormOpen}
                          <div class="wh-roles-add">
                            <input class="wh-role-label" type="text" placeholder="Name (e.g. Raid)" value={(whRoleDraft[wh.id] ?? {}).label ?? ""} oninput={(e) => { whRoleDraft = { ...whRoleDraft, [wh.id]: { label: e.currentTarget.value, raw: (whRoleDraft[wh.id] ?? {}).raw ?? "" } }; }} />
                            <input class="wh-role-id" type="text" placeholder="Role or user ID" value={(whRoleDraft[wh.id] ?? {}).raw ?? ""} oninput={(e) => { whRoleDraft = { ...whRoleDraft, [wh.id]: { label: (whRoleDraft[wh.id] ?? {}).label ?? "", raw: e.currentTarget.value } }; }} onkeydown={(e) => { if (e.key === "Enter") { e.preventDefault(); addRole(wh); } }} />
                            <button class="wh-role-add-btn" type="button" onclick={() => addRole(wh)} disabled={!(whRoleDraft[wh.id] ?? {}).raw?.trim()}>Add</button>
                            <button class="wh-role-cancel-btn" type="button" onclick={() => { wh._roleFormOpen = false; whRoleDraft = { ...whRoleDraft, [wh.id]: { label: "", raw: "" } }; }}>Cancel</button>
                          </div>
                          {/if}
                          <div class="wh-section-divider"></div>
                          <div class="wh-global-mentions">
                            <span class="wh-global-label">Global mentions</span>
                            <div class="wh-mention-chips">
                              <button class="wh-mention-chip" type="button" onmousedown={(e) => e.preventDefault()} onclick={() => insertMention(wh, "@everyone")}>@everyone</button>
                              <button class="wh-mention-chip" type="button" onmousedown={(e) => e.preventDefault()} onclick={() => insertMention(wh, "@here")}>@here</button>
                            </div>
                          </div>
                        </div>
                    
                  </div>
              {#if !!wh.url?.trim() && !whUrlValid(wh.url)}
                <div class="wh-status wh-status-invalid">
                  ⚠ Invalid webhook URL
                </div>
              {/if}
              {#if whThreadHelp[wh.id]}
                <div class="wh-thread-help">Enable <b>Developer Mode</b> (User Settings → Advanced), right-click the thread, then <b>Copy Thread ID</b>. Paste it above.</div>
              {/if}
              {#if wh.filters && (wh.filters.kinds.length || wh.filters.outcomes.length || wh.filters.only_cm !== null || wh.filters.only_lcm !== null || wh.filters.bosses.length)}
                <div class="wh-filter-summary">
                  {#each wh.filters.kinds as k}<span class="wh-fchip">{k}</span>{/each}
                  {#each wh.filters.outcomes as o}<span class="wh-fchip">{o}</span>{/each}
                  {#if wh.filters.only_cm === true}<span class="wh-fchip">CM</span>{/if}
                  {#if wh.filters.only_cm === false}<span class="wh-fchip">non-CM</span>{/if}
                  {#if wh.filters.only_lcm === true}<span class="wh-fchip">LCM</span>{/if}
                  {#if wh.filters.bosses[0]}<span class="wh-fchip">boss: {wh.filters.bosses[0]}</span>{/if}
                </div>
              {/if}
<div class="wh-presets">
                  <button class="wh-preset" onclick={() => { wh.filters.kinds = ['raid', 'strike', 'fractal', 'convergence', 'golem', 'wvw']; wh.filters.outcomes = ['kill', 'wipe']; wh.filters.only_cm = null; wh.filters.only_lcm = null; discord_webhooks = [...discord_webhooks]; }}>All</button>
                  <button class="wh-preset" onclick={() => { wh.filters.kinds = ['raid']; wh.filters.outcomes = ['kill', 'wipe']; wh.filters.only_cm = null; wh.filters.only_lcm = null; discord_webhooks = [...discord_webhooks]; }}>Raids</button>
                  <button class="wh-preset" onclick={() => { wh.filters.kinds = ['strike']; wh.filters.outcomes = ['kill', 'wipe']; wh.filters.only_cm = null; wh.filters.only_lcm = null; discord_webhooks = [...discord_webhooks]; }}>Strikes</button>
                  <button class="wh-preset" onclick={() => { wh.filters.kinds = ['raid', 'strike', 'fractal', 'convergence', 'golem']; wh.filters.outcomes = ['kill', 'wipe']; wh.filters.only_cm = true; wh.filters.only_lcm = null; discord_webhooks = [...discord_webhooks]; }}>CM</button>
                </div>
                <button class="wh-filters-header" onclick={() => { suppressDirty = true; wh._showFilters = !wh._showFilters; discord_webhooks = [...discord_webhooks]; }}>
                  <i class="fa-solid fa-filter"></i> More filters
                </button>
                {#if wh._showFilters}
                <div class="wh-filters-body">
                  <div class="wh-filter-row wh-filter-row-type">
                    <span class="wh-filter-label">Type</span>
                    <div class="chip-group">
                      {#each ["raid", "strike", "fractal", "convergence", "golem", "wvw"] as k}
                        <button class="chip chip-type" class:on={wh.filters.kinds.includes(k)} onclick={() => { toggleArr(wh.filters.kinds, k); discord_webhooks = [...discord_webhooks]; }}>{k}</button>
                      {/each}
                    </div>
                  </div>
                  <div class="wh-filter-row wh-filter-row-outcome">
                    <span class="wh-filter-label">Outcome</span>
                    <div class="chip-group">
                      {#each ["kill", "wipe"] as o}
                        <button class="chip chip-outcome" class:on={wh.filters.outcomes.includes(o)} onclick={() => { toggleArr(wh.filters.outcomes, o); discord_webhooks = [...discord_webhooks]; }}>{o}</button>
                      {/each}
                    </div>
                  </div>
                  <div class="wh-filter-row wh-filter-row-mode">
                    <span class="wh-filter-label">Mode</span>
                    <div class="chip-group">
                      <button class="chip chip-mode" class:on={wh.filters.only_cm === true} onclick={() => { wh.filters.only_cm = wh.filters.only_cm === true ? null : true; discord_webhooks = [...discord_webhooks]; }}>CM</button>
                      <button class="chip chip-mode" class:on={wh.filters.only_cm === false} onclick={() => { wh.filters.only_cm = wh.filters.only_cm === false ? null : false; discord_webhooks = [...discord_webhooks]; }}>non-CM</button>
                      <button class="chip chip-lcm" class:on={wh.filters.only_lcm === true} onclick={() => { wh.filters.only_lcm = wh.filters.only_lcm === true ? null : true; discord_webhooks = [...discord_webhooks]; }}>LCM</button>
                    </div>
                  </div>
                  <div class="wh-filter-row wh-filter-row-boss">
                    <span class="wh-filter-label">Boss</span>
                    <input class="wh-boss" type="text" placeholder="substring e.g. ura (optional)" bind:value={wh.filters.bosses[0]} oninput={() => { wh.filters.bosses = wh.filters.bosses[0] ? [wh.filters.bosses[0]] : []; }} />
                  </div>
                  <span class="help">Empty filters = post everything. Selected filters are AND-ed; within a row, any match counts.</span>
                </div>
              {/if}
              </div>
            {/if}
              </div>
            {/each}
            {/if}
          </div>
          <span class="help" style="display: block; margin-top: 8px; margin-left: 12px;">Posts a rich embed to each enabled channel on every upload. Legacy single URL (if any) was migrated into this list.</span>
          </div>
        </section>

        <!-- ─── CARD: Behavior ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-sliders"></i></span>
            <div class="settings-card-titles">
              <h3>Behavior</h3>
              <p>How the app runs and notifies you.</p>
            </div>
          </header>
          <div class="settings-card-body">
            <div class="form-checkbox">
              <input id="auto-watch" type="checkbox" bind:checked={auto_upload}/>
              <label for="auto-watch">Enable Automatic Background Uploading</label>
            </div>
            <div class="form-checkbox">
              <input id="autostart" type="checkbox" bind:checked={autostart}/>
              <label for="autostart">Start App Automatically on Windows Boot</label>
            </div>
            <div class="form-checkbox">
              <input id="desktop-notif" type="checkbox" bind:checked={desktop_notifications}/>
              <label for="desktop-notif">Show Windows Desktop Notifications</label>
            </div>
            <div class="form-checkbox">
              <input id="hide-startup" type="checkbox" bind:checked={hide_on_startup}/>
              <label for="hide-startup">Start Hidden in System Tray</label>
              <span style="font-size: 10px; color: var(--text-muted);">App launches to the tray; click the icon to open.</span>
            </div>
            <div class="form-checkbox" style="display: flex; align-items: center; gap: 10px;">
              <label for="max-concurrent" style="min-width: 150px;">Max Simultaneous Uploads</label>
              <select id="max-concurrent" class="settings-select" bind:value={max_concurrent_uploads}>
                <option value={1}>1 (Strict queue)</option>
                <option value={2}>2 (Balanced)</option>
                <option value={3}>3 (Aggressive)</option>
                <option value={0}>Unlimited (legacy)</option>
              </select>
              <span style="font-size: 10px; color: var(--text-muted);">Caps how many logs upload to dps.report at once.</span>
            </div>
          </div>
        </section>

        <!-- ─── CARD: Sound ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-volume-high"></i></span>
            <div class="settings-card-titles">
              <h3>Sound</h3>
              <p>Play a short chime when a log finishes uploading.</p>
            </div>
          </header>
          <div class="settings-card-body">
            <div class="form-checkbox">
              <input id="sound-notif" type="checkbox" bind:checked={sound_notifications} onchange={() => persistConfig()}/>
              <label for="sound-notif">Play sound on successful upload</label>
            </div>

            <div class="sound-settings">
              <div class="sound-row">
                <label for="sound-select">Built-in sound</label>
                {#if custom_sound_path}
                  <div class="sound-current">
                    <i class="fa-solid fa-waveform"></i>
                    <span>Custom: {custom_sound_name()}</span>
                  </div>
                {:else}
                  <select id="sound-select" class="settings-select" bind:value={sound_id} onchange={() => persistConfig()}>
                    <option value="chime">Classic Chime</option>
                    <option value="soft_bell">Soft Bell</option>
                    <option value="rising_two_note">Rising Two-Note</option>
                    <option value="success_arpeggio">Success Arpeggio</option>
                  </select>
                {/if}
              </div>

              <div class="sound-row">
                <span id="test-label">Test sound</span>
                <div class="sound-actions">
                  <button type="button" class="sound-btn primary" onclick={test_sound}>Play</button>
                  <button type="button" class="sound-btn" onclick={stop_sound}>Stop</button>
                </div>
              </div>

              <div class="sound-row">
                <label for="custom-sound">Custom sound</label>
                <div class="sound-actions">
                  <button id="custom-sound" type="button" class="sound-btn" onclick={import_custom_sound}>
                    {custom_sound_path ? "Replace custom sound" : "Import custom sound"}
                  </button>
                  {#if custom_sound_path}
                    {#if confirm_remove_custom}
                      <button type="button" class="sound-btn danger" onclick={remove_custom_sound}>Yes, remove</button>
                      <button
                        type="button"
                        class="sound-btn"
                        onclick={() => (confirm_remove_custom = false)}
                      >Cancel</button>
                    {:else}
                      <button type="button" class="sound-btn danger" onclick={remove_custom_sound}>Remove</button>
                    {/if}
                  {/if}
                </div>
              </div>

              {#if custom_sound_path}
                <div class="sound-file">
                  <i class="fa-solid fa-file-audio"></i>
                  <span>{custom_sound_name()}</span>
                  <span class="sound-hint">MP3 or WAV · max 5 MB · max 10 seconds</span>
                </div>
              {/if}

              <div class="sound-volume-row">
                <label for="sound-volume">Volume</label>
                <input
                  id="sound-volume"
                  type="range"
                  min="0"
                  max="100"
                  step="5"
                  bind:value={sound_volume}
                  onchange={() => persistConfig()}
                />
                <span class="sound-value">{sound_volume}%</span>
              </div>
            </div>

            {#if sound_message}
              <div
                class="sound-message"
                class:error={sound_message.startsWith("Could not") ||
                  sound_message.startsWith("The custom") ||
                  sound_message.startsWith("Custom sound removed from settings")}
                aria-live="polite"
              >{sound_message}</div>
            {/if}
            <span class="help">Test works even when upload sounds are off; uploads stay silent. Supported custom sound extensions: .mp3 and .wav.</span>
          </div>
        </section>

        <!-- ─── CARD: Appearance ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-palette"></i></span>
            <div class="settings-card-titles">
              <h3>Appearance</h3>
              <p>Personalize the look and motion.</p>
            </div>
          </header>
          <div class="settings-card-body">
            <div class="form-checkbox">
              <input id="reduce-motion" type="checkbox" bind:checked={reduce_motion} onchange={() => applyReduceMotion(reduce_motion)}/>
              <label for="reduce-motion">Reduce Motion (disable UI animations)</label>
            </div>
            <div class="form-checkbox">
              <input id="compact-mode" type="checkbox" bind:checked={compact_mode} onchange={() => applyCompactMode(compact_mode)}/>
              <label for="compact-mode">Compact Mode</label>
              <span style="font-size: 10px; color: var(--text-muted);">Tighter card spacing, smaller tabs, and denser upload rows.</span>
            </div>
            <div style="margin-top: 12px;">
              <span style="font-size: 12px; color: var(--text-muted); display: block; margin-bottom: 6px;">Accent Color</span>
              <button type="button" class="accent-customize-btn" onclick={() => openAccentPicker()} aria-haspopup="dialog">
                <span class="accent-customize-swatch" style="background: {accent};"></span>
                <span>Customize Accent</span>
                <span class="accent-customize-hex">{accent.toUpperCase()}</span>
              </button>
            </div>
            <div style="margin-top: 16px;">
              <label for="app-font-select" style="font-size: 12px; color: var(--text-muted); display: block; margin-bottom: 6px;">Font Family</label>
              <select id="app-font-select" class="settings-select" bind:value={app_font} onchange={(e) => { app_font = (e.currentTarget as HTMLSelectElement).value; applyFont(app_font); persistConfig(); }}>
                {#each APP_FONTS as f}
                  <option value={f.id}>{f.label}</option>
                {/each}
              </select>
              <span style="font-size: 10px; color: var(--text-muted);">Change the typography layout of the uploader application.</span>
            </div>
          </div>
        </section>

        <!-- ─── CARD: Storage & Cache ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-hard-drive"></i></span>
            <div class="settings-card-titles">
              <h3>Storage &amp; Cache Maintenance</h3>
              <p>Manage local JSON log cache, history database, and free up space.</p>
            </div>
          </header>
          <div class="settings-card-body" style="display: flex; flex-direction: column; gap: 16px;">
            <div style="display: flex; flex-direction: column; gap: 6px;">
              <div style="display: flex; align-items: center; justify-content: space-between; background: rgba(255,255,255,0.03); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
                <div>
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">Stats Log Cache</div>
                  <div class="tabular-nums" style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">
                    {formatSize(statsCacheSize)} cached across {statsCacheCount} logs
                  </div>
                </div>
                <button
                  type="button"
                  class="cache-clear-btn"
                  onclick={openClearCacheModal}
                  disabled={statsCacheCount === 0}
                  title="Clear the cached log data used by the Stats modal"
                >
                  <i class="fa-solid fa-trash-can"></i> Clear Cache
                </button>
              </div>
              <span style="font-size: 10px; color: var(--text-muted); display: block; margin-left: 4px;">
                Compact Stats payloads are cached so the Stats button opens instantly. Clearing this cache removes only those payloads; log files and raw EI data stay, and Stats rebuilds on the next open.
              </span>
            </div>

            <!-- Slider: how many parsed EI files to keep (Stats payloads are capped separately below) -->
            <div style="display: flex; flex-direction: column; gap: 6px;">
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px; background: rgba(255,255,255,0.03); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
                <div style="display: flex; align-items: center; gap: 8px;">
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">Max Cached Parsed Files to Keep</div>
                  <span class="custom-tooltip-container" aria-label="How many cached EI JSON files the app keeps for local re-parsing. Stats payloads have their own log-based limit below.">
                    <i class="fa-solid fa-circle-info" style="font-size: 11px; color: var(--text-muted); cursor: help;"></i>
                    <span class="custom-tooltip custom-tooltip-box">How many cached EI JSON files the app keeps for local re-parsing. This counts <b>files, not Stats logs</b>. Stats payloads have their own limit in the next slider. Older files are auto-deleted. Higher = keep more history ready; lower = save disk. <b>0 = keep everything</b> (unbounded).</span>
                  </span>
                </div>
                <span class="tabular-nums" style="font-size: 12px; color: var(--accent); font-weight: 600;">{log_cache_max_files === 0 ? 'Unlimited' : log_cache_max_files + ' files'}</span>
              </div>
            <div style="display: flex; align-items: center; gap: 12px; padding: 0 4px;">
            <span style="font-size: 10px; color: var(--text-muted);">Off</span>
            <input
            type="range"
            min="0"
            max="200"
            step="5"
            bind:value={log_cache_max_files}
            onchange={async () => { await persistConfig(); try { await invoke('prune_log_cache'); await refreshCacheSize(); } catch (e) { console.error('prune_log_cache failed', e); } }}
            style="flex: 1; accent-color: var(--accent); cursor: pointer;"
            title="Number of cached files to retain (0 = unlimited)"
            />
            <span style="font-size: 10px; color: var(--text-muted);">200</span>
            </div>
            <span style="font-size: 10px; color: var(--text-muted); display: block; margin-left: 4px;">
            Changing this prunes older cached parsed files immediately. It does not include the compact Stats payloads; those follow the Max Stats Logs to Keep limit.
            </span>
            </div>

            <!-- Slider: how many Stats payloads (logs) to keep -->
            <div style="display: flex; flex-direction: column; gap: 6px;">
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px; background: rgba(255,255,255,0.03); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
                <div style="display: flex; align-items: center; gap: 8px;">
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">Max Stats Logs to Keep</div>
                  <span class="custom-tooltip-container" aria-label="How many logs the app keeps a compact Stats cache for. Oldest caches are evicted when a new log is parsed or opened. 0 = keep all (unbounded).">
                    <i class="fa-solid fa-circle-info" style="font-size: 11px; color: var(--text-muted); cursor: help;"></i>
                    <span class="custom-tooltip custom-tooltip-box">How many logs the app keeps an instant-open Stats payload for. When a new log pushes the count past this limit, the oldest caches are deleted to make room. This counts <b>logs</b>, not cache files. Set higher to keep more history at hand; lower to save disk. <b>0 = keep everything</b> (unbounded).</span>
                  </span>
                </div>
                <span class="tabular-nums" style="font-size: 12px; color: var(--accent); font-weight: 600;">{stats_cache_max_logs === 0 ? 'Unlimited' : stats_cache_max_logs + ' logs'}</span>
              </div>
              <div style="display: flex; align-items: center; gap: 12px; padding: 0 4px;">
                <span style="font-size: 10px; color: var(--text-muted);">Off</span>
                <input
                  type="range"
                  min="0"
                  max="200"
                  step="5"
                  bind:value={stats_cache_max_logs}
                  onchange={async () => { await persistConfig(); try { await invoke('prune_stats_cache'); await refreshCacheSize(); } catch (e) { console.error('prune_stats_cache failed', e); } }}
                  style="flex: 1; accent-color: var(--accent); cursor: pointer;"
                  title="Number of logs with a Stats payload to retain (0 = unlimited)"
                />
                <span style="font-size: 10px; color: var(--text-muted);">200</span>
              </div>
              <span style="font-size: 10px; color: var(--text-muted); display: block; margin-left: 4px;">
                The Stats prewarm during upload fills this cache. Lowering the limit removes the oldest Stats payloads immediately; raising it keeps the existing payloads.
              </span>
            </div>

            <!-- EI HTML Report Cache -->
            <div style="display: flex; flex-direction: column; gap: 6px;">
              <div style="display: flex; align-items: center; justify-content: space-between; background: rgba(255,255,255,0.03); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
                <div>
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">EI HTML Report Cache</div>
                  <div class="tabular-nums" style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">
                    {htmlCacheCount} report files cached ({formatSize(htmlCacheSize)})
                  </div>
                </div>
                <button
                  type="button"
                  class="cache-clear-btn"
                  onclick={openClearHtmlCacheModal}
                  disabled={htmlCacheCount === 0}
                  title="Clear all cached EI HTML reports"
                >
                  <i class="fa-solid fa-trash-can"></i> Clear Cache
                </button>
              </div>
              <span style="font-size: 10px; color: var(--text-muted); display: block; margin-left: 4px;">
                HTML reports are cached locally so the View Report button opens instantly. Clearing cache will re-parse logs on demand.
              </span>
            </div>

            <!-- Slider: how many cached HTML reports to keep -->
            <div style="display: flex; flex-direction: column; gap: 6px;">
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px; background: rgba(255,255,255,0.03); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
                <div style="display: flex; align-items: center; gap: 8px;">
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">Max Cached HTML Reports to Keep</div>
                  <span class="custom-tooltip-container" aria-label="How many EI HTML report files the app keeps on disk for instant View Report re-opening. Older reports are auto-deleted to free space. Higher = keep more history ready; lower = save disk. 0 = keep everything (unbounded).">
                    <i class="fa-solid fa-circle-info" style="font-size: 11px; color: var(--text-muted); cursor: help;"></i>
                    <span class="custom-tooltip custom-tooltip-box">How many EI HTML report files the app keeps on disk for instant View Report re-opening. Older reports are auto-deleted to free space. Higher = keep more history ready; lower = save disk. <b>0 = keep everything</b> (unbounded).</span>
                  </span>
                </div>
                <span class="tabular-nums" style="font-size: 12px; color: var(--accent); font-weight: 600;">{html_cache_max_files === 0 ? 'Unlimited' : html_cache_max_files + ' reports'}</span>
              </div>
              <div style="display: flex; align-items: center; gap: 12px; padding: 0 4px;">
                <span style="font-size: 10px; color: var(--text-muted);">Off</span>
                <input
                  type="range"
                  min="0"
                  max="200"
                  step="5"
                  bind:value={html_cache_max_files}
                  onchange={async () => { await persistConfig(); try { await invoke('prune_ei_html_cache'); await refreshCacheSize(); } catch (e) { console.error('prune_ei_html_cache failed', e); } }}
                  style="flex: 1; accent-color: var(--accent); cursor: pointer;"
                  title="Number of cached HTML reports to retain (0 = unlimited)"
                />
                <span style="font-size: 10px; color: var(--text-muted);">200</span>
              </div>
              <span style="font-size: 10px; color: var(--text-muted); display: block; margin-left: 4px;">
                Changing this prunes older cached reports immediately. The View Report button still works for any log — it just re-parses when not cached.
              </span>
            </div>

            <div style="display: flex; flex-direction: column; gap: 6px;">
              <div style="display: flex; align-items: center; justify-content: space-between; background: rgba(255,255,255,0.03); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
                <div>
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">History Records</div>
                  <div class="tabular-nums" style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">
                    {formatSize(historyCacheSize)} accumulated across {historyCacheCount} uploaded records
                  </div>
                </div>
                <button
                  type="button"
                  class="cache-clear-btn"
                  onclick={openClearHistoryModal}
                  disabled={historyCacheCount === 0}
                  title="Clear local history database and analytics"
                >
                  <i class="fa-solid fa-trash-can"></i> Clear History
                </button>
              </div>
              <span style="font-size: 10px; color: var(--text-muted); display: block; margin-left: 4px;">
                Clears the History list and Analytics graphs. Stored in history.db.
              </span>
            </div>

            <!-- Database maintenance -->
            <div style="display: flex; flex-direction: column; gap: 6px; background: rgba(255,255,255,0.02); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px;">
                <div>
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">Database Maintenance</div>
                  <div class="tabular-nums" style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">
                    {formatSize(historyDbBytes)} on disk · {historyDbReclaimable > 0 ? formatSize(historyDbReclaimable) + ' reclaimable' : 'no free space'} · {historyDbIntegrity === null ? 'not checked' : historyDbIntegrity ? 'integrity OK' : 'integrity FAILED'}
                  </div>
                </div>
              </div>
              <div style="display: flex; gap: 8px; flex-wrap: wrap; margin-top: 6px;">
                <button class="cache-export-btn" style="padding: 6px 12px;" disabled={dbMaintBusy !== ""} onclick={async () => { dbMaintBusy = "optimizing"; try { await invoke("vacuum_history_db"); await refreshCacheSize(); showToast("Database optimized.", "success"); } catch (e) { showToast(`Optimize failed: ${e}`, "default"); } finally { dbMaintBusy = ""; } }}>
                  <i class="fa-solid fa-broom" style="margin-right: 4px;"></i> {dbMaintBusy === "optimizing" ? "Optimizing…" : "Optimize DB"}
                </button>
                <button class="cache-export-btn" style="padding: 6px 12px;" disabled={dbMaintBusy !== ""} onclick={async () => { dbMaintBusy = "reindexing"; try { await invoke("reindex_history_db"); showToast("Search index rebuilt.", "success"); } catch (e) { showToast(`Reindex failed: ${e}`, "default"); } finally { dbMaintBusy = ""; } }}>
                  <i class="fa-solid fa-rotate" style="margin-right: 4px;"></i> {dbMaintBusy === "reindexing" ? "Rebuilding…" : "Rebuild Index"}
                </button>
                <button class="cache-export-btn" style="padding: 6px 12px;" disabled={dbMaintBusy !== ""} onclick={async () => { dbMaintBusy = "checking"; try { const ok = await invoke("check_history_db_integrity") as boolean; historyDbIntegrity = ok; showToast(ok ? "Database integrity OK." : "Integrity check FAILED.", ok ? "success" : "default"); } catch (e) { showToast(`Integrity check failed: ${e}`, "default"); } finally { dbMaintBusy = ""; } }}>
                  <i class="fa-solid fa-shield-halved" style="margin-right: 4px;"></i> {dbMaintBusy === "checking" ? "Checking…" : "Check Integrity"}
                </button>
                <button class="cache-export-btn" style="padding: 6px 12px;" disabled={dbMaintBusy !== ""} onclick={async () => { dbMaintBusy = "backingup"; try { const p = await invoke("backup_history_db") as string; showToast(`Backup saved: ${p}`, "success"); } catch (e) { showToast(`Backup failed: ${e}`, "default"); } finally { dbMaintBusy = ""; } }}>
                  <i class="fa-solid fa-copy" style="margin-right: 4px;"></i> {dbMaintBusy === "backingup" ? "Backing up…" : "Backup DB"}
                </button>
              </div>
              <span style="font-size: 10px; color: var(--text-muted); display: block; margin-top: 4px;">
                              Optimize DB runs VACUUM and reclaims free space. Rebuild Index rebuilds database indexes. Check Integrity runs PRAGMA integrity_check. Backup DB writes a verified copy to history_backups/manual. Automatic launch/close backups go to history_backups/auto and keep the last 7. Clear History creates a manual backup first and stops if that backup fails.
                            </span>
            </div>

            <!-- CM / LCM / Quick Play backfill -->
            <div style="display: flex; flex-direction: column; gap: 6px; background: rgba(255,255,255,0.02); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
              <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px;">
                <div>
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">Complete Missing Mode Badges</div>
                  <div style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">CM / LCM / Quick Play</div>
                  <div style="font-size: 11px; color: var(--text-muted); margin-top: 4px;">
                    CM = Challenge Mode, LCM = Legendary Challenge Mode, QP = Quick Play. Older logs can have a blank mode flag, so the badge may be missing. This fills those blanks from the log file and a boss list. It only writes when it can prove the mode; if it can't, it leaves the record alone. A large “would change” number often means blank flags, not wrong badges.
                  </div>
                  <div style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">
                    {#if modeBackfillStatus === null}
                                        Checking safe-pass status…
                                      {:else if modeBackfillStatus.defaults_done && modeBackfillStatus.ei_done}
                                        Safe pass and optional EI pass complete.
                                      {:else if modeBackfillStatus.defaults_done}
                                        Safe pass complete. {modeBackfillStatus.remaining_ei} record(s) still need LCM data; this safe pass does not run Elite Insights.
                                      {:else}
                                        No safe pass has run yet. Local-only: reads .evtc files and boss rules. It does not call dps.report or Elite Insights.
                                      {/if}
                  </div>
                </div>
              </div>
              <div style="display: flex; gap: 8px; flex-wrap: wrap; margin-top: 6px;">
                <button type="button" class="cache-export-btn" disabled={modeBackfillBusy !== ""} onclick={() => void runModeBackfillDryRun()}>
                  <i class="fa-solid fa-flask" style="margin-right: 4px;"></i> {modeBackfillBusy === "dry" ? "Checking…" : "Check what would change"}
                </button>
                <button
                  type="button"
                  class="cache-export-btn"
                  disabled={modeBackfillBusy !== "" || !modeBackfillDryRun || modeBackfillDryRun.fixed === 0}
                  onclick={openModeBackfillConfirm}
                  title={!modeBackfillDryRun ? "Run a dry run first" : modeBackfillDryRun.fixed === 0 ? "There are no changes to apply" : "Back up history, then apply the safe pass"}
                >
                  <i class="fa-solid fa-hard-drive" style="margin-right: 4px;"></i> Back up &amp; apply
                </button>
              </div>
              {#if modeBackfillDryRun}
                <div style="font-size: 11px; color: var(--text-muted); margin-top: 6px;">
                  Dry run: <b style="color: var(--text);">{modeBackfillDryRun.fixed}</b> of {modeBackfillDryRun.processed} record(s) would change.
                  {#if modeBackfillDryRun.remaining_ei > 0}
                    <div style="margin-top: 2px;">{modeBackfillDryRun.remaining_ei} EI-eligible record(s) remain; the safe pass does not touch them.</div>
                  {/if}
                </div>
              {:else}
                <div style="font-size: 11px; color: var(--text-muted); margin-top: 6px;">
                  Run a dry run to see what would change. Nothing is written until you confirm after a backup.
                </div>
              {/if}
              {#if modeBackfillBackupPath}
                <div style="font-size: 10px; color: #4ade80; margin-top: 4px; word-break: break-all;">Backup ready: {modeBackfillBackupPath}</div>
              {/if}
              {#if modeBackfillBackupError}
                <div style="font-size: 10px; color: #fca5a5; margin-top: 4px;">{modeBackfillBackupError}</div>
              {/if}
              {#if modeBackfillBackendStuck || (modeBackfillBusy !== "" && !modeBackfillProgress)}
                              <div style="margin-top: 6px; font-size: 11px; color: var(--text-muted);" role="status" aria-live="polite">
                                <div style="display: flex; align-items: center; gap: 6px;">
                                  <i class="fa-solid fa-circle-notch fa-spin"></i>
                                  <span>{modeBackfillBusy === "apply" ? "Applying safe pass..." : "Checking local logs..."}</span>
                                </div>
                                {#if modeBackfillStuck || modeBackfillBackendStuck}
                                  <div style="margin-top: 4px; color: #fcd34d;">
                                    {modeBackfillBackendStuck
                                      ? "A previous backfill is still marked active."
                                      : "Still waiting after 8s. This usually means a previous run did not release its lock."}
                                  </div>
                                  <button type="button" class="cache-export-btn" style="margin-top: 6px; padding: 4px 10px; font-size: 10px;" onclick={resetModeBackfill}>
                                    <i class="fa-solid fa-rotate-left" style="margin-right: 4px;"></i>
                                    {modeBackfillResetArmed ? "Click again to confirm reset" : "Reset stuck state"}
                                  </button>
                                {/if}
                              </div>
                            {:else if modeBackfillProgress && modeBackfillBusy !== ""}
                <div style="margin-top: 6px;" role="status" aria-live="polite">
                  <div style="display: flex; justify-content: space-between; gap: 10px; font-size: 10px; color: var(--text-muted);">
                    <span>{modeBackfillProgress.phase === "ei" ? "Running EI" : "Checking local logs"}</span>
                    <span>{modeBackfillProgress.processed}/{modeBackfillProgress.total}</span>
                  </div>
                  <div class="mode-backfill-track">
                    <div
                      class="mode-backfill-fill"
                      style="width: {modeBackfillProgress.total > 0 ? Math.min(100, Math.round((modeBackfillProgress.processed / modeBackfillProgress.total) * 100)) : 0}%;"
                    ></div>
                  </div>
                  {#if modeBackfillProgress.current_boss}
                    <div style="font-size: 10px; color: var(--text-muted); margin-top: 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis;">{modeBackfillProgress.current_boss}</div>
                  {/if}
                  {#if modeBackfillBusy === "apply"}
                    <button type="button" class="cache-export-btn" style="margin-top: 6px; padding: 4px 10px; font-size: 10px;" onclick={cancelModeBackfill}>
                      <i class="fa-solid fa-square-xmark" style="margin-right: 4px;"></i> Cancel backfill
                    </button>
                  {/if}
                </div>
              {/if}
            </div>

            <div style="display: flex; flex-direction: column; gap: 6px;">
              <div style="display: flex; align-items: center; justify-content: space-between; background: rgba(255,255,255,0.03); border: 1px solid var(--border); border-radius: 8px; padding: 10px 14px;">
                <div>
                  <div style="font-size: 13px; font-weight: 600; color: var(--text);">Analytics Cache</div>
                  <div style="font-size: 11px; color: var(--text-muted); margin-top: 2px;">
                    In-memory memoized stats. Regenerable from History.
                  </div>
                </div>
                <button
                  type="button"
                  class="cache-clear-btn"
                  onclick={async () => { const m = await import("../lib/analyticsEngine"); m.clearAnalyticsCache(); showToast("Analytics cache cleared.", "success"); }}
                  title="Clear in-memory analytics memo"
                >
                  <i class="fa-solid fa-trash-can"></i> Clear
                </button>
              </div>
            </div>
          </div>
        </section>

        <!-- ─── CARD: Upload & Network Resilience ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-shield-halved"></i></span>
            <div class="settings-card-titles">
              <h3>Upload &amp; Network Resilience</h3>
              <p>Survive outages and partial writes.</p>
            </div>
          </header>
          <div class="settings-card-body">
            <div class="form-checkbox">
              <input id="use-backup-dps" type="checkbox" bind:checked={use_backup_dps}/>
              <label for="use-backup-dps">Use b.dps.report fallback when dps.report is down</label>
              <span style="font-size: 10px; color: var(--text-muted);">Automatically reroutes uploads to the backup domain during a dps.report outage.</span>
            </div>
            <div class="form-checkbox" style="display: flex; align-items: center; gap: 10px;">
              <label for="stability-delay" style="min-width: 200px;">File-write settle delay</label>
              <input id="stability-delay" type="number" min="0" max="10000" step="100" bind:value={watch_stability_delay_ms} style="width: 90px; background: rgba(0,0,0,0.2); border: 1px solid rgba(255,255,255,0.1); padding: 6px; border-radius: 4px; color: white; font-size: 11px; outline: none;"/>
              <span style="font-size: 10px; color: var(--text-muted);">ms — debounce against ArcDPS partial writes. Default 500.</span>
            </div>
            <div class="form-checkbox" style="display: flex; align-items: center; gap: 10px;">
              <label for="poll-interval" style="min-width: 200px;">Watcher poll interval</label>
              <input id="poll-interval" type="number" min="100" max="30000" step="100" bind:value={watch_poll_interval_ms} style="width: 90px; background: rgba(0,0,0,0.2); border: 1px solid rgba(255,255,255,0.1); padding: 6px; border-radius: 4px; color: white; font-size: 11px; outline: none;"/>
              <span style="font-size: 10px; color: var(--text-muted);">ms — how often the watcher scans for new logs. Default 5000.</span>
            </div>
            <div class="form-checkbox" style="display: flex; align-items: center; gap: 10px;">
              <label for="upload-retries" style="min-width: 200px;">Upload retries</label>
              <input id="upload-retries" type="number" min="0" max="10" step="1" bind:value={max_upload_retries} style="width: 90px; background: rgba(0,0,0,0.2); border: 1px solid rgba(255,255,255,0.1); padding: 6px; border-radius: 4px; color: white; font-size: 11px; outline: none;"/>
              <span style="font-size: 10px; color: var(--text-muted);">extra attempts on dps.report outages (3s, 6s, 12s… backoff). Default 3.</span>
            </div>
            <div class="form-checkbox" style="display: flex; align-items: center; gap: 10px;">
              <label for="min-seconds" style="min-width: 200px;">Min fight seconds</label>
              <input id="min-seconds" type="number" min="0" max="600" step="1" bind:value={min_log_seconds} style="width: 90px; background: rgba(0,0,0,0.2); border: 1px solid rgba(255,255,255,0.1); padding: 6px; border-radius: 4px; color: white; font-size: 11px; outline: none;"/>
              <span style="font-size: 10px; color: var(--text-muted);">0 = off. Skip logs shorter than this (fast /gg, insta-wipe) → "Skipped".</span>
            </div>
          </div>
        </section>

        <!-- ─── CARD: Data & Portability ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-floppy-disk"></i></span>
            <div class="settings-card-titles">
              <h3>Data &amp; Portability</h3>
              <p>Back up or move your configuration.</p>
            </div>
          </header>
          <div class="settings-card-body">
            <div style="display: flex; gap: 10px; flex-wrap: wrap;">
              <button class="cache-export-btn" style="padding: 8px 16px;" onclick={async () => { try { const p = await invoke<string>("export_config"); saveMessage = `Exported to ${p}`; setTimeout(() => { saveMessage = ""; }, 4000); } catch (e: any) { if (!String(e).includes("cancelled")) saveMessage = `Export failed: ${e}`; } }}>
                  <i class="fa-solid fa-file-export" style="margin-right: 4px;"></i> Export Settings
              </button>
              <button class="cache-export-btn" style="padding: 8px 16px;" onclick={async () => { try { await invoke("import_config"); await loadConfig(true); saveMessage = "Settings imported!"; setTimeout(() => { saveMessage = ""; }, 4000); } catch (e: any) { if (!String(e).includes("cancelled")) saveMessage = `Import failed: ${e}`; } }}>
                  <i class="fa-solid fa-file-import" style="margin-right: 4px;"></i> Import Settings
              </button>
              <button class="cache-export-btn" style="padding: 8px 16px;" onclick={async () => { try { await invoke("open_settings_folder"); } catch (e: any) { saveMessage = `Couldn't open folder: ${e}`; } }}>
                  <i class="fa-solid fa-folder-open" style="margin-right: 4px;"></i> Open Settings Folder
              </button>
            </div>
            <span style="font-size: 10px; color: var(--text-muted); display: block; margin-top: 6px;">Exports all config + saved sessions/folders to a JSON file (portable backup). Import replaces current settings.</span>
          </div>
        </section>

        <!-- ─── CARD: Window ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-window-restore"></i></span>
            <div class="settings-card-titles">
              <h3>Window</h3>
              <p>Size, position, and tray behavior.</p>
            </div>
          </header>
          <div class="settings-card-body">
            <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px;">
              <span style="font-size: 11px; color: var(--text-muted);">Your last window size and position are remembered across restarts.</span>
              <button class="cache-export-btn" style="padding: 6px 14px;" onclick={async () => {
                try {
                  await invoke('reset_window_state');
                  saveMessage = 'Window size/position reset to default';
                  setTimeout(() => { saveMessage = ''; }, 4000);
                } catch (e: any) {
                  saveMessage = `Reset failed: ${e}`;
                }
              }}>
                <i class="fa-solid fa-rotate-left" style="margin-right: 4px;"></i> Reset saved window size/position
              </button>
            </div>
          </div>
        </section>

        <!-- ─── CARD: Version History & Patch Notes ─── -->
        <section class="settings-card">
          <header class="settings-card-head">
            <span class="settings-card-icon"><i class="fa-solid fa-clock-rotate-left"></i></span>
            <div class="settings-card-titles">
              <h3>Version History</h3>
              <p>Review release notes and feature logs.</p>
            </div>
          </header>
          <div class="settings-card-body" style="display: flex; flex-direction: column; gap: 14px;">
            <div style="display: flex; align-items: center; justify-content: space-between; gap: 16px;">
              <span style="font-size: 11px; color: var(--text-muted);">Select an installed or past release version to read its patch notes.</span>
              <div class="version-select-wrapper" style="position: relative; display: inline-block;">
                <select 
                  class="version-select-dropdown" 
                  bind:value={selectedPatchNotesVersion}
                  style="background: rgba(0,0,0,0.3); border: 1px solid rgba(255,255,255,0.1); border-radius: 6px; padding: 6px 28px 6px 12px; color: var(--text); font-size: 12px; outline: none; cursor: pointer; appearance: none;"
                >
                  {#each PATCH_NOTES_DATA as p}
                    <option value={p.version} style="background: #1a1a24; color: white;">v{p.version}</option>
                  {/each}
                </select>
                <span class="dropdown-chevron-arrow" style="position: absolute; right: 10px; top: 50%; transform: translateY(-50%); font-size: 9px; color: rgba(255,255,255,0.4); pointer-events: none;">▼</span>
              </div>
            </div>

            {#if PATCH_NOTES_DATA.find(p => p.version === selectedPatchNotesVersion)}
              {@const viewNotes = PATCH_NOTES_DATA.find(p => p.version === selectedPatchNotesVersion)}
              {#if viewNotes}
                <div class="version-history-box scrollbar-custom" style="max-height: 250px; overflow-y: auto; background: rgba(0,0,0,0.2); border: 1px solid rgba(255,255,255,0.05); border-radius: 8px; padding: 16px; display: flex; flex-direction: column; gap: 16px;">
                  <div style="border-bottom: 1px solid rgba(255,255,255,0.06); padding-bottom: 8px; margin-bottom: 4px;">
                    <strong style="font-size: 13px; color: var(--text);">Portal Protocol v{viewNotes.version}</strong>
                    <span style="font-size: 10px; color: var(--text-muted); float: right; margin-top: 3px;">Released on {viewNotes.date}</span>
                  </div>
                  {#if viewNotes.image}
                    <img src={viewNotes.image} alt="Patch screenshot" style="width: 100%; max-height: 320px; object-fit: contain; border-radius: 8px; border: 1px solid rgba(255,255,255,0.08); background: rgba(0,0,0,0.3); margin-bottom: 4px;" />
                  {/if}
                  {#each viewNotes.notes as category}
                    <div style="display: flex; flex-direction: column; gap: 8px;">
                      <div style="font-size: 11px; font-weight: 700; color: var(--accent); letter-spacing: 0.05em; text-transform: uppercase;">{category.category}</div>
                      <ul style="list-style: none; margin: 0; padding: 0 0 0 4px; display: flex; flex-direction: column; gap: 6px;">
                        {#each category.items as item}
                          <li style="font-size: 11px; line-height: 1.5; color: rgba(255,255,255,0.8);">
                            <strong style="color: var(--text);">{item.title}:</strong> {item.desc}{#if item.url} <a href={item.url} target="_blank" rel="noopener noreferrer" style="color:#fbbf24; font-weight:600; text-decoration:underline;">Download .NET 10 ↗</a>{/if}
                          </li>
                        {/each}
                      </ul>
                    </div>
                  {/each}
                </div>
              {/if}
            {/if}
          </div>
        </section>
        <div class="form-actions">
          <button class="cache-export-btn" style="padding: 8px 24px;" onclick={saveConfig}>
            <i class="fa-solid fa-floppy-disk" style="margin-right: 4px;"></i> Save Settings
          </button>
          <button class="cache-export-btn" style="padding: 8px 16px;" onclick={() => checkForUpdate(false)} disabled={updateChecking}>
            <i class="fa-solid fa-arrow-up-from-bracket" style="margin-right: 4px;"></i> Check for updates
          </button>
          {#if saveMessage}
            <span class="save-msg" style="color: #34d399; font-size: 11px; animation: fadeIn 0.2s;">{saveMessage}</span>
          {/if}
        </div>
        <div class="version-row">
          App: <strong>v{appVersion}</strong> · Elite Insights: <strong>{EI_VERSION}</strong>{#if updateAvailable} · Latest: <strong style="color: #34d399;">v{updateAvailable.version}</strong>{/if}
        </div>
      </div>
      </div>
    {:else if activeTab === "folders"}
      <div class="view-panel" style="display: flex; flex-direction: column; gap: 20px; height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
        <div class="folders-view">
        <div class="feed-header-row" style="margin-bottom: 16px;">
          <div>
            <h2 class="feed-title" style="display: flex; align-items: center; gap: 8px;">
              <i class="fa-solid fa-folder" style="color: var(--accent);"></i> Folders
            </h2>
            <p class="feed-subtitle">Organize your logs into folders. Click a card to open it.</p>
          </div>
          <button class="action-btn btn-new" onclick={() => { editFolderId = null; newSessionName = ""; newSessionColor = "#14b8a6"; newFolderModalOpen = true; }} style="display: inline-flex; align-items: center; gap: 6px;">
            <i class="fa-solid fa-folder-plus"></i> New Folder
          </button>
        </div>

        {#if sessions.length === 0}
          <div class="empty-state card" style="margin-top: 12px;">
            <div class="empty-icon"><i class="fa-solid fa-folder-open"></i></div>
            <h3>No folders yet</h3>
            <p>Create a folder to organize raid-night or training logs. You can also use "Save to Folder" from any log in the Uploads Feed.</p>
          </div>
        {:else}
          <div class="folders-grid">
            {#each sessions as session (session.id)}
              <div class="folder-card" style="--folder-color: {swatchHex(session.color)};">
                <span class="folder-accent"></span>
                <button class="folder-card-open" onclick={() => { activeSessionId = session.id; subFolderId = null; activeTab = "session"; }}>
                  <span class="folder-card-icon"><i class="fa-solid fa-folder"></i></span>
                  <span class="folder-card-name">{session.name}</span>
                  <span class="folder-card-meta">
                    <span class="folder-card-count">{sessionTotalLogs(session)} {sessionTotalLogs(session) === 1 ? "log" : "logs"}</span>
                    {#if (session.subfolders ?? []).length > 0}
                      <span class="folder-card-subchip">{(session.subfolders ?? []).length} sub{(session.subfolders ?? []).length === 1 ? "" : "s"}</span>
                    {/if}
                  </span>
                  <span class="folder-card-last">Last log: {formatSessionLast(sessionLastLog(session))}</span>
                </button>
                <div class="folder-card-actions">
                  <button class="folder-card-action" title="Edit Folder" onclick={() => openEditFolder(session.id)}>
                    <i class="fa-solid fa-pen"></i>
                  </button>
                  <button class="folder-card-action danger" title="Delete" onclick={() => openConfirm(`Delete folder "${session.name}"?`, `All ${sessionTotalLogs(session)} logs in it (including subfolders) will be removed.`, () => deleteSession(session.id))}>
                    <i class="fa-solid fa-trash"></i>
                  </button>
                </div>
              </div>
            {/each}
          </div>
        {/if}
      </div>
      </div>
    {:else if activeTab === "session"}
      {@const activeSession = sessions.find(s => s.id === activeSessionId)}
      {#if activeSession}
        <div class="view-panel" style="display: flex; flex-direction: column; gap: 20px; height: 100%; overflow-y: auto;" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }} out:fade={{ duration: prefersReducedMotion ? 0 : 150 }}>
          <div class="feed-header-row" style="margin-bottom: 8px;">
          <div>
            <h2 class="feed-title" style="display: flex; align-items: center; gap: 8px;">
              <svg class="folder-svg-icon" style="color: {swatchHex(activeSession.color)}; width: 20px; height: 20px;" viewBox="0 0 20 20" fill="currentColor">

                <path d="M2 6a2 2 0 012-2h5l2 2h5a2 2 0 012 2v6a2 2 0 01-2 2H4a2 2 0 01-2-2V6z" />
              </svg>
              {activeSession.name}
            </h2>
            <FilterBar
                          {filters}
                          onchange={handleFilterChange}
                          bosses={distinctBossOptions(sessionDisplayPool(activeSession))}
              vlRanks={vlDropdownRanks(filters.cmMode)}
              professions={PROFESSION_OPTIONS}
              professionGroups={PROFESSION_GROUPS}
              showCounts={true}
              resultCount={getFilteredSessionLogs(activeSession).length}
              totalCount={sessionDisplayPool(activeSession).length}
            />
            <button class="action-btn btn-delete" onclick={() => copyAllLinks(getFilteredSessionLogs(activeSession))} title="Copy every uploaded link in this folder">
              <i class="fa-solid fa-copy" style="margin-right: 4px;"></i> Copy All Links
            </button>
            <div class="subfolder-tabs" bind:this={subfolderTabsEl}>
              <span class="subfolder-underline" class:visible={subfolderIndicator.visible} style="left: {subfolderIndicator.left}px; top: {subfolderIndicator.top}px; width: {subfolderIndicator.width}px;"></span>
              <button class="filter-btn tab" class:active={subFolderId === null} onclick={() => subFolderId = null}><i class="fa-solid fa-folder" style="margin-right: 5px; color: var(--text-muted);"></i>Main Folder</button>
              {#each (activeSession.subfolders ?? []).filter(sf => !hasActiveFilter() || filterLogs(sf.logs).length > 0) as sf (sf.id)}
                <div class="subfolder-tab" class:active={subFolderId === sf.id} class:new-pulse={creatingSubFolderId === sf.id} out:fly={{ duration: prefersReducedMotion ? 0 : 150, y: -6 }}>
                  <button class="tab-label" onclick={() => subFolderId = sf.id} ondblclick={(e) => { e.stopPropagation(); renamingSubFolderId = sf.id; renameSubFolderValue = sf.name; }}>
                    <i class="fa-solid fa-folder folder-glyph" style="color: {swatchHex(sf.color)};"></i>
                    {#if renamingSubFolderId === sf.id}
                      <input class="tab-rename-input" maxlength="60" bind:value={renameSubFolderValue} onkeydown={(e) => { e.stopPropagation(); if (e.key === 'Enter') renameSubFolder(activeSession.id, sf.id, renameSubFolderValue); if (e.key === 'Escape') { renamingSubFolderId = null; renameSubFolderValue = ''; } }} onblur={() => renameSubFolder(activeSession.id, sf.id, renameSubFolderValue)} />
                    {:else}
                      {sf.name}
                    {/if}
                    <span class="tab-count">{sf.logs.length}</span>
                  </button>
                  <button class="tab-delete" title="Delete subfolder" onclick={(e) => { e.stopPropagation(); pendingDeleteSubFolder = { sessionId: activeSession.id, subFolderId: sf.id, name: sf.name }; showConfirmDelete = true; }}>
                    <i class="fa-solid fa-xmark"></i>
                  </button>
                </div>
              {/each}
              <button class="add-session-icon-btn btn-neutral" title="Create Subfolder" onclick={() => { isCreatingSubFolder = true; newSubFolderName = ''; newSubFolderColor = '#14b8a6'; }} style="font-size: 11px; padding: 2px 6px;">➕ Subfolder</button>
            </div>
          </div>
        </div>

        {#if selectedLogs.size > 0}
          <div class="copy-toolbar">
            <span class="copy-count">{selectedLogs.size} log{selectedLogs.size > 1 ? 's' : ''} selected</span>
            <button class="btn btn-copy" onclick={() => copySelectedLinks(getFilteredSessionLogs(activeSession))} title="Copy links for the selected logs">
              <i class="fa-solid fa-copy" style="margin-right: 4px;"></i> Copy Selected Links
            </button>
            <button class="btn btn-move" onclick={() => moveSelectedToFolder(getFilteredSessionLogs(activeSession))} title="Move selected logs into a subfolder">
              <i class="fa-solid fa-folder-plus" style="margin-right: 4px;"></i> Move to Subfolder
            </button>
            <button class="btn btn-discord" onclick={() => showFormatterPanel = !showFormatterPanel}>
              <i class="fa-solid fa-wand-magic-sparkles" style="margin-right: 4px;"></i> Log Formatter
            </button>
            <button class="btn btn-clear" onclick={() => { selectedLogs = new Set(); showFormatterPanel = false; }}>
              <i class="fa-solid fa-xmark" style="margin-right: 4px;"></i> Close
            </button>
          </div>
        {/if}

        <div style="display: flex; gap: 20px; align-items: flex-start; width: 100%;">
          <div style="flex: 1 1 100%; min-width: 0;">
            {#if getFilteredSessionLogs(activeSession).length === 0}
              <div class="empty-state card" style="margin-top: 12px;">
                <div class="empty-icon"><i class="fa-solid fa-folder-open"></i></div>
                <h3>No logs in this folder yet</h3>
                <p>Drag .evtc/.zevtc files here or use <strong>Save to Session</strong> from the Uploads Feed to file them here.</p>
              </div>
            {:else}
              {@render recordsListRenderer(groupLogsForSession(getFilteredSessionLogs(activeSession)), subFolderId, activeSession)}
            {/if}
          </div>
        </div>
      </div>
      {/if}
    {/if}
    </div>
  </section>
  <!-- ─── Bottom API Health Status Bar ─── -->
  <footer class="app-status-bar">
    <div class="sb-item" title="File watcher status">
      <span class="status-dot {auto_upload ? 'online' : 'offline'}"></span>
      <span class="sb-label">{auto_upload ? 'Watcher Active' : 'Watcher Inactive'}</span>
    </div>
    <button class="sb-path" title="Open folder in File Explorer" onpointerdown={() => openPathInExplorer(logs_directory)}>
      {logs_directory || 'No folder configured'}
    </button>

    <div class="sb-divider"></div>

    <!-- dps.report -->
    <div class="sb-item" title="Checking upload API health at https://dps.report/uploadContent">
      <span class="status-dot {dpsReportStatus === 'online' ? 'online' : dpsReportStatus === 'offline' ? 'offline' : dpsReportStatus === 'outage_dps' ? 'offline' : dpsReportStatus.startsWith('degraded_') ? 'degraded' : 'checking'}"></span>
      <span class="sb-label">dps.report</span>
      <span class="sb-badge {dpsReportStatus === 'online' ? 'ok' : dpsReportStatus.startsWith('degraded_') ? 'warn' : dpsReportStatus === 'checking' ? 'muted' : 'err'}">
        {#if dpsReportStatus === 'online'}Online
        {:else if dpsReportStatus === 'outage_dps'}Outage
        {:else if dpsReportStatus.startsWith('degraded_')}Degraded
        {:else if dpsReportStatus === 'offline'}Offline
        {:else}…{/if}
      </span>
    </div>

    <!-- b.dps.report (only when primary is down) -->
    {#if dpsReportStatus !== 'online'}
    <div class="sb-divider"></div>
    <div class="sb-item" title="Fallback API: b.dps.report">
      <span class="status-dot {bDpsReportStatus === 'online' ? 'online' : bDpsReportStatus === 'offline' ? 'offline' : bDpsReportStatus.startsWith('degraded_') ? 'degraded' : 'checking'}"></span>
      <span class="sb-label">b.dps.report</span>
      <span class="sb-badge {bDpsReportStatus === 'online' ? 'ok' : bDpsReportStatus.startsWith('degraded_') ? 'warn' : 'err'}">
        {#if bDpsReportStatus === 'online'}Online
        {:else if bDpsReportStatus.startsWith('degraded_')}Degraded
        {:else if bDpsReportStatus === 'offline'}Down
        {:else}…{/if}
      </span>
    </div>
    {/if}

    <div class="sb-divider"></div>

    <!-- Wingman -->
    <div class="sb-item" title="Checking upload API health at https://gw2wingman.com/runupload">
      <span class="status-dot {wingmanStatus === 'online' ? 'online' : wingmanStatus === 'offline' ? 'offline' : wingmanStatus === 'degraded' ? 'degraded' : 'checking'}"></span>
      <span class="sb-label">Wingman</span>
      <span class="sb-badge {wingmanStatus === 'online' ? 'ok' : wingmanStatus === 'degraded' ? 'warn' : wingmanStatus === 'unknown' ? 'muted' : 'err'}">
        {#if wingmanStatus === 'online'}Online
        {:else if wingmanStatus === 'degraded'}Degraded
        {:else if wingmanStatus === 'offline'}Down
        {:else}…{/if}
      </span>
    </div>

    <!-- Right-aligned: queue info + retry buttons -->
    <div class="sb-right">
      {#if uploadQueue.length > 0 || uploadPaused}
        <button
          class="sb-queue-pill upload-queue-pill"
          class:queue-pulsing={queuePulse && !queueDrawerOpen}
          class:queue-paused={uploadPaused}
          aria-expanded={queueDrawerOpen}
          title={uploadPaused ? 'Paused — click body to resume · click arrow to view queue' : 'Click body to pause · click arrow to view queue'}
          onclick={togglePauseUploads}
          oncontextmenu={(e) => { e.preventDefault(); queueDrawerOpen = !queueDrawerOpen; }}
        >
          {#if uploadPaused}
            <i class="fa-solid fa-pause sb-pause"></i> Paused
          {:else}
            <i class="fa-solid fa-layer-group"></i> {activeCount} active
          {/if}
          {#if queuedCount > 0}<span class="sb-queue-count">{queuedCount} queued</span>{/if}
          <i
            class="fa-solid fa-chevron-up sb-chevron"
            class:open={queueDrawerOpen}
            role="button"
            tabindex="0"
            title="Show upload queue"
            onclick={(e) => { e.stopPropagation(); queueDrawerOpen = !queueDrawerOpen; }}
            onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); e.stopPropagation(); queueDrawerOpen = !queueDrawerOpen; } }}
          ></i>
        </button>

        {#if queueDrawerOpen}
          <div class="queue-drawer" transition:fly={{ y: 8, duration: prefersReducedMotion ? 0 : 180 }}>
            <div class="queue-drawer-head">
              <span>Upload Queue</span>
              <span class="queue-drawer-meta">{activeCount} active · {queuedCount} queued · {doneCount} done · {skippedCount} skipped</span>
              <div class="queue-progress" style="height: 4px; background: rgba(255,255,255,0.08); border-radius: 2px; margin-top: 4px; overflow: hidden;"><div class="queue-progress-bar" style="height: 100%; background: var(--accent); width: {uploadQueue.length ? (doneCount / uploadQueue.length * 100) : 0}%; transition: width 0.3s;"></div></div>
            </div>
            <div class="queue-drawer-list">
              {#each uploadQueue as q (q.file_path)}
                <div class="queue-row queue-{q.state}" transition:fly={{ x: -8, duration: prefersReducedMotion ? 0 : 150 }}>
                  <i class="fa-solid {q.state === 'active' ? 'fa-spinner fa-spin' : q.state === 'done' ? 'fa-check' : q.state === 'skipped' ? 'fa-ban' : 'fa-clock'} queue-row-icon"></i>
                  <div class="queue-row-main">
                    <span class="queue-row-name" title={q.state === 'skipped' ? (q.reason ? `Skipped — ${q.reason}` : "Skipped — already in History or filtered by min-fight (no re-upload needed)") : q.file_name}>{q.file_name}</span>
                                                            {#if q.state === 'skipped'}
                                                                                  <span class="queue-row-reason">{q.reason || "Skipped — History or min-fight"}</span>
                                                                                {/if}
                  </div>
                  <span class="queue-row-state">{q.state === 'active' ? 'Uploading' : q.state === 'done' ? 'Done' : q.state === 'skipped' ? 'Skipped' : 'Queued'}</span>
                  {#if q.state !== 'done' && q.state !== 'skipped'}
                    <button class="queue-row-cancel" style="border: none; background: transparent; color: var(--accent); cursor: pointer; font-size: 12px; padding: 0 4px;" onclick={() => invoke('cancel_upload', { filePath: q.file_path })} title="Cancel">✕</button>
                  {/if}
                </div>
              {/each}
            </div>
            <button class="queue-drawer-pause" onclick={togglePauseUploads}>
              {uploadPaused ? '▶ Resume Uploads' : '⏸ Pause Uploads'}
            </button>
            <button class="queue-drawer-pause" onclick={() => { uploadQueue = uploadQueue.filter(q => q.state !== 'done' && q.state !== 'skipped'); }} style="margin-left: 6px;">
              Clear finished
            </button>
          </div>
        {/if}
      {/if}

      {#if wingmanQueue.length > 0 && wingman_enabled}
        <button
          class="sb-queue-pill"
          aria-expanded={wingmanDrawerOpen}
          onclick={() => { wingmanDrawerOpen = !wingmanDrawerOpen; }}
        >
          <i class="fa-solid fa-rotate sb-spin"></i>
          Wingman retry {wingmanQueue.length}
          <i class="fa-solid fa-chevron-up sb-chevron" class:open={wingmanDrawerOpen}></i>
        </button>
        {#if wingmanDrawerOpen}
          <div class="queue-drawer" transition:fly={{ y: 8, duration: prefersReducedMotion ? 0 : 180 }}>
            <div class="queue-drawer-head">
              <span>Wingman Retries</span>
              <span class="queue-drawer-meta">{wingmanQueue.length} queued</span>
            </div>
            <div class="queue-drawer-list">
              {#each wingmanQueue as fp (fp)}
                <div class="queue-row">
                  <i class="fa-solid fa-clock queue-row-icon"></i>
                  <span class="queue-row-name" title={fp}>{fp.split('/').pop()}</span>
                  <button class="queue-row-cancel" style="border: none; background: transparent; color: #fca5a5; cursor: pointer; font-size: 12px; padding: 0 4px;" onclick={() => { wingmanQueue = wingmanQueue.filter(x => x !== fp); }} title="Cancel">✕</button>
                </div>
              {/each}
            </div>
            <button class="queue-drawer-pause" style="background: color-mix(in srgb, #ef4444 15%, transparent); border-color: #ef4444; color: #fca5a5;" onclick={() => { wingmanQueue = []; wingmanQueueRunning = false; wingmanDrawerOpen = false; }}>
              Cancel all
            </button>
          </div>
        {/if}
      {/if}

      {#if dpsQueue.length > 0 || dpsQueueRunning}
        <span class="sb-queue-pill">
          <i class="fa-solid fa-rotate sb-spin"></i>
          dps.report re-upload {dpsQueueRunning ? `${dpsQueueDone}/${dpsQueueDone + dpsQueue.length}` : dpsQueue.length}
        </span>
      {:else if onHoldCount > 0 && !dpsQueueRunning && dpsQueue.length === 0}
        <button class="sb-retry-btn" onclick={retryOnHoldLogs} disabled={dpsReportStatus !== 'online'}
          title={dpsReportStatus === 'online' ? 'Re-upload all On Hold logs now.' : 'dps.report offline — retry paused'}>
          <i class="fa-solid fa-rotate-right"></i> Retry On Hold ({onHoldCount})
        </button>
      {/if}
      {#if failedWingmanCount > 0 && !wingmanQueueRunning && wingmanQueue.length === 0}
        <button class="sb-retry-btn" onclick={retryAllFailedWingman} disabled={wingmanStatus === 'offline'}
          title={wingmanStatus === 'offline' ? 'Wingman down — retry will resume when it recovers.' : 'Re-send all failed Wingman imports now.'}>
          <i class="fa-solid fa-rotate-right"></i> Retry Wingman ({failedWingmanCount})
        </button>
      {/if}
    </div>
  </footer>
</main>

{#if activeReplayUrl}
  <div class="replay-modal-overlay" role="button" tabindex="0" aria-label="Close replay" onclick={(e) => { if (e.target === e.currentTarget) closeReplayModal(); }} onkeydown={(e) => { if (e.key === 'Escape' || e.key === 'Enter') closeReplayModal(); }}>
    <div class="replay-modal">
      <div class="replay-modal-header">
        <span class="replay-modal-title"><i class="fa-solid fa-gamepad" style="margin-right:6px;"></i>2D Replay</span>
        <div class="replay-modal-controls">
          <div class="custom-tooltip-container">
            <button class="replay-ctrl-btn" title="" aria-label="Zoom out" onclick={() => zoomLevel = Math.max(0.3, +(zoomLevel - 0.1).toFixed(2))}><i class="fa-solid fa-magnifying-glass-minus"></i></button>
            <div class="custom-tooltip">Zoom out</div>
          </div>
          <span class="replay-zoom-label">{Math.round(zoomLevel * 100)}%</span>
          <div class="custom-tooltip-container">
            <button class="replay-ctrl-btn" title="" aria-label="Zoom in" onclick={() => zoomLevel = Math.min(2.5, +(zoomLevel + 0.1).toFixed(2))}><i class="fa-solid fa-magnifying-glass-plus"></i></button>
            <div class="custom-tooltip">Zoom in</div>
          </div>
          <div class="custom-tooltip-container">
            <button class="replay-ctrl-btn" title="" aria-label="Open in browser" onclick={() => { if (activeReplayUrl) openExternalUrl(activeReplayUrl); }}><i class="fa-solid fa-arrow-up-right-from-square"></i></button>
            <div class="custom-tooltip">Open in browser</div>
          </div>
          <div class="custom-tooltip-container" style="cursor: pointer;">
            <button class="replay-ctrl-btn close" title="" aria-label="Close" onclick={closeReplayModal}><i class="fa-solid fa-xmark"></i></button>
            <div class="custom-tooltip">Close</div>
          </div>
        </div>
      </div>
      <div class="replay-modal-body">
        {#if isIframeLoading}
          <div class="replay-loading"><i class="fa-solid fa-spinner fa-spin"></i> Loading replay…</div>
        {/if}
        <iframe
          src={activeReplayUrl}
          title="dps.report 2D Replay"
          class="replay-iframe"
          style="zoom: {zoomLevel};"
          onload={() => isIframeLoading = false}
        ></iframe>
      </div>
    </div>
  </div>
{/if}

{#if confirmDialog}
  <div class="confirm-modal-overlay" role="button" tabindex="0" aria-label="Cancel" onclick={(e) => { if (e.target === e.currentTarget) closeConfirm(); }} onkeydown={(e) => { if (e.key === 'Escape' || e.key === 'Enter') closeConfirm(); }}>
    <div class="confirm-modal">
      <div class="confirm-modal-icon"><i class="fa-solid fa-triangle-exclamation"></i></div>
      <h3 class="confirm-modal-title">{confirmDialog.title}</h3>
      <p class="confirm-modal-message">{confirmDialog.message}</p>
      <div class="confirm-modal-actions">
        <button class="creator-btn cancel" onclick={closeConfirm}>Cancel</button>
        <button class="creator-btn save confirm-danger" onclick={() => { confirmDialog?.onConfirm(); closeConfirm(); }}>Delete</button>
      </div>
    </div>
  </div>
{/if}

{#if showConfirmDelete && pendingDeleteSubFolder}
  <div class="confirm-modal-overlay" role="button" tabindex="0" aria-label="Cancel" onclick={(e) => { if (e.target === e.currentTarget) showConfirmDelete = false; }} onkeydown={(e) => { if (e.key === 'Escape' || e.key === 'Enter') showConfirmDelete = false; }}>
    <div class="confirm-modal">
      <div class="confirm-modal-icon"><i class="fa-solid fa-triangle-exclamation"></i></div>
      <h3 class="confirm-modal-title">Delete subfolder "{pendingDeleteSubFolder.name}"?</h3>
      <p class="confirm-modal-message">Its logs move back to Main Folder.</p>
      <div class="confirm-modal-actions">
        <button class="creator-btn cancel" onclick={() => showConfirmDelete = false}>Cancel</button>
        <button class="creator-btn save confirm-danger" onclick={() => {
          deletingSubFolderId = pendingDeleteSubFolder!.subFolderId;
          const sid = pendingDeleteSubFolder!.subFolderId;
          const ssid = pendingDeleteSubFolder!.sessionId;
          showConfirmDelete = false;
          pendingDeleteSubFolder = null;
          setTimeout(() => { deleteSubFolder(ssid, sid); }, 150);
        }}>Delete</button>
      </div>
    </div>
  </div>
{/if}

{#if showConfirmDelete && pendingDeleteSubFolder}
  <div class="confirm-modal-overlay" role="button" tabindex="0" aria-label="Cancel" onclick={(e) => { if (e.target === e.currentTarget) showConfirmDelete = false; }} onkeydown={(e) => { if (e.key === 'Escape' || e.key === 'Enter') showConfirmDelete = false; }}>
    <div class="confirm-modal">
      <div class="confirm-modal-icon"><i class="fa-solid fa-triangle-exclamation"></i></div>
      <h3 class="confirm-modal-title">Delete subfolder "{pendingDeleteSubFolder.name}"?</h3>
      <p class="confirm-modal-message">Its logs move back to Main Folder.</p>
      <div class="confirm-modal-actions">
        <button class="creator-btn cancel" onclick={() => showConfirmDelete = false}>Cancel</button>
        <button class="creator-btn save confirm-danger" onclick={() => {
          deletingSubFolderId = pendingDeleteSubFolder!.subFolderId;
          const sid = pendingDeleteSubFolder!.subFolderId;
          const ssid = pendingDeleteSubFolder!.sessionId;
          showConfirmDelete = false;
          pendingDeleteSubFolder = null;
          setTimeout(() => { deleteSubFolder(ssid, sid); }, 150);
        }}>Delete</button>
      </div>
    </div>
  </div>
{/if}

{#if isCreatingSubFolder && activeSession}
  <div class="subfolder-modal-overlay" role="button" tabindex="0" aria-label="Cancel" onclick={(e) => { if (e.target === e.currentTarget) { isCreatingSubFolder = false; newSubFolderName = ''; } }} onkeydown={(e) => { if (e.key === 'Escape' || e.key === 'Enter') { isCreatingSubFolder = false; newSubFolderName = ''; } }}>
    <div class="subfolder-modal" role="dialog" aria-modal="true">
      <div class="subfolder-modal-head">
        <div class="subfolder-modal-title"><i class="fa-solid fa-folder-plus"></i> New Subfolder</div>
        <button class="subfolder-modal-close" onclick={() => { isCreatingSubFolder = false; newSubFolderName = ''; }} aria-label="Close"><i class="fa-solid fa-xmark"></i></button>
      </div>

      <label class="sf-field-label" for="sf-name-input">Name</label>
      <input
        id="sf-name-input"
        class="sf-name-input"
        type="text"
        placeholder="Subfolder name..."
        bind:value={newSubFolderName}
        onkeydown={(e) => { e.stopPropagation(); if (e.key === 'Enter') { if (!newSubFolderName.trim()) return; if (!createSubFolder(activeSession.id, newSubFolderName, newSubFolderColor)) showToast(`"${newSubFolderName.trim()}" already exists in ${activeSession.name}.`); } if (e.key === 'Escape') { isCreatingSubFolder = false; newSubFolderName = ''; } }}
        use:focusOnMount
      />

      {@render swatchPicker({ label: "Subfolder color", selected: newSubFolderColor, hex: newSubFolderColor, onSelect: (hex) => newSubFolderColor = hex, onCustom: (hex) => newSubFolderColor = hex })}

      <div class="sf-preview">
        <span class="sf-preview-label">Preview</span>
        <span class="subfolder-tab" style="pointer-events: none;">
          <button class="tab-label">
            <i class="fa-solid fa-folder folder-glyph" style="color: {swatchHex(newSubFolderColor)};"></i>
            {newSubFolderName.trim() || 'New Subfolder'}
            <span class="tab-count">0</span>
          </button>
        </span>
      </div>

      <div class="subfolder-modal-actions">
        <button class="creator-btn cancel btn-neutral" onclick={() => { isCreatingSubFolder = false; newSubFolderName = ''; }}>Cancel</button>
        <button class="creator-btn save" disabled={!newSubFolderName.trim()} onclick={() => { if (!createSubFolder(activeSession.id, newSubFolderName, newSubFolderColor)) showToast(`"${newSubFolderName.trim()}" already exists in ${activeSession.name}.`); }}>Create</button>
      </div>
    </div>
  </div>
{/if}

<!-- Colour palette used by the folder/session modals (swatch grid + custom input) -->
{#snippet swatchPicker({ label, selected, hex, onSelect, onCustom }: {
  label: string;
  selected: string;
  hex: string;
  onSelect: (hex: string) => void;
  onCustom: (hex: string) => void;
})}
  <span class="sf-field-label" role="group" aria-label={label}>Color</span>
  <div class="sf-swatches">
    {#each FOLDER_PALETTE as p}
      <button
        class="sf-swatch"
        class:selected={selected === p.hex}
        aria-label={`Use ${p.name}`}
        title={p.name}
        style={`background:${p.hex};`}
        onclick={() => onSelect(p.hex)}
      ></button>
    {/each}
  </div>
  <div class="sf-custom-color">
    <input
      type="color"
      class="sf-color-input"
      aria-label="Custom color"
      value={selected}
      oninput={(e) => onCustom((e.currentTarget as HTMLInputElement).value)}
    />
    <span class="sf-custom-label">Custom</span>
    <span class="sf-custom-hex">{hex.toUpperCase()}</span>
  </div>
{/snippet}

<!-- Compact dot palette used by the end-session and inline create-folder forms -->
{#snippet colorDotPicker({ label, selected, onSelect, onCustom }: {
  label: string;
  selected: string;
  onSelect: (hex: string) => void;
  onCustom: (hex: string) => void;
})}
  <div class="color-picker-row" role="radiogroup" aria-label={label}>
    {#each FOLDER_PALETTE as p}
      <button
        class="color-dot-btn"
        class:selected={selected === p.hex}
        role="radio"
        aria-checked={selected === p.hex}
        aria-label={`Choose ${p.name}`}
        title={p.name}
        onclick={() => onSelect(p.hex)}
        style={`width: 18px; height: 18px; border-radius: 50%; border: ${selected === p.hex ? '2px solid white' : 'none'}; cursor: pointer; background: ${p.hex};`}
      ></button>
    {/each}
    <input
      type="color"
      class="sf-color-input"
      aria-label="Custom color"
      title="Custom color"
      value={selected}
      oninput={(e) => onCustom((e.currentTarget as HTMLInputElement).value)}
      style="width:18px; height:18px; padding:0; border:none; background:none; cursor:pointer;"
    />
  </div>
{/snippet}

{#if newFolderModalOpen}
  <div class="subfolder-modal-overlay" role="button" tabindex="0" aria-label="Cancel" onclick={(e) => { if (e.target === e.currentTarget) { newFolderModalOpen = false; editFolderId = null; } }} onkeydown={(e) => { if (e.key === 'Escape') { newFolderModalOpen = false; editFolderId = null; } }}>
    <div class="subfolder-modal" role="dialog" aria-modal="true">
      <div class="subfolder-modal-head">
        <div class="subfolder-modal-title">
          <i class="fa-solid {editFolderId ? 'fa-pen-to-square' : 'fa-folder-plus'}"></i>
          {editFolderId ? 'Edit Folder' : 'New Folder'}
        </div>
        <button class="subfolder-modal-close" onclick={() => { newFolderModalOpen = false; editFolderId = null; }} aria-label="Close"><i class="fa-solid fa-xmark"></i></button>
      </div>

      <label class="sf-field-label" for="folder-name-input">Name</label>
      {#if editFolderId}
        <input
          id="folder-name-input"
          class="sf-name-input"
          type="text"
          placeholder="Folder name..."
          bind:value={editFolderName}
          onkeydown={(e) => { e.stopPropagation(); if (e.key === 'Enter') applyEditFolder(); if (e.key === 'Escape') { newFolderModalOpen = false; editFolderId = null; } }}
          use:focusOnMount
        />
      {:else}
        <input
          id="folder-name-input"
          class="sf-name-input"
          type="text"
          placeholder="Folder name..."
          bind:value={newSessionName}
          onkeydown={(e) => { e.stopPropagation(); if (e.key === 'Enter') createSession(); if (e.key === 'Escape') { newFolderModalOpen = false; editFolderId = null; } }}
          use:focusOnMount
        />
      {/if}

      {@render swatchPicker({ label: "Folder color", selected: editFolderId ? editFolderColor : newSessionColor, hex: editFolderId ? editFolderColor : newSessionColor, onSelect: (hex) => { if (editFolderId) editFolderColor = hex; else newSessionColor = hex; }, onCustom: (hex) => { if (editFolderId) editFolderColor = hex; else newSessionColor = hex; } })}

      <div class="sf-preview">
        <span class="sf-preview-label">Preview</span>
        <span class="folder-card" style="--folder-color: {swatchHex(editFolderId ? editFolderColor : newSessionColor)}; width: 100%; cursor: default;">
          <span class="folder-accent"></span>
          <span class="folder-card-icon" style="font-size: 18px;"><i class="fa-solid fa-folder"></i></span>
          <span class="folder-card-name" style="font-size: 13px;">{(editFolderId ? editFolderName : newSessionName).trim() || (editFolderId ? 'Folder name' : 'New Folder')}</span>
        </span>
      </div>

      <div class="subfolder-modal-actions">
        <button class="creator-btn cancel" onclick={() => { newFolderModalOpen = false; editFolderId = null; }}>Cancel</button>
        {#if editFolderId}
          <button class="creator-btn save" disabled={!editFolderName.trim()} onclick={applyEditFolder}>Save</button>
        {:else}
          <button class="creator-btn save" disabled={!newSessionName.trim()} onclick={createSession}>Create</button>
        {/if}
      </div>
    </div>
  </div>
{/if}

{#if pickerModal}
  {@const pm = pickerModal}
  {@const bossNames = distinctBossNames(pm.logs)}
  <div class="picker-modal-overlay" role="button" tabindex="0" aria-label="Close" onclick={(e) => { if (e.target === e.currentTarget) closePickerModal(); }} onkeydown={(e) => { if (e.key === 'Escape') closePickerModal(); }}>
    <div class="picker-modal" role="dialog" aria-modal="true" tabindex="-1" onkeydown={pickerKeydown}>
      <div class="picker-modal-head">
        <div class="picker-modal-title"><i class="fa-solid fa-folder-open"></i> {pm.title}</div>
        <button class="picker-modal-close" onclick={closePickerModal} aria-label="Close"><i class="fa-solid fa-xmark"></i></button>
      </div>

      {#if pm.logs.length > 1}
        <div class="picker-modal-sub">{pm.logs.length} logs selected</div>
        {#if bossNames.length}
          <div class="picker-modal-bosses" title={bossNames.join(", ")}>
            {bossNames.slice(0, 4).join(" · ")}{bossNames.length > 4 ? ` +${bossNames.length - 4} more` : ""}
          </div>
        {/if}
      {:else if pm.logs[0]?.boss_name}
        <div class="picker-modal-sub">{pm.logs[0].boss_name}</div>
      {/if}

      <!-- End-Session only: rename + pick subfolder color before filing -->
      {#if pm.flow === "session" && captureSession}
        <div class="session-meta-edit">
          <div class="session-meta-label-row">
            <label class="session-meta-label" for="session-name-input">Subfolder name</label>
            <span class="session-name-count" class:near-limit={sessionDraftName.length >= 50}>{sessionDraftName.length}/60</span>
          </div>
          <input
            id="session-name-input"
            class="session-name-input"
            bind:value={sessionDraftName}
            placeholder="Session name…"
            maxlength="60"
            use:focusOnMount
            onkeydown={(e) => { if (e.key === "Enter") { e.preventDefault(); document.querySelector<HTMLElement>(".picker-modal .picker-item")?.focus(); } }}
          />
          <span class="session-meta-label">Color</span>
          {@render colorDotPicker({ label: "Subfolder color", selected: sessionColor, onSelect: (hex) => sessionColor = hex, onCustom: (hex) => sessionColor = hex })}
          <div class="sf-preview">
            <span class="sf-preview-label">Preview</span>
            <span class="subfolder-tab" style="pointer-events: none;">
              <span class="tab-label">
                <i class="fa-solid fa-folder folder-glyph" style="color: {swatchHex(sessionColor)};"></i>
                {sessionDraftName.trim() || "New Subfolder"}
              </span>
            </span>
          </div>
        </div>
      {/if}

      <!-- Move flow: pick a target subfolder (or [Main Folder]) -->
      {#if pm.flow === "move"}
        {#if pm.excludeSubFolderId != null}
          <button class="picker-item" onclick={() => pm.onPick(null)}>
            📂 [Main Folder]
          </button>
        {/if}
        {#each sessions.find(s => s.id === pm.sessionId)?.subfolders ?? [] as sf}
          {#if sf.id !== pm.excludeSubFolderId}
            <button class="picker-item" onclick={() => pm.onPick(sf.id)}>
              <span class="folder-dot" style="color: {swatchHex(sf.color)};">●</span> {sf.name}
              <span class="picker-item-count">{sf.logs.length}</span>
            </button>
          {/if}
        {/each}
      <!-- Save / End-Session flow: pick a destination Folder (or create one inline) -->
      {:else}
        {#if creatingNewFolderInPicker}
          <!-- Inline Create-Folder form (same modal surface) -->
          <div class="picker-create-folder">
            <label class="session-meta-label" for="picker-new-folder-name">Folder name</label>
            <input
              id="picker-new-folder-name"
              class="session-name-input"
              bind:value={newSessionName}
              placeholder="Folder name…"
              maxlength="32"
              use:focusOnMount
              onkeydown={async (e) => { if (e.key === "Enter" && newSessionName.trim()) { const id = await createSession(); creatingNewFolderInPicker = false; if (id) pm.onPick(id); } }}
            />
            <span class="session-meta-label">Color</span>
            {@render colorDotPicker({ label: "Folder color", selected: newSessionColor, onSelect: (hex) => newSessionColor = hex, onCustom: (hex) => newSessionColor = hex })}
            <div class="picker-create-actions">
              <button
                class="creator-btn confirm"
                disabled={!newSessionName.trim()}
                onclick={async () => { const id = await createSession(); creatingNewFolderInPicker = false; if (id) pm.onPick(id); }}
              >Create</button>
              <button class="creator-btn cancel" onclick={() => { creatingNewFolderInPicker = false; newSessionName = ""; }}>Cancel</button>
            </div>
          </div>
        {:else if sessions.length === 0}
          <div class="picker-empty">
            <i class="fa-solid fa-folder-open"></i>
            <p class="picker-empty-title">No folders yet</p>
            <p class="picker-empty-hint">Create a folder to file this session into.</p>
          </div>
          <button class="picker-item picker-create-btn" onclick={() => { creatingNewFolderInPicker = true; }}>
            <i class="fa-solid fa-folder-plus"></i> Create Folder
          </button>
        {:else}
          <button class="picker-item picker-create-btn" onclick={() => { creatingNewFolderInPicker = true; }}>
            <i class="fa-solid fa-folder-plus"></i> Create new folder
          </button>
          {#each sessions as s}
            {@const folderLogCount = s.logs.length + (s.subfolders ?? []).reduce((n, sf) => n + sf.logs.length, 0)}
            <button class="picker-item" onclick={() => pm.onPick(s.id)}>
              <span class="folder-dot" style="color: {swatchHex(s.color)};">●</span> {s.name}
              <span class="picker-item-count">{folderLogCount}</span>
            </button>
          {/each}
        {/if}
      {/if}

      {#if pm.flow === "session" && captureSession}
        <div class="picker-session-footer">
          <span class="picker-session-hint">{pm.logs.length} log{pm.logs.length > 1 ? "s" : ""} will be filed into a new subfolder</span>
          <div class="picker-session-actions">
            <button class="creator-btn cancel" onclick={closePickerModal}>Cancel</button>
            <button class="creator-btn danger" title="Ends the session — logs stay in the Feed" onclick={discardCaptureSession}>Don't Save</button>
          </div>
        </div>
      {/if}
    </div>
  </div>
{/if}

{#if vlModal}
  <div class="vl-modal-overlay" role="button" tabindex="0" aria-label="Close" onclick={(e) => { if (e.target === e.currentTarget) vlModal = null; }} onkeydown={(e) => { if (e.key === 'Escape') vlModal = null; }}>
    <div class="vl-modal">
      <div class="vl-modal-head">
        <div>
          <div class="vl-modal-title"><i class="fa-solid fa-medal"></i> Void Lounge Rank</div>
          <div class="vl-modal-sub">{vlModal.encounter.display}</div>
        </div>
        <button class="vl-modal-close" onclick={() => (vlModal = null)} aria-label="Close"><i class="fa-solid fa-xmark"></i></button>
      </div>
      <div class="vl-rank-grid">
        {#each vlModal.encounter.ranks as rank}
          {@const selected = vlRanksOf(vlModal.log).includes(rank.id)}
          <button class="vl-rank-card" class:selected onclick={() => setVlRanks(rank.id, !selected)} style="--vl-text: {rank.text_color}; --vl-bg: {rank.bg_color};">
            <div class="vl-rank-card-top">
              <img src={rank.icon} alt="" class="vl-rank-icon" />
              <span class="vl-rank-label">{rank.label}</span>
              {#if selected}<span class="vl-rank-check"><i class="fa-solid fa-circle-check"></i></span>{/if}
            </div>
            <p class="vl-rank-desc">{rank.description}</p>
            {#if rank.url}<a href={rank.url} target="_blank" rel="noopener noreferrer" class="vl-rank-link">{rank.url} ↗</a>{/if}
            {#if rank.auto}<span class="vl-rank-auto">Auto-awarded on a successful {rank.auto === 'lcm' ? 'Legendary CM' : 'CM'} kill</span>{/if}
          </button>
        {/each}
      </div>
      {#if vlRanksOf(vlModal.log).length}
        <div class="vl-modal-foot">
          <button class="creator-btn cancel" onclick={() => { for (const id of vlRanksOf(vlModal?.log)) setVlRanks(id, false); }}>Clear all ranks</button>
        </div>
      {/if}
    </div>
  </div>
{/if}

{#if webhookLogOpen}
  <div class="confirm-modal-overlay" role="button" tabindex="0" aria-label="Close webhook log" onclick={(e) => { if (e.target === e.currentTarget) webhookLogOpen = false; }} onkeydown={(e) => { if (e.key === 'Escape' || e.key === 'Enter') webhookLogOpen = false; }}>
    <div class="wh-log-modal" role="dialog" aria-modal="true" aria-label="Webhook delivery log" tabindex="-1">
      <div class="wh-log-head">
        <div class="wh-log-title">
          <span class="wh-log-icon"><i class="fa-solid fa-clipboard-list"></i></span>
          <div>
            <h3>Webhook Delivery Log</h3>
            <p class="wh-log-sub">Every delivery decision — why a log did or didn't post. Capped at the last 1000 entries.</p>
          </div>
        </div>
        <button class="wh-log-close" onclick={() => (webhookLogOpen = false)} aria-label="Close"><i class="fa-solid fa-xmark"></i></button>
      </div>
      {#if webhookLogLoading}
        <div class="wh-log-empty">Loading…</div>
      {:else if webhookLogRows.length === 0}
        <div class="wh-log-empty">No webhook activity recorded yet. Upload a log (or hit Test) to populate this.</div>
      {:else}
        <div class="wh-log-table-wrap">
          <table class="wh-log-table">
            <thead>
              <tr>
                <th>Time</th>
                <th>Webhook</th>
                <th>Boss</th>
                <th>Result</th>
                <th>Mode</th>
                <th>Evaluated</th>
                <th>Reason</th>
                <th>Delivered</th>
              </tr>
            </thead>
            <tbody>
              {#each webhookLogRows as row}
                <tr class:wh-row-skip={!row.evaluated}>
                  <td class="wh-cell-ts"><span class="wh-ts-dot"></span>{row.ts.split('.')[0].replace('T', ' ')}</td>
                  <td><span class="wh-pill wh-pill-wh">{row.webhook_label || row.webhook_id}</span></td>
                  <td class="wh-cell-boss">{row.boss || "—"}</td>
                  <td><span class="wh-pill {row.outcome === 'kill' ? 'wh-pill-kill' : row.outcome === 'wipe' ? 'wh-pill-wipe' : 'wh-pill-muted'}">{row.outcome || "—"}</span></td>
                  <td><span class="wh-pill wh-pill-mode">{row.mode || "—"}</span></td>
                  <td><span class="wh-pill {row.evaluated ? 'wh-yes' : 'wh-no'}">{row.evaluated ? "yes" : "no"}</span></td>
                  <td class="wh-cell-reason">{row.reason || "—"}</td>
                  <td>
                    {#if row.delivered === true}<span class="wh-deliv wh-deliv-ok"><i class="fa-solid fa-check"></i></span>
                    {:else if row.delivered === false}<span class="wh-deliv wh-deliv-bad"><i class="fa-solid fa-xmark"></i></span>
                    {:else}<span class="wh-deliv wh-deliv-na">—</span>{/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>
  </div>
{/if}

{#if ctxMenu}
  <div class="ctx-menu" style="left:{ctxMenu.x}px; top:{ctxMenu.y}px;" role="menu">
    {#each ctxMenu.items as item}
      <button class="ctx-item {item.danger ? 'danger' : ''}" role="menuitem" onclick={() => { item.onSelect(); closeContextMenu(); }}>
        {#if item.icon}<i class="fa-solid {item.icon}"></i>{/if}
        {item.label}
      </button>
    {/each}
  </div>
{/if}

<LogFormatterModal
  logs={selectedLogsList}
  ctx={formatterContext}
  open={showFormatterPanel}
  onclose={() => (showFormatterPanel = false)}
/>

{#if statsModal}
  <StatsModal
    permalink={statsModal.permalink}
    external={statsModal.external}
    bossName={statsModal.bossName}
    bossIcon={statsModal.bossIcon}
    localPath={statsModal.localPath}
    onClose={() => { statsModal = null; refreshCacheSize(); }}
  />
{/if}

{#if showClearCacheModal}
  <div
    class="confirm-modal-overlay"
    role="button"
    tabindex="0"
    aria-label="Close cache confirm modal"
    onclick={(e) => { if (e.target === e.currentTarget) showClearCacheModal = false; }}
    onkeydown={(e) => { if (e.key === 'Escape') showClearCacheModal = false; }}
  >
    <div class="confirm-modal-card" role="dialog" aria-modal="true" aria-label="Clear cache confirmation" tabindex="-1">
      <div class="confirm-modal-head">
        <span class="confirm-modal-icon danger"><i class="fa-solid fa-triangle-exclamation"></i></span>
        <div>
          <h3 class="confirm-modal-title">Clear Stats Log Cache?</h3>
          <p class="confirm-modal-sub">This action will delete the Stats payload for {statsCacheCount} logs ({formatSize(statsCacheSize)}).</p>
        </div>
      </div>
      <div class="confirm-modal-body">
        <p>Parsed logs are stored on your disk so the <strong>Stats</strong> button opens instantly. Clearing the cache frees disk space; those logs are re-parsed or re-downloaded the next time you open them.</p>
      </div>
      <div class="confirm-modal-actions">
        <button type="button" class="confirm-btn cancel" onclick={() => (showClearCacheModal = false)}>
          Cancel
        </button>
        <button type="button" class="confirm-btn danger" onclick={confirmPurgeStatsCache}>
          <i class="fa-solid fa-trash-can" style="margin-right: 4px;"></i> Clear Cache
        </button>
      </div>
    </div>
  </div>
{/if}

{#if showClearHistoryModal}
  <div
    class="confirm-modal-overlay"
    role="button"
    tabindex="0"
    aria-label="Close history confirm modal"
    onclick={(e) => { if (e.target === e.currentTarget) showClearHistoryModal = false; }}
    onkeydown={(e) => { if (e.key === 'Escape') showClearHistoryModal = false; }}
  >
    <div class="confirm-modal-card" role="dialog" aria-modal="true" aria-label="Clear history confirmation" tabindex="-1">
      <div class="confirm-modal-head">
        <span class="confirm-modal-icon danger"><i class="fa-solid fa-triangle-exclamation"></i></span>
        <div>
          <h3 class="confirm-modal-title">Purge Analytics &amp; History?</h3>
          <p class="confirm-modal-sub">This action will delete {historyCacheCount} uploaded records ({formatSize(historyCacheSize)}).</p>
        </div>
      </div>
      <div class="confirm-modal-body">
              <p>This action will completely empty your local history database (`history.db`). Before purging, the app creates a backup in <code>history_backups/manual</code>. If that backup fails, the purge will stop. Your Analytics Dashboard graphs, wipe statistics, and the History Log list will be cleared. This action cannot be undone.</p>
              {#if clearHistoryError}
                <p style="color: #fca5a5; margin-top: 8px;">{clearHistoryError}</p>
              {/if}
            </div>
            <div class="confirm-modal-actions">
              <button type="button" class="confirm-btn cancel" onclick={() => { showClearHistoryModal = false; clearHistoryError = null; }}>
                Cancel
              </button>
              <button type="button" class="confirm-btn danger" onclick={confirmPurgeHistoryCache}>
                <i class="fa-solid fa-trash-can" style="margin-right: 4px;"></i> Purge History
              </button>
            </div>
    </div>
  </div>
{/if}

{#if showCloseBackupModal}
  <div
    class="confirm-modal-overlay"
    role="dialog"
    aria-modal="true"
    aria-label={closeBackupError ? "Backup failed" : closeBackupDone ? "Backup complete" : "Backing up database"}
    transition:fade={{ duration: 150 }}
  >
    <div
      class="confirm-modal-card close-backup-card"
      transition:scale={{ duration: 200, start: 0.9 }}
      style={closeBackupDone || closeBackupError ? "min-height:160px;" : ""}
    >
      <div
        class="confirm-modal-head"
        style={closeBackupDone || closeBackupError
          ? "flex:1;flex-direction:column;align-items:center;justify-content:center;text-align:center;gap:12px;"
          : ""}
      >
        <span
          class="confirm-modal-icon close-backup-icon"
          class:done={closeBackupDone}
          class:error={closeBackupError}
          style={closeBackupDone || closeBackupError
            ? "margin-bottom:4px;width:44px;height:44px;font-size:20px;"
            : ""}
        >
          <i class={closeBackupError ? "fa-solid fa-triangle-exclamation" : "fa-solid fa-database"}></i>
        </span>
        <div>
          <h3 class="confirm-modal-title">
            {closeBackupError
              ? "Backup did not complete"
              : closeBackupDone
                ? closeBackupEmpty
                  ? "Nothing to back up"
                  : "Backup completed"
              : "Backing up database…"}
          </h3>
          <p class="confirm-modal-sub">
            {closeBackupError
              ? "Your history is safe. The app is still open — fix the backup and retry, or cancel closing."
              : closeBackupDone
                ? closeBackupEmpty
                  ? "No history database was found. Nothing to back up."
                  : "You're safe to close the app."
              : "Creating a fresh backup. Please wait."}
          </p>
        </div>
      </div>
      <div class="confirm-modal-body">
        {#if closeBackupError}
          <p style="color: #fca5a5;">{closeBackupError}</p>
        {:else if !closeBackupDone}
          <div style="display:flex;align-items:center;gap:10px;">
            <i class="fa-solid fa-spinner fa-spin close-backup-spinner"></i>
            <span>Working…</span>
          </div>
        {:else if closeBackupEmpty}
                  <p>No history database was found, so there was nothing to back up.</p>
                {/if}
              </div>
              <div class="confirm-modal-actions close-backup-actions">
                {#if closeBackupError}
                  <button type="button" class="confirm-btn cancel" onclick={cancelCloseBackup} disabled={closeBackupRetrying}>
                    Cancel close
                  </button>
                  <button type="button" class="confirm-btn" onclick={runCloseBackup} disabled={closeBackupRetrying}>
                    {closeBackupRetrying ? "Retrying…" : "Try again"}
                  </button>
                {:else if closeBackupDone}
                  <button type="button" class="confirm-btn danger close-backup-close" onclick={finishClose}>
                    <i class="fa-solid fa-xmark" style="margin-right: 4px;"></i> Close
                  </button>
                {:else}
                  <button type="button" class="confirm-btn" disabled>Working…</button>
                {/if}
              </div>
            </div>
          </div>
{/if}

{#if showClearHtmlCacheModal}
  <div
    class="confirm-modal-overlay"
    role="button"
    tabindex="0"
    aria-label="Close HTML cache confirm modal"
    onclick={(e) => { if (e.target === e.currentTarget) showClearHtmlCacheModal = false; }}
    onkeydown={(e) => { if (e.key === 'Escape') showClearHtmlCacheModal = false; }}
  >
    <div class="confirm-modal-card" role="dialog" aria-modal="true" aria-label="Clear HTML cache confirmation" tabindex="-1">
      <div class="confirm-modal-head">
        <span class="confirm-modal-icon danger"><i class="fa-solid fa-triangle-exclamation"></i></span>
        <div>
          <h3 class="confirm-modal-title">Purge EI HTML Report Cache?</h3>
          <p class="confirm-modal-sub">This action will delete {htmlCacheCount} cached report files ({formatSize(htmlCacheSize)}).</p>
        </div>
      </div>
      <div class="confirm-modal-body">
        <p>This action will completely empty your local EI HTML report cache. Cached reports will be re-generated from the source <code>.evtc</code> files when you click the View Report button again. This action cannot be undone.</p>
      </div>
      <div class="confirm-modal-actions">
        <button type="button" class="confirm-btn cancel" onclick={() => (showClearHtmlCacheModal = false)}>
          Cancel
        </button>
        <button type="button" class="confirm-btn danger" onclick={confirmPurgeHtmlCache}>
          <i class="fa-solid fa-trash-can" style="margin-right: 4px;"></i> Purge Cache
        </button>
      </div>
    </div>
  </div>
{/if}

{#if showModeBackfillConfirm}
  <div
    class="confirm-modal-overlay"
    role="button"
    tabindex="0"
    aria-label="Close mode backfill confirmation"
    onclick={(e) => { if (e.target === e.currentTarget) showModeBackfillConfirm = false; }}
    onkeydown={(e) => { if (e.key === 'Escape') showModeBackfillConfirm = false; }}
  >
    <div class="confirm-modal-card" role="dialog" aria-modal="true" aria-label="Mode backfill confirmation" tabindex="-1">
      <div class="confirm-modal-head">
        <span class="confirm-modal-icon"><i class="fa-solid fa-shield-halved"></i></span>
        <div>
          <h3 class="confirm-modal-title">Back up history, then apply?</h3>
          <p class="confirm-modal-sub">This will update {modeBackfillDryRun?.fixed ?? 0} record(s) from local log data.</p>
        </div>
      </div>
      <div class="confirm-modal-body">
        <p>The safe pass reads <code>.evtc</code> / <code>.zevtc</code> files and the CM/LCM/Quick Play eligibility rules. It does not call dps.report or Elite Insights. It fills missing flags and corrects provably wrong LCM values.</p>
        {#if modeBackfillBackupPath}
          <div class="mode-backfill-backup-ok">
            <i class="fa-solid fa-circle-check"></i>
            <span>Backup saved: <code>{modeBackfillBackupPath}</code></span>
          </div>
        {:else}
          <div class="mode-backfill-backup-warn">
            <i class="fa-solid fa-triangle-exclamation"></i>
            <span>No backup yet. Take one before applying.</span>
          </div>
          <button type="button" class="confirm-btn" onclick={backupForModeBackfill}>
            <i class="fa-solid fa-copy" style="margin-right: 4px;"></i> Back up DB now
          </button>
        {/if}
        {#if modeBackfillBackupError}
          <p style="color: #fca5a5; font-size: 11px; margin-top: 8px;">{modeBackfillBackupError}</p>
        {/if}
      </div>
      <div class="confirm-modal-actions">
        <button type="button" class="confirm-btn cancel" onclick={() => (showModeBackfillConfirm = false)}>Cancel</button>
        {#if modeBackfillBackupPath && modeBackfillDryRun && modeBackfillDryRun.fixed > 0}
          <button type="button" class="confirm-btn" onclick={startModeBackfillApply}>
            <i class="fa-solid fa-check" style="margin-right: 4px;"></i> Apply {modeBackfillDryRun.fixed} change{modeBackfillDryRun.fixed === 1 ? "" : "s"}
          </button>
        {/if}
      </div>
    </div>
  </div>
{/if}

{#if showPatchNotesModal}
  {@const currentNotes = PATCH_NOTES_DATA.find(p => p.version === currentAppVersion)}
  <div
    class="confirm-modal-overlay patch-notes-overlay"
    role="button"
    tabindex="0"
    aria-label="Close patch notes"
    onclick={(e) => { if (e.target === e.currentTarget) { showPatchNotesModal = false; localStorage.setItem("last_seen_patch_notes", currentAppVersion); } }}
    onkeydown={(e) => { if (e.key === 'Escape') { showPatchNotesModal = false; localStorage.setItem("last_seen_patch_notes", currentAppVersion); } }}
  >
    <div class="patch-notes-modal" role="dialog" aria-modal="true" aria-label="Patch Notes" tabindex="-1">
      <div class="patch-notes-header">
        <div class="patch-notes-title-row">
          <h2>What's New</h2>
          <span class="patch-version-badge">v{currentNotes?.version}</span>
        </div>
        <p class="patch-notes-subtitle">Released on {currentNotes?.date}</p>
      </div>

      {#if currentNotes?.image}
        <img src={currentNotes.image} alt="Patch screenshot" style="width: 100%; max-height: 260px; object-fit: contain; border-radius: 8px; border: 1px solid rgba(255,255,255,0.08); background: rgba(0,0,0,0.3); margin-bottom: 4px;" />
      {/if}

      <div class="patch-notes-body scrollbar-custom">
        {#if currentNotes}
          {#each currentNotes.notes as category}
            <div class="patch-section">
              <h3 class="patch-section-title">{category.category}</h3>
              <div class="patch-items-list">
                {#each category.items as item}
                  <div class="patch-item">
                    <span class="patch-item-bullet">•</span>
                    <div class="patch-item-content">
                      <strong class="patch-item-title">{item.title}</strong>
                      <p class="patch-item-desc">{item.desc}{#if item.url} <a href={item.url} target="_blank" rel="noopener noreferrer" style="color:#fbbf24; font-weight:600; text-decoration:underline;">Download .NET 10 ↗</a>{/if}</p>
                    </div>
                  </div>
                {/each}
              </div>
            </div>
          {/each}
        {/if}
      </div>

      <div class="patch-notes-footer">
        <button type="button" class="btn patch-notes-confirm-btn" onclick={() => { showPatchNotesModal = false; localStorage.setItem("last_seen_patch_notes", currentAppVersion); }}>
          Got It
        </button>
      </div>
    </div>
  </div>
{/if}

{#if isDragging}
  <div class="drag-overlay" class:no-motion={prefersReducedMotion} aria-hidden="true">
    <div class="drag-panel">
      <span class="drag-glyph"><i class="fa-solid fa-file-zipper"></i></span>
      <span class="drag-title">Drop arcdps logs to upload</span>
      <span class="drag-sub">.evtc / .zevtc</span>
    </div>
  </div>
{/if}

{#if accentPickerOpen}
  <div class="accent-picker-overlay" role="button" tabindex="0" aria-label="Close accent picker" onclick={(e) => { if (e.target === e.currentTarget) closeAccentPicker(); }} onkeydown={(e) => { if (e.key === 'Escape') closeAccentPicker(); }}>
    <div class="accent-picker-modal" role="dialog" aria-modal="true" aria-label="Accent color picker">
      <div class="accent-picker-head">
        <div class="accent-picker-title"><i class="fa-solid fa-palette"></i> Accent Color</div>
        <button type="button" class="accent-picker-close" onclick={closeAccentPicker} aria-label="Close"><i class="fa-solid fa-xmark"></i></button>
      </div>

      <!-- Preset dots -->
      <div class="accent-picker-presets">
        {#each ACCENT_PRESETS as c}
          <button type="button" class="accent-picker-dot" class:selected={pickerDraft.toLowerCase() === c.toLowerCase()} style="background: {c};" title={c} aria-label={`Preset ${c}`} onclick={() => pickPreset(c)}></button>
        {/each}
      </div>

      <!-- Custom hue / saturation picker -->
      <div
        class="accent-picker-sv"
        style="background-color: hsl({pickerHue}, 100%, 50%);"
        role="slider"
        aria-label="Saturation and lightness"
        aria-valuenow={Math.round(pickerLight)}
        aria-valuemin="0"
        aria-valuemax="100"
        aria-valuetext={pickerDraft}
        tabindex="0"
        onpointerdown={(e) => {
          const svEl = e.currentTarget as HTMLDivElement;
          const compute = (ev: PointerEvent) => {
            const rect = svEl.getBoundingClientRect();
            const x = Math.max(0, Math.min(1, (ev.clientX - rect.left) / rect.width));
            const y = Math.max(0, Math.min(1, (ev.clientY - rect.top) / rect.height));
            pickerDraft = hslToHex(pickerHue, x * 100, (1 - y) * 100);
          };
          const up = () => { window.removeEventListener('pointermove', compute); window.removeEventListener('pointerup', up); };
          window.addEventListener('pointermove', compute);
          window.addEventListener('pointerup', up);
          compute(e);
        }}
      >
        <span class="accent-picker-sv-cursor" style="left: {pickerSat}%; top: {100 - pickerLight}%; background: {pickerDraft};"></span>
      </div>

      <div class="accent-picker-hue-row">
        <span class="accent-picker-slider-icon"><i class="fa-solid fa-sliders"></i></span>
        <input
          type="range"
          class="accent-picker-hue"
          min="0" max="360" step="1"
          value={pickerHue}
          oninput={setHue}
          aria-label="Hue"
          style="--hue: {pickerHue}deg;"
        />
      </div>

      <!-- Live preview (only this chip repaints) + hex readout -->
      <div class="accent-picker-preview-row">
        <span class="accent-picker-preview" style="background: {pickerDraft};"></span>
        <span class="accent-picker-hex">{pickerDraft.toUpperCase()}</span>
      </div>

      <div class="accent-picker-footer">
        <button type="button" class="accent-picker-cancel" onclick={closeAccentPicker}>Cancel</button>
        <button type="button" class="accent-picker-apply" onclick={applyAccentFromPicker} style="background: {pickerDraft};">Apply</button>
      </div>
    </div>
  </div>
{/if}

{#if missingModalOpen}
  {#if missingMinimized}
    {#if missingBadgeVisible}
          <button
                      type="button"
                      class="missing-minimized-chip"
                      transition:fade={{ duration: 120 }}
                      onclick={restoreMissingLogs}
                      title="Restore manage-logs modal"
                    >
            <i class="fa-solid fa-layer-group"></i>
            <span>Manage Logs {missingBadgeLabel}</span>
            <i class="fa-solid fa-expand"></i>
          </button>
        {/if}
  {:else}
    <div
          class="missing-modal-overlay"
          transition:fade={{ duration: 180 }}
                role="dialog"
            tabindex="-1"
            aria-modal="true"
      aria-label="Manage logs"
      onclick={(e) => { if (e.target === e.currentTarget) closeMissingLogs(); }}
      onkeydown={(e) => { if (e.key === "Escape") closeMissingLogs(); }}
    >
      <div
        class="missing-modal-card"
        in:fly={{ y: 10, duration: prefersReducedMotion ? 0 : 180 }}
        out:fly={{ y: -8, duration: prefersReducedMotion ? 0 : 140 }}
      >
        <div class="missing-modal-head">
          <div class="missing-modal-title">
            <i class="fa-solid fa-layer-group"></i>
            Manage Logs
          </div>
          <div class="missing-modal-actions">
                      {#if manageTab === "category"}
                                    <button
                                      type="button"
                                      class="missing-modal-btn missing-modal-action"
                                      class:loading={categoryRefreshing}
                                      onclick={refreshCategoryLogs}
                                      disabled={categoryRefreshing}
                                      title={categoryRefreshing ? "Refreshing category…" : "Refresh category"}
                                      aria-label={categoryRefreshing ? "Refreshing category" : "Refresh category"}
                                      aria-busy={categoryRefreshing}
                                    >
                                      <i class="fa-solid {categoryRefreshing ? 'fa-spinner fa-spin' : 'fa-rotate'}"></i>
                                      <span>{categoryRefreshing ? "Refreshing…" : "Refresh"}</span>
                                    </button>
                                  {:else}
                                    <button
                                      type="button"
                                      class="missing-modal-btn missing-modal-action"
                                      class:loading={missingScanning}
                                      onclick={() => refreshMissingLogs()}
                                      disabled={missingScanning}
                                      title={missingScanning ? "Scanning…" : "Rescan"}
                                      aria-label={missingScanning ? "Scanning" : "Rescan missing logs"}
                                      aria-busy={missingScanning}
                                    >
                                      <i class="fa-solid {missingScanning ? 'fa-spinner fa-spin' : 'fa-rotate'}"></i>
                                      <span>{missingScanning ? "Scanning…" : "Rescan"}</span>
                                    </button>
                                  {/if}
            <button type="button" class="missing-modal-btn" onclick={minimizeMissingLogs} title="Minimize">
              <i class="fa-solid fa-minus"></i>
            </button>
            <button type="button" class="missing-modal-btn" onclick={closeMissingLogs} aria-label="Close manage logs" title="Close">
              <i class="fa-solid fa-xmark"></i>
            </button>
          </div>
        </div>

        <div class="manage-tabbar" role="tablist" aria-label="Manage Logs views">
          <button
            type="button"
            role="tab"
            class="manage-tab"
            class:active={manageTab === "category"}
            aria-selected={manageTab === "category"}
            aria-controls="manage-logs-panel"
            onclick={() => (manageTab = "category")}
          >
            Category
          </button>
          <button
            type="button"
            role="tab"
            class="manage-tab"
            class:active={manageTab === "missed"}
            aria-selected={manageTab === "missed"}
            aria-controls="manage-logs-panel"
            onclick={() => (manageTab = "missed")}
          >
            Missed Logs
          </button>
        </div>

        <div class="missing-modal-status" class:is-busy={categoryRefreshing || missingScanning} role="status" aria-live="polite">
          {#if modalActionStatus}
            <i class="fa-solid {categoryRefreshing || missingScanning ? 'fa-spinner fa-spin' : 'fa-check'}"></i>
            <span>{modalActionStatus}</span>
          {/if}
        </div>

        <div class="missing-modal-body" id="manage-logs-panel" role="tabpanel">
          {#if manageTab === "category"}
            <CategoryTree tree={categoryTree} resetToken={categoryResetToken}></CategoryTree>
                      {:else if missingError}
                                  <div class="missing-error" role="alert">
                                    <i class="fa-solid fa-triangle-exclamation"></i>
                                    <span>{missingError}</span>
                                    <button type="button" class="missing-modal-btn" onclick={() => openManageLogs("missed")}>Retry</button>
                                  </div>
                                {:else if !missingSnapshot}
            <div class="missing-scanning">
              <i class="fa-solid fa-spinner fa-spin"></i>
              <span>Scanning the log folder for missed logs…</span>
            </div>
          {:else if missingSnapshot.missingCount === 0}
                      <div class="missing-empty">
                        <i class="fa-solid fa-circle-check"></i>
                        {#if missingSnapshot.excludedConvergences > 0 || missingSnapshot.excludedMinFight > 0}
                          <strong>No logs to upload with current filters</strong>
                          <span>
                            {#if missingSnapshot.excludedConvergences > 0}
                              {missingSnapshot.excludedConvergences} convergence log{missingSnapshot.excludedConvergences === 1 ? "" : "s"}
                              {missingSnapshot.excludedConvergences === 1 ? "is" : "are"} hidden by the Exclude Convergences filter.
                            {/if}
                            {#if missingSnapshot.excludedMinFight > 0}
                              {#if missingSnapshot.excludedConvergences > 0}<br />{/if}
                              {missingSnapshot.excludedMinFight} short log{missingSnapshot.excludedMinFight === 1 ? "" : "s"} hidden while min-fight check is on.
                            {/if}
                                                      </span>
                                                      {#if missingSnapshot.excludedMinFight > 0}
                                                        <div class="missing-short-actions">
                                                          <span>
                                                            <strong>{missingSnapshot.excludedMinFight}</strong> short log{missingSnapshot.excludedMinFight === 1 ? "" : "s"}
                                                            {missingDeleteMinFight ? "will be deleted from the folder." : "are hidden while min-fight check is on."}
                                                          </span>
                                                          <button
                                                            type="button"
                                                            class="missing-secondary-btn"
                                                            onclick={requestDeleteShortLogs}
                                                            disabled={deletingShortLogs || missingBatchActive || missingStarting}
                                                          >
                                                            <i class="fa-solid {deletingShortLogs ? 'fa-spinner fa-spin' : 'fa-trash-can'}"></i>
                                                            {deletingShortLogs ? "Deleting…" : `Delete ${missingSnapshot.excludedMinFight} marked`}
                                                          </button>
                                                        </div>
                                                        {#if deleteShortLogsSummary}
                                                                                                                  <span class="missing-delete-summary">{deleteShortLogsSummary}</span>
                                                                                                                {/if}
                                                                                                                {#if deleteShortLogsDetail}
                                                                                                                  <span class="missing-delete-error">{deleteShortLogsDetail}</span>
                                                                                                                {/if}
                                                                                                                {#if deleteShortLogsError}
                                                                                                                  <span class="missing-delete-error">{deleteShortLogsError}</span>
                                                                                                                {/if}
                                                      {/if}
                                                    {:else}
                          <strong>No missed logs</strong>
                          <span>Every stable log in {missingSnapshot.folderName} is already in History or queued.</span>
                        {/if}
                      </div>
                    {:else}
            <div class="missing-summary">
              <div class="missing-folder">
                <i class="fa-solid fa-folder"></i>
                <div>
                  <strong>{missingSnapshot.folderName}</strong>
                  <code>{missingSnapshot.folderPath}</code>
                </div>
              </div>
              <div class="missing-stats">
                <span><strong>{missingSnapshot.missingCount}</strong> missed</span>
                                <span><strong>{missingSnapshot.readyCount}</strong> ready</span>
                                <span><strong>{missingSnapshot.queuedCount + missingSnapshot.activeCount}</strong> pending</span>
                                <span><strong>{missingSnapshot.excludedConvergences + missingSnapshot.excludedMinFight}</strong> excluded</span>
                                <span><strong>{missingSnapshot.totalLogs}</strong> total logs</span>
                              </div>
                            </div>

                            <div class="missing-filters">
                              <label class="missing-filter">
                                <input
                                                                  type="checkbox"
                                                                  bind:checked={missingExcludeConvergences}
                                                                  disabled={missingBatchActive || missingStarting}
                                                                  onchange={() => {
                                                                    if (missingSnapshot && !missingStarting && !missingBatchActive) {
                                                                      refreshMissingLogs({ showLoading: false });
                                                                    }
                                                                  }}
                                                                />
                                <span>Exclude Convergences</span>
                              </label>
                              <label class="missing-filter">
                                <input
                                                                  type="checkbox"
                                                                  bind:checked={missingExcludeMinFight}
                                                                  disabled={missingBatchActive || missingStarting || min_log_seconds <= 0}
                                                                  onchange={() => {
                                                                    if (missingSnapshot && !missingStarting && !missingBatchActive) {
                                                                      refreshMissingLogs({ showLoading: false });
                                                                    }
                                                                  }}
                                                                />
                                <span>Check min-fight on upload</span>
                                                              </label>
                                                              <label class="missing-filter">
                                                                <input
                                                                                                  type="checkbox"
                                                                                                  bind:checked={missingDeleteMinFight}
                                                                                                  disabled={!missingExcludeMinFight || missingBatchActive || missingStarting || min_log_seconds <= 0}
                                                                                                  onchange={() => {
                                                                                                    if (!missingExcludeMinFight) missingDeleteMinFight = false;
                                                                                                  }}
                                                                                                />
                                                                <span>Delete short logs instead of skipping</span>
                                                              </label>
                                                              {#if missingSnapshot.excludedMinFight > 0}
                                                                                              <div class="missing-short-actions">
                                                                                                <span>
                                                                                                  <strong>{missingSnapshot.excludedMinFight}</strong> short log{missingSnapshot.excludedMinFight === 1 ? "" : "s"}
                                                                                                  {missingDeleteMinFight ? "will be deleted from the folder when you Start." : "are hidden while min-fight check is on."}
                                                                                                </span>
                                                                                                <button
                                                                                                  type="button"
                                                                                                  class="missing-secondary-btn"
                                                                                                  onclick={requestDeleteShortLogs}
                                                                                                  disabled={deletingShortLogs || missingBatchActive || missingStarting}
                                                                                                >
                                                                                                  <i class="fa-solid {deletingShortLogs ? 'fa-spinner fa-spin' : 'fa-trash-can'}"></i>
                                                                                                  {deletingShortLogs ? "Deleting…" : `Delete ${missingSnapshot.excludedMinFight} marked`}
                                                                                                </button>
                                                                                              </div>
                                                                                              {#if deleteShortLogsSummary}
                                                                                                                                                        <span class="missing-delete-summary">{deleteShortLogsSummary}</span>
                                                                                                                                                      {/if}
                                                                                                                                                      {#if deleteShortLogsDetail}
                                                                                                                                                        <span class="missing-delete-error">{deleteShortLogsDetail}</span>
                                                                                                                                                      {/if}
                                                                                                                                                      {#if deleteShortLogsError}
                                                                                                                                                        <span class="missing-delete-error">{deleteShortLogsError}</span>
                                                                                                                                                      {/if}
                                                                                            {/if}
                                                                                            {#if min_log_seconds <= 0}
                                <span class="missing-filter-hint">Set Min fight seconds in Settings to enable this.</span>
                              {/if}
                            </div>

                            {#if missingBatchItems.length > 0}
                              <div class="missing-batch-summary" aria-live="polite">
                                <span>
                                  <strong>{missingBatchUploading}</strong> uploading ·
                                  <strong>{missingBatchCompleted}</strong> completed ·
                                  <strong>{missingBatchFailed}</strong> failed ·
                                                                                                      <strong>{missingBatchExcluded}</strong> excluded ·
                                                                                                      <strong>{missingBatchDeleted}</strong> deleted
                                </span>
                                {#if missingBatchActive}
                                                                  <span class="missing-batch-paused">
                                                                    <i class="fa-solid {missingBatchPaused ? 'fa-pause' : 'fa-hourglass-half'}"></i>
                                                                    {missingBatchPaused ? "Uploads paused — resume to continue" : "Paused or waiting on the current upload"}
                                                                  </span>
                                                                {/if}
                              </div>
                            {/if}

                            <div class="missing-list" aria-live="polite">
                                                        {#if missingOtherItems.length > 0 && missingBatchItems.length > 0}
                                                          <div class="missing-section">
                                                            <div class="missing-section-title">
                                                              Other missing logs
                                                              <span>{missingOtherItems.length}</span>
                                                            </div>
                                                            {#each missingOtherItems as item (item.path)}
                                                              <div class="missing-row" class:is-pending={item.status !== "ready"}>
                                                                <i class="fa-solid {item.status === 'ready' ? 'fa-circle-dot' : 'fa-hourglass-half'}"></i>
                                                                <div class="missing-row-main">
                                                                  <strong>{item.name}</strong>
                                                                  <span>{item.relativePath}</span>
                                                                </div>
                                                                <div class="missing-row-meta">
                                                                  <span>{formatMissingBytes(item.sizeBytes)}</span>
                                                                  <span>{formatMissingDate(item.modifiedMs)}</span>
                                                                  <span class="missing-status missing-status-{item.status}">
                                                                    {item.status === "ready" ? "Ready" : item.status === "queued" ? "Queued" : "Active"}
                                                                  </span>
                                                                </div>
                                                              </div>
                                                            {/each}
                                                            {#if missingSnapshot && missingOtherItems.length > 0 && missingSnapshotLoadedCount < missingSnapshot.missingCount}
                                                              <div class="missing-more">
                                                                <button type="button" class="missing-modal-btn" onclick={showMissingMore} disabled={missingLoadingMore}>
                                                                  <i class="fa-solid {missingLoadingMore ? 'fa-spinner fa-spin' : 'fa-list'}"></i>
                                                                  {missingLoadingMore ? "Loading…" : "Show more missing logs"}
                                                                </button>
                                                              </div>
                                                            {/if}
                                                          </div>
                                                        {/if}

                                                        {#if missingBatchItems.length > 0}
                                                            {#each missingBatchPage as item (item.path)}
                                                              <div
                                                                class="missing-row"
                                                                class:is-pending={item.status === "queued" || item.status === "uploading" || item.status === "onHold"}
                                                              >
                                                                <i class="fa-solid {missingBatchStatusIcon(item.status)}"></i>
                                                                <div class="missing-row-main">
                                                                  <strong>{item.name}</strong>
                                                                  <span>{item.relativePath}</span>
                                                                </div>
                                                                <div class="missing-row-meta">
                                                                  <span>{formatMissingBytes(item.sizeBytes)}</span>
                                                                  <span>{formatMissingDate(item.modifiedMs)}</span>
                                                                  {#if item.error}
                                                                    <span class="missing-row-error" title={item.error}>{item.error}</span>
                                                                  {/if}
                                                                  <span class="missing-status missing-status-{item.status}">
                                                                    {missingBatchStatusLabel(item.status)}
                                                                  </span>
                                                                </div>
                                                              </div>
                                                            {/each}
                                                          {:else if missingSnapshot}
                                                            {#each missingSortedSnapshotItems as item (item.path)}
                                                              <div class="missing-row" class:is-pending={item.status !== "ready"}>
                                                                <i class="fa-solid {item.status === 'ready' ? 'fa-circle-dot' : 'fa-hourglass-half'}"></i>
                                                                <div class="missing-row-main">
                                                                  <strong>{item.name}</strong>
                                                                  <span>{item.relativePath}</span>
                                                                </div>
                                                                <div class="missing-row-meta">
                                                                  <span>{formatMissingBytes(item.sizeBytes)}</span>
                                                                  <span>{formatMissingDate(item.modifiedMs)}</span>
                                                                  <span class="missing-status missing-status-{item.status}">
                                                                    {item.status === "ready" ? "Ready" : item.status === "queued" ? "Queued" : "Active"}
                                                                  </span>
                                                                </div>
                                                              </div>
                                                            {/each}
                                                          {/if}
                                                        </div>

            {#if missingBatchItems.length > 0}
                                          {#if missingBatchHasMore}
                                            <div class="missing-more">
                                              <button type="button" class="missing-modal-btn" onclick={showMissingBatchMore} disabled={missingLoadingMore}>
                                                <i class="fa-solid {missingLoadingMore ? 'fa-spinner fa-spin' : 'fa-list'}"></i>
                                                {missingLoadingMore ? "Loading…" : `Show ${Math.min(200, missingBatchItems.length - missingBatchPage.length)} more`}
                                              </button>
                                            </div>
                                          {/if}
                                        {:else if missingSnapshotHasMore}
                                                                                  <div class="missing-more">
                                                                                    <button type="button" class="missing-modal-btn" onclick={showMissingMore} disabled={missingLoadingMore}>
                                                                                      <i class="fa-solid {missingLoadingMore ? 'fa-spinner fa-spin' : 'fa-list'}"></i>
                                                                                      {missingLoadingMore ? "Loading…" : `Show ${Math.min(200, missingSnapshot.missingCount - missingSnapshotLoadedCount)} more`}
                                                                                    </button>
                                                                                  </div>
                                        {:else if missingSnapshot.unreadableCount > 0}
                                          <p class="missing-warning">
                                            <i class="fa-solid fa-circle-info"></i>
                                            {missingSnapshot.unreadableCount} file(s) could not be read during the scan.
                                          </p>
                                        {/if}
          {/if}
                  </div>

                  {#if manageTab === "category"}
                    <div class="missing-modal-foot">
                      <button type="button" class="missing-secondary-btn" onclick={closeMissingLogs}>
                        <i class="fa-solid fa-xmark"></i> Close
                      </button>
                      <button type="button" class="missing-secondary-btn" onclick={refreshCategoryLogs}>
                        <i class="fa-solid fa-rotate"></i> Refresh
                      </button>
                      <span class="missing-foot-note">Read-only browser · {categoryLogs.length} logs</span>
                    </div>
                  {:else}
                  <div class="missing-modal-foot">
                    <button
                                type="button"
                                class="missing-primary-btn"
                                onclick={requestStartMissingUploads}
                                disabled={!missingCanStart}
                                          >
                                            <i class="fa-solid {missingStarting ? 'fa-spinner fa-spin' : missingBatchPaused ? 'fa-pause' : 'fa-play'}"></i>
                                                                                            {missingPrimaryLabel}
                                                                  </button>
                                  {#if uploadPaused}
                                    <button type="button" class="missing-secondary-btn" onclick={resumeMissingUploads}>
                                      <i class="fa-solid fa-play"></i> Resume uploads
                                    </button>
                                  {:else}
                                    <button type="button" class="missing-secondary-btn" onclick={pauseMissingUploads} disabled={missingScanning}>
                                      <i class="fa-solid fa-pause"></i> Pause uploads
                                    </button>
                                  {/if}
                                  <span class="missing-foot-note">
                                    {#if missingStarting}
                                                                          Checking the folder and applying filters…
                                                                        {:else if missingBatchPaused}
                                                                                                                                                  Uploads paused — press Resume uploads to continue.
                                                                                                                                                {:else if missingDeleteMinFight && missingSnapshot && missingSnapshot.excludedMinFight > 0}
                                                                                                                                                  Short logs under Min fight will be deleted from the folder when you Start; the rest uploads normally.
                                                                                                                                                {:else}
                                                                                                                                                  Start uses manual uploads (bypasses the minimum log-age wait). Pending logs stay in the queue drawer.
                                                                                                                                                {/if}
                                  </span>
                                          </div>
                                                    {/if}
                                          </div>
                                        </div>
                                    {/if}
                                    {/if}

<style>
  /* ── Global Upload Queue pill (footer, visible on every tab) ── */
  .upload-queue-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: #fff;
    border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent);
    border-radius: 7px;
    padding: 4px 9px;
    font-size: 11px;
    font-weight: 600;
    cursor: pointer;
    position: relative;
    transition: background .15s ease, box-shadow .15s ease;
  }
  .upload-queue-pill:hover { background: color-mix(in srgb, var(--accent) 22%, transparent); }
  .sb-queue-count {
    background: color-mix(in srgb, #fff 12%, transparent);
    border-radius: 10px;
    padding: 1px 7px;
    font-size: 10px;
    font-weight: 700;
  }
  .sb-chevron {
    font-size: 11px;
    transition: transform .2s ease, background .15s ease;
    opacity: .85;
    width: 20px;
    height: 20px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: 50%;
    background: color-mix(in srgb, var(--accent) 12%, transparent);
  }
  .sb-chevron:hover {
    background: color-mix(in srgb, var(--accent) 25%, transparent);
    opacity: 1;
  }
  .sb-chevron.open { transform: rotate(180deg); }

  /* Paused state — amber pulse to signal uploads are held */
  .queue-paused {
    background: color-mix(in srgb, #f59e0b 18%, transparent);
    border-color: color-mix(in srgb, #f59e0b 55%, transparent);
    color: #fde68a;
  }
  .queue-paused .sb-pause { color: #f59e0b; }
  .queue-paused.queue-pulsing { animation: queue-pulse 1.2s ease-in-out infinite; }
  @keyframes queue-pulse {
    0%, 100% { box-shadow: 0 0 0 0 color-mix(in srgb, #f59e0b 0%, transparent); }
    50% { box-shadow: 0 0 0 4px color-mix(in srgb, #f59e0b 35%, transparent); }
  }
  /* Active "logs just landed" cascade pulse (accent) */
  .upload-queue-pill.queue-pulsing:not(.queue-paused) {
    animation: queue-pulse-accent .6s ease-out 1;
  }
  @keyframes queue-pulse-accent {
    0% { box-shadow: 0 0 0 0 color-mix(in srgb, var(--accent) 45%, transparent); }
    100% { box-shadow: 0 0 0 6px color-mix(in srgb, var(--accent) 0%, transparent); }
  }

  /* ── Queue drawer (expands upward) ── */
  .queue-drawer {
    position: absolute;
    bottom: calc(100% + 6px);
    right: 0;
    width: 320px;
    max-height: 320px;
    background: var(--bg-elev, #0f1722);
    border: 1px solid var(--border, #2a3744);
    border-radius: 10px;
    box-shadow: 0 10px 30px rgba(0,0,0,.5);
    display: flex;
    flex-direction: column;
    overflow: hidden;
    z-index: 50;
  }
  .queue-drawer-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 12px;
    font-size: 12px;
    font-weight: 700;
    border-bottom: 1px solid var(--border, #2a3744);
    color: var(--text, #e2e8f0);
  }
  .queue-drawer-meta { font-size: 10px; color: var(--text-muted, #94a3b8); font-weight: 600; }
  .queue-drawer-list {
    overflow-y: auto;
    padding: 4px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .queue-row {
    display: grid;
    grid-template-columns: 16px 1fr auto;
    align-items: center;
    gap: 8px;
    padding: 5px 8px;
    border-radius: 6px;
    font-size: 11px;
    background: color-mix(in srgb, #fff 3%, transparent);
  }
  .queue-row-icon { font-size: 10px; }
  .queue-queued .queue-row-icon { color: var(--text-muted, #94a3b8); }
  .queue-active .queue-row-icon { color: var(--accent, #38bdf8); }
  .queue-done .queue-row-icon { color: #4ade80; }
  .queue-done .queue-row-name { color: var(--text-muted, #94a3b8); }
  .queue-skipped .queue-row-icon { color: #f59e0b; }
  .queue-skipped .queue-row-name { color: var(--text-muted, #94a3b8); }
  .queue-row-name {
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--text, #e2e8f0);
  }
  .queue-row-main {
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .queue-row-reason {
    font-size: 10px;
    color: #f59e0b;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .queue-row-state { font-size: 10px; color: var(--text-muted, #94a3b8); font-weight: 600; }
  .queue-drawer-pause {
    margin: 6px 8px 8px;
    padding: 6px;
    border-radius: 7px;
    border: 1px solid var(--border, #2a3744);
    background: color-mix(in srgb, #fff 5%, transparent);
    color: var(--text, #e2e8f0);
    font-size: 11px;
    font-weight: 600;
    cursor: pointer;
  }
  .queue-drawer-pause:hover { background: color-mix(in srgb, var(--accent) 16%, transparent); }

  /* Respect the user's reduce-motion setting */
  :global(.reduce-motion) .queue-pulsing,
  :global(.reduce-motion) .upload-queue-pill.queue-pulsing {
    animation: none !important;
  }
  /* ── Log card file path bar ── */
  .file-name-bar {
    margin-top: 6px;
    padding: 2px 0 0;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .file-name {
    display: block;
    font-size: 10px;
    font-style: italic;
    color: var(--text-muted, #94a3b8);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    line-height: 1.3;
  }

  :global(.reduce-motion) .sb-chevron { transition: none; }

    /* ─── Missing-logs scan ─── */
    .missing-scan-btn {
      border-color: color-mix(in srgb, var(--accent) 55%, transparent);
      background: color-mix(in srgb, var(--accent) 16%, transparent);
    }
    .missing-scan-btn:hover {
      background: color-mix(in srgb, var(--accent) 26%, transparent);
    }
    .missing-count-badge {
          display: inline-flex;
          align-items: center;
          justify-content: center;
          min-width: 20px;
          height: 20px;
          margin-left: 4px;
          padding: 0 7px;
          border-radius: 10px;
          background: var(--accent);
          color: #fff;
          font-size: 11px;
          font-weight: 700;
          line-height: 1;
          white-space: nowrap;
        }

        .missing-filters {
          display: flex;
          align-items: center;
          gap: 14px;
          flex-wrap: wrap;
          margin: -4px 0 12px;
          font-size: 11px;
          color: var(--text, #f1f2f4);
        }
        .missing-filter {
          display: inline-flex;
          align-items: center;
          gap: 6px;
          cursor: pointer;
          user-select: none;
        }
        .missing-filter input {
          accent-color: var(--accent, #6366f1);
          margin: 0;
        }
        .missing-filter input:disabled {
          cursor: default;
          opacity: 0.5;
        }
        .missing-filter-hint {
                  font-size: 10px;
                  color: var(--text-muted, #7c7f8a);
                }
                .missing-short-actions {
                  display: flex;
                  align-items: center;
                  gap: 10px;
                  flex-wrap: wrap;
                  margin: -2px 0 10px;
                  font-size: 11px;
                  color: var(--text-muted, #7c7f8a);
                }
                .missing-short-actions .missing-secondary-btn {
                  min-height: 30px;
                  padding: 6px 12px;
                  font-size: 11px;
                }
                .missing-delete-error {
                                  color: #fca5a5;
                                  font-size: 11px;
                                }
                                .missing-delete-summary {
                                  color: var(--text-muted, #7c7f8a);
                                  font-size: 11px;
                                  line-height: 1.45;
                                }

        .missing-batch-summary {
          display: flex;
          align-items: center;
          justify-content: space-between;
          gap: 8px;
          flex-wrap: wrap;
          padding: 8px 10px;
          margin-bottom: 10px;
          border: 1px solid var(--border, #27272e);
          border-radius: 8px;
          background: color-mix(in srgb, #fff 3%, transparent);
          font-size: 11px;
          color: var(--text-muted, #7c7f8a);
        }
        .missing-batch-summary strong { color: var(--text, #f1f2f4); }
        .missing-batch-paused {
          color: #fde68a;
          font-size: 10px;
        }

    .missing-modal-overlay {
      position: fixed;
      inset: 0;
      z-index: 2000;
      display: flex;
      align-items: center;
      justify-content: center;
      padding: 16px;
      background: rgba(0, 0, 0, 0.62);
      backdrop-filter: blur(3px);
    }
    .missing-modal-card {
      display: flex;
      flex-direction: column;
      width: min(820px, 94vw);
      max-height: min(84vh, 840px);
      overflow: hidden;
      background: var(--bg-card, #18181c);
      border: 1px solid var(--border, #27272e);
      border-radius: 14px;
      box-shadow: 0 24px 80px rgba(0, 0, 0, 0.55);
    }
    .missing-modal-head {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      padding: 14px 16px;
      border-bottom: 1px solid var(--border, #27272e);
    }
    .missing-modal-title {
      display: flex;
      align-items: center;
      gap: 8px;
      font-size: 16px;
      font-weight: 700;
      color: var(--text, #f1f2f4);
    }
    .missing-modal-title i {
          display: inline-flex;
          align-items: center;
          justify-content: center;
          width: 28px;
          height: 28px;
          border: 1px solid color-mix(in srgb, var(--accent, #6366f1) 35%, transparent);
          border-radius: 8px;
          background: color-mix(in srgb, var(--accent, #6366f1) 16%, transparent);
          font-size: 13px;
        }
        .missing-modal-actions {
          display: flex;
          align-items: center;
          gap: 6px;
        }
        .manage-tabbar {
          display: flex;
          align-items: stretch;
          gap: 2px;
          flex: none;
          padding: 8px 12px 0;
          border-bottom: 1px solid var(--border, #27272e);
          background: color-mix(in srgb, #fff 1.5%, transparent);
        }
        .manage-tab {
          position: relative;
          display: inline-flex;
          align-items: center;
          justify-content: center;
          min-height: 36px;
          padding: 0 14px;
          border: 0;
          border-radius: 8px 8px 0 0;
          background: transparent;
          color: var(--text-muted, #7c7f8a);
          font: inherit;
          font-size: 12px;
          font-weight: 700;
          white-space: nowrap;
          cursor: pointer;
          transition:
            color 0.18s var(--ease-smooth),
            background-color 0.18s var(--ease-smooth),
            transform 0.18s var(--ease-smooth);
        }
        .manage-tab:hover {
          color: var(--text, #f1f2f4);
          background: color-mix(in srgb, #fff 4%, transparent);
        }
        .manage-tab:active {
          transform: translateY(1px);
        }
        .manage-tab.active {
          color: var(--text, #f1f2f4);
          background: color-mix(in srgb, var(--accent, #6366f1) 16%, transparent);
        }
        .manage-tab.active::after {
          content: "";
          position: absolute;
          left: 10px;
          right: 10px;
          bottom: -1px;
          height: 2px;
          border-radius: 2px;
          background: var(--accent, #6366f1);
        }
        .manage-tab:focus-visible {
                  outline: 2px solid var(--accent, #6366f1);
                  outline-offset: -2px;
                }
            .missing-modal-status {
              display: flex;
              align-items: center;
              gap: 6px;
              min-height: 27px;
              padding: 5px 16px;
              border-bottom: 1px solid var(--border, #27272e);
              background: color-mix(in srgb, #fff 1.5%, transparent);
              color: var(--text-muted, #7c7f8a);
              font-size: 11px;
              font-weight: 600;
            }
            .missing-modal-status i { font-size: 11px; }
            .missing-modal-status.is-busy { color: var(--text, #f1f2f4); }
            .missing-modal-action {
              width: auto;
              min-width: 96px;
              gap: 6px;
              padding: 0 10px;
              font-size: 11px;
            }
            .missing-modal-action span { white-space: nowrap; }
            .missing-modal-btn {
                  display: inline-flex;
          align-items: center;
          justify-content: center;
          width: 30px;
          height: 30px;
          padding: 0;
          border: 1px solid var(--border, #27272e);
          border-radius: 7px;
          background: color-mix(in srgb, #fff 4%, transparent);
          color: var(--text, #f1f2f4);
          font-size: 12px;
          cursor: pointer;
          transition:
            background-color 0.16s var(--ease-smooth),
            border-color 0.16s var(--ease-smooth),
            transform 0.16s var(--ease-smooth);
        }
        .missing-modal-btn:hover:not(:disabled) {
          background: color-mix(in srgb, var(--accent) 22%, transparent);
          border-color: color-mix(in srgb, var(--accent) 55%, transparent);
        }
        .missing-modal-btn:active:not(:disabled) {
          transform: translateY(1px);
        }
        .missing-modal-btn:disabled { opacity: 0.45; cursor: default; }
    .missing-modal-btn.loading {
      cursor: wait;
      background: color-mix(in srgb, var(--accent) 14%, transparent);
      border-color: color-mix(in srgb, var(--accent) 45%, transparent);
    }
    .missing-modal-btn:disabled.loading {
      opacity: 0.8;
    }
    .missing-modal-body {
      flex: 1;
      min-height: 0;
      overflow-y: auto;
      padding: 16px;
    }
    .missing-modal-foot {
      display: flex;
      align-items: center;
      gap: 8px;
      flex-wrap: wrap;
      padding: 12px 16px;
      border-top: 1px solid var(--border, #27272e);
      background: color-mix(in srgb, #fff 2%, transparent);
    }
    .missing-primary-btn,
        .missing-secondary-btn {
          display: inline-flex;
          align-items: center;
          gap: 6px;
          padding: 8px 12px;
          border-radius: 8px;
          font-size: 12px;
          font-weight: 600;
          cursor: pointer;
          transition:
            background-color 0.16s var(--ease-smooth),
            border-color 0.16s var(--ease-smooth),
            transform 0.16s var(--ease-smooth);
        }
        .missing-primary-btn {
                  display: inline-flex;
                  align-items: center;
                  gap: 6px;
                  padding: 8px 12px;
                  border-radius: 8px;
                  font-size: 12px;
                  font-weight: 600;
                  border: 1px solid color-mix(in srgb, var(--accent) 65%, transparent);
                  background: var(--accent, #6366f1);
                  color: #fff;
                }
        .missing-primary-btn:hover:not(:disabled) {
          background: color-mix(in srgb, var(--accent) 88%, #000);
        }
        .missing-primary-btn:active:not(:disabled),
        .missing-secondary-btn:active:not(:disabled) {
          transform: translateY(1px);
        }
        .missing-secondary-btn {
          border: 1px solid var(--border, #27272e);
          background: color-mix(in srgb, #fff 4%, transparent);
          color: var(--text, #f1f2f4);
        }
        .missing-secondary-btn:hover:not(:disabled) {
          background: color-mix(in srgb, var(--accent) 16%, transparent);
        }
    .missing-primary-btn:disabled,
    .missing-secondary-btn:disabled {
      opacity: 0.45;
      cursor: default;
    }
    .missing-foot-note {
      flex: 1;
      min-width: 220px;
      font-size: 11px;
      color: var(--text-muted, #7c7f8a);
    }

    .missing-scanning,
        .missing-empty {
          display: flex;
          flex-direction: column;
          align-items: center;
          justify-content: center;
          gap: 8px;
          min-height: 240px;
          padding: 24px;
          text-align: center;
          color: var(--text-muted, #7c7f8a);
          background: var(--bg-panel, #14141a);
          border: 1px solid var(--border, #27272e);
          border-radius: var(--radius, 10px);
        }
    .missing-scanning i { font-size: 24px; color: var(--accent, #6366f1); }
    .missing-empty strong { color: var(--text, #f1f2f4); font-size: 16px; }
    .missing-empty span { max-width: 460px; font-size: 12px; }
    .missing-error {
      display: flex;
      align-items: flex-start;
      gap: 10px;
      padding: 14px;
      border: 1px solid color-mix(in srgb, #ef4444 55%, transparent);
      border-radius: 10px;
      background: color-mix(in srgb, #ef4444 12%, transparent);
      color: #fecaca;
      font-size: 13px;
    }
    .missing-error i { margin-top: 2px; }
    .missing-error span { flex: 1; }
    .missing-error .missing-modal-btn {
      flex: 0 0 auto;
      color: #fecaca;
      border-color: color-mix(in srgb, #ef4444 55%, transparent);
    }

    .missing-summary {
          display: flex;
          align-items: flex-start;
          justify-content: space-between;
          gap: 16px;
          flex-wrap: wrap;
          margin-bottom: 14px;
          padding: 12px;
          border: 1px solid var(--border, #27272e);
          border-radius: var(--radius, 10px);
          background: var(--bg-panel, #14141a);
        }
    .missing-folder {
      display: flex;
      align-items: flex-start;
      gap: 10px;
      min-width: 260px;
    }
    .missing-folder > i {
      margin-top: 3px;
      color: var(--accent, #6366f1);
    }
    .missing-folder div {
      display: flex;
      flex-direction: column;
      gap: 2px;
      min-width: 0;
    }
    .missing-folder strong { font-size: 13px; color: var(--text, #f1f2f4); }
    .missing-folder code {
      font-size: 11px;
      color: var(--text-muted, #7c7f8a);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .missing-stats {
      display: flex;
      align-items: center;
      gap: 12px;
      flex-wrap: wrap;
      font-size: 11px;
      color: var(--text-muted, #7c7f8a);
    }
    .missing-stats strong { color: var(--text, #f1f2f4); }

    .missing-list {
          display: flex;
          flex-direction: column;
          gap: 7px;
        }
        .missing-section {
          display: flex;
          flex-direction: column;
          gap: 6px;
          padding-top: 6px;
        }
        .missing-section + .missing-section {
          padding-top: 12px;
          border-top: 1px solid var(--border, #2a3744);
        }
        .missing-section-title {
          display: flex;
          align-items: center;
          gap: 8px;
          font-size: 11px;
          font-weight: 700;
          color: var(--text, #f1f2f4);
        }
        .missing-section-title span {
          min-width: 20px;
          height: 20px;
          padding: 0 6px;
          border-radius: 10px;
          background: color-mix(in srgb, #fff 8%, transparent);
          color: var(--text-muted, #94a3b8);
          font-size: 10px;
          font-weight: 700;
          line-height: 20px;
          text-align: center;
        }
        .missing-row {
          display: grid;
          grid-template-columns: 16px minmax(0, 1fr) auto;
          align-items: center;
          gap: 10px;
          padding: 9px 11px;
          border: 1px solid transparent;
          border-radius: 9px;
          background: color-mix(in srgb, #fff 3%, transparent);
          transition:
            background-color 0.16s var(--ease-smooth),
            border-color 0.16s var(--ease-smooth),
            box-shadow 0.16s var(--ease-smooth);
        }
        .missing-row:hover {
          background: color-mix(in srgb, var(--accent) 8%, transparent);
          border-color: color-mix(in srgb, var(--accent) 26%, transparent);
          box-shadow: inset 2px 0 0 var(--accent, #6366f1);
        }
        .missing-row.is-pending {
          background: color-mix(in srgb, #f59e0b 7%, transparent);
        }
        .missing-row > i {
          font-size: 13px;
          color: var(--success, #10b981);
          transition: color 0.16s var(--ease-smooth);
        }
        .missing-row.is-pending > i { color: #f59e0b; }
    .missing-row-main {
      display: flex;
      flex-direction: column;
      gap: 1px;
      min-width: 0;
    }
    .missing-row-main strong {
      font-size: 12px;
      font-weight: 600;
      color: var(--text, #f1f2f4);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .missing-row-main > span {
      font-size: 11px;
      color: var(--text-muted, #7c7f8a);
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }
    .missing-row-meta {
      display: flex;
      align-items: center;
      gap: 10px;
      font-size: 10px;
      color: var(--text-muted, #7c7f8a);
      white-space: nowrap;
    }
    .missing-status {
      padding: 2px 6px;
      border-radius: 5px;
      font-size: 10px;
      font-weight: 700;
      text-transform: uppercase;
      letter-spacing: 0.03em;
    }
    .missing-status-ready {
      color: #86efac;
      background: color-mix(in srgb, #10b981 18%, transparent);
    }
    .missing-status-queued,
        .missing-status-active {
          color: #fde68a;
          background: color-mix(in srgb, #f59e0b 18%, transparent);
        }
        .missing-status-uploading {
          color: #bfdbfe;
          background: color-mix(in srgb, #3b82f6 20%, transparent);
        }
        .missing-status-completed {
          color: #bbf7d0;
          background: color-mix(in srgb, #22c55e 20%, transparent);
        }
        .missing-status-failed,
        .missing-status-onHold {
          color: #fecaca;
          background: color-mix(in srgb, #ef4444 20%, transparent);
        }
        .missing-status-excluded,
                .missing-status-deleted {
                  color: #fecaca;
                  background: color-mix(in srgb, #ef4444 22%, transparent);
                }
        .missing-row-error {
          max-width: 240px;
          overflow: hidden;
          text-overflow: ellipsis;
          white-space: nowrap;
          color: #fca5a5;
        }
        .missing-more {
              display: flex;
              justify-content: center;
              padding: 14px 0 4px;
            }
            .missing-more .missing-modal-btn {
              min-width: min(320px, 80%);
              min-height: 38px;
              padding: 9px 18px;
              border: 1px solid color-mix(in srgb, var(--accent) 50%, transparent);
              border-radius: 8px;
              background: color-mix(in srgb, var(--accent) 16%, transparent);
              font-size: 12px;
            }
            .missing-more .missing-modal-btn:hover:not(:disabled) {
              background: color-mix(in srgb, var(--accent) 26%, transparent);
              border-color: color-mix(in srgb, var(--accent) 70%, transparent);
            }
    .missing-warning {
      display: flex;
      align-items: center;
      gap: 8px;
      margin: 12px 0 0;
      font-size: 11px;
      color: #fde68a;
    }
    .missing-minimized-chip {
      position: fixed;
      right: 20px;
      bottom: 20px;
      z-index: 2001;
      display: inline-flex;
      align-items: center;
      gap: 8px;
      padding: 10px 14px;
      border: 1px solid color-mix(in srgb, var(--accent) 60%, transparent);
      border-radius: 999px;
      background: color-mix(in srgb, var(--bg-card, #18181c) 96%, transparent);
      color: var(--text, #f1f2f4);
      font-size: 12px;
      font-weight: 600;
      box-shadow: 0 12px 40px rgba(0, 0, 0, 0.45);
      cursor: pointer;
    }
    .missing-minimized-chip i { color: var(--accent, #6366f1); }

    @media (max-width: 680px) {
      .missing-modal-card {
        width: 100%;
        max-height: 90vh;
      }
      .missing-modal-overlay { padding: 8px; }
      .missing-row {
        grid-template-columns: 14px minmax(0, 1fr);
      }
      .missing-row-meta {
        grid-column: 2;
        justify-content: flex-start;
        flex-wrap: wrap;
        gap: 6px 10px;
      }
      .missing-foot-note { width: 100%; min-width: 0; }
      .missing-summary { display: block; }
      .missing-stats { margin-top: 10px; }
    }

    @media (prefers-reduced-motion: reduce) {
      .missing-modal-btn,
            .missing-primary-btn,
            .missing-secondary-btn,
            .missing-minimized-chip,
            .missing-row,
            .manage-tab {
              transition: none !important;
            }
    }
  </style>

