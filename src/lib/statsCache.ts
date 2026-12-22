// Portal Protocol - Log Uploader & Log Manager Suite
// Copyright (C) 2026 Mestiak
// Licensed under MIT License

import { extractMechanics, type MechanicReport } from "./mechanicParser";
import { extractPhaseStats, type PhaseStat } from "./phaseStats";
import { extractDefenseSupport, type DefenseSupportStats } from "./defenseSupport";
import { PHASE_BOON_META } from "./boons";

/**
 * Compact stats payload persisted by `store_stats_cache` and served instantly by
 * `load_stats_cache`. Any change to this shape OR to a parser value it contains
 * requires bumping STATS_CACHE_VERSION, otherwise warm opens keep serving the old
 * parse even after a restart.
 */
export const STATS_CACHE_VERSION = 33;

export interface StatsCachePayload {
  version: number;
  stats: any;
  mechanics: MechanicReport | null;
  phases: PhaseStat[] | null;
  defenseSupport: DefenseSupportStats | null;
  skillMap?: Record<string, { name?: string; icon?: string }>;
  buffMap?: Record<string, { name?: string }>;
}

/** Build the payload from a parsed log without the UI's extra overlays. */
export function buildStatsCache(
  stats: any,
  raw: any,
  mechanics: MechanicReport | null = extractMechanics(raw, stats.boss_name),
  phases: PhaseStat[] | null = extractPhaseStats(raw, PHASE_BOON_META),
  defenseSupport: DefenseSupportStats | null = extractDefenseSupport(raw),
): StatsCachePayload {
  return {
    version: STATS_CACHE_VERSION,
    stats,
    mechanics,
    phases,
    defenseSupport,
    skillMap: (raw as any)?.skillMap ?? {},
    buffMap: (raw as any)?.buffMap ?? {},
  };
}