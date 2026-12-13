// Provider icon helpers for the Boon Uptime tab.
// A provider is measured by outgoing generation for the group, not uptime,
// not incoming attribution, and not volume. Every provider gets the regular
// DPS Quickness/Alacrity icon; there is no healer distinction.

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

const QUICKNESS_ICON = "/boons/quickness.png";
const ALACRITY_ICON = "/boons/alacrity.png";

function num(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) ? value : 0;
}

export function providerKey(p: {
  account: string;
  name: string;
  profession: string;
  group: number;
}): string {
  return p.account || `${p.name}\u0000${p.profession}\u0000${p.group}`;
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
): ProviderIcon[] {
  const icons: ProviderIcon[] = [];
  const add = (id: number, label: string, icon: string) => {
    const boon = player.groupBoons.find((b) => num(b.id) === id);
    const generation = num(boon?.generation);
    if (generation < PROVIDER_GENERATION_MIN) return;
    icons.push({ id, icon, label, generation });
  };

  add(QUICKNESS_ID, "Quickness", QUICKNESS_ICON);
  add(ALACRITY_ID, "Alacrity", ALACRITY_ICON);
  return icons;
}
