// Portal Protocol - Log Uploader & Log Manager Suite
// Copyright (C) 2026 Mestiak
// Licensed under MIT License

/** Boon columns shown in the Stats modal. Shared by the modal and the prewarm builder. */
export const ALL_BOONS: { id: number; key: string; label: string; icon: string; default: boolean; stacks?: boolean }[] = [
  { id: 1187,  key: "quickness",   label: "Quickness",   icon: "/boons/quickness.png",   default: true },
  { id: 30328, key: "alacrity",    label: "Alacrity",    icon: "/boons/alacrity.png",    default: true },
  { id: 717,   key: "protection",  label: "Protection",  icon: "/boons/protection.png",  default: true },
  { id: 740,   key: "might",       label: "Might",       icon: "/boons/might.png",       default: true, stacks: true },
  { id: 718,   key: "regeneration",label: "Regen",       icon: "/boons/regeneration.png",default: true },
  { id: 725,   key: "fury",        label: "Fury",        icon: "/boons/fury.png",        default: true },
  { id: 726,   key: "vigor",       label: "Vigor",       icon: "/boons/vigor.png",       default: true },
  { id: 719,   key: "swiftness",   label: "Swiftness",   icon: "/boons/swiftness.png",   default: false },
  { id: 743,   key: "aegis",       label: "Aegis",       icon: "/boons/aegis.png",       default: false },
  { id: 1122,  key: "stability",   label: "Stability",   icon: "/boons/stability.png",   default: false },
  { id: 26980, key: "resistance",  label: "Resistance",  icon: "/boons/resistance.png",  default: false },
  { id: 873,   key: "resolution",  label: "Resolution",  icon: "/boons/resolution.png",  default: false },
];

/** Boon metadata for the per-phase extractor (EI buff ids + stacking flags). */
export const PHASE_BOON_META = ALL_BOONS.map((b) => ({ id: b.id, name: b.label, stacks: b.stacks }));