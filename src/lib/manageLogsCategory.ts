// Portal Protocol - Log Uploader & Log Manager Suite
// Copyright (C) 2026 Mestiak
// Licensed under MIT License

// Pure helpers for the Category tab of Manage Logs. The tree itself is built
// in +page.svelte because it reuses the app's encounter classifiers; this
// module owns the node shape, flattening, labels, and icon paths so the
// CategoryTree component stays small and the data logic is testable.

export interface CategoryLog {
  file_path: string;
  file_name: string;
  timestamp: string;
  status: string;
  boss_name?: string;
  duration?: number;
  is_cm?: boolean;
  is_lcm?: boolean;
  is_convergence?: boolean;
  is_story?: boolean;
  is_wvw?: boolean;
}

export type CategoryNodeKind = "section" | "expansion" | "encounter" | "boss";

export interface CategoryNode {
  key: string;
  name: string;
  kind: CategoryNodeKind;
  order: number;
  section?: string;
  expansion?: string;
  icon?: string;
  count: number;
  directCount: number;
  children: CategoryNode[];
  logs?: CategoryLog[];
}

export interface FlatCategoryRow {
  node: CategoryNode;
  depth: number;
}

export function normalizeManageLogPath(path: string): string {
  return path.trim().replace(/\\/g, "/").toLowerCase();
}

export function iconForExpansion(expansion: string): string {
  const key = expansion.trim().toLowerCase();
  if (key.includes("heart of thorns")) return "/raids_strikes_icons/heart_of_thorns.png";
  if (key.includes("path of fire")) return "/raids_strikes_icons/path_of_fire.png";
  if (key.includes("icebrood")) return "/raids_strikes_icons/icebrood_saga.png";
  if (key.includes("end of dragons")) return "/raids_strikes_icons/end_of_dragons.png";
  if (key.includes("secrets of the obscure")) return "/raids_strikes_icons/secrets_of_the_obscure.png";
  if (key.includes("visions of eternity")) return "/raids_strikes_icons/visions_of_eternity.png";
  if (key.includes("janthir")) return "/raids_strikes_icons/janthir_wilds.png";
  if (key.includes("wintersday")) return "/raids_strikes_icons/wintersday.png";
  if (key.includes("special forces")) return "/raids_strikes_icons/strike_mission.png";
  if (key.includes("world vs world")) return "/raids_strikes_icons/wvw.png";
  if (key.includes("personal story")) return "/raids_strikes_icons/core_game.png";
  if (key.includes("converg")) return "/raids_strikes_icons/raid_icon.png";
  if (key.includes("fractal")) return "/raids_strikes_icons/fractals.png";
  return "/raids_strikes_icons/raid_icon.png";
}

export function iconForSection(section: string): string {
  const key = section.trim().toLowerCase();
  if (key === "fractals") return "/raids_strikes_icons/fractals.png";
  if (key === "world vs world") return "/raids_strikes_icons/wvw.png";
  if (key === "wintersday") return "/raids_strikes_icons/wintersday.png";
  if (key === "strikes" || key.includes("special forces")) {
    return "/raids_strikes_icons/strike_mission.png";
  }
  if (key === "personal story") return "/raids_strikes_icons/core_game.png";
  return "/raids_strikes_icons/raid_icon.png";
}

export function logModeLabel(log: CategoryLog): string {
  if (log.is_lcm) return "LCM";
  if (log.is_convergence) return "Convergence";
  if (log.is_wvw) return "WvW";
  if (log.is_story) return "Story";
  if (log.is_cm) return "CM";
  return "Normal";
}

export function formatLogDuration(seconds?: number): string {
  if (!seconds || seconds <= 0) return "—";
  const total = Math.round(seconds);
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const secs = total % 60;
  if (hours > 0) {
    return `${hours}:${String(minutes).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
  }
  return `${minutes}:${String(secs).padStart(2, "0")}`;
}

export function flattenCategoryTree(
  tree: CategoryNode[],
  expanded: Record<string, boolean>,
): FlatCategoryRow[] {
  const rows: FlatCategoryRow[] = [];
  const walk = (nodes: CategoryNode[], depth: number) => {
    for (const node of nodes) {
      rows.push({ node, depth });
      if (node.children.length > 0 && expanded[node.key]) {
        walk(node.children, depth + 1);
      }
    }
  };
  walk(tree, 0);
  return rows;
}