// Portal Protocol - Log Uploader & Log Manager Suite
// Copyright (C) 2026 Mestiak
// Licensed under MIT License

// Mechanic parsers — faithful TS port of the Mechanic Analyzer's Cerus extractor.
//
// SOURCE: Mechanic Analyzer `src/utils/cerusParser.js` (extractCerusMechanics).
// That tool fetches dps.report getJson and re-derives encounter mechanics from
// Elite Insights' processed JSON. We reuse the EXACT same dps.report JSON
// (returned by the Rust `get_log_full` command, already fetched once for the
// combat tab) and run the same math in-browser — no second download, no local
// EVTC parser, no GW2 skill-API calls (we only need ids, not names).

import { CC_SKILL_IDS } from "./ccSkillIds.ts";
//
// SCOPE: what the Stats-modal tabs render:
//   • Statistics  — 4 cards + fight timeline (orb-block eff, shadows reached,
//                   empowered gained, rage hits) straight from the MA overview.
//   • Shadows    — damage to Malicious Shadows (id 25645) per player.
//   • Orbs       — Gluttony buff (70253) collected/leaked per player.
//   • Empowered  — Emp.A consumed per phase (orbs/malice/rage/slam).
//
// The full per-shadow CC breakdown (the bulk of cerusParser.js:79–348) is NOT
// used by any tab, so it is intentionally omitted to keep parse cost + bundle lean.
//
// Boss detection is driven by `bossName` from the upload record (the app already
// knows the boss), so we never force a picker like the MA does.

// ─── Types ────────────────────────────────────────────────────────────────────
// A single skill's contribution to a player's damage on one Malicious Shadow.
export interface SkillHit {
  id: number;          // GW2 skill id
  name: string;        // resolved from skillMap ("s"+id); "Unknown" if absent
  icon: string;        // skill/passive/minion icon URL from skillMap ("" if absent)
  damage: number;      // damage this skill dealt to this shadow (this phase)
  percent: number;     // share of the player's total to this shadow
}

// Per-player entry inside a single Malicious Shadow (L3 drill-down).
// CC data is deferred — `ccTypes` stays [] until the buff-attribution phase.
export interface ShadowPlayer {
  name: string;        // toon name
  account: string;     // account tag
  profession: string;  // elite-spec string → /professions/{profession}.png
  damage: number;      // damage dealt to this shadow
  percent: number;     // share of this shadow's total
  topSkill: string;    // highest-damage skill name (derived from `skills[0]`)
  skills: SkillHit[];  // per-skill breakdown (player + minions), desc by damage
  ccTypes: string[];   // CC categories applied (deferred — empty until buff-attribution)
  hasAnyCC: boolean;   // deferred — always false for now
}

// A single Malicious Shadow spawned in a phase (L2).
export interface MaliciousShadow {
  name: string;        // "Malicious Shadow 1"
  index: number;       // target index (stable id)
  totalDamage: number; // sum of squad damage to this shadow
  players: ShadowPlayer[];
}

// A fight phase in the Shadows drill-down (L1).
export interface ShadowPhase {
  phaseName: string;   // "Phase 1" / "50%-10%" / "Enraged Smash"
  maliceCount: number; // number of shadows spawned in this phase
  totalDamage: number; // total cleave dmg to shadows this phase
  shadows: MaliciousShadow[];
}

export interface MechanicTabPlayer {
  name: string;
  account: string;
  profession: string;
  damage: number;
  percent: number;
}

/** A down that followed a teleport, with the mechanic that caused it. */
export interface TeleportDown {
  /** Seconds into the fight, 1 dp. */
  time: number;
  cause: string;       // 'Green' | 'Floor' | 'Seeker' | 'Boss Attack'
  causeDetail: string; // EI's full description, e.g. 'Unstable Pylon (Red Floor dmg)'
}

export interface TeleportPlayer {
  name: string;
  account: string;
  profession: string;
  bossTp: number;
  splitTp: number;
  total: number;
  /** Every teleport in order, with the fight time and which side cast it. */
  events: { time: number; source: 'boss' | 'split' }[];
  downs: TeleportDown[];
}

/** One oil slick's first hit on a player — EI already dedupes per slick. */
export interface OilTrigger {
  time: number; // seconds into the fight, 1 dp
  name: string;
  account: string;
  profession: string;
  /** Players who went down to this particular slick. */
  downs: { name: string; account: string; profession: string; time: number }[];
}

export interface OilPlayer {
  name: string;
  account: string;
  profession: string;
  count: number;
  events: { time: number }[];
  downs: number; // downs caused by oil
}

/**
 * One hold by the Ender's Echo (Dhuum CM).
 *
 * `time` is when the echo grabbed the player, `end` when it let go — measured as
 * the last tick of the pickup buff, so it stays correct even when the buff is
 * stripped because the player died instead.
 */
export interface EchoPickup {
  time: number;            // seconds into the fight, 1 dp
  end: number;             // seconds, 1 dp
  name: string;
  account: string;
  profession: string;
  /** Set when that hold is what killed the player. */
  diedAt: number | null;   // seconds, 1 dp
}

export interface EchoPlayer {
  name: string;
  account: string;
  profession: string;
  count: number;
  events: { time: number; end: number; diedAt: number | null }[];
  deaths: number; // holds that ended in a death
}

/** A skill attributed to an eye override, with its wiki icon. */
export interface EyeSkill {
  name: string;
  icon: string;
}

/** One Daze/Fear/Knockdown application on an eye — anything but the intended stun. */
export interface EyeOverride {
  time: number;          // seconds, 1 dp
  duration: number;      // seconds the eye was incapacitated, 1 dp
  eye: 'judgment' | 'fate';
  eyeName: string;
  category: 'daze' | 'fear' | 'knockdown' | 'stun';
  name: string;
  account: string;
  profession: string;
  skills: EyeSkill[];    // empty when the source cannot be pinned to a cast
  /**
   * Present when `skills` is empty, so the gap reads as missing data rather than
   * an oversight: `not-a-player-skill` means the player never cast a skill of this
   * CC type at all (so it came from a familiar, trait, relic or proc), while
   * `no-cast-at-moment` means they have one but none lands near this application.
   */
  unmatched?: 'no-cast-at-moment' | 'not-a-player-skill';
}

export interface EyePlayerRow {
  name: string;
  account: string;
  profession: string;
  judgment: number;
  fate: number;
  total: number;
}

/** An eye blinking to a new spot, read from its replay position track. */
export interface EyeTeleport {
  time: number;          // seconds, 1 dp
  eye: 'judgment' | 'fate';
  eyeName: string;
}

export interface MechanicPhase {
  phaseName: string;
  start: number;
  end: number;
  maliceDamage: number;
  orbsEaten: number;
  maliceHits: number;   // stacked Emp.A consumed by shadows (capped 5 / shadow)
  shadowCount: number;  // number of distinct shadows that reached Cerus
  rageHits: number;
  empGained: number;
  empEnd: number;
  smashStacks: number;
  smashCount: number;
  rageHitsList: string[];
  timeline: { rawTime: number; type: string; detail: string; stacks: number; closeName?: string; closeDist?: number }[];
}

export interface TimelinePoint {
  t: number; // ms
  orbBlocked: number; // orbs intercepted this tick
  orbLeaked: number; // orbs expired this tick
  shadowReached: number; // shadows that reached Cerus this tick
  rageHit: number; // true dome failures this tick
  type?: 'orb_blocked' | 'orb_leaked' | 'shadow_close' | 'shadow_reached' | 'rage_hit'; // event kind (chart dots)
  actor?: string; // who blocked / leaked / raged
  detail?: string; // event text (Slam cast time, close-spawn label)
  closeName?: string; // player who dropped malice near Cerus
  closeDist?: number; // drop distance in units
}

// Per-player squad ledger (Cerus Statistics view — Squad Mechanics table).
export interface SquadLedgerPlayer {
  name: string;        // toon name
  account: string;     // account (e.g. ":Dejh.5971")
  profession: string;  // elite-spec string (e.g. "Scourge") → /professions/{profession}.png
  orbs: number;        // Gluttony buff (70253) stack gains collected
  cryRage: number;     // Cry of Rage hits taken (big AoE, player totalDamageTaken)
  envyStrip: number;   // Envy Wall touches (EnvGaze.Strip, time-clustered per player)
  dps: number;         // player DPS (from EI players[].dpsAll / dpsTargets)
}

// Harvest Temple stealth-break tracker (Mass Invisibility → Revealed proc).
export interface RevealedEvent {
  time: number;         // ms from fight start
  phaseName: string;    // matched phase from dps.report.phases[]
  player: string;       // account or toon name
  toonName?: string;    // character name when available
  profession: string;   // elite-spec string → /professions/{profession}.png
  source: string;       // Revealed / player-name / add-name
  sourceId?: number;
  sourceIcon?: string;
}

export interface MechanicReport {
  boss: string;
  isLCM: boolean;
  // Generic combat summary (non-Cerus bosses land here; never empty).
  summary: { totalDps: number; durationSec: number; players: number; avgBoonPct: number };
  // Statistics cards (Cerus only — 0/empty otherwise).
  orbEfficiency: number; // 0..100 collected / (collected + leaked)
  totalOrbs: number;
  totalOrbsLeaked: number;
  totalOrbsSpawned: number;   // Collected + Leaked (conservation; no deleted tracking)
  shadowsReached: number;
  shadowsLeaked: number;
  empoweredGained: number;
  rageHits: number;
  bestPull: number;           // best single-log boss % HP burned (0..100), 0 if no HP data
  timeline: TimelinePoint[];
  // Boon-strip summary (Envy Wall)
  boonStrippedPlayers: number; // distinct players stripped
  totalEnvyStrips: number;     // summed touches across squad
  // Shadows tab
  totalMaliceDamage: number;
  malicePlayers: MechanicTabPlayer[];
  maliceTargetCount: number; // number of Malicious Shadow targets (e.g. 23)
  shadowPhases: ShadowPhase[]; // L1→L2→L3 drill-down (phases → shadows → players)
  // Orbs tab
  orbLeaderboard: MechanicTabPlayer[];
  orbPhaseLeaders: { phaseName: string; collected: number; leaked: number; players: { name: string; account: string; profession: string; orbs: number }[] }[]; // per-phase collected leaderboard + leaked
  // Empowered tab
  phases: MechanicPhase[];
  // Squad Mechanics table (Cerus only — empty otherwise)
  squadLedger: SquadLedgerPlayer[];
  // Harvest Temple stealth breaks (empty unless boss === "Harvest Temple").
  revealedBreakers: RevealedEvent[];
  // Vale Guardian teleports. Absent on every other boss, so the existing
  // extractors do not have to carry them.
  teleports?: TeleportPlayer[];
  teleportSummary?: { total: number; bossTp: number; splitTp: number; downsAfterTp: number };
  // Deimos oils (absent on every other boss).
  oils?: OilTrigger[];
  oilPlayers?: OilPlayer[];
  oilSummary?: { total: number; players: number; downsAfterOil: number };
  // Dhuum CM Ender's Echo holds. Only present in CM — a Normal-mode log has no
  // pickup events at all, and the tab reads their absence as "not this encounter".
  echoPickups?: EchoPickup[];
  echoPlayers?: EchoPlayer[];
  echoSummary?: { total: number; players: number; deaths: number };
  // Statues of Darkness stun overrides (absent on every other boss).
  eyeOverrides?: EyeOverride[];
  eyePlayers?: EyePlayerRow[];
  eyeTeleports?: EyeTeleport[];
  // Ura Bloodstone shards (absent on every other boss).
  uraShards?: UraFeedRow[];
  uraPlayers?: UraPlayerRow[];
  uraSummary?: {
    pickups: number; drops: number; doubles: number; wasted: number; early: number; lostDown: number;
    saturated: number; bubbles: number; lateDrops: number; avgFloatS: number | null;
  };
  eyeSummary?: { total: number; judgment: number; fate: number; players: number };
  // Aetherblade Hideout CM Exposed stacks (absent on every other boss).
  ahExposed?: AhExposedRow[];
  ahPlayers?: AhPlayerRow[];
  ahSummary?: { applications: number; players: number; downs: number };
  rawMechanicsCount?: number;
  debugMechanicNames?: { mechanics: string[]; buffs: string[] };
}

type Json = any;

// Per-player ALL-targets DPS from EI. `dpsAll` is an ARRAY [{dps}] in the live
// schema (NOT an object) — the prior `.dpsAll.dps` read returned undefined and
// zeroed every player. Index robustly: array→arr[0].dps, else object .get("0").dps.
function playerAllDps(p: Json): number {
  if (!p) return 0;
  const da = p.dpsAll;
  if (da == null) return 0;
  let node: Json | undefined;
  if (Array.isArray(da)) node = da[0];
  else node = da["0"];
  const d = node && node.dps;
  return typeof d === "number" ? Math.round(d) : 0;
}

// EI's SpeciesIDs.cs: 25747 = Malicious Shadow (Normal), 25645 = CM variant.
const MALICE_IDS = new Set<number>([25645, 25747]);
const GLUTTONY_ID = 70253;

// Mesmer-family professions — scope for skill overrides below. Includes the new
// Janthir Wilds elite spec "Troubadour" (dps.report emits the canonical spelling).
const MESMER_PROFS = new Set(["Mesmer", "Chronomancer", "Mirage", "Virtuoso", "Troubadour"]);
// dps.report reuses some Ranger skill ids for Mesmer phantasms (e.g. the Virtuoso /
// Troubadour Focus-5 "Phantasmal Warden" comes back labeled "Whirling Defense" with
// the Ranger axe icon). Map the mislabeled source *name* → { correct name, correct
// GW2 icon }. Applied ONLY for Mesmer-family casters, so genuine Ranger skills keep
// their own name+icon.
interface SkillOverride { name: string; icon: string; }
const SKILL_OVERRIDES: Record<string, SkillOverride> = {
  "Whirling Defense": {
    name: "Phantasmal Warden",
    icon: "https://render.guildwars2.com/file/4E08BB09C3E6BE013AE255D763A3EB7C99AE2644/103768.png", // Mesmer Focus 5 phantasm
  },
};

// Aggregate a player's per-skill damage to one Malicious Shadow in one phase.
// Pulls `targetDamageDist[target][phase]` from the player AND each minion so the
// sum reconciles exactly to the slot total in `dpsTargets` (verified: diff 0).
// Skill names resolve via `skillMap["s"+id]`; damage-over-time effects that
// dps.report files as buffs (e.g. Bleeding/Poison) live in `buffMap["b"+id]`,
// which we use as a fallback so they show a real name + icon instead of "id<n>".
function skillBreakdownForTarget(
  logData: Json, p: Json, targetIdx: number, phaseIdx: number,
  skillMap: Record<string, Json>, buffMap: Record<string, Json>,
): SkillHit[] {
  const agg: Record<number, number> = {};
  const add = (tdd: Json) => {
    if (!tdd || !tdd[targetIdx] || !tdd[targetIdx][phaseIdx] || !Array.isArray(tdd[targetIdx][phaseIdx])) return;
    for (const sk of tdd[targetIdx][phaseIdx]) {
      const d = sk.totalDamage || 0;
      if (d > 0) agg[sk.id] = (agg[sk.id] || 0) + d;
    }
  };
  add(p.targetDamageDist);
  if (p.minions && Array.isArray(p.minions)) for (const m of p.minions) add(m.targetDamageDist);
  const total = Object.keys(agg).reduce((s: number, k: string) => s + agg[Number(k)], 0);
  const hits: SkillHit[] = Object.keys(agg).map((k: string) => {
    const id = Number(k);
    const dmg = agg[id];
    const sk = skillMap["s" + k];
    // Force `k` to a real string before adding the "b" prefix. This keeps the
    // lookup stable even if `k` ever arrives as a non-string type in the future.
    const buf = buffMap["b" + String(k)];
    const entry = sk || buf;
    const baseName = (entry && entry.name) || ("id" + k);
    const baseIcon = (entry && entry.icon) || "";
    // dps.report reuses Ranger ids for Mesmer phantasms → wrong name+icon. Apply the
    // override only for Mesmer-family casters so genuine Ranger skills are untouched.
    const ov = (p.profession && MESMER_PROFS.has(p.profession) && SKILL_OVERRIDES[baseName]) || null;
    const name = ov ? ov.name : baseName;
    const icon = ov ? ov.icon : baseIcon;
    return {
      id,
      name,
      icon,
      damage: dmg,
      percent: total > 0 ? Math.round((dmg / total) * 1000) / 10 : 0,
    };
  });
  hits.sort((a, b) => b.damage - a.damage);
  return hits;
}

// ─── Boss routing ──────────────────────────────────────────────────────────────
// Maps the uploader's `boss_name` (or dps.report fightName) to a parser.
// Temple of Febe IS the Cerus fight but dps.report names it "Temple of Febe"
// (no "cerus" substring), so we also route on that name and — most robustly —
// on the presence of a Malicious Shadow target (id 25645), which only spawns
// in Cerus. Ura/Dhuum keep their own (currently empty/graceful) routes.
export function extractMechanics(logData: Json, bossName: string, localRevealedSources?: { time: number; src_character?: string; src_account?: string; src_profession?: string; skill_id?: number }[]): MechanicReport | null {
  const key = (bossName || "").toLowerCase();
  const hasMaliceShadow =
    Array.isArray(logData.targets) &&
    logData.targets.some((t: Json) => t && MALICE_IDS.has(t.id));
  const isCerus = key.includes("cerus") || key.includes("febe") || hasMaliceShadow;
  if (isCerus) return extractCerus(logData);
  if (key.includes("ura")) return extractUra(logData);
  if (key.includes("dhuum")) return extractDhuum(logData);
  if (key.includes("harvest") || key.includes("temple")) return extractHarvestTemple(logData, localRevealedSources);
  if (key.includes("vale") || key.includes("spirit vale")) return extractValeGuardian(logData);
  if (key.includes("deimos")) return extractDeimos(logData);
  if ((key.includes("aetherblade") || key.includes("mai trin")) && logData.isCM === true) return extractAetherbladeHideoutCm(logData);
  if (key.includes("statue") || key.includes("darkness")) return extractStatueOfDarkness(logData);
  // Unknown / non-mechanic boss → only the Combat + generic summary apply.
  return null;
}

// ─── Generic combat summary (every boss) ───────────────────────────────────────
function combatSummary(logData: Json): { totalDps: number; durationSec: number; players: number; avgBoonPct: number; bestPull: number } {
  let totalDps = 0;
  let players = 0;
  let boonSum = 0;
  let boonN = 0;
  let bestPull = 0;
  if (logData.players) {
    logData.players.forEach((p: Json) => {
      players++;
      totalDps += playerAllDps(p);
      // best single-log boss % HP burned: from dps.report per-player percentBurned (boss target)
      const pb = p.percentBurned;
      const pct = typeof pb === "number" ? pb : (Array.isArray(p.dpsTargets) && p.dpsTargets[0] && p.dpsTargets[0][0] && typeof p.dpsTargets[0][0].percentBurned === "number" ? p.dpsTargets[0][0].percentBurned : 0);
      if (typeof pct === "number" && pct > bestPull) bestPull = pct;
      if (Array.isArray(p.buffUptimes)) {
        p.buffUptimes.forEach((b: Json) => {
          if (b && Array.isArray(b.buffData) && b.buffData[0] && typeof b.buffData[0].uptime === "number") {
            boonSum += b.buffData[0].uptime;
            boonN++;
          }
        });
      }
    });
  }
  const dur = (logData.phases && logData.phases[0] && logData.phases[0].end) || (logData.duration || 0) * 1000;
  return {
    totalDps: Math.round(totalDps),
    durationSec: Math.round(dur / 1000),
    players,
    avgBoonPct: boonN ? Math.round((boonSum / boonN) * 10) / 10 : 0,
    bestPull: Math.round(bestPull * 10) / 10,
  };
}

// ─── Ura (Bloodstone shards) ─────────────────────────────────────────────────
// Shards are trash mobs, so EI never exports them. What it does export is the
// player side: picking a shard up applies `Deterrence` (`Pick-up Shard`), using one
// is a Dispel (SAK), and whether that use landed shows up as a nearby Hardened Crust
// removal or bubble rescue. A use with no result within a second means the player
// stood outside the shard's 180-unit radius.
const URA_DROP_LINK_MS = 1000;
// A missed use followed this closely by another pick-up is the "couldn't reach it,
// grabbed another shard and broke it straight away" case.
const URA_DOUBLE_DROP_MS = 5000;
// Bloodstone Saturation lingers this long after a shard is used.
const URA_SATURATION_WINDOW_MS = 10000;
// A bubble lasts until it is dispelled, so a rescue can land well after the lift.
const URA_FLOAT_PARTNER_MAX_MS = 15000;
// Removal events by the same player this close together are one multi-bubble rescue.
const URA_RESCUE_CLUSTER_MS = 100;
// A spent shard with no removal was early only if its target appeared moments
// later. A bubble lift is too slow to prove that on its own — 4-5 s after a shard
// is just normal fight timing — so only a close lift counts.
const URA_EARLY_GEYSER_MS = 2000;
const URA_EARLY_BUBBLE_MS = 2000;
// Damage ticks (ToxGeyser.H) fire every second during a geyser phase, so they
// cannot prove a shard was early — only a spawn/eruption/targeting event can.
const URA_EARLY_GEYSER_SIGNALS: { name: string; label: string }[] = [
  { name: 'SulfErup.H', label: 'Sulfuric Geyser' },
  { name: 'ErupVent.H', label: 'Sulfuric Geyser' },
  { name: 'SulfGey.T', label: 'Sulfuric Geyser' },
  { name: 'UraJump.H', label: 'Titanspawn Geyser' },
];
// Anyone still floating after this long was freed by a late shard drop.
const URA_LATE_DROP_S = 1.5;
// A crate/geyser clear is only evidence for that exact geyser, but a bubble wave
// can be cleared a beat before the next player throws their shard at it.
const URA_SCOOPED_CRUST_MAX_S = 1;
const URA_SCOOPED_BUBBLE_MAX_S = 2;

const URA_CRUST_MECHANICS: { name: string; label: string }[] = [
  { name: 'Dispel.Sulf', label: 'Sulfuric Geyser' },
  { name: 'Dispel.Toxc', label: 'Toxic Geyser' },
  { name: 'Dispel.Titn', label: 'Titanspawn Geyser' },
];

/** One row of the Shards timeline. */
export interface UraFeedRow {
  time: number;                       // seconds, 1 dp
  name: string;
  account: string;
  profession: string;
  kind: 'pickup' | 'bubble-drop' | 'crust-drop' | 'double-drop' | 'wasted-drop' | 'early-drop' | 'down-drop';
  /** `saturated` = picked up while Bloodstone Saturation was active. */
  tag: 'saturated' | 'out of range' | 'wasted' | null;
  /** True when a bubble drop freed players who had been floating too long. */
  lateDrop?: boolean;
  /** What the shard was early for: bubbles or a named geyser. */
  earlyOn?: string | null;
  /** Set when somebody else's shard cleared this wave or crust moments before. */
  scooped?: { kind: 'bubbles' | 'crust'; target: string | null };
  /** Crust drops: which geyser the Hardened Crust came off. */
  target: string | null;
  /** Bubble drops: everyone lifted in the wave that shard freed. */
  freed: { name: string; profession: string; floatS: number }[];
  /** Longest time anyone in that wave spent floating, seconds. */
  floatS: number | null;
  /** Double drops: when the follow-up pick-up happened, seconds. */
  againAt: number | null;
}

export interface UraPlayerRow {
  name: string;
  account: string;
  profession: string;
  pickups: number;
  drops: number;
  doubleDrops: number;
  wasted: number;
  saturatedPickups: number;
  /** Drops caused by the carrier going down. */
  lostDown: number;
}

// Aetherblade Hideout (CM) Exposed tracking.
export type AhExposedSource = 'Nightmare Fusillade (Cone Attack)' | 'Nightmare Fusillade (long) (Cone Attack)' | 'Tormenting Wave';

export interface AhExposedRow {
  time: number; // seconds, 1 dp
  name: string;
  account: string;
  profession: string;
  kind: 'exposed' | 'down';
  /** Named attack for an Exposed row; null when no tracked hit matches. */
  source: AhExposedSource | null;
  /** Active Exposed stacks just before this application; null on down rows. */
  stacksBefore: number | null;
  /** Active Exposed stacks after this application, or at a down. */
  stacks: number | null;
}

export interface AhPlayerRow {
  name: string;
  account: string;
  profession: string;
  applications: number;
  downs: number;
}

function extractUra(logData: Json): MechanicReport {
  const base: MechanicReport = { boss: "Ura", isLCM: /(legendary|lcm)/i.test(logData.fightName || ""), summary: combatSummary(logData),
    orbEfficiency: 0, totalOrbs: 0, totalOrbsLeaked: 0, totalOrbsSpawned: 0, shadowsReached: 0, shadowsLeaked: 0,
    empoweredGained: 0, rageHits: 0, bestPull: 0, timeline: [], boonStrippedPlayers: 0, totalEnvyStrips: 0,
    totalMaliceDamage: 0, malicePlayers: [], maliceTargetCount: 0, shadowPhases: [], orbLeaderboard: [], orbPhaseLeaders: [], phases: [], squadLedger: [], revealedBreakers: [] };

  const identity = new Map<string, { account: string; profession: string }>();
  for (const p of Array.isArray(logData.players) ? logData.players : []) {
    identity.set(String(p?.name ?? ""), {
      account: String(p?.account ?? ""),
      profession: String(p?.profession ?? ""),
    });
  }
  const idOf = (name: string) => identity.get(name) ?? { account: "", profession: "" };

  const picks = collectMechanics(logData, "Pick-up Shard").sort((a, b) => a.time - b.time);
  const dispels = collectMechanics(logData, "Dispel").sort((a, b) => a.time - b.time);
  const lifts = collectMechanics(logData, "Pres.Blast.Up").sort((a, b) => a.time - b.time);
  const liftUsed = new Array<boolean>(lifts.length).fill(false);

  // Everything a shard use can land on, in one timeline. Consecutive removals by
  // the same player are one rescue that freed several bubbles.
  type UraResult = { time: number; actor: string; kind: 'crust' | 'bubble'; label: string | null; count: number };
  const results: UraResult[] = [];
  for (const { name, label } of URA_CRUST_MECHANICS) {
    for (const e of collectMechanics(logData, name)) {
      results.push({ time: e.time, actor: e.actor, kind: 'crust', label, count: 1 });
    }
  }
  for (const e of collectMechanics(logData, "Dispel.P").sort((a, b) => a.time - b.time)) {
    const last = results[results.length - 1];
    if (last && last.kind === 'bubble' && last.actor === e.actor && e.time - last.time <= URA_RESCUE_CLUSTER_MS) {
      last.count++;
    } else {
      results.push({ time: e.time, actor: e.actor, kind: 'bubble', label: null, count: 1 });
    }
  }
  results.sort((a, b) => a.time - b.time);

  // Replay positions, so a rescue can pick the players actually inside the shard's
  // radius instead of whoever happened to be lifted in the same second.
  const posTracks = new Map<string, { start: number; end: number; pos: number[][] }>();
  for (const p of Array.isArray(logData.players) ? logData.players : []) {
    const cr = p?.combatReplayData;
    if (Array.isArray(cr?.positions) && (cr.positions as unknown[]).length > 1) {
      posTracks.set(String(p?.name ?? ""), {
        start: Number(cr.start ?? 0),
        end: Number(cr.end ?? 0),
        pos: cr.positions as number[][],
      });
    }
  }
  const posAt = (name: string, t: number): [number, number] | null => {
    const tr = posTracks.get(name);
    if (!tr || !tr.pos.length || tr.end <= tr.start) return null;
    const i = Math.max(0, Math.min(tr.pos.length - 1, Math.floor(((t - tr.start) / (tr.end - tr.start)) * tr.pos.length)));
    const p = tr.pos[i];
    return Array.isArray(p) ? [Number(p[0]), Number(p[1])] : null;
  };
  const distAt = (a: string, b: string, t: number): number | null => {
    const pa = posAt(a, t);
    const pb = posAt(b, t);
    return pa && pb ? Math.hypot(pa[0] - pb[0], pa[1] - pb[1]) : null;
  };

  const round = (ms: number) => Math.round((ms / 1000) * 10) / 10;
  const dispelTimes = new Map<string, number[]>();
  for (const d of dispels) {
    const list = dispelTimes.get(d.actor) ?? [];
    list.push(d.time);
    dispelTimes.set(d.actor, list);
  }

  // Things that appear just after a shard was spent too soon. A geyser activation
  // says the crust came late; a bubble lift only counts when it is really close.
  const earlyTimes = URA_EARLY_GEYSER_SIGNALS
    .flatMap(({ name, label }) => collectMechanics(logData, name).map((e) => ({ time: e.time, label })))
    .sort((a, b) => a.time - b.time);
  const liftTimes = collectMechanics(logData, "Pres.Blast.Up").map((e) => e.time).sort((a, b) => a - b);

  const rows: UraFeedRow[] = [];
  for (const d of dispels) {
    const idn = idOf(d.actor);
    // A removal is always made by the player who spent the shard, so only their
    // own events count — a shard cannot clear a wave somebody else already took.
    let best = URA_DROP_LINK_MS;
    let hit: UraResult | null = null;
    for (const own of results) {
      if (own.actor !== d.actor) continue;
      const gap = Math.abs(own.time - d.time);
      if (gap <= best) { best = gap; hit = own; }
    }
    if (!hit) {
      // Nothing landed. Re-picking up within a few seconds is the classic out of
      // range miss; otherwise the shard may simply have come before its target.
      // A double drop needs the SAME player to pick up again. Somebody else taking
      // the shard seconds later is just the next person in the rotation.
      const again = picks.find((p) => p.actor === d.actor && d.time < p.time && p.time - d.time <= URA_DOUBLE_DROP_MS);
      const nextSignal = earlyTimes.find((t) => t.time > d.time);
      const nextLift = liftTimes.find((t) => t > d.time);
      const geyserGap = nextSignal && nextSignal.time - d.time <= URA_EARLY_GEYSER_MS
        ? nextSignal.time - d.time : null;
      const bubbleGap = nextLift !== undefined && nextLift - d.time <= URA_EARLY_BUBBLE_MS
        ? nextLift - d.time : null;
      const early = !again && (geyserGap !== null || bubbleGap !== null);
      // A bubble lift is a discrete, rare event; geyser eruptions happen constantly.
      // When both qualify, the shard was aimed at the bubbles.
      const earlyOn = bubbleGap !== null ? 'bubbles' : geyserGap !== null ? nextSignal!.label : null;
      rows.push({
        time: round(d.time), name: d.actor, account: idn.account, profession: idn.profession,
        kind: again ? 'double-drop' : early ? 'early-drop' : 'wasted-drop',
        tag: again ? 'out of range' : early ? null : 'wasted',
        earlyOn: early ? earlyOn : null,
        target: null, freed: [], floatS: null, againAt: again ? round(again.time) : null,
      });
      continue;
    }
    if (hit.kind === 'crust') {
      rows.push({
        time: round(d.time), name: d.actor, account: idn.account, profession: idn.profession,
        kind: 'crust-drop', tag: null, target: hit.label, freed: [], floatS: null, againAt: null,
      });
      continue;
    }
    // The shard freed bubbles: claim as many lifted players as there were removal
    // events, closest first — the shard only reaches 180 units.
    const claimed: { i: number; name: string; floatS: number }[] = [];
    const options: { d: number; i: number; name: string; floatS: number }[] = [];
    lifts.forEach((l, i) => {
      if (liftUsed[i] || l.time > hit.time || hit.time - l.time > URA_FLOAT_PARTNER_MAX_MS) return;
      options.push({
        d: distAt(d.actor, l.actor, hit.time) ?? Number.POSITIVE_INFINITY,
        i, name: l.actor, floatS: hit.time - l.time,
      });
    });
    options.sort((a, b) => a.d - b.d);
    for (const o of options.slice(0, Math.max(1, hit.count))) {
      liftUsed[o.i] = true;
      claimed.push({ i: o.i, name: o.name, floatS: round(o.floatS) });
    }
    if (claimed.length === 0) {
      // The wave had already been cleared by someone else's shard.
      rows.push({
        time: round(d.time), name: d.actor, account: idn.account, profession: idn.profession,
        kind: 'wasted-drop', tag: 'wasted', target: null, freed: [], floatS: null, againAt: null,
      });
      continue;
    }
    const freed = claimed
      .map((c) => ({ name: c.name, profession: idOf(c.name).profession, floatS: c.floatS }))
      .sort((a, b) => a.name.localeCompare(b.name));
    const floatS = Math.max(...claimed.map((c) => c.floatS));
    rows.push({
      time: round(d.time), name: d.actor, account: idn.account, profession: idn.profession,
      kind: 'bubble-drop', tag: null, target: null, freed,
      floatS, againAt: null, lateDrop: floatS >= URA_LATE_DROP_S,
    });
  }

  // Who is carrying a shard, so a down can report the drop. A hold ends when the
  // shard is used, or when its carrier goes down or dies — either way it lands on
  // the ground.
  type HoldEvent = { time: number; actor: string; type: 'pickup' | 'use' | 'down' | 'death' };
  const holds: HoldEvent[] = [
    ...picks.map((e) => ({ time: e.time, actor: e.actor, type: 'pickup' as const })),
    ...dispels.map((e) => ({ time: e.time, actor: e.actor, type: 'use' as const })),
    ...collectMechanics(logData, "Downed").map((e) => ({ time: e.time, actor: e.actor, type: 'down' as const })),
    ...collectMechanics(logData, "Dead").map((e) => ({ time: e.time, actor: e.actor, type: 'death' as const })),
  ].sort((a, b) => a.time - b.time || a.actor.localeCompare(b.actor));
  const carrying = new Map<string, number>();
  for (const h of holds) {
    if (h.type === 'pickup') carrying.set(h.actor, h.time);
    else if (h.type === 'use') carrying.delete(h.actor);
    else {
      if (h.type === 'down' && carrying.has(h.actor)) {
        const idn = idOf(h.actor);
        rows.push({
          time: round(h.time), name: h.actor, account: idn.account, profession: idn.profession,
          kind: 'down-drop', tag: null, target: null, freed: [], floatS: null, againAt: null,
        });
      }
      carrying.delete(h.actor);
    }
  }

  for (const p of picks) {
    const idn = idOf(p.actor);
    const saturated = (dispelTimes.get(p.actor) ?? []).some((t) => 0 < p.time - t && p.time - t <= URA_SATURATION_WINDOW_MS);
    rows.push({
      time: round(p.time), name: p.actor, account: idn.account, profession: idn.profession,
      kind: 'pickup', tag: saturated ? 'saturated' : null,
      target: null, freed: [], floatS: null, againAt: null,
    });
  }
  rows.sort((a, b) => a.time - b.time || a.name.localeCompare(b.name));

  // Two players often spend shards on the same wave within a fraction of a second.
  // The one who comes second found nothing left, so say why instead of calling it
  // an unexplained waste.
  const cleared = rows.filter((r) => r.kind === 'bubble-drop' || r.kind === 'crust-drop');
  for (const r of rows) {
    if (r.kind !== 'wasted-drop' && r.kind !== 'double-drop' && r.kind !== 'early-drop') continue;
    const other = cleared
      .filter((s) => s.name !== r.name && s.time <= r.time
        && r.time - s.time <= (s.kind === 'bubble-drop' ? URA_SCOOPED_BUBBLE_MAX_S : URA_SCOOPED_CRUST_MAX_S))
      .sort((a, b) => b.time - a.time)[0];
    if (!other) continue;
    // Being beaten to the target is a better explanation than "early": a geyser
    // erupting moments later is normal fight timing, not the cause of this miss.
    if (r.kind === 'early-drop') { r.kind = 'wasted-drop'; r.tag = 'wasted'; }
    r.scooped = {
      kind: other.kind === 'bubble-drop' ? 'bubbles' : 'crust',
      target: other.kind === 'crust-drop' ? other.target : null,
    };
  }

  const players = new Map<string, UraPlayerRow>();
  const rowOf = (r: UraFeedRow) => {
    const cur = players.get(r.name) ?? {
      name: r.name, account: r.account, profession: r.profession,
      pickups: 0, drops: 0, doubleDrops: 0, wasted: 0, saturatedPickups: 0, lostDown: 0,
    };
    if (r.kind === 'pickup') cur.pickups++;
    else cur.drops++;
    if (r.kind === 'double-drop') cur.doubleDrops++;
    if (r.kind === 'wasted-drop') cur.wasted++;
    if (r.kind === 'down-drop') cur.lostDown++;
    if (r.tag === 'saturated') cur.saturatedPickups++;
    players.set(r.name, cur);
  };
  rows.forEach(rowOf);
  const playerRows = [...players.values()].sort(
    (a, b) => b.pickups - a.pickups || b.drops - a.drops || a.name.localeCompare(b.name),
  );

  const floats = rows.filter((r) => r.floatS !== null).map((r) => r.floatS as number);
  return {
    ...base,
    uraShards: rows,
    uraPlayers: playerRows,
    uraSummary: {
      pickups: picks.length,
      // Every way a shard left a player: used, missed, or dropped on a down.
      drops: dispels.length + rows.filter((r) => r.kind === 'down-drop').length,
      doubles: rows.filter((r) => r.kind === 'double-drop').length,
      wasted: rows.filter((r) => r.kind === 'wasted-drop').length,
      early: rows.filter((r) => r.kind === 'early-drop').length,
      lostDown: rows.filter((r) => r.kind === 'down-drop').length,
      lateDrops: rows.filter((r) => r.lateDrop).length,
      saturated: rows.filter((r) => r.tag === 'saturated').length,
      bubbles: rows.filter((r) => r.kind === 'bubble-drop').length,
      avgFloatS: floats.length ? Math.round((floats.reduce((a, b) => a + b, 0) / floats.length) * 10) / 10 : null,
    },
  };
}
// ─── Aetherblade Hideout (CM) ─────────────────────────────────────────────────
// Each Exposed application adds one 60-second stack. EI exports the hits that
// apply it as Cone / Cone.S / Shck.Wv, so a same-player hit within the window
// names the attacking skill; applications from other sources stay unnamed.
const AH_STACK_MS = 60000;
const AH_SOURCE_MATCH_MS = 100;

function extractAetherbladeHideoutCm(logData: Json): MechanicReport {
  const base: MechanicReport = { boss: "Aetherblade Hideout", isLCM: false, summary: combatSummary(logData),
    orbEfficiency: 0, totalOrbs: 0, totalOrbsLeaked: 0, totalOrbsSpawned: 0, shadowsReached: 0, shadowsLeaked: 0,
    empoweredGained: 0, rageHits: 0, bestPull: 0, timeline: [], boonStrippedPlayers: 0, totalEnvyStrips: 0,
    totalMaliceDamage: 0, malicePlayers: [], maliceTargetCount: 0, shadowPhases: [], orbLeaderboard: [], orbPhaseLeaders: [], phases: [], squadLedger: [], revealedBreakers: [] };

  const identity = new Map<string, { account: string; profession: string }>();
  for (const p of Array.isArray(logData.players) ? logData.players : []) {
    identity.set(String(p?.name ?? ""), {
      account: String(p?.account ?? ""),
      profession: String(p?.profession ?? ""),
    });
  }
  const idOf = (name: string) => identity.get(name) ?? { account: "", profession: "" };

  const applies = collectMechanics(logData, "Exposed").sort((a, b) => a.time - b.time);
  const fusillade = collectMechanics(logData, "Cone");
  const longFusillade = collectMechanics(logData, "Cone.S");
  const wave = collectMechanics(logData, "Shck.Wv");
  const downs = collectMechanics(logData, "Downed");

  const sourceOf = (e: MechEvent): AhExposedSource | null => {
    const hasHit = (hits: MechEvent[]) =>
      hits.some((h) => h.actor === e.actor && Math.abs(h.time - e.time) <= AH_SOURCE_MATCH_MS);
    if (hasHit(fusillade)) return "Nightmare Fusillade (Cone Attack)";
    if (hasHit(longFusillade)) return "Nightmare Fusillade (long) (Cone Attack)";
    if (hasHit(wave)) return "Tormenting Wave";
    return null;
  };
  const stacksAt = (actor: string, time: number) =>
    Math.min(10, applies.filter((a) => a.actor === actor && a.time <= time && time - a.time <= AH_STACK_MS).length);

  const rows: AhExposedRow[] = [];
  for (const [i, a] of applies.entries()) {
    const who = idOf(a.actor);
    const before = Math.min(10, applies.filter((x, j) => j < i && x.actor === a.actor && a.time - x.time <= AH_STACK_MS).length);
    rows.push({ time: Math.round(a.time / 100) / 10, name: a.actor, account: who.account,
      profession: who.profession, kind: "exposed", source: sourceOf(a),
      stacksBefore: before, stacks: Math.min(10, before + 1) });
  }
  for (const d of downs) {
    const who = idOf(d.actor);
    rows.push({ time: Math.round(d.time / 100) / 10, name: d.actor, account: who.account,
      profession: who.profession, kind: "down", source: null, stacksBefore: null, stacks: stacksAt(d.actor, d.time) });
  }
  rows.sort((a, b) => a.time - b.time);

  const perName = new Map<string, AhPlayerRow>();
  const touch = (name: string) => {
    let row = perName.get(name);
    if (!row) {
      const who = idOf(name);
      row = { name, account: who.account, profession: who.profession, applications: 0, downs: 0 };
      perName.set(name, row);
    }
    return row;
  };
  for (const a of applies) touch(a.actor).applications++;
  for (const d of downs) touch(d.actor).downs++;
  const players = [...perName.values()].sort((a, b) => b.applications - a.applications || a.name.localeCompare(b.name));

  return { ...base,
    ahExposed: rows,
    ahPlayers: players,
    ahSummary: { applications: applies.length, players: players.filter((p) => p.applications > 0).length, downs: downs.length },
  };
}

// ─── Dhuum CM (Ender's Echo pick ups) ─────────────────────────────────────────
// EI applies EchosPickup through PlayerDstBuffApplyMechanic, which re-fires about
// every 120 ms for as long as the player is held — so `Echo PU` is a per-tick
// stream, not one event per pick up. One hold is a run of those ticks per player,
// and a gap above ECHO_RUN_GAP_MS starts the next one.
const ECHO_RUN_GAP_MS = 1500;
// A death counts as taken by the echo when it lands at the end of the hold.
// `F Echo` is deliberately not used: buffs are stripped on death as well, so that
// mechanic fires both when the echo lets go and when the player dies.
const ECHO_DEATH_TAIL_MS = 1500;

function extractDhuum(logData: Json): MechanicReport {
  const isLCM = /(legendary|lcm)/i.test(String(logData.fightName || ""));
  const isCM = logData.isCM === true || /\bcm\b/i.test(String(logData.fightName || ""));
  const base: MechanicReport = {
    boss: "Dhuum", isLCM, summary: combatSummary(logData),
    orbEfficiency: 0, totalOrbs: 0, totalOrbsLeaked: 0, totalOrbsSpawned: 0,
    shadowsReached: 0, shadowsLeaked: 0, empoweredGained: 0, rageHits: 0, bestPull: 0,
    timeline: [], boonStrippedPlayers: 0, totalEnvyStrips: 0,
    totalMaliceDamage: 0, malicePlayers: [], maliceTargetCount: 0, shadowPhases: [],
    orbLeaderboard: [], orbPhaseLeaders: [], phases: [], squadLedger: [], revealedBreakers: [],
  };
  if (!isCM) return base;

  const identity = new Map<string, { account: string; profession: string }>();
  for (const p of Array.isArray(logData.players) ? logData.players : []) {
    identity.set(String(p?.name ?? ""), {
      account: String(p?.account ?? ""),
      profession: String(p?.profession ?? ""),
    });
  }

  const deathsByActor = new Map<string, number[]>();
  for (const d of collectMechanics(logData, "Dead")) {
    const list = deathsByActor.get(d.actor) ?? [];
    list.push(d.time);
    deathsByActor.set(d.actor, list);
  }

  // Group the pickup ticks per player, then split each list into holds.
  const ticksByActor = new Map<string, MechEvent[]>();
  for (const e of collectMechanics(logData, "Echo PU")) {
    const list = ticksByActor.get(e.actor) ?? [];
    list.push(e);
    ticksByActor.set(e.actor, list);
  }

  const pickups: EchoPickup[] = [];
  for (const [actor, ticks] of ticksByActor) {
    ticks.sort((a, b) => a.time - b.time);
    let runStart = ticks[0];
    let prev = ticks[0];
    const flush = () => {
      const id = identity.get(actor);
      const deaths = deathsByActor.get(actor) ?? [];
      const death = deaths.find((t) => runStart.time <= t && t <= prev.time + ECHO_DEATH_TAIL_MS);
      pickups.push({
        time: Math.round((runStart.time / 1000) * 10) / 10,
        end: Math.round((prev.time / 1000) * 10) / 10,
        name: actor,
        account: id?.account ?? "",
        profession: id?.profession ?? "",
        diedAt: death === undefined ? null : Math.round((death / 1000) * 10) / 10,
      });
    };
    for (let i = 1; i < ticks.length; i++) {
      const tick = ticks[i];
      if (tick.time - prev.time > ECHO_RUN_GAP_MS) {
        flush();
        runStart = tick;
      }
      prev = tick;
    }
    flush();
  }
  pickups.sort((a, b) => a.time - b.time);

  const byPlayer = new Map<string, EchoPlayer>();
  for (const name of identity.keys()) {
    byPlayer.set(name, {
      name,
      account: identity.get(name)?.account ?? "",
      profession: identity.get(name)?.profession ?? "",
      count: 0,
      events: [],
      deaths: 0,
    });
  }
  for (const p of pickups) {
    let row = byPlayer.get(p.name);
    if (!row) {
      row = { name: p.name, account: p.account, profession: p.profession, count: 0, events: [], deaths: 0 };
      byPlayer.set(p.name, row);
    }
    row.count += 1;
    row.events.push({ time: p.time, end: p.end, diedAt: p.diedAt });
    if (p.diedAt !== null) row.deaths += 1;
  }

  const players = [...byPlayer.values()].sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
  return {
    ...base,
    echoPickups: pickups,
    echoPlayers: players,
    echoSummary: {
      total: pickups.length,
      players: players.filter((p) => p.count > 0).length,
      deaths: pickups.filter((p) => p.diedAt !== null).length,
    },
  };
}

// ─── Statues of Darkness (Eyes) ───────────────────────────────────────────────
// EI models the eyes' CC as `Hard CC Fate` / `Hard CC Judge`, but those entries
// carry only player and time. The eye targets' own buff states are richer: they
// name the kind of CC, who applied it, and for how long.
//
// Buff ids come from EI's SkillIDs.cs: Daze = 833, Fear = 791, Knockdown = 6892.
// Stun (872) is the light orb's incapacitate and is deliberately not an override.
const EYE_JUDGMENT_IDS = [19651, 19684];
const EYE_FATE_ID = 19844;
const EYE_STUN_BUFF = 872;

const EYE_CC_BUFFS: { id: number; category: EyeOverride['category'] }[] = [
  { id: 833, category: 'daze' },
  { id: 791, category: 'fear' },
  { id: 6892, category: 'knockdown' },
  // Stun is the light orb's own incapacitate. Tracked because anyone holding an
  // orb can throw it, and a Flare from the wrong player overrides the planned stun.
  { id: EYE_STUN_BUFF, category: 'stun' },
];

// Skills the generated tooltip table cannot cover: encounter-granted skills, and
// skills whose tooltip never states the effect because something else delivers it
// (a mech or minion command applies its control from a distance). One line each,
// added when a log proves the skill.
const EYE_EXTRA_SKILL_IDS: Record<string, EyeOverride['category'][]> = {
  47074: ['stun'], // Flare (light orb)
  48755: ['stun'], // Flare (second eye)
  63121: ['daze'], // Jade Mortar (Jade Mech command)
  62732: ['stun'], // Artillery Slash (Bladesworn)
};

/** Skill ids that apply a given control effect, from both sources. */
function eyeSkillCats(id: unknown): EyeOverride['category'][] {
  return [...(CC_SKILL_IDS[String(id)] ?? []), ...(EYE_EXTRA_SKILL_IDS[String(id)] ?? [])];
}

const EYE_CC_KEYWORDS: Record<EyeOverride['category'], string[]> = {
  daze: ['daze', 'magic bullet', 'distracting throw', 'backfire', 'wild strikes', 'supersonic arrow',
    'summon spirits', 'deft strike', 'flustering flute', 'deafening drum', 'headshot', 'smoldering arrow',
    'diversion', 'chaos storm', 'mantra of distraction', 'power block', 'ineptitude', 'gouge',
    'disrupting stab', 'tail lash', 'dazing strike', 'gale strike', 'face smash', 'confounding suggestions',
    'chaotic interruption', 'shift signet', 'throw shield', 'disruption', 'mesmerize', 'shriek',
    'tactical strike', 'choking gas', 'sleight of hand', 'half moon slash', 'dazing', 'bladesong dissonance',
    'surprise shot', 'snap strike', 'mantra of silence', 'lesser chaos storm', 'focusing', 'gag swarm',
    'darkrazor', 'polaric leap', 'comet', 'galvanic bomb', 'flashbang', 'call lightning', 'leeching bite',
    'overclock signet', 'dazzling', 'addle', 'mental collapse', 'brilliant slam', 'brilliant', 'lunar impact'],
  fear: ['fear', 'garish pillar', 'doom', 'terrify', 'wail of doom', "reaper's mark", 'frightening howl',
    'fear me', 'spectral ring', 'innervate wanderlust'],
  knockdown: ['knockdown', 'earthshaker', 'gravity well', 'wind shear', 'wanderlust', 'stomp', 'trip', 'quake',
    'shadowwave', 'tremor', 'slick shoes', 'bane signet', 'hammer of wisdom', 'crashing waves',
    'weight of the world', 'magnetic inversion', 'boulder', "dragon's maw", 'drop cannon',
    'force signet', 'brutal charge', 'charging bite', "bull's charge", 'topple', 'overpower',
    'knock down', 'flatten', 'earthquake', 'belly smash', 'spike trap', "wolf's pounce"],
  stun: ['stun', 'flare', 'light orb'],
};

interface EyeCast {
  time: number; // ms
  name: string;
  icon: string;
  /** Skill id from the rotation entry; drives the id table lookup. */
  id?: number;
}

/**
 * Read an eye's teleports off its replay position track: consecutive samples are
 * otherwise identical (the eye is stationary), so any jump is a blink.
 */
const EYE_TELEPORT_UNITS = 80;

function eyeTeleportTimes(cr: Json): number[] {
  const pos = Array.isArray(cr?.positions) ? cr.positions : [];
  if (pos.length < 2) return [];
  const start = Number(cr?.start ?? 0);
  const end = Number(cr?.end ?? start);
  const step = (end - start) / (pos.length - 1);
  const out: number[] = [];
  for (let i = 1; i < pos.length; i++) {
    const a = pos[i - 1];
    const b = pos[i];
    if (!Array.isArray(a) || !Array.isArray(b)) continue;
    if (Math.hypot(Number(b[0]) - Number(a[0]), Number(b[1]) - Number(a[1])) > EYE_TELEPORT_UNITS) {
      out.push(start + i * step);
    }
  }
  return out;
}

/** Turn a buff's per-source state list into [start, end] intervals in ms. */
function eyeIntervals(states: unknown[], fallbackEnd: number): [number, number][] {
  const out: [number, number][] = [];
  let start: number | null = null;
  for (const s of states as [number, number][]) {
    if (!Array.isArray(s)) continue;
    const active = Number(s[1]) > 0;
    if (active && start === null) start = Number(s[0]);
    else if (!active && start !== null) { out.push([start, Number(s[0])]); start = null; }
  }
  // An application still running when the recording ends counts up to that end.
  if (start !== null) out.push([start, fallbackEnd || start]);
  return out;
}

function extractStatueOfDarkness(logData: Json): MechanicReport {
  const isLCM = /(legendary|lcm)/i.test(String(logData.fightName || ""));
  const fightEnd = Number(logData.durationMS) || 0;

  const identity = new Map<string, { account: string; profession: string }>();
  for (const p of Array.isArray(logData.players) ? logData.players : []) {
    identity.set(String(p?.name ?? ""), {
      account: String(p?.account ?? ""),
      profession: String(p?.profession ?? ""),
    });
  }

  const eyes: { side: EyeOverride['eye']; name: string; target: Json }[] = [];
  for (const t of Array.isArray(logData.targets) ? logData.targets : []) {
    const id = Number(t?.id);
    if (id === EYE_FATE_ID) eyes.push({ side: 'fate', name: 'Eye of Fate', target: t });
    else if (EYE_JUDGMENT_IDS.includes(id)) eyes.push({ side: 'judgment', name: 'Eye of Judgment', target: t });
  }

  // Every player's casts, so an override can be credited to the skill behind it.
  const castsByPlayer = new Map<string, EyeCast[]>();
  const skillMap = (logData.skillMap ?? {}) as Record<string, { name?: string; icon?: string }>;
  for (const p of Array.isArray(logData.players) ? logData.players : []) {
    const casts: EyeCast[] = [];
    for (const rg of Array.isArray(p?.rotation) ? p.rotation : []) {
      const info = skillMap["s" + rg?.id] ?? {};
      const name = String(info.name ?? "") || ("id" + rg?.id);
      const icon = String(info.icon ?? "");
      for (const c of Array.isArray(rg?.skills) ? rg.skills : []) {
        if (typeof c?.castTime !== "number") continue;
        casts.push({ time: c.castTime, name, icon, id: rg?.id });
      }
    }
    casts.sort((a, b) => a.time - b.time);
    castsByPlayer.set(String(p?.name ?? ""), casts);
  }

  // Which CC categories each player has any skill for. A player with no Daze skill
  // cannot have dazed the eye with one of their own casts.
  const ccAvailable = new Map<string, Set<EyeOverride['category']>>();
  for (const [name, casts] of castsByPlayer) {
    const cats = new Set<EyeOverride['category']>();
    for (const c of casts) {
      for (const cat of eyeSkillCats(c.id)) cats.add(cat);
      const lower = c.name.toLowerCase();
      for (const [cat, words] of Object.entries(EYE_CC_KEYWORDS)) {
        if (words.some((w) => lower.includes(w))) cats.add(cat as EyeOverride['category']);
      }
    }
    ccAvailable.set(name, cats);
  }

  const overrides: EyeOverride[] = [];
  const teleports: EyeTeleport[] = [];
  for (const eye of eyes) {
    for (const ms of eyeTeleportTimes(eye.target?.combatReplayData)) {
      teleports.push({
        time: Math.round((ms / 1000) * 10) / 10,
        eye: eye.side,
        eyeName: eye.name,
      });
    }

    const buffs = new Map<number, Json>();
    for (const b of Array.isArray(eye.target?.buffs) ? eye.target.buffs : []) {
      buffs.set(Number(b?.id), b);
    }

    // An override always lands right after a stun ends; anchoring on that end
    // keeps the search window clear of the previous cast sequence.
    const stunBuff = buffs.get(EYE_STUN_BUFF);
    const stunEnds = stunBuff
      ? Object.entries(stunBuff.statesPerSource ?? {})
          .flatMap(([, states]) => eyeIntervals(states as unknown[], fightEnd).map(([, end]) => end))
          .sort((a, b) => a - b)
      : [];

    for (const { id, category } of EYE_CC_BUFFS) {
      const buff = buffs.get(id);
      if (!buff) continue;
      for (const [src, states] of Object.entries((buff.statesPerSource ?? {}) as Record<string, unknown[]>)) {
        const idn = identity.get(src);
        for (const [rawStart, rawEnd] of eyeIntervals(states, fightEnd)) {
          const end = rawEnd || fightEnd || rawStart;
          const anchor = stunEnds.filter((e) => e <= rawStart).pop() ?? rawStart;
          const keywords = EYE_CC_KEYWORDS[category];
          const windowCasts = (castsByPlayer.get(src) ?? []).filter(
            (c) => c.time >= anchor - 8000 && c.time <= rawStart + 500,
          );
          const seen = new Set<string>();
          const skills: EyeSkill[] = [];
          for (const c of windowCasts) {
            // The id table is authoritative; the name keywords are a fallback for
            // skills the tooltip scan missed.
            const byId = eyeSkillCats(c.id).includes(category);
            if (!byId && !keywords.some((k) => c.name.toLowerCase().includes(k))) continue;
            if (seen.has(c.name)) continue;
            seen.add(c.name);
            skills.push({ name: c.name, icon: c.icon });
          }
          overrides.push({
            time: Math.round((rawStart / 1000) * 10) / 10,
            duration: Math.round(((end - rawStart) / 1000) * 10) / 10,
            eye: eye.side,
            eyeName: eye.name,
            category,
            name: src,
            account: idn?.account ?? "",
            profession: idn?.profession ?? "",
            skills,
            ...(skills.length === 0
              ? {
                  unmatched: ccAvailable.get(src)?.has(category)
                    ? ('no-cast-at-moment' as const)
                    : ('not-a-player-skill' as const),
                }
              : {}),
          });
        }
      }
    }
  }

  overrides.sort((a, b) => a.time - b.time);

  const byPlayer = new Map<string, EyePlayerRow>();
  for (const name of identity.keys()) {
    byPlayer.set(name, {
      name,
      account: identity.get(name)?.account ?? "",
      profession: identity.get(name)?.profession ?? "",
      judgment: 0, fate: 0, total: 0,
    });
  }
  for (const o of overrides) {
    let row = byPlayer.get(o.name);
    if (!row) {
      row = { name: o.name, account: o.account, profession: o.profession, judgment: 0, fate: 0, total: 0 };
      byPlayer.set(o.name, row);
    }
    row[o.eye] += 1;
    row.total += 1;
  }
  const players = [...byPlayer.values()].sort((a, b) => b.total - a.total || a.name.localeCompare(b.name));

  return {
    boss: "Statues of Darkness", isLCM, summary: combatSummary(logData),
    orbEfficiency: 0, totalOrbs: 0, totalOrbsLeaked: 0, totalOrbsSpawned: 0,
    shadowsReached: 0, shadowsLeaked: 0, empoweredGained: 0, rageHits: 0, bestPull: 0,
    timeline: [], boonStrippedPlayers: 0, totalEnvyStrips: 0,
    totalMaliceDamage: 0, malicePlayers: [], maliceTargetCount: 0, shadowPhases: [],
    orbLeaderboard: [], orbPhaseLeaders: [], phases: [], squadLedger: [], revealedBreakers: [],
    eyeOverrides: overrides,
    eyePlayers: players,
    eyeTeleports: teleports,
    eyeSummary: {
      total: overrides.length,
      judgment: overrides.filter((o) => o.eye === 'judgment').length,
      fate: overrides.filter((o) => o.eye === 'fate').length,
      players: players.filter((p) => p.total > 0).length,
    },
  };
}

// ─── Vale Guardian ────────────────────────────────────────────────────────────
// EI models both teleports as PlayerDstHealthDamageHitMechanic with a 500 ms
// window, and emits one event per hit inside it — so the same teleport shows up
// several times, at timestamps a few milliseconds apart. Dedupe per player within
// that same 500 ms window.
const VG_DEDUPE_MS = 500;
// A down counts as caused by a teleport when it lands within two seconds of it.
// Whether the player was already under fire is not filtered out: the cause line
// reports what actually landed, so a down that was already coming still shows it.
const VG_DOWN_WINDOW_MS = 2000;
const VG_CAUSE_TAIL_MS = 500;

interface MechEvent {
  actor: string;
  time: number;
  desc: string;
}

/** Every event of one mechanic, matched by its exact EI name. */
function collectMechanics(logData: Json, name: string): MechEvent[] {
  const out: MechEvent[] = [];
  for (const m of Array.isArray(logData.mechanics) ? logData.mechanics : []) {
    if (String(m?.name ?? "") !== name) continue;
    const desc = String(m?.description ?? "");
    for (const e of Array.isArray(m?.mechanicsData) ? m.mechanicsData : []) {
      if (!e || typeof e.time !== "number" || !e.actor) continue;
      out.push({ actor: String(e.actor), time: e.time, desc });
    }
  }
  return out;
}

/**
 * Collapse EI's per-hit duplicates within `windowMs`, per actor.
 *
 * The window is per actor because the whole squad often takes the same hit in the
 * same instant — a global dedupe would collapse different players together.
 */
function dedupePerActor(events: MechEvent[], windowMs: number): MechEvent[] {
  const byActor = new Map<string, MechEvent[]>();
  for (const e of events) {
    const list = byActor.get(e.actor) ?? [];
    list.push(e);
    byActor.set(e.actor, list);
  }
  const out: MechEvent[] = [];
  for (const list of byActor.values()) {
    list.sort((a, b) => a.time - b.time);
    let last = -Infinity;
    for (const e of list) {
      if (e.time - last < windowMs) continue;
      out.push(e);
      last = e.time;
    }
  }
  return out;
}

function extractValeGuardian(logData: Json): MechanicReport {
  const isLCM = /(legendary|lcm)/i.test(String(logData.fightName || ""));

  const bossTp = dedupePerActor(collectMechanics(logData, "Boss TP"), VG_DEDUPE_MS);
  const splitTp = dedupePerActor(collectMechanics(logData, "Split TP"), VG_DEDUPE_MS);
  const downs = dedupePerActor(collectMechanics(logData, "Downed"), VG_DEDUPE_MS);
  const green = collectMechanics(logData, "Green");
  const seeker = collectMechanics(logData, "Seeker");
  const floors = [
    ...collectMechanics(logData, "Floor R"),
    ...collectMechanics(logData, "Floor B"),
    ...collectMechanics(logData, "Floor G"),
  ];

  const identity = new Map<string, { account: string; profession: string }>();
  for (const p of Array.isArray(logData.players) ? logData.players : []) {
    identity.set(String(p?.name ?? ""), {
      account: String(p?.account ?? ""),
      profession: String(p?.profession ?? ""),
    });
  }

  const names = new Set<string>([
    ...identity.keys(),
    ...bossTp.map((e) => e.actor),
    ...splitTp.map((e) => e.actor),
  ]);

  const consumedDowns = new Set<MechEvent>();
  const causePriority = (kind: string) => (kind === "Green" ? 3 : kind === "Floor" ? 2 : 1);

  const players: TeleportPlayer[] = [];
  for (const name of names) {
    const id = identity.get(name) ?? { account: "", profession: "" };
    const teleports = [
      ...bossTp.filter((e) => e.actor === name).map((e) => ({ ...e, source: "boss" as const })),
      ...splitTp.filter((e) => e.actor === name).map((e) => ({ ...e, source: "split" as const })),
    ].sort((a, b) => a.time - b.time);

    const playerDowns: TeleportDown[] = [];
    for (const tp of teleports) {
      const down = downs.find(
        (d) => d.actor === name && d.time > tp.time && d.time <= tp.time + VG_DOWN_WINDOW_MS && !consumedDowns.has(d),
      );
      if (!down) continue;
      consumedDowns.add(down);

      const candidates = [
        ...green.filter((e) => e.actor === name).map((e) => ({ e, kind: "Green" })),
        ...floors.filter((e) => e.actor === name).map((e) => ({ e, kind: "Floor" })),
        ...seeker.filter((e) => e.actor === name).map((e) => ({ e, kind: "Seeker" })),
      ].filter((c) => c.e.time >= tp.time && c.e.time <= down.time + VG_CAUSE_TAIL_MS);

      let cause = "Boss Attack";
      let causeDetail = tp.desc || "Unstable Magic Spike";
      if (candidates.length > 0) {
        candidates.sort((a, b) => {
          const byPriority = causePriority(b.kind) - causePriority(a.kind);
          if (byPriority !== 0) return byPriority;
          return Math.abs(a.e.time - down.time) - Math.abs(b.e.time - down.time);
        });
        cause = candidates[0].kind;
        causeDetail = candidates[0].e.desc || cause;
      }

      playerDowns.push({
        time: Math.round((down.time / 1000) * 10) / 10,
        cause,
        causeDetail,
      });
    }

    players.push({
      name,
      account: id.account,
      profession: id.profession,
      bossTp: teleports.filter((t) => t.source === "boss").length,
      splitTp: teleports.filter((t) => t.source === "split").length,
      total: teleports.length,
      events: teleports.map((t) => ({
        time: Math.round((t.time / 1000) * 10) / 10,
        source: t.source,
      })),
      downs: playerDowns,
    });
  }

  players.sort((a, b) => b.total - a.total || a.name.localeCompare(b.name));
  const total = players.reduce((s, p) => s + p.total, 0);
  const bossTotal = players.reduce((s, p) => s + p.bossTp, 0);
  const splitTotal = players.reduce((s, p) => s + p.splitTp, 0);
  const downsAfterTp = players.reduce((s, p) => s + p.downs.length, 0);

  return {
    boss: "Vale Guardian",
    isLCM,
    summary: combatSummary(logData),
    orbEfficiency: 0, totalOrbs: 0, totalOrbsLeaked: 0, totalOrbsSpawned: 0,
    shadowsReached: 0, shadowsLeaked: 0, empoweredGained: 0, rageHits: 0, bestPull: 0,
    timeline: [], boonStrippedPlayers: 0, totalEnvyStrips: 0,
    totalMaliceDamage: 0, malicePlayers: [], maliceTargetCount: 0, shadowPhases: [],
    orbLeaderboard: [], orbPhaseLeaders: [], phases: [], squadLedger: [], revealedBreakers: [],
    teleports: players,
    teleportSummary: { total, bossTp: bossTotal, splitTp: splitTotal, downsAfterTp },
  };
}

// ─── Deimos ───────────────────────────────────────────────────────────────────
// EI splits the oil into two mechanics. `Oil` is every tick of Rapid Decay on a
// player (roughly once a second while they stand in it); `Oil T.` is
// PlayerDstFirstHealthDamageHitMechanic, which keeps only the first hit per source
// slick.
//
// Neither is a complete slick list. Counting `Oil` would call a few hundred ticks
// "oils", but `Oil T.` under-reports: one log with four oils had three triggers,
// because a slick whose source agent matches an earlier one never fires. So the
// slicks come from the damage itself — one slick per burst of ticks — and each
// burst is named after the nearest `Oil T.` event, falling back to the first
// player it hit.
const OIL_BURST_GAP_MS = 6000;
// A burst this small with no trigger of its own is people wandering back into an
// old slick, not a new one.
const OIL_MIN_TICKS_NEW_SLICK = 5;
const OIL_MIN_PLAYERS_NEW_SLICK = 3;
const OIL_TRIGGER_WINDOW_MS = 2000;
const OIL_DOWN_WINDOW_MS = 2000;

interface OilSlick {
  startMs: number;
  endMs: number;
  name: string;
  account: string;
  profession: string;
  downs: { name: string; account: string; profession: string; time: number }[];
}

function extractDeimos(logData: Json): MechanicReport {
  const isLCM = /(legendary|lcm|\bcm\b)/i.test(String(logData.fightName || ""));

  const identity = new Map<string, { account: string; profession: string }>();
  for (const p of Array.isArray(logData.players) ? logData.players : []) {
    identity.set(String(p?.name ?? ""), {
      account: String(p?.account ?? ""),
      profession: String(p?.profession ?? ""),
    });
  }
  const named = (actor: string) => {
    const id = identity.get(actor);
    return { account: id?.account ?? "", profession: id?.profession ?? "" };
  };

  // Ticks are about a second apart while anyone stands in a slick. A run breaks
  // where the damage pauses, and also at a trigger — but only when the run already
  // belongs to an earlier trigger, because EI's first-hit label can land several
  // seconds after the slick's real first tick.
  const ticks = collectMechanics(logData, "Oil").sort((a, b) => a.time - b.time);
  const triggers = collectMechanics(logData, "Oil T.").sort((a, b) => a.time - b.time);

  /** The trigger EI attaches to a slick starting around `time`, if any. */
  const labelNear = (time: number) =>
    triggers.find((t) => time - OIL_TRIGGER_WINDOW_MS <= t.time && t.time <= time + 1000);

  // A run breaks where the damage pauses, and also at a trigger — but only when
  // the run already belongs to an earlier trigger, because EI's first-hit label
  // can land several seconds after a slick's real first tick.
  const runs: { ticks: MechEvent[]; label?: MechEvent }[] = [];
  let prev: MechEvent | null = null;
  for (const e of ticks) {
    let cross: MechEvent | undefined;
    if (prev) {
      for (const t of triggers) {
        if (prev.time < t.time && t.time <= e.time) { cross = t; break; }
      }
    }
    const cur = runs[runs.length - 1];
    const lull = prev !== null && e.time - prev.time > OIL_BURST_GAP_MS;
    const split = prev !== null && ((cross !== undefined && cur!.label !== undefined) || lull);
    if (split) {
      runs.push({ ticks: [e], label: cross ?? labelNear(e.time) });
    } else {
      if (!cur) runs.push({ ticks: [] });
      const run = runs[runs.length - 1];
      run.ticks.push(e);
      if (run.label === undefined) run.label = cross ?? labelNear(run.ticks[0].time);
    }
    prev = e;
  }

  // A pause that yields only a couple of ticks is people walking back into a slick
  // nobody had labelled, not a fresh one.
  const merged: { ticks: MechEvent[]; label?: MechEvent }[] = [];
  for (const r of runs) {
    const players = new Set(r.ticks.map((e) => e.actor));
    const reentry = r.label === undefined && merged.length > 0
      && (r.ticks.length < OIL_MIN_TICKS_NEW_SLICK || players.size < OIL_MIN_PLAYERS_NEW_SLICK);
    if (reentry) merged[merged.length - 1].ticks.push(...r.ticks);
    else merged.push(r);
  }

  const slicks: OilSlick[] = [];
  const tickOwner = new Map<number, OilSlick>();
  for (const r of merged) {
    const who = r.label?.actor ?? r.ticks[0].actor;
    const slick: OilSlick = { startMs: r.ticks[0].time, endMs: r.ticks[r.ticks.length - 1].time, name: who, ...named(who), downs: [] };
    slicks.push(slick);
    for (const e of r.ticks) tickOwner.set(e.time, slick);
  }

  // A trigger with no recorded damage at all is still an oil.
  for (const t of triggers) {
    const covered = slicks.some((s) => s.startMs - 1000 <= t.time && t.time <= s.endMs + OIL_TRIGGER_WINDOW_MS);
    if (covered) continue;
    slicks.push({ startMs: t.time, endMs: t.time, name: t.actor, ...named(t.actor), downs: [] });
  }
  slicks.sort((a, b) => a.startMs - b.startMs);

  // A down belongs to the oil when that player was taking Rapid Decay damage just
  // beforehand, and it goes to the slick that dealt that damage — not to whichever
  // trigger happens to be newest, which can be a minute stale.
  const ticksByActor = new Map<string, number[]>();
  for (const e of ticks) {
    const list = ticksByActor.get(e.actor) ?? [];
    list.push(e.time);
    ticksByActor.set(e.actor, list);
  }
  const downsByPlayer = new Map<string, number>();
  for (const d of collectMechanics(logData, "Downed")) {
    const recent = (ticksByActor.get(d.actor) ?? []).filter((t) => d.time - OIL_DOWN_WINDOW_MS <= t && t <= d.time);
    if (recent.length === 0) continue;
    downsByPlayer.set(d.actor, (downsByPlayer.get(d.actor) ?? 0) + 1);
    const slick = tickOwner.get(recent[recent.length - 1]);
    slick?.downs.push({ name: d.actor, ...named(d.actor), time: Math.round((d.time / 1000) * 10) / 10 });
  }


  const byPlayer = new Map<string, OilPlayer>();
  for (const name of identity.keys()) {
    byPlayer.set(name, {
      name,
      account: identity.get(name)?.account ?? "",
      profession: identity.get(name)?.profession ?? "",
      count: 0,
      events: [],
      downs: downsByPlayer.get(name) ?? 0,
    });
  }
  for (const s of slicks) {
    let row = byPlayer.get(s.name);
    if (!row) {
      row = { name: s.name, account: s.account, profession: s.profession, count: 0, events: [], downs: 0 };
      byPlayer.set(s.name, row);
    }
    row.count += 1;
    row.events.push({ time: Math.round((s.startMs / 1000) * 10) / 10 });
  }

  const players = [...byPlayer.values()].sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));
  const total = players.reduce((s, p) => s + p.count, 0);

  return {
    boss: "Deimos",
    isLCM,
    summary: combatSummary(logData),
    orbEfficiency: 0, totalOrbs: 0, totalOrbsLeaked: 0, totalOrbsSpawned: 0,
    shadowsReached: 0, shadowsLeaked: 0, empoweredGained: 0, rageHits: 0, bestPull: 0,
    timeline: [], boonStrippedPlayers: 0, totalEnvyStrips: 0,
    totalMaliceDamage: 0, malicePlayers: [], maliceTargetCount: 0, shadowPhases: [],
    orbLeaderboard: [], orbPhaseLeaders: [], phases: [], squadLedger: [], revealedBreakers: [],
    oils: slicks.map((s) => ({
      time: Math.round((s.startMs / 1000) * 10) / 10,
      name: s.name,
      account: s.account,
      profession: s.profession,
      downs: s.downs,
    })),
    oilPlayers: players,
    oilSummary: {
      total,
      players: players.filter((p) => p.count > 0).length,
      downsAfterOil: players.reduce((s, p) => s + p.downs, 0),
    },
  };
}

// ─── Harvest Temple ────────────────────────────────────────────────────────────
function extractHarvestTemple(logData: Json, localRevealedSources?: { time: number; src_character?: string; src_account?: string; src_profession?: string; skill_id?: number }[]): MechanicReport {
  const isLCM = /(legendary|lcm)/i.test((logData.fightName || "").toLowerCase());
  const phases: { phaseName: string; start: number; end: number }[] = [];
  if (logData.phases) {
    logData.phases.forEach((p: Json) => {
      if (p && typeof p.name === "string") phases.push({ phaseName: p.name, start: p.start || 0, end: p.end || 0 });
    });
  }

  // Harvest Temple can come back from dps.report as coarse names like "Full Fight".
  // Map them to the canonical Dragonvoid phase list so the Phase column is useful.
  const normalizePhase = (name: string): string => {
    const n = name.toLowerCase();
    if (n.includes("jormag")) return "Jormag";
    if (n.includes("primordus")) return "Primordus";
    if (n.includes("kralk")) return "Kralkatorrik";
    if (n.includes("zhaitan")) return "Zhaitan";
    if (n.includes("mordremoth")) return "Mordremoth";
    if (n.includes("soowon") || n.includes("soo-won")) return "Soo-Won";
    if (n.includes("heart")) return "Heart Breakbar";
    const purMatch = n.match(/purification\s*(\d+)/);
    if (purMatch) return `Purification ${purMatch[1]}`;
    if (n.includes("purification")) return "Purification";
    if (n.includes("void time caster")) return "Void Time Caster";
    if (n.includes("giant")) return "Giants";
    if (n.includes("saltspray")) return "Void Saltspray Dragon";
    if (n.includes("obliterator")) return "Void Obliterator";
    if (n.includes("goliath")) return "Void Goliath";
    if (n === "full fight" || n === "fullfight" || n.includes("full")) return "Full Fight";
    return name;
  };

  const mappedPhases = phases.map((p) => ({ ...p, phaseName: normalizePhase(p.phaseName) }));

  const skillMap: Record<string, Json> = (logData.skillMap as Record<string, Json>) || {};
  const skillName = (id: number | undefined | null) => {
    if (id == null) return "Unknown";
    const a = skillMap["s" + id];
    return (a && a.name) ? a.name : ("id" + id);
  };

  const matchPhase = (t: number) => {
    for (const p of mappedPhases) {
      if (p.phaseName === "Full Fight") continue;
      if (t >= p.start && t <= p.end) return p.phaseName;
    }
    // Reveal often lands in the short gap between phases (e.g. just before
    // Primordus starts). Prefer the next phase within a small tolerance.
    const TOL = 10000;
    let bestNext: { phaseName: string; start: number } | null = null;
    for (const p of mappedPhases) {
      if (p.phaseName === "Full Fight") continue;
      if (p.start >= t && p.start - t <= TOL) {
        if (!bestNext || p.start < bestNext.start) bestNext = { phaseName: p.phaseName, start: p.start };
      }
    }
    if (bestNext) return bestNext.phaseName;
    for (const p of mappedPhases) {
      if (p.phaseName === "Full Fight" && t >= p.start && t <= p.end) return p.phaseName;
    }
    return "Global";
  };

  let out: RevealedEvent[] = [];
  const mechNames: string[] = [];
  const buffNames: string[] = [];
  const seen = new Set<string>();
  if (Array.isArray(logData.mechanics)) {
    for (const m of logData.mechanics) {
      const name = (m && m.name || "").toString();
      if (!seen.has(name)) { seen.add(name); mechNames.push(name); }
    }
  }
  seen.clear();
  if (Array.isArray(logData.buffData)) {
    for (const b of logData.buffData) {
      const name = (b && b.name || "").toString();
      if (!seen.has(name)) { seen.add(name); buffNames.push(name); }
    }
  }
  // dps.report exposes Revealed as a buffUptime under the squad buff map, not
  // as a top-level mechanics[] event. Build player→profession from players[],
  // locate Revealed by name or id 890 in buffMap/buffUptimes, then read the
  // per-player time-series in `statesPerSource` and emit one row per apply.
  const playerProfession: Record<string, string> = {};
  if (Array.isArray(logData.players)) {
    for (const p of logData.players) {
      const acct = String(p.account || "").trim();
      const name = String((p as any).name || "").trim();
      const prof = String(p.profession || "").trim();
      if (acct) playerProfession[acct] = prof;
      if (name) playerProfession[name] = prof;
    }
  }
  const buffById: Record<string, Json> = (logData.buffMap as Record<string, Json>) || {};
  let revealedBuffId: string | null = null;
  for (const [key, b] of Object.entries(buffById)) {
    const name = String(b && b.name || "").trim();
    if (/^b\d+$/.test(key) && name.toLowerCase() === "revealed") { revealedBuffId = key; break; }
  }
  const scanUptimesForRevealed = (players: Json[]) => {
    if (!revealedBuffId) return;
    for (const p of players) {
      const acct = String(p.account || "").trim();
      const name = String((p as any).name || "").trim();
      if (!acct && !name) continue;
      const uptimes: Json[] = Array.isArray(p.buffUptimes) ? p.buffUptimes : [];
      const match = uptimes.find((u) => String(u.id || "") === revealedBuffId.replace("b", ""));
      if (!match || !match.statesPerSource) continue;
      // Prefer the account-keyed series when present; fall back to the
      // character-name-keyed series. dps.report keys `statesPerSource` by
      // account for most logs, but some older logs key by character name
      // instead. This fallback preserves both paths without dropping data.
      const series: Json[] = match.statesPerSource[acct] || match.statesPerSource[name];
      if (!Array.isArray(series)) continue;
      const playerKey = acct || name;
      const toonName = name || playerKey;
      const sourceKey = acct ? (match.statesPerSource[acct] ? acct : (name ? (match.statesPerSource[name] ? name : "Unknown") : "Unknown")) : (name ? (match.statesPerSource[name] ? name : "Unknown") : "Unknown");
      for (let i = 0; i < series.length; i++) {
        const entry = series[i];
        if (!Array.isArray(entry) || entry.length < 2) continue;
        const tRaw = typeof entry[0] === "number" ? entry[0] : Number(entry[0]);
        const state = typeof entry[1] === "number" ? entry[1] : Number(entry[1]);
        if (!Number.isFinite(tRaw) || !Number.isFinite(state)) continue;
        if (state < 1) continue;
        const t = Math.max(0, tRaw);
        out.push({
          time: t,
          phaseName: matchPhase(t),
          player: playerKey,
          toonName,
          profession: playerProfession[playerKey] || "",
          source: resolveRevealedSource(t, localRevealedSources) || "Unknown",
          sourceId: 719,
        });
        break;
      }
    }
  };
  scanUptimesForRevealed(Array.isArray(logData.players) ? logData.players : []);
  if (out.length === 0 && Array.isArray(logData.buffData)) {
    for (const b of logData.buffData) {
      if (!b || !Array.isArray(b.events)) continue;
      const id = typeof b.id === "number" ? b.id : Number(b.id);
      if (id !== 719 && !/reveal/i.test(String(b.name || ""))) continue;
      for (const ev of b.events) {
        const t = typeof ev.time === "number" ? ev.time : Number(ev.time) || 0;
        out.push({
          time: t,
          phaseName: matchPhase(t),
          player: String(ev.target || ev.actor || "Unknown"),
          profession: "",
          source: "Revealed",
          sourceId: id || undefined,
        });
      }
    }
  }

  out.sort((a, b) => a.time - b.time);
  seen.clear();
  const deduped: typeof out = [];
  for (const ev of out) {
    // Use composite player+time key so a single account that breaks Revealed
    // multiple times across different phases/times keeps every row (the UI
    // requirement says "all revealed events for the log").
    const key = `${ev.player}|${ev.time}`;
    if (seen.has(key)) continue;
    seen.add(key);
    deduped.push(ev);
  }
  out = deduped;
  return {
    boss: "Harvest Temple",
    isLCM,
    summary: combatSummary(logData),
    orbEfficiency: 0, totalOrbs: 0, totalOrbsLeaked: 0, totalOrbsSpawned: 0,
    shadowsReached: 0, shadowsLeaked: 0, empoweredGained: 0, rageHits: 0, bestPull: 0, timeline: [],
    boonStrippedPlayers: 0, totalEnvyStrips: 0,
    totalMaliceDamage: 0, malicePlayers: [], maliceTargetCount: 0, shadowPhases: [],
    orbLeaderboard: [], orbPhaseLeaders: [], phases: [], squadLedger: [],
    revealedBreakers: out,
  };
}


function resolveRevealedSource(time: number, local?: { time: number; src_character?: string; src_account?: string; src_profession?: string; skill_id?: number }[]): string {
  if (!Array.isArray(local) || !local.length) return "";
  let best = "";
  let bestDist = Infinity;
  for (const row of local) {
    const t = typeof row.time === "number" ? row.time : Number(row.time);
    if (!Number.isFinite(t)) continue;
    const dist = Math.abs(t - time);
    if (dist < bestDist) {
      bestDist = dist;
      const parts = [row.src_character, row.src_account, row.src_profession].filter((v) => typeof v === "string" && v.trim() !== "");
      best = parts.join(" | ") || "";
    }
  }
  return best;
}

// ─── Cerus ──────────────────────────────────────────────────────────────────────
function extractCerus(logData: Json): MechanicReport {
  const isLCM = /(legendary|lcm)/i.test((logData.fightName || "").toLowerCase());
  const smashStacksPerSlam = isLCM ? 3 : 2;

  // Malicious Shadow targets (index into logData.targets = dpsTargets key).
  const maliceTargets: { index: number; name: string }[] = [];
  if (logData.targets) {
    logData.targets.forEach((t: Json, index: number) => {
      if (t && MALICE_IDS.has(t.id)) maliceTargets.push({ index, name: t.name || "Malicious Shadow" });
    });
  }

  // ── Main (non-breakbar/non-split) phases ──
  //   • phaseStats — lightweight list (Empowered tab needs start/end/phaseIdx).
  //   • shadowPhases — full L1→L2→L3 drill-down (Shadows tab).
  const phaseStats: { phaseName: string; start: number; end: number; phaseIdx: number; totalDamage: number }[] = [];
  const shadowPhases: ShadowPhase[] = [];
  const skillMap: Record<string, Json> = (logData.skillMap as Record<string, Json>) || {};
  const buffMap: Record<string, Json> = (logData.buffMap as Record<string, Json>) || {};
  // Friendly phase names (dps.report feeds "50%-10%" for the third phase).
  const normPhase = (n: string) => (/50%\s*-\s*10%/i.test(n) ? "Phase 3" : n);
  if (logData.phases && logData.players) {
    for (let phaseIdx = 1; phaseIdx < logData.phases.length; phaseIdx++) {
      const phase = logData.phases[phaseIdx];
      const pName = (phase.name || "").toLowerCase();
      if (pName.includes("breakbar") || pName.includes("split")) continue;

      let phaseTotalDamage = 0;
      const shadowsInPhase: MaliciousShadow[] = [];

      maliceTargets.forEach((malice) => {
        const shadowPlayersMap: Record<string, ShadowPlayer> = {};
        logData.players.forEach((p: Json) => {
          const slot = p.dpsTargets && p.dpsTargets[malice.index] && p.dpsTargets[malice.index][phaseIdx];
          const dmg = slot ? (slot.damage || 0) : 0;
          if (dmg > 0) {
            const skills = skillBreakdownForTarget(logData, p, malice.index, phaseIdx, skillMap, buffMap);
            shadowPlayersMap[p.account || "Unknown"] = {
              name: p.name, account: p.account || "Unknown", profession: p.profession,
              damage: dmg, percent: 0,
              topSkill: skills.length ? skills[0].name : "",
              skills,
              ccTypes: [], hasAnyCC: false,
            };
          }
        });
        const shadowPlayers = Object.values(shadowPlayersMap);
        const shadowTotalDamage = shadowPlayers.reduce((s, pl) => s + pl.damage, 0);
        if (shadowTotalDamage > 0) {
          shadowPlayers.forEach((pl) => (pl.percent = Math.round((pl.damage / shadowTotalDamage) * 1000) / 10));
          shadowPlayers.sort((a, b) => b.damage - a.damage);
          shadowsInPhase.push({ name: malice.name, index: malice.index, totalDamage: shadowTotalDamage, players: shadowPlayers });
          phaseTotalDamage += shadowTotalDamage;
        }
      });

      if (phaseTotalDamage > 0) {
        shadowsInPhase.sort((a, b) => b.totalDamage - a.totalDamage);
        shadowPhases.push({
        phaseName: normPhase(phase.name), maliceCount: shadowsInPhase.length,
        totalDamage: phaseTotalDamage, shadows: shadowsInPhase,
        });
        phaseStats.push({ phaseName: normPhase(phase.name), start: phase.start, end: phase.end, phaseIdx, totalDamage: phaseTotalDamage });
      }
    }
  }

  // Orb/empowered phases — drop strict supersets (e.g. broad "Phase 3" that
  // contains "50%-10%" + "Enraged Smash") so orbs/leaks attribute to leaf phases.
  const mainPhases: { phaseName: string; start: number; end: number; phaseIdx: number; totalDamage: number }[] =
    phaseStats.filter((p) =>
    !phaseStats.some((q) => q !== p && q.start >= p.start && q.end <= p.end && (q.start > p.start || q.end < p.end)));

  // Empowered phases cover EVERY non-breakbar/non-split phase, not just the ones
  // that happened to have Malicious Shadow damage. Filtering on shadow damage
  // dropped whole phases — and every stack Cerus gained in them.
  let empPhaseWindows: { phaseName: string; start: number; end: number; phaseIdx: number }[] = [];
  if (logData.phases) {
    for (let phaseIdx = 1; phaseIdx < logData.phases.length; phaseIdx++) {
      const phase = logData.phases[phaseIdx];
      const pName = (phase.name || "").toLowerCase();
      if (pName.includes("breakbar") || pName.includes("split")) continue;
      empPhaseWindows.push({ phaseName: normPhase(phase.name), start: phase.start, end: phase.end, phaseIdx });
    }
    empPhaseWindows = empPhaseWindows.filter((p) =>
      !empPhaseWindows.some((q) => q !== p && q.start >= p.start && q.end <= p.end && (q.start > p.start || q.end < p.end)));
  }

  // ── Overall damage to Shadows + per-player share ──
  let overallTotalDamage = 0;
  const overallPlayersMap: Record<string, { account: string; toonName: string; profession: string; damage: number }> = {};
  logData.players && logData.players.forEach((p: Json) => {
    let playerOverallDamage = 0;
    maliceTargets.forEach((malice) => {
      const slot = p.dpsTargets && p.dpsTargets[malice.index] && p.dpsTargets[malice.index][0];
      if (slot) playerOverallDamage += slot.damage || 0;
    });
    if (playerOverallDamage > 0) {
      overallTotalDamage += playerOverallDamage;
      overallPlayersMap[p.account || "Unknown"] = {
        account: p.account || "Unknown", toonName: p.name, profession: p.profession, damage: playerOverallDamage,
      };
    }
  });
  const malicePlayers: MechanicTabPlayer[] = Object.values(overallPlayersMap)
    .map((p) => ({ name: p.toonName, account: p.account, profession: p.profession, damage: p.damage,
      percent: overallTotalDamage > 0 ? Math.round((p.damage / overallTotalDamage) * 1000) / 10 : 0 }))
    .sort((a, b) => b.damage - a.damage);

  // ── Mechanic event times ──
  const empAByTime: number[] = [];
  const malIntAEvents: number[] = [];
  const rageEvents: { time: number; actor: string }[] = [];
  const cryRageCasts: number[] = [];
  const enrSmashCasts: number[] = [];
  const cerusPos = [373.396, 363.581];
  if (logData.targets && logData.targets[0] && logData.targets[0].combatReplayData &&
      logData.targets[0].combatReplayData.positions && logData.targets[0].combatReplayData.positions[0]) {
    cerusPos[0] = logData.targets[0].combatReplayData.positions[0][0];
    cerusPos[1] = logData.targets[0].combatReplayData.positions[0][1];
  }

  // EI's Emp.A mechanic fires for ANY enemy that gains the Empowered buff — the
  // Empowered Embodiments gain it too. This tab is Cerus's, so keep only the
  // events on the boss target.
  const bossTarget: Json | null =
    (logData.targets || []).find((t: Json) => /cerus/i.test(t.name || "")) || logData.targets?.[0] || null;
  const bossTargetId = bossTarget ? bossTarget.id : null;

  if (logData.mechanics) {
    logData.mechanics.forEach((mech: Json) => {
      const name = mech.name || "";
      const events: { time: number; id?: number; actor?: string }[] = mech.mechanicsData || [];
      if (name === "Emp.A") events.forEach((ev) => { if (bossTargetId == null || ev.id === bossTargetId) empAByTime.push(ev.time); });
      else if (name === "MalInt.A") events.forEach((ev) => malIntAEvents.push(ev.time));
      else if (name === "Emp.CryRage.H" || name === "CryRage.H") events.forEach((ev) => rageEvents.push({ time: ev.time, actor: ev.actor || "Unknown Player" }));
      else if (name === "CryRage.C") events.forEach((ev) => cryRageCasts.push(ev.time));
      else if (name === "EnrSmash.C") events.forEach((ev) => enrSmashCasts.push(ev.time));
    });
  }
  empAByTime.sort((a, b) => a - b);
  malIntAEvents.sort((a, b) => a - b);
  rageEvents.sort((a, b) => a.time - b.time);
  cryRageCasts.sort((a, b) => a - b);
  enrSmashCasts.sort((a, b) => a - b);

  // Shadow spawn times (dedup within 500ms, like the MA).
  const shadowSpawnTimes: number[] = [];
  let lastShadowT = -99999;
  malIntAEvents.forEach((t) => { if (t - lastShadowT > 500) { shadowSpawnTimes.push(t); lastShadowT = t; } });

  // Rage hits (true dome failures) for each phase.
  const skillName = (logData: Json, id: number): string => {
    const s = logData.skillMap && (logData.skillMap["s" + id] || logData.skillMap[id]);
    return (s && s.name) || "";
  };
  const phaseRageHits = (phaseIdx: number): string[] => {
    const list: string[] = [];
    if (!logData.players) return list;
    logData.players.forEach((p: Json) => {
      const pList = p.totalDamageTaken ? p.totalDamageTaken[phaseIdx] : null;
      let hits = 0;
      if (pList) pList.forEach((item: Json) => {
        const sn = skillName(logData, item.id).toLowerCase();
        if (sn.includes("cry of rage")) {
          const dmg = item.totalDamage || item.damage || 0;
          if (dmg >= 20000 || item.blocked > 0 || item.evaded > 0 || dmg === 0) hits += (item.hits || 0);
        }
      });
      if (hits > 0) list.push(p.name + (hits > 1 ? " x" + hits : ""));
    });
    return list;
  };

  // ── Build per-phase empowered breakdowns (faithful MA math) ──
  // Emp.A events are deduped by time (one phase wins) because this dps.report
  // version omits the per-event `phase` field the MA keys on — overlapping
  // windows (Phase 3 / 50%-10% / Enraged Smash share time) would double-count.
  const empPhases: any[] = [];
  const usedEmpA = new Set<number>();
  const usedRage = new Set<number>();
  // Global across phases: spawn→entity map, reached set, the burst→spawn owner
  // map, and the set of already-emitted shadows (so a shadow is never double-
  // counted when its orb-burst lands in a different phase than its spawn).
  const spawnClusters: Record<number, number[]> = {};
  const emittedShadows = new Set<number>();
  // Shadow rows are collected globally and filed into the phase that contains
  // their reach moment afterwards — a shadow's orb burst can be assigned in a
  // different phase than the one it reached in.
  const pendingShadowRows: { rawTime: number; type: string; detail: string; closeName?: string; closeDist?: number; stacks: number }[] = [];
  let globalReachedBuilt = false;
  let globalReached: { idx: number; spawnT: number; sh: Json | null; reachT: number; minDist: number }[] = [];
  empPhaseWindows.forEach((phase) => {
    const start = phase.start, end = phase.end, phaseIdx = phase.phaseIdx;
    const pEmpA: number[] = [];
    empAByTime.forEach((t, idx) => { if (t >= start && t <= end && !usedEmpA.has(idx)) { pEmpA.push(t); usedEmpA.add(idx); } });
    const pShadowSpawns = shadowSpawnTimes.filter((t) => t >= start && t <= end);
    const pSmashCasts = enrSmashCasts.filter((t) => t >= start && t <= end);
    const pRageEvents: { time: number; actor: string }[] = [];
    rageEvents.forEach((ev, idx) => { if (ev.time >= start && ev.time <= end && !usedRage.has(idx)) { pRageEvents.push(ev); usedRage.add(idx); } });

    // matchedRage = rage hits that coincide with an Emp.A. Cry of Rage grants its
    // stack when the dome resolves, a few hundred ms after the hit, so the match
    // needs a bound — without one the nearest-orb search steals from an unrelated
    // shadow cluster (observed: a rage 12s late took one of a shadow's five orbs,
    // which then displayed +4). Genuine matches sit within ~314ms; the steals are
    // seconds away.
    // Each rage hit grants Cerus one stack, so each hit pairs with its own
    // Emp.A. Pairing by "first event within 100ms" collapsed a simultaneous
    // dome (six players hit at once) onto whichever player happened to be
    // listed first — the tab credited one player with all six stacks.
    // The dome resolves a couple of seconds after the hit, so the window has to
    // cover that: measured delays run 0..2177ms, while the nearest-orb steals
    // start at 6406ms. 3000ms separates them.
    const RAGE_MATCH_WINDOW = 3000;
    const rageIndices = new Set<number>();
    const matchedRageMap: Record<number, string> = {};
    pRageEvents.forEach(({ time: rt, actor }) => {
      let closestT = -1, closestDiff = Infinity;
      pEmpA.forEach((t, idx) => {
        if (rageIndices.has(idx)) return;
        const diff = Math.abs(t - rt);
        if (diff < closestDiff) { closestDiff = diff; closestT = idx; }
      });
      if (closestT !== -1 && closestDiff <= RAGE_MATCH_WINDOW) {
        rageIndices.add(closestT);
        matchedRageMap[closestT] = actor;
      }
    });

    let remainingEmpA: number[] = [];
    const timeline: { rawTime: number; type: string; detail: string; stacks: number; closeName?: string; closeDist?: number }[] = [];
    pEmpA.forEach((t, idx) => {
      // Cry of Rage is an autonomous empowered-gain source (+1) — it does NOT consume
      // a stack from remainingEmpA (orbs/shadows/slams stay attributed correctly).
      if (rageIndices.has(idx)) timeline.push({ rawTime: t, type: "Rage Hit", detail: matchedRageMap[idx] || "", stacks: 1 });
      else remainingEmpA.push(t);
    });

    // Slams (Enraged Smash casts consume smashStacksPerSlam Emp.A within 2s).
    let smashCount = 0, smashStacks = 0;
    // Shadow (Malicious Shadow) orb-consumption events. Accumulated across the
    // whole fight: shadowStacks = Emp.A consumed by shadows (malice that reached
    // Cerus via a shadow); shadowCount = reached shadows that gained stacks.
    let shadowStacks = 0, shadowCount = 0;
    pSmashCasts.forEach((castT) => {
      let matched = 0;
      for (let i = 0; i < remainingEmpA.length; i++) {
        const t = remainingEmpA[i];
        if (t >= castT && t <= castT + 2000) {
          timeline.push({ rawTime: t, type: "Slam", detail: "Cast at " + Math.round(castT / 1000) + "s", stacks: 1 });
          remainingEmpA.splice(i, 1); i--; matched++; if (matched >= smashStacksPerSlam) break;
        }
      }
      if (matched > 0) { smashCount++; smashStacks += matched; }
    });

    // Shadows reached (Emp.A cluster of >=4 within 200ms, 2-20s after a shadow spawn,
    // that ended up within 250u of Cerus — needs combatReplayData positions).
    // Two semantically different cases, which the user wants shown distinctly:
    //   • CLOSE SPAWN — the malice was DROPPED near Cerus (spawn position within
    //     250u of the boss). The dropper (MalInt.A actor) is named; this is a
    //     placement mistake by that player. Badge: "Close Spawn: **Player** (Xu)".
    //   • WALK-IN — the malice spawned FAR from Cerus (e.g. 336-365u, by the
    //     door) and the squad FAILED to immobilize/slow/kill it, so it walked
    //     into Cerus and gained stacks. No close-spawn player; the dot simply
    //     marks "Shadow Reached Boss". (Verified against replay: the 5:55 Sheetz
    //     case is a walk-in, NOT a close spawn.)
    // The "Close Spawn" dropper is the squad member paired 1:1 to this shadow by
    // spawn-instant index in the globalReached build (e.closeName) — NOT by
    // position (a shadow spawns at its dropper and walks to Cerus, so "closest
    // to Cerus" matches a different nearby player) and NOT by time-nearest (which
    // would hand all siblings sharing a spawn instant the same single actor).
    const CLOSE_SPAWN_DIST = 250; // u: spawn position within this of Cerus = close spawn
    const closeSpawnPlayer = (e: any): { name: string; dist: number } | null => {
      if (!e || !e.sh || !e.sh.combatReplayData) return null;
      if (e.spawnDist == null || e.spawnDist >= CLOSE_SPAWN_DIST) return null; // walk-in, not a close spawn
      const dist = Math.round(e.spawnDist); // how close to Cerus it was DROPPED
      if (e.closeName) return { name: e.closeName, dist };
      return null;
    };

    // to within 250u of Cerus (its combatReplayData trajectory) AND (b) consumes
    // its orb stack there (an Emp.A burst near that reach moment). If it reached
    // but no orb was consumed near it, it was intercepted/blocked (not a "reached"
    // shadow). The Emp.A burst that a shadow consumes must be assigned to the
    // NEAREST shadow spawn — never to whichever spawn's fixed window happens to
    // overlap it — otherwise an early spawn (e.g. 146s) can "steal" a later
    // spawn's burst (e.g. 161s/Past Gone) and get mis-named. So we first match
    // each spawn to its own replay entity (by start time), compute that entity's
    // reach moment, then greedily assign each Emp.A burst to the nearest reached
    // shadow. This is theft-proof by construction and catches genuinely-reached
    // late shadows (whose orb consumption can land 30-60s after spawn) without
    // letting an early spawn swallow them.
    // 1) Build the GLOBAL "reached Cerus" set ONCE, from EI's own Malicious
    //    Shadow (id 25645) targets — the authoritative source. A shadow "reached"
    //    when its combatReplayData trajectory passes within 250u of Cerus. Each
    //    reached entry carries the matched MalInt.A spawn time (the player who
    //    summoned it) and its closest-approach moment (reachT). This is the
    //    ground-truth candidate pool — every later phase can attach an Emp.A
    //    burst to any of these, regardless of which phase the spawn lived in.
    if (!globalReachedBuilt) {
      globalReachedBuilt = true;
      const malIntA = (logData.mechanics || []).find((m: Json) => m.name === "MalInt.A");
      const malIntTimes = malIntA ? (malIntA.mechanicsData || []).map((e: Json) => e.time) : [];
      // Multiple Malicious Shadows spawn at the SAME MalInt.A instant (e.g. three
      // at 308.7s, each owned by a different player: Keira / Vaalye / Sheetz). We
      // must pair them 1:1 by spawn-instant INDEX — not time-nearest (which would
      // hand every sibling the same single actor) and not position (which picks
      // whoever stood near Cerus). Build: spawnInstant -> [actors in EI order];
      // the i-th shadow spawned at that instant owns the i-th actor.
      const actorsBySpawn: Record<string, string[]> = {};
      (malIntA?.mechanicsData || []).forEach((ev: Json) => {
        const k = String(ev.time);
        if (!actorsBySpawn[k]) actorsBySpawn[k] = [];
        actorsBySpawn[k].push(ev.actor);
      });
      let seenAt: Record<string, number> = {};
      globalReached = (logData.targets || [])
        .filter((t: Json) => MALICE_IDS.has(t.id) && t.combatReplayData && t.combatReplayData.positions && t.combatReplayData.positions[0])
        .map((t: Json, idx: number) => {
          const crd = t.combatReplayData;
          const start = crd.start || 0;
          const pos = crd.positions;
          let minDist = Infinity, minIdx = 0;
          pos.forEach((pt: number[], i: number) => {
            const d = Math.hypot(pt[0] - cerusPos[0], pt[1] - cerusPos[1]);
            if (d < minDist) { minDist = d; minIdx = i; }
          });
          // matched MalInt.A instant = the spawn event nearest (start - 5000ms).
          // NOTE: this instant is NOT unique per shadow (3 shadows can share it)
          // — so we pair by spawn-instant INDEX below, not by the time alone.
          let spawnT = -1, best = Infinity;
          for (const mt of malIntTimes) { const diff = Math.abs(mt - (start - 5000)); if (diff < best) { best = diff; spawnT = mt; } }
          // reachT = the shadow's OWN closest-approach moment (authoritative; the
          // instant it actually reached Cerus), not the spawn time.
          const reachT = start + minIdx * 300;
          // spawnDist = where the malice was DROPPED (positions[0]), distance
          // from Cerus. <250u => a "Close Spawn" (dropper placement mistake);
          // far (336-365u) => a "Walk-in" the squad failed to stop.
          const spawnDist = Math.hypot(pos[0][0] - cerusPos[0], pos[0][1] - cerusPos[1]);
          // Pair this shadow (the i-th spawned at `spawnT`) with the i-th MalInt.A
          // actor at that instant. This is the authoritative dropper.
          const k = String(spawnT);
          const n = seenAt[k] || 0; seenAt[k] = n + 1;
          const actor = (actorsBySpawn[k] && actorsBySpawn[k][n]) ? actorsBySpawn[k][n] : null;
          return { idx, spawnT, start, sh: t, reachT, minDist, spawnDist, closeName: actor };
        })
        .filter((e: any) => e.minDist < 250);
    }
    const reached = globalReached;
    // 2) Each reached shadow carries exactly ONE orb, so each (keyed by its own
    //    target idx) may own at most ONE Emp.A burst. Assign each burst to the
    //    globally-nearest reached shadow by reachT; if that one is taken, the
    //    next-nearest. The burst→shadow attribution defines the *stacks gained*
    //    (malice that actually reached Cerus via a shadow); reached-without-burst
    //    = blocked. Keying by idx keeps the 3 shadows that share one spawn instant
    //    distinct, so all of them can be counted.
    // A shadow's orbs are absorbed as one tight cluster. Cluster by GAP, not by
    // a window anchored on an event: a 5-orb absorption can span a few hundred
    // milliseconds, and an anchored ±200ms window splits it (e.g. 3 orbs at
    // 279960 + 2 at 280204 became a 3-burst and a leftover, so the shadow was
    // reported with fewer than 5 stacks). Measured across the cached logs:
    // intra-cluster gaps top out at 394ms, inter-cluster gaps start at 520ms.
    const BURST_GAP = 400;
    const bursts: { t: number; times: number[] }[] = [];
    {
      let cur: number[] = [];
      const flush = () => {
        if (cur.length >= 4) bursts.push({ t: remainingEmpA[cur[0]], times: cur.map((i) => remainingEmpA[i]) });
        cur = [];
      };
      for (let i = 0; i < remainingEmpA.length; i++) {
        if (cur.length && remainingEmpA[i] - remainingEmpA[cur[cur.length - 1]] > BURST_GAP) flush();
        cur.push(i);
      }
      flush();
    }
    const burstCount: Record<number, number> = {}; // idx -> #bursts
    const CAP = 1;
    bursts.forEach((b) => {
      let bestIdx = -1, bestDiff = Infinity;
      const tryAssign = (allowCapped: boolean) => {
        bestIdx = -1; bestDiff = Infinity;
        reached.forEach((e: any) => {
          const over = (burstCount[e.idx] || 0) >= CAP;
          if (over && !allowCapped) return;
          const diff = Math.abs(e.reachT - b.t);
          if (diff < bestDiff) { bestDiff = diff; bestIdx = e.idx; }
        });
      };
      tryAssign(false);
      if (bestIdx === -1) tryAssign(true); // only if every near shadow is full
      if (bestIdx === -1) return; // no reached shadow near → stays an orb
      (spawnClusters[bestIdx] ||= []).push(...b.times);
      burstCount[bestIdx] = (burstCount[bestIdx] || 0) + 1;
      shadowStacks += b.times.length; // malice that reached Cerus via this shadow
      // Immediately remove these Emp.A from remainingEmpA so they can't later
      // leak as an orb (critical when the burst sits in a phase with no spawns).
      remainingEmpA = remainingEmpA.filter((t) => !b.times.includes(t));
    });
    // 3) Emit ONE Shadow event per reached shadow (keyed by idx) that owns a
    //    burst. This is the "Shadows Reached Cerus" stat (shadows that reached
    //    AND gained stacks = malice that actually reached Cerus via a shadow).
    //    Blocked shadows (reached but no Emp.A) are intentionally NOT counted here.
    reached.forEach((e: any) => {
      const cluster = spawnClusters[e.idx];
      if (!cluster || !cluster.length) return;
      if (emittedShadows.has(e.idx)) return; // already emitted
      emittedShadows.add(e.idx);
      shadowCount++;
      const close = closeSpawnPlayer(e);
      const sMin = Math.floor(e.start / 60000), sSec = Math.floor((e.start % 60000) / 1000);
      // ONE event per shadow, placed at its actual reach moment (reachT), not one
      // per burst-time (the cluster repeats -> inflated dots/counts). stacks =
      // orbs gained via this shadow (cluster length).
      if (close) {
        // CLOSE SPAWN — dropped near Cerus; name the dropper (MalInt.A actor).
        // The player and distance are carried as fields so no markup travels
        // through the timeline and reaches the UI as literal `**`.
        const detail = `${sMin}:${sSec.toString().padStart(2, "0")} ⚠️ Close Spawn`;
        pendingShadowRows.push({ rawTime: e.reachT, type: "ShadowClose", detail, closeName: close.name, closeDist: close.dist, stacks: cluster.length });
      } else {
        // WALK-IN — spawned far, squad failed to stop it; no close-spawn player.
        pendingShadowRows.push({ rawTime: e.reachT, type: "ShadowWalk", detail: "", stacks: cluster.length });
      }
    });

    // Leaked orbs (remaining Emp.A) → Orb events, then group like MA
    // (Slam/Shadow grouped by detail, Orb grouped by second, Rage kept as-is).
    remainingEmpA.forEach((t) => timeline.push({ rawTime: t, type: "Orb", detail: "", stacks: 1 }));
    timeline.sort((a, b) => a.rawTime - b.rawTime);
    const groupedTimeline: { rawTime: number; type: string; detail: string; stacks: number; closeName?: string; closeDist?: number }[] = [];
    const sg: Record<string, any> = {}, og: Record<string, any> = {};
    timeline.forEach((ev) => {
      if (ev.type === "Slam" && ev.detail) {
        // Slams group by cast text. Close spawns stay one row per drop on
        // purpose: merging by player would sum their stacks and misstate the
        // contribution of a single shadow.
        if (!sg[ev.detail]) { sg[ev.detail] = { rawTime: ev.rawTime, type: ev.type, detail: ev.detail, closeName: ev.closeName, closeDist: ev.closeDist, stacks: 1 }; groupedTimeline.push(sg[ev.detail]); }
        else sg[ev.detail].stacks++;
      } else if (ev.type === "Orb") {
        const key = Math.floor(ev.rawTime / 1000).toString();
        if (!og[key]) { og[key] = { rawTime: ev.rawTime, type: "Orb", detail: "", stacks: 1 }; groupedTimeline.push(og[key]); }
        else og[key].stacks++;
      } else {
        groupedTimeline.push({ ...ev });
      }
    });
    groupedTimeline.sort((a, b) => a.rawTime - b.rawTime);

    const orbStacks = remainingEmpA.length; // remaining Emp.A after slam/shadow = orbs eaten
    const empGained = pEmpA.length; // every Emp.A gain is empowered: orbs + shadows + slam + cry of rage
    const rageHitsList = phaseRageHits(phaseIdx);
    // Count the stacks Cry of Rage actually contributed, not every dome that
    // landed — a hit whose Emp.A falls outside the match window must not be
    // counted, or the source split stops footing to empGained.
    const rageHits = rageIndices.size;

    empPhases.push({
      phaseName: phase.phaseName, start, end,
      empGained: Math.max(0, empGained),
      orbsEaten: orbStacks,
      maliceHits: shadowStacks,
      shadowCount,
      smashStacks, smashCount,
      rageHits,
      rageHitsList,
      timeline: groupedTimeline,
    });
  });

  // File each shadow row under the phase its reach moment falls in. The burst
  // that fed it may have been assigned in an earlier phase, so emitting during
  // the loop put rows under a phase their own timestamp did not belong to.
  for (const row of pendingShadowRows) {
    let host = empPhases.find((p) => row.rawTime >= p.start && row.rawTime <= p.end);
    if (!host) {
      // reach moments can sit just outside a phase boundary; use the nearest.
      let bestDiff = Infinity;
      for (const p of empPhases) {
        const diff = Math.min(Math.abs(row.rawTime - p.start), Math.abs(row.rawTime - p.end));
        if (diff < bestDiff) { bestDiff = diff; host = p; }
      }
    }
    if (host) host.timeline.push({ ...row });
  }
  for (const p of empPhases) p.timeline.sort((a: any, b: any) => a.rawTime - b.rawTime);

  // ── Orb collection/leak per player (Gluttony buff 70253 stack gains) ──
  // mainPhases (deduped leaf phases) is defined earlier.
  const orbWindows = mainPhases.map((cp, i) => ({
    name: cp.phaseName, start: cp.start,
    end: i < mainPhases.length - 1 ? mainPhases[i + 1].start : (logData.phases[0] ? logData.phases[0].end : (logData.duration || 0) * 1000),
  }));

  const playerOrbs: Record<string, { account: string; toonName: string; profession: string; phases: Record<string, number>; total: number }> = {};
  let totalOrbs = 0;
  if (logData.players) {
    logData.players.forEach((p: Json) => {
      playerOrbs[p.name] = { account: p.account || "Unknown", toonName: p.name, profession: p.profession, phases: {}, total: 0 };
      orbWindows.forEach((pw) => (playerOrbs[p.name].phases[pw.name] = 0));
      if (p.buffUptimes) {
        const b = p.buffUptimes.find((x: Json) => x.id === GLUTTONY_ID);
        if (b && b.states) {
          for (let s = 1; s < b.states.length; s++) {
            const t = b.states[s][0];
            const stack = b.states[s][1];
            const prev = b.states[s - 1][1];
            if (stack > prev) {
              const diff = stack - prev;
              playerOrbs[p.name].total += diff;
              totalOrbs += diff;
              orbWindows.forEach((pw) => { if (t >= pw.start && t <= pw.end) playerOrbs[p.name].phases[pw.name] += diff; });
            }
          }
        }
      }
    });
  }
  const orbLeaderboard: MechanicTabPlayer[] = Object.values(playerOrbs)
    .filter((p) => p.total > 0)
    .map((p) => ({ name: p.toonName, account: p.account, profession: p.profession, damage: p.total, percent: 0 }))
    .sort((a, b) => b.damage - a.damage);

  // Per-phase leaderboard (players who collected orbs in that phase) + leaked count.
  // Collected per player already lives in playerOrbs[p].phases[phaseName];
  // leaked per phase lives in empPhases[].orbsEaten (remaining Emp.A after rage/slam/shadow).
  const leakedByPhase: Record<string, number> = {};
  empPhases.forEach((ep) => { leakedByPhase[ep.phaseName] = ep.orbsEaten; });
  const orbPhaseLeaders = mainPhases.map((cp) => {
    const leaked = leakedByPhase[cp.phaseName] || 0;
    const collected = Object.values(playerOrbs).reduce((s, p) => s + (p.phases[cp.phaseName] || 0), 0);
    return {
      phaseName: cp.phaseName,
      collected,
      leaked,
      players: Object.values(playerOrbs)
        .filter((p) => (p.phases[cp.phaseName] || 0) > 0)
        .map((p) => ({ name: p.toonName, account: p.account, profession: p.profession, orbs: p.phases[cp.phaseName] }))
        .sort((a, b) => b.orbs - a.orbs),
    };
  });

  // ── Timeline events (faithful MA ordering) ──
  const timelineEvents: TimelinePoint[] = [];
  // orb_blocked from Gluttony gains; orb_leaked from remaining Emp.A (per phase).
  if (logData.players) {
    logData.players.forEach((p: Json) => {
      if (p.buffUptimes) {
        const b = p.buffUptimes.find((x: Json) => x.id === GLUTTONY_ID);
        if (b && b.states) {
          for (let s = 1; s < b.states.length; s++) {
            const t = b.states[s][0];
            const stack = b.states[s][1];
            const prev = b.states[s - 1][1];
            if (stack > prev) timelineEvents.push({ t, orbBlocked: stack - prev, orbLeaked: 0, shadowReached: 0, rageHit: 0, type: 'orb_blocked', actor: p.name });
          }
        }
      }
    });
  }
  empPhases.forEach((ph) => {
    ph.timeline.forEach((ev: any) => {
      if (ev.type === "Orb") timelineEvents.push({ t: ev.rawTime, orbBlocked: 0, orbLeaked: ev.stacks || 1, shadowReached: 0, rageHit: 0, type: 'orb_leaked' });
      else if (ev.type === "ShadowClose") timelineEvents.push({ t: ev.rawTime, orbBlocked: 0, orbLeaked: 0, shadowReached: ev.stacks || 1, rageHit: 0, type: 'shadow_close', detail: ev.detail, closeName: ev.closeName, closeDist: ev.closeDist });
      else if (ev.type === "ShadowWalk") timelineEvents.push({ t: ev.rawTime, orbBlocked: 0, orbLeaked: 0, shadowReached: ev.stacks || 1, rageHit: 0, type: 'shadow_reached' });
      else if (ev.type === "Rage Hit") timelineEvents.push({ t: ev.rawTime, orbBlocked: 0, orbLeaked: 0, shadowReached: 0, rageHit: 1, type: 'rage_hit', actor: ev.detail });
    });
  });
  timelineEvents.sort((a, b) => a.t - b.t);

  // ── Totals for the Statistics cards ──
  const totalOrbsLeaked = timelineEvents.reduce((s, e) => s + e.orbLeaked, 0);
  // Spawned is derived by conservation (Emp.A undercounts collected orbs), so it
  // always reconciles: Spawned = Collected + Leaked. No deleted-orb tracking.
  const totalOrbsSpawned = totalOrbs + totalOrbsLeaked;
  // shadowsReached = distinct Malicious Shadows that reached Cerus AND gained a
  // stack. shadowCount is incremented once per shadow (keyed by its target idx
  // across the whole fight), so summing per-phase shadowCount is the authoritative
  // distinct-shadow count — it is NOT affected by the MA-style grouping that
  // collapses same-detail shadows into one chart line.
  const shadowsReached = empPhases.reduce((s, p) => s + (p.shadowCount || 0), 0);
  const shadowsLeaked = 0; // MA counts reached; leaked = shadows that despawned (omitted for KISS)
  const empoweredGained = empPhases.reduce((s, p) => s + (p.empGained || 0), 0);
  const rageHits = empPhases.reduce((s, p) => s + (p.rageHits || 0), 0);
  const orbEfficiency = totalOrbs + totalOrbsLeaked > 0
    ? Math.round((totalOrbs / (totalOrbs + totalOrbsLeaked)) * 1000) / 10 : 0;

  // ── Phases (Empowered tab) with running total ──
  const phases: MechanicPhase[] = [];
  let running = 0;
  empPhases.forEach((p) => {
    running += p.empGained || 0;
    phases.push({
      phaseName: p.phaseName, start: p.start, end: p.end,
      maliceDamage: 0, orbsEaten: p.orbsEaten, maliceHits: p.maliceHits, shadowCount: p.shadowCount || 0,
      rageHits: p.rageHits, empGained: p.empGained, empEnd: running,
      smashStacks: p.smashStacks || 0, smashCount: p.smashCount || 0,
      rageHitsList: p.rageHitsList || [], timeline: p.timeline || [],
    });
  });
  // attach per-phase malice damage
  phases.forEach((ph) => {
    const ps = phaseStats.find((s) => s.phaseName === ph.phaseName);
    ph.maliceDamage = ps ? ps.totalDamage : 0;
  });

  // ── Squad Mechanics ledger (per-player: orbs, Cry of Rage, Envy Wall) ──
  // Cry of Rage hits (big AoE) — player totalDamageTaken skill "Cry of Rage".
  // Envy Wall boon strips — mechanic EnvGaze.Strip, one event per boon removed.
  // A single wall-touch strips several boons within the same ~1ms window, so we
  // CLUSTER by time (gap < 2000ms = same touch) and count TOUCHES, not boons.
  const stripByPlayer: Record<string, number[]> = {};
  if (logData.mechanics) {
    logData.mechanics.forEach((m: Json) => {
      if (m.name === "EnvGaze.Strip") {
        (m.mechanicsData || []).forEach((e: Json) => {
          (stripByPlayer[e.actor] ||= []).push(e.time);
        });
      }
    });
  }
  // Cry of Rage hits per player — authoritative source is the Emp.CryRage.H /
  // CryRage.H "true dome failure" mechanic, which already carries the actor.
  // This is the SAME source the cohort "Squad Rage Hits" card uses, so the table
  // agrees with the card. The old per-player totalDamageTaken gate (dmg >= 20000)
  // silently drops real hits (e.g. CM Cry of Rage ticks of 11139 dmg) and made the
  // table disagree with the card — so we key off the mechanic event instead and
  // only fall back to damage-taken when that mechanic data is absent.
  const cryRageByActor: Record<string, number> = {};
  if (logData.mechanics) {
    logData.mechanics.forEach((m: Json) => {
      if (m.name === "Emp.CryRage.H" || m.name === "CryRage.H") {
        (m.mechanicsData || []).forEach((e: Json) => {
          if (e.actor) cryRageByActor[e.actor] = (cryRageByActor[e.actor] || 0) + 1;
        });
      }
    });
  }
  const stripTouches = (actor: string): number => {
    const times = (stripByPlayer[actor] || []).slice().sort((a: number, b: number) => a - b);
    let touches = 0, last = -Infinity;
    for (const t of times) { if (t - last > 2000) { touches++; } last = t; }
    return touches;
  };
  const playerNames: string[] = [];
  if (logData.players) logData.players.forEach((p: Json) => { if (p && p.name) playerNames.push(p.name); });
  const squadLedger: SquadLedgerPlayer[] = playerNames.map((nm) => {
    const orbs = playerOrbs[nm] ? playerOrbs[nm].total : 0;
    // Cry of Rage (true dome failure) per player — use the authoritative
    // Emp.CryRage.H mechanic (matches the cohort "Squad Rage Hits" card). Fall
    // back to the per-player damage-taken gate only when that mechanic is absent.
    let cry = cryRageByActor[nm] || 0;
    if (cry === 0 && Object.keys(cryRageByActor).length === 0 && logData.players) {
      const pp = logData.players.find((x: Json) => x.name === nm);
      if (pp && pp.totalDamageTaken) {
        pp.totalDamageTaken.forEach((list: Json[]) => {
          (list || []).forEach((item: Json) => {
            const sn = skillName(logData, item.id).toLowerCase();
            if (sn.includes("cry of rage")) {
              const dmg = item.totalDamage || item.damage || 0;
              if (dmg >= 20000 || item.blocked > 0 || item.evaded > 0 || dmg === 0) cry += (item.hits || 0);
            }
          });
        });
      }
    }
    let dps = 0;
    if (logData.players) {
      const pp = logData.players.find((x: Json) => x.name === nm);
      if (pp) dps = playerAllDps(pp);
    }
    return { name: nm, account: (playerOrbs[nm] && playerOrbs[nm].account) || "", profession: (playerOrbs[nm] && playerOrbs[nm].profession) || "", orbs, cryRage: cry, envyStrip: stripTouches(nm), dps };
  });
  const boonStrippedPlayers = squadLedger.filter((p) => p.envyStrip > 0).length;
  const totalEnvyStrips = squadLedger.reduce((s, p) => s + p.envyStrip, 0);

  return {
    boss: "Cerus",
    isLCM,
    summary: combatSummary(logData),
    orbEfficiency,
    totalOrbs,
    totalOrbsLeaked,
    totalOrbsSpawned,
    shadowsReached,
    shadowsLeaked,
    empoweredGained,
    rageHits,
    bestPull: combatSummary(logData).bestPull,
    timeline: timelineEvents,
    boonStrippedPlayers,
    totalEnvyStrips,
    totalMaliceDamage: overallTotalDamage,
    malicePlayers,
    maliceTargetCount: maliceTargets.length,
    shadowPhases,
    orbLeaderboard,
    orbPhaseLeaders,
    phases,
    squadLedger,
    revealedBreakers: [],
  };
}

// ─── Multi-log aggregation ───────────────────────────────────────────────────
// Cap on how many Cerus logs a single aggregate "Analyze" can sum. Above this we
// still run, but the UI warns that the cohort may be skewed (e.g. 80 logs vs 3).
export const MAX_AGGREGATE_LOGS = 25;

// Merge two already-extracted Cerus reports into one summed cohort report.
// Used by the Mechanics tab: select N logs → render ONE dashboard with numbers
// summed across all of them. Identity/drill-down fields (shadowPhases, phases,
// orbPhaseLeaders) are taken from the first log (they're per-fight shape, not
// summable); the aggregate cards/leaderboards are summed per-player so the
// "Squad Mechanics" and "Orb Leaderboard" tables reflect the cohort.
export function mergeCerusReports(reports: MechanicReport[]): MechanicReport | null {
  const valid = reports.filter((r) => r && r.boss === "Cerus");
  if (valid.length === 0) return null;
  if (valid.length === 1) return valid[0];

  const base = valid[0];
  const isLCM = valid.some((r) => r.isLCM);

  // Sum scalar cards.
  let totalOrbs = 0, totalOrbsLeaked = 0, totalOrbsSpawned = 0;
  let shadowsReached = 0, shadowsLeaked = 0, empoweredGained = 0, rageHits = 0, bestPull = 0;
  let totalMaliceDamage = 0, maliceTargetCount = 0, totalEnvyStrips = 0;
  let boonStrippedPlayers = 0;
  for (const r of valid) {
    totalOrbs += r.totalOrbs;
    totalOrbsLeaked += r.totalOrbsLeaked;
    totalOrbsSpawned += r.totalOrbsSpawned;
    shadowsReached += r.shadowsReached;
    shadowsLeaked += r.shadowsLeaked;
    empoweredGained += r.empoweredGained;
    rageHits += r.rageHits;
    if (r.bestPull > bestPull) bestPull = r.bestPull;
    totalMaliceDamage += r.totalMaliceDamage;
    maliceTargetCount += r.maliceTargetCount;
    totalEnvyStrips += r.totalEnvyStrips;
    boonStrippedPlayers += r.boonStrippedPlayers;
  }
  const orbEfficiency = totalOrbs + totalOrbsLeaked > 0
    ? Math.round((totalOrbs / (totalOrbs + totalOrbsLeaked)) * 1000) / 10
    : 0;

  // Sum per-player squad ledger + orb leaderboard + malice contribution.
  const byKey = (name: string, account: string) => `${account}::${name}`.toLowerCase();
  const squadMap = new Map<string, SquadLedgerPlayer>();
  const orbMap = new Map<string, MechanicTabPlayer>();
  const maliceMap = new Map<string, { name: string; account: string; profession: string; damage: number; percent: number }>();
  for (const r of valid) {
    for (const p of r.squadLedger) {
      const k = byKey(p.name, p.account);
      const cur = squadMap.get(k) || { name: p.name, account: p.account, profession: p.profession, orbs: 0, cryRage: 0, envyStrip: 0, dps: 0 };
      cur.orbs += p.orbs; cur.cryRage += p.cryRage; cur.envyStrip += p.envyStrip; cur.dps += p.dps;
      squadMap.set(k, cur);
    }
    for (const p of r.orbLeaderboard) {
      const k = byKey(p.name, p.account);
      const cur = orbMap.get(k) || { name: p.name, account: p.account, profession: p.profession, damage: 0, percent: 0 };
      cur.damage += p.damage; // field reused for "orbs taken" count in UI
      orbMap.set(k, cur);
    }
    for (const p of r.malicePlayers) {
      const k = byKey(p.name, p.account);
      const cur = maliceMap.get(k) || { name: p.name, account: p.account, profession: p.profession, damage: 0, percent: 0 };
      cur.damage += p.damage;
      maliceMap.set(k, cur);
    }
  }
  const squadLedger = [...squadMap.values()];
  const orbLeaderboard = [...orbMap.values()];
  const malicePlayers = [...maliceMap.values()];
  // Recompute per-player percent shares against the summed totals.
  const squadTotalOrbs = squadLedger.reduce((s, p) => s + p.orbs, 0) || 1;
  for (const p of squadLedger) p.orbs = p.orbs; // already summed
  const orbTotal = orbLeaderboard.reduce((s, p) => s + p.damage, 0) || 1;
  for (const p of orbLeaderboard) p.percent = Math.round((p.damage / orbTotal) * 1000) / 10;
  const maliceTotal = malicePlayers.reduce((s, p) => s + p.damage, 0) || 1;
  for (const p of malicePlayers) p.percent = Math.round((p.damage / maliceTotal) * 1000) / 10;

  // Timeline: aggregate only when all logs are single-log (handled in UI — we
  // leave timeline empty on multi-log so the chart is omitted, not misleading).
  return {
    boss: "Cerus",
    isLCM,
    summary: base.summary,
    orbEfficiency,
    totalOrbs,
    totalOrbsLeaked,
    totalOrbsSpawned,
    shadowsReached,
    shadowsLeaked,
    empoweredGained,
    rageHits,
    bestPull,
    timeline: [], // multi-log: chart omitted (per-fight offsets not summable)
    boonStrippedPlayers,
    totalEnvyStrips,
    totalMaliceDamage,
    malicePlayers,
    maliceTargetCount,
    shadowPhases: base.shadowPhases,   // shape from first log (drill-down)
    orbPhaseLeaders: base.orbPhaseLeaders, // shape from first log
    phases: base.phases,               // shape from first log
    squadLedger,
    orbLeaderboard,                    // summed per-player orb collection
    revealedBreakers: [],
  };
}
