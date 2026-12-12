// Pure builder for the "Log Formatter" output.
//
// Extracted from the feed/folders formatter panel so the formatting rules live
// in one testable place. It is intentionally given the domain helpers it needs
// (through FormatterContext) instead of importing the component, so it can be
// unit-tested with small fixtures and so the component keeps a single source of
// truth for those helpers.
//
// The output format is intentionally unchanged: this is a behaviour-preserving
// extraction, not a redesign.

export interface LogFormatterOptions {
  /** Custom header text; trimmed and emitted as the first lines when non-empty. */
  header: string;
  /** Show Victory / Failed - x% left / Failed metadata on each log. */
  results: boolean;
  /** Append total convergence time per wing/category when > 0. */
  convergenceTime: boolean;
  /** Append boss duration per log (convergences use boss_duration when present). */
  bossTime: boolean;
  /** Append the date part of the log timestamp. */
  dates: boolean;
  /** Append a spec composition to boss headers (from the first log in the group). */
  specs: boolean;
  /** Move the lowest-HP log to a "Best Pull" line at the end of its group. */
  bestPull: boolean;
}

export interface FormatterLog {
  url?: string | null;
  success?: boolean | null;
  boss_name?: string;
  num_players?: number;
  is_convergence?: boolean;
  is_cm?: boolean;
  players?: Array<{ elite_spec?: number; profession?: number }> | null;
  boss_hp_left?: number | null;
  ura_health_regen?: string | null;
  duration?: number | null;
  boss_duration?: number | null;
  timestamp?: string | null;
  vl_rank?: string[] | string | null;
}

export interface FormatterWing {
  name: string;
  bosses: string[];
}

export interface FormatterContext {
  wings: ReadonlyArray<FormatterWing>;
  bossToWing: Record<string, number>;
  clean: (s: string | undefined) => string;
  getEncounterType: (
    bossName: string | undefined,
    numPlayers?: number,
    isConvergence?: boolean
  ) => "raid" | "strike" | "fractal" | "convergence";
  getExpansionNameForWing: (wingIndex: number) => string;
  getDiscordBossName: (bossName: string | undefined, numPlayers?: number) => string;
  getEliteSpecName: (elite: number | undefined, prof: number | undefined) => string;
  vlRankLabel: (
    bossName: string | undefined,
    rankId: string[] | string | null | undefined
  ) => string | null;
  shouldShowHpLeft: (log: FormatterLog) => boolean;
  getNonRaidCategory: (
    bossName: string,
    isConvergence?: boolean,
    isCm?: boolean
  ) => { exp: string; cat: string };
  strikeInstanceFor: (bossName: string | undefined) => string | null;
  strikeBossName: (bossName: string | undefined) => string | null;
  formatDuration: (seconds?: number | null) => string;
  dragonvoidWipePoint: (log: FormatterLog) => { name: string; order: number; key: string } | null;
}

export function buildLogFormatter(
  logs: FormatterLog[],
  options: LogFormatterOptions,
  ctx: FormatterContext
): string {
  if (logs.length === 0) {
    return "No logs selected. Check some logs in the feed to begin!";
  }
  const selected = logs;
  const lines: string[] = [];
  if (options.header.trim()) {
    lines.push(options.header.trim());
    lines.push("");
  }

  let lastExpansion = "";

  // Group raid logs by wing, preserve wing + boss order
  const raidSelected = selected.filter(l => ctx.getEncounterType(l.boss_name, l.num_players, l.is_convergence) === "raid");
  const nonRaidSelected = selected.filter(l => ctx.getEncounterType(l.boss_name, l.num_players, l.is_convergence) !== "raid");

  // (Dragonvoid logs are intercepted below into the wipe-tally block)
  const dragonvoidSelected = nonRaidSelected.filter((l) => ctx.dragonvoidWipePoint(l) !== null);
  const otherNonRaidSelected = nonRaidSelected.filter((l) => ctx.dragonvoidWipePoint(l) === null);

  const wingMap = new Map<number, Map<string, FormatterLog[]>>();
  for (const log of raidSelected) {
    const c = ctx.clean(log.boss_name);
    const wingIdx = ctx.bossToWing[c] ?? -1;
    if (!wingMap.has(wingIdx)) wingMap.set(wingIdx, new Map());
    const bm = wingMap.get(wingIdx)!;
    if (!bm.has(c)) bm.set(c, []);
    bm.get(c)!.push(log);
  }

  for (let wi = 0; wi < ctx.wings.length; wi++) {
    if (!wingMap.has(wi)) continue;
    const bossMap = wingMap.get(wi)!;
    
    const expName = ctx.getExpansionNameForWing(wi);
    if (expName && expName !== lastExpansion) {
      if (lines.length > 0) lines.push("");
      lines.push(`# **${expName}**`);
      lines.push("");
      lastExpansion = expName;
    }
    
    const formattedWing = ctx.wings[wi].name.replace("·", "-");
    lines.push(`**Raid ${formattedWing}**`);
    lines.push("");

    for (const bossKey of ctx.wings[wi].bosses) {
      if (!bossMap.has(bossKey)) continue;
      const bosslogs = [...bossMap.get(bossKey)!].sort((a, b) => {
        const aSuccess = a.success === true;
        const bSuccess = b.success === true;
        if (aSuccess && !bSuccess) return 1;
        if (!aSuccess && bSuccess) return -1;
        return 0;
      });
      
      let bossHeader = `__**${ctx.getDiscordBossName(bosslogs[0].boss_name, bosslogs[0].num_players)}**__`;
      
      // Add Specs list or count if selected
      if (options.specs && bosslogs[0].players) {
        const specCount: { [key: string]: number } = {};
        for (const p of bosslogs[0].players) {
          const specName = ctx.getEliteSpecName(p.elite_spec, p.profession);
          specCount[specName] = (specCount[specName] || 0) + 1;
        }
        const specStr = Object.entries(specCount)
          .map(([sName, count]) => `${count}x ${sName}`)
          .join(", ");
        if (specStr) bossHeader += ` (${specStr})`;
      }
      
      lines.push(bossHeader);
      // Determine the best-pull (lowest HP left) log up front so it can be moved
      // to the end instead of duplicated when the toggle is on.
      let best: { hp: number; url: string } | null = null;
      if (options.bestPull) {
        // For Ura logs with AHR (health regeneration), prefer AHR logs for Best Pull
        const isUra = bosslogs.some(l => {
          const n = (l.boss_name ?? "").toLowerCase();
          return n.includes("ura") && (n.includes("steamshrieker") || n === "ura" || n.includes("godscream"));
        });
        const ahrLogs = isUra ? bosslogs.filter(l => l.ura_health_regen === "AHR") : [];
        const candidates = ahrLogs.length > 0 ? ahrLogs : bosslogs;
        for (const l of candidates) {
          if (l.url && typeof l.boss_hp_left === "number" && (best === null || l.boss_hp_left < best.hp)) {
            best = { hp: l.boss_hp_left, url: l.url };
          }
        }
      }
      for (const l of bosslogs) {
        // Skip the best-pull log here; it's surfaced once at the end.
        if (best && l.url === best.url) continue;
        if (l.url) {
          const vl = ctx.vlRankLabel(l.boss_name, l.vl_rank);
          let logLine = `> `;
          if (vl) logLine += `**${vl}** — `;
          if (l.success === true) {
            logLine += `**Kill Log** → ${l.url}`;
          } else {
            logLine += `${l.url}`;
          }
          
          const metaParts: string[] = [];
          if (options.results) {
            if (l.success === true) {
              metaParts.push("Victory");
            } else if (l.boss_hp_left !== undefined && l.boss_hp_left !== null && ctx.shouldShowHpLeft(l)) {
              metaParts.push(`Failed - ${l.boss_hp_left.toFixed(2)}% left${l.ura_health_regen === "AHR" ? " AHR" : ""}`);
            } else {
              metaParts.push("Failed");
            }
          }
          if (options.bossTime && l.duration) {
            // Non-convergence logs: duration is the boss/encounter time.
            // Convergences: only show boss time when boss_duration was actually fetched
            // (from EI). If unavailable, omit it rather than falling back to the total
            // convergence time, which would duplicate "Total Convergence Time".
            if (l.is_convergence) {
              if (l.boss_duration != null) metaParts.push(ctx.formatDuration(l.boss_duration));
            } else {
              metaParts.push(ctx.formatDuration(l.duration));
            }
          }
          if (options.dates && l.timestamp) {
            metaParts.push(l.timestamp.split(" ")[0]);
          }
          
          if (metaParts.length > 0) {
            logLine += ` *(${metaParts.join(" | ")})*`;
          }
          lines.push(logLine);
        }
      }
      if (best) {
        const bestLog = bosslogs.find((l) => l.url === best!.url);
        const vl = ctx.vlRankLabel(bestLog?.boss_name, bestLog?.vl_rank);
        let bestLine = `> **Best Pull →** `;
        if (vl) bestLine += `**${vl}** — `;
        bestLine += best.url;
        const metaParts: string[] = [];
        if (options.results) {
          if (bestLog?.success === true) {
            metaParts.push("Victory");
          } else if (bestLog?.boss_hp_left !== undefined && bestLog?.boss_hp_left !== null) {
            metaParts.push(`Failed - ${bestLog.boss_hp_left.toFixed(2)}% left${bestLog.ura_health_regen === "AHR" ? " AHR" : ""}`);
          } else {
            metaParts.push("Failed");
          }
        }
        if (options.bossTime && bestLog?.duration) {
          if (bestLog.is_convergence) {
            if (bestLog.boss_duration != null) metaParts.push(ctx.formatDuration(bestLog.boss_duration));
          } else {
            metaParts.push(ctx.formatDuration(bestLog.duration));
          }
        }
        if (options.dates && bestLog?.timestamp) {
          metaParts.push(bestLog.timestamp.split(" ")[0]);
        }
        if (metaParts.length > 0) {
          bestLine += ` *(${metaParts.join(" | ")})*`;
        }
        lines.push(bestLine);
      }
    }
    const wingAllLogs = [...bossMap.values()].flat();
    const wingConvTotal = wingAllLogs.filter(l => l.is_convergence).reduce((s, l) => s + (l.duration ?? 0), 0);
    if (options.convergenceTime && wingConvTotal > 0) {
      lines.push(`> **Total Convergence Time:** ${ctx.formatDuration(wingConvTotal)}`);
    }
    lines.push("");
  }

  if (otherNonRaidSelected.length > 0) {
    const nonRaidMap = new Map<string, Map<string, Map<string, FormatterLog[]>>>();
    for (const log of otherNonRaidSelected) {
      const { exp, cat } = ctx.getNonRaidCategory(log.boss_name ?? "", log.is_convergence, log.is_cm);
      if (!nonRaidMap.has(exp)) nonRaidMap.set(exp, new Map());
      const catMap = nonRaidMap.get(exp)!;
      if (!catMap.has(cat)) catMap.set(cat, new Map());
      const bossMap = catMap.get(cat)!;
      const bKey = log.boss_name ?? "Unknown";
      if (!bossMap.has(bKey)) bossMap.set(bKey, []);
      bossMap.get(bKey)!.push(log);
    }
    
    for (const [exp, catMap] of nonRaidMap) {
      if (exp !== lastExpansion) {
        if (lines.length > 0) lines.push("");
        lines.push(`# **${exp}**`);
        lines.push("");
        lastExpansion = exp;
      }
      for (const [cat, bossMap] of catMap) {
        if (cat !== exp) {
          lines.push(`**${cat}**`);
          lines.push("");
        }
        for (const [bossName, logs] of bossMap) {
          const si = ctx.strikeInstanceFor(bossName);
          const bossKey = (bossName ?? "").toLowerCase().replace(/[^a-z0-9]/g, "");
          const regBoss = si ? (ctx.strikeBossName(bossName) ?? null) : null;
          let bossHeader = `__**${regBoss ?? ctx.getDiscordBossName(bossName, logs[0].num_players)}**__`;
          if (options.specs && logs[0].players) {
            const specCount: { [key: string]: number } = {};
            for (const p of logs[0].players) {
              const specName = ctx.getEliteSpecName(p.elite_spec, p.profession);
              specCount[specName] = (specCount[specName] || 0) + 1;
            }
            const specStr = Object.entries(specCount)
              .map(([sName, count]) => `${count}x ${sName}`)
              .join(", ");
            if (specStr) bossHeader += ` (${specStr})`;
          }
          // Strikes: prepend the instance (strike) name so the header is 3-tier:
          // Expansion (#, emitted by the exp loop) / Instance / Boss.
          if (si) lines.push(`**${si}**`);
          lines.push(bossHeader);
          const sortedLogs = [...logs].sort((a, b) => {
            const aSuccess = a.success === true;
            const bSuccess = b.success === true;
            if (aSuccess && !bSuccess) return 1;
            if (!aSuccess && bSuccess) return -1;
            return 0;
          });
          // Determine the best-pull (lowest HP left) log up front so it can be moved
          // to the end instead of duplicated when the toggle is on.
          let best: { hp: number; url: string } | null = null;
          if (options.bestPull) {
            // For Ura logs with AHR (health regeneration), prefer AHR logs for Best Pull
            const isUra = sortedLogs.some(l => {
              const n = (l.boss_name ?? "").toLowerCase();
              return n.includes("ura") && (n.includes("steamshrieker") || n === "ura" || n.includes("godscream"));
            });
            const ahrLogs = isUra ? sortedLogs.filter(l => l.ura_health_regen === "AHR") : [];
            const candidates = ahrLogs.length > 0 ? ahrLogs : sortedLogs;
            for (const l of candidates) {
              if (l.url && typeof l.boss_hp_left === "number" && (best === null || l.boss_hp_left < best.hp)) {
                best = { hp: l.boss_hp_left, url: l.url };
              }
            }
          }
          for (const l of sortedLogs) {
            // Skip the best-pull log here; it's surfaced once at the end.
            if (best && l.url === best.url) continue;
            if (l.url) {
              const vl = ctx.vlRankLabel(l.boss_name, l.vl_rank);
              let logLine = `> `;
              if (vl) logLine += `**${vl}** — `;
              if (l.success === true) {
                logLine += `**Kill Log** → ${l.url}`;
              } else {
                logLine += `${l.url}`;
              }
              
              const metaParts: string[] = [];
              if (options.results) {
                if (l.success === true) {
                  metaParts.push("Victory");
                } else if (l.boss_hp_left !== undefined && l.boss_hp_left !== null && ctx.shouldShowHpLeft(l)) {
                  metaParts.push(`Failed - ${l.boss_hp_left.toFixed(2)}% left${l.ura_health_regen === "AHR" ? " AHR" : ""}`);
                } else {
                  metaParts.push("Failed");
                }
              }
              if (options.bossTime && l.duration) {
                // Non-convergence logs: duration is the boss/encounter time.
                // Convergences: only show boss time when boss_duration was actually fetched
                // (from EI). If unavailable, omit it rather than falling back to the total
                // convergence time, which would duplicate "Total Convergence Time".
                if (l.is_convergence) {
                  if (l.boss_duration != null) metaParts.push(ctx.formatDuration(l.boss_duration));
                } else {
                  metaParts.push(ctx.formatDuration(l.duration));
                }
              }
              if (options.dates && l.timestamp) {
                metaParts.push(l.timestamp.split(" ")[0]);
              }
              
              if (metaParts.length > 0) {
                logLine += ` *(${metaParts.join(" | ")})*`;
              }
              lines.push(logLine);
            }
          }
          if (best) {
            const bestLog = sortedLogs.find((l) => l.url === best!.url);
            const vl = ctx.vlRankLabel(bestLog?.boss_name, bestLog?.vl_rank);
            let bestLine = `> **Best Pull** → `;
            if (vl) bestLine += `**${vl}** — `;
            bestLine += best.url;
            const metaParts: string[] = [];
            if (options.results) {
              if (bestLog?.success === true) {
                metaParts.push("Victory");
              } else if (bestLog?.boss_hp_left !== undefined && bestLog?.boss_hp_left !== null && ctx.shouldShowHpLeft(bestLog)) {
                metaParts.push(`Failed - ${bestLog.boss_hp_left.toFixed(2)}% left${bestLog.ura_health_regen === "AHR" ? " AHR" : ""}`);
              } else {
                metaParts.push("Failed");
              }
            }
            if (options.bossTime && bestLog?.duration) {
              if (bestLog.is_convergence) {
                if (bestLog.boss_duration != null) metaParts.push(ctx.formatDuration(bestLog.boss_duration));
              } else {
                metaParts.push(ctx.formatDuration(bestLog.duration));
              }
            }
            if (options.dates && bestLog?.timestamp) {
              metaParts.push(bestLog.timestamp.split(" ")[0]);
            }
            if (metaParts.length > 0) {
              bestLine += ` *(${metaParts.join(" | ")})*`;
            }
            lines.push(bestLine);
          }
        }
        lines.push("");
        const catAllLogs = [...bossMap.values()].flat();
        const catConvTotal = catAllLogs.filter(l => l.is_convergence).reduce((s, l) => s + (l.duration ?? 0), 0);
        if (options.convergenceTime && catConvTotal > 0) {
          lines.push(`> **Total Convergence Time:** ${ctx.formatDuration(catConvTotal)}`);
        }
      }
    }
  }

  // ── Harvest Temple (The Dragonvoid) wipe-tally ──────────────────────
  // Group every selected Dragonvoid attempt by the phase where it ended, then
  // emit `**{phase}** ({count})` followed by one bullet per log URL, ordered
  // by fight progression (kills sort last under Soo-Won ✅).
  if (dragonvoidSelected.length > 0) {
    if (lines.length > 0) lines.push("");
    lines.push(`# **End of Dragons Strikes**`);
    lines.push("");
    lines.push("**Harvest Temple**");
    lines.push("__**The Dragonvoid**__");
    lines.push("");

    const byWipe = new Map<string, { label: string; order: number; logs: FormatterLog[] }>();
    for (const log of dragonvoidSelected) {
      const wp = ctx.dragonvoidWipePoint(log)!;
      const key = wp.key;
      if (!byWipe.has(key)) byWipe.set(key, { label: wp.name, order: wp.order, logs: [] });
      byWipe.get(key)!.logs.push(log);
    }

    const groups = [...byWipe.values()].sort((a, b) => b.order - a.order);
    for (const g of groups) {
      const count = g.logs.length;
      const label = g.order >= 9999 ? `${g.label} ✅` : g.label;
      lines.push(`**${label}** (${count})`);
      for (const l of g.logs) {
        if (l.url) lines.push(`- ${l.url}`);
      }
      lines.push("");
    }
  }

  return lines.join("\n").trim();
}
