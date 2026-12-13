// Provider icon helpers for the Boon Uptime tab.
// A provider is measured by outgoing generation for the group, not uptime,
// not incoming attribution, and not volume.

export interface ProviderBoon {
  id: number;
  generation: number;
}

export interface ProviderPlayer {
  name: string;
  account: string;
  profession: string;
  group: number;
  dps: number;
  groupBoons: ProviderBoon[];
}

export interface ProviderIcon {
  id: number;
  icon: string;
  label: string;
  generation: number;
}

export interface SupportBoonSource {
  id: number;
  generation: number;
}

export interface SupportPlayerSource {
  name: string;
  account: string;
  profession: string;
  group: number;
  groupBoons: SupportBoonSource[];
}

export interface PlayerDpsSource {
  name: string;
  account: string;
  profession: string;
  group: number;
  dps: number;
}

export const QUICKNESS_ID = 1187;
export const ALACRITY_ID = 30328;
export const PROVIDER_GENERATION_MIN = 20;
export const HEALER_DPS_RATIO_MAX = 0.75;

const HEALER_SPECS = new Set([
  "firebrand",
  "luminary",
  "willbender",
  "herald",
  "renegade",
  "vindicator",
  "conduit",
  "berserker",
  "bladesworn",
  "paragon",
  "scrapper",
  "mechanist",
  "amalgam",
  "druid",
  "untamed",
  "specter",
  "tempest",
  "catalyst",
  "evoker",
  "chronomancer",
  "mirage",
  "troubadour",
  "scourge",
  "harbinger",
  "ritualist",
].map((name) => name.toLowerCase()));

const QUICKNESS_ICON = "/boons/quickness.png";
const ALACRITY_ICON = "/boons/alacrity.png";
const QUICK_HEAL_ICON = "/boons/quickheal.png";
const ALAC_HEAL_ICON = "/boons/alacheal.png";

function num(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

function normalize(value: string): string {
  return value.trim().toLowerCase().replace(/\s+/g, " ");
}

export function providerKey(p: {
  account: string;
  name: string;
  profession: string;
  group: number;
}): string {
  return p.account || `${p.name}\u0000${p.profession}\u0000${p.group}`;
}

export function medianDps(players: ProviderPlayer[]): number {
  if (players.length === 0) return 0;
  const values = players.map((p) => num(p.dps)).sort((a, b) => a - b);
  const mid = Math.floor(values.length / 2);
  return values.length % 2 === 1
    ? values[mid]
    : (values[mid - 1] + values[mid]) / 2;
}

export function mergeProviderSources(
  players: PlayerDpsSource[],
  support: SupportPlayerSource[],
): ProviderPlayer[] {
  const supportByKey = new Map<string, SupportPlayerSource>();
  for (const s of support) {
    const key = providerKey(s);
    if (!supportByKey.has(key)) supportByKey.set(key, s);
  }

  return players.map((p) => {
    const s = supportByKey.get(providerKey(p));
    return {
      name: p.name,
      account: p.account,
      profession: p.profession,
      group: p.group,
      dps: num(p.dps),
      groupBoons: (s?.groupBoons ?? []).map((b) => ({
        id: num(b.id),
        generation: num(b.generation),
      })),
    };
  });
}

export function providerIconsForPlayer(
  player: ProviderPlayer,
  squad?: ProviderPlayer[],
): ProviderIcon[] {
  // The UI passes the full squad; a missing squad skips the DPS gate (test/default).
  const median = squad ? medianDps(squad) : Number.POSITIVE_INFINITY;
  // Healer specs below the squad's 75% DPS median get the heal icon; at or
  // above it they are playing damage and get the DPS icon.
  const isHealer =
    HEALER_SPECS.has(normalize(player.profession)) &&
    median > 0 &&
    num(player.dps) < median * HEALER_DPS_RATIO_MAX;

  const icons: ProviderIcon[] = [];
  const add = (
    id: number,
    label: string,
    dpsIcon: string,
    healIcon: string,
  ) => {
    const boon = player.groupBoons.find((b) => num(b.id) === id);
    const generation = num(boon?.generation);
    if (generation < PROVIDER_GENERATION_MIN) return;
    icons.push({ id, icon: isHealer ? healIcon : dpsIcon, label, generation });
  };

  add(QUICKNESS_ID, "Quickness", QUICKNESS_ICON, QUICK_HEAL_ICON);
  add(ALACRITY_ID, "Alacrity", ALACRITY_ICON, ALAC_HEAL_ICON);
  return icons;
}
