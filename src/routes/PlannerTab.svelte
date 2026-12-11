<!-- Squad Planner — SQLite-backed roster planning with roles and notes. -->
<script lang="ts">
  import { onMount } from "svelte";
  import { fly } from "svelte/transition";
  import { invoke } from "@tauri-apps/api/core";
  import { PROFESSIONS, PROFESSION_GROUPS } from "../lib/professionData";
  import { ENCOUNTERS, WING_BANNER_ITEMS, BOSS_BANNER_ITEMS, wingBannerKeyForLabel, bannerImageUrl } from "../lib/encounterData";
  import { notesToEditorHtml, notesToPlainText, notesPreview, sanitizeNotesHtml } from "../lib/notes";
  import NotesEditor from "./NotesEditor.svelte";
  import {
    type SquadPlan,
    type SquadSlot,
    type SquadRole,
    newFolder,
    newRoster,
    newSubgroup,
    isFolderPlan,
    resolveWingLabel,
    visibleRoles,
    ROLE_LABELS,
    planWarnings,
    countRosters,
    slotIcon,
    slotSpecName,
    slotRoleItems,
  } from "../lib/squadPlanner";

  let { prefersReducedMotion = false }: { prefersReducedMotion?: boolean } = $props();

  let plans = $state<SquadPlan[]>([]);
  let folderId = $state<string | null>(null);
  let compPlan = $state<SquadPlan | null>(null);
  let compParentId = $state<string | null>(null);
  let planDirty = $state(false);
  let notesDirty = $state(false);
  let compDirty = $derived(planDirty || notesDirty);
  let notesHtml = $state("");
  let notesBaselineHtml = $state("");
  let notesModalPlan = $state<SquadPlan | null>(null);
  let folderDraft = $state<{ name: string; selection: string } | null>(null);
  let selectedSlotId = $state<string | null>(null);
  let saving = $state(false);
  let error = $state("");
  let notesCopied = $state(false);
  let saveChain = Promise.resolve();

  function findPlan(list: SquadPlan[], id: string): SquadPlan | null {
    for (const p of list) {
      if (p.id === id) return p;
      const found = findPlan(p.children ?? [], id);
      if (found) return found;
    }
    return null;
  }

  let folder = $derived(folderId ? findPlan(plans, folderId) : null);
  let current = $derived(folder ? (folder.children ?? []) : plans);
  let effectiveWing = $derived(compPlan?.encounterTag ? resolveWingLabel(compPlan.encounterTag) : undefined);
  let roles = $derived(visibleRoles(effectiveWing));
  let selectedSlot = $derived.by(() => {
    if (!compPlan || !selectedSlotId) return null;
    for (const group of compPlan.subgroups) {
      const slot = group.slots.find((s) => s.id === selectedSlotId);
      if (slot) return slot;
    }
    return null;
  });

  onMount(() => {
    void load();
  });

  async function load() {
    try {
      plans = await invoke<SquadPlan[]>("list_squad_plans");
      if (folderId && !findPlan(plans, folderId)) folderId = null;
    } catch (e) {
      error = String(e);
    }
  }

  function enqueue(op: () => Promise<void>) {
    saveChain = saveChain
      .then(op)
      .catch((e) => { error = String(e); });
  }

  async function commit(plan: SquadPlan, parentId: string | null) {
    saving = true;
    try {
      await invoke("save_squad_plan", { plan, parentId });
      await load();
    } finally {
      saving = false;
    }
  }

  function openComp(plan: SquadPlan) {
    compPlan = JSON.parse(JSON.stringify(plan)) as SquadPlan;
    compParentId = folderId;
    planDirty = false;
    notesDirty = false;
    notesBaselineHtml = notesToEditorHtml(compPlan.notes ?? "");
    notesHtml = notesBaselineHtml;
    selectedSlotId = compPlan.subgroups[0]?.slots[0]?.id ?? null;
    error = "";
  }

  function newComp() {
    compPlan = newRoster("New Composition");
    compParentId = folderId;
    planDirty = false;
    notesDirty = false;
    notesBaselineHtml = "<p></p>";
    notesHtml = "<p></p>";
    selectedSlotId = compPlan.subgroups[0]?.slots[0]?.id ?? null;
    error = "";
  }

  function createFolder() {
    folderDraft = { name: "New Folder", selection: ENCOUNTERS[0]?.label ?? "" };
    error = "";
  }

  function bannerForSelection(selection: string): string | undefined {
    const wing = ENCOUNTERS.find((g) => g.label === selection);
    if (wing) return wingBannerKeyForLabel(wing.label);
    const bossGroup = ENCOUNTERS.find((g) => g.bosses.some((b) => b.name === selection));
    if (!bossGroup) return undefined;
    const bossBanner = BOSS_BANNER_ITEMS.find((b) => b.label === selection)?.key;
    return bossBanner ?? wingBannerKeyForLabel(bossGroup.label);
  }

  async function saveFolderDraft() {
    if (!folderDraft) return;
    const name = folderDraft.name.trim();
    if (!name) {
      error = "Give the folder a name first.";
      return;
    }
    const plan = newFolder(name);
    plan.encounterTag = folderDraft.selection;
    plan.banner = bannerForSelection(folderDraft.selection);
    folderDraft = null;
    enqueue(() => commit(plan, null));
  }

  function createRoster() {
    newComp();
  }

  function openPlan(plan: SquadPlan) {
    if (isFolderPlan(plan)) {
      folderId = plan.id;
    } else {
      openComp(plan);
    }
  }

  function closeComp() {
    if (compDirty && !window.confirm("Discard unsaved changes?")) return;
    compPlan = null;
    compParentId = null;
    selectedSlotId = null;
    planDirty = false;
    notesDirty = false;
    notesHtml = "";
    notesBaselineHtml = "";
  }

  async function saveComp() {
    if (!compPlan) return;
    const name = compPlan.name.trim();
    if (!name) {
      error = "Give the composition a name first.";
      return;
    }
    const plan = { ...compPlan, name, updatedAt: Date.now(), notes: notesHtml };
    compPlan = plan;
    error = "";
    saving = true;
    try {
      await invoke("save_squad_plan", { plan, parentId: compParentId });
      await load();
      notesBaselineHtml = notesHtml;
      planDirty = false;
      notesDirty = false;
    } catch (e) {
      error = String(e);
      planDirty = true;
      notesDirty = notesHtml !== notesBaselineHtml;
    } finally {
      saving = false;
    }
  }

  function removePlan(plan: SquadPlan) {
    enqueue(async () => {
      await invoke("delete_squad_plan", { id: plan.id });
      await load();
    });
  }

  function duplicatePlan(plan: SquadPlan) {
    enqueue(async () => {
      await invoke("duplicate_squad_plan", { id: plan.id });
      await load();
    });
  }

  function openNotes(plan: SquadPlan) {
    notesModalPlan = JSON.parse(JSON.stringify(plan)) as SquadPlan;
    notesCopied = false;
    error = "";
  }

  async function copyNotes() {
    if (!notesModalPlan) return;
    try {
      await navigator.clipboard.writeText(notesToPlainText(notesModalPlan.notes) || "No notes yet.");
      notesCopied = true;
      window.setTimeout(() => (notesCopied = false), 1600);
    } catch {
      notesCopied = false;
    }
  }

  function addSubgroup() {
    if (!compPlan || compPlan.subgroups.length >= 2) return;
    compPlan = { ...compPlan, subgroups: [...compPlan.subgroups, newSubgroup()] };
    planDirty = true;
  }

  function updateSlot(groupId: string, slotId: string, patch: Partial<SquadSlot>) {
    if (!compPlan) return;
    compPlan = {
      ...compPlan,
      subgroups: compPlan.subgroups.map((g) =>
        g.id !== groupId ? g : { ...g, slots: g.slots.map((s) => (s.id === slotId ? { ...s, ...patch } : s)) },
      ),
    };
    planDirty = true;
  }

  function toggleRole(slot: SquadSlot, role: SquadRole) {
    const roles = slot.roles.includes(role)
      ? slot.roles.filter((r) => r !== role)
      : [...slot.roles, role];
    for (const group of compPlan?.subgroups ?? []) {
      if (group.slots.some((s) => s.id === slot.id)) {
        updateSlot(group.id, slot.id, { roles });
        break;
      }
    }
  }

  function specOptions(professionId?: number) {
    if (!professionId) return [];
    return PROFESSION_GROUPS.find((g) => g.id === professionId)?.specs ?? [];
  }

  function coverageFor(plan: SquadPlan, label: string): boolean {
    return !planWarnings(plan).some((w) => w.includes(label));
  }

  function findGroupId(plan: SquadPlan | null, slotId: string): string {
    for (const group of plan?.subgroups ?? []) {
      if (group.slots.some((s) => s.id === slotId)) return group.id;
    }
    return "";
  }

  </script>

<div class="planner-shell" in:fly={{ y: 6, duration: prefersReducedMotion ? 0 : 200 }}>
  <header class="planner-header">
    <div>
      <h2 class="planner-title">Squad Planner</h2>
      <p class="planner-sub">Build compositions with roles, notes and live boon coverage.</p>
      {#if folder}
        <div class="planner-crumbs">
          <button class="planner-crumb" onclick={() => (folderId = null)}>All compositions</button>
          <span class="planner-crumb-sep">/</span>
          <span class="planner-crumb-current">{folder.name}</span>
        </div>
      {/if}
    </div>
    <div class="planner-header-actions">
      <button class="planner-btn" onclick={createFolder}><i class="fa-solid fa-folder-plus"></i> New folder</button>
      <button class="planner-btn planner-primary" onclick={createRoster}><i class="fa-solid fa-plus"></i> New composition</button>
    </div>
  </header>

  {#if error}
    <div class="planner-error" role="alert">{error}</div>
  {/if}

  {#if current.length === 0}
    <div class="planner-empty">
      <i class="fa-solid fa-users"></i>
      <p>{folder ? "No compositions in this folder yet." : "No compositions yet."} Create one to start planning.</p>
    </div>
  {:else}
    <div class="planner-grid">
      {#each current as plan (plan.id)}
        {@const banner = plan.banner ? bannerImageUrl(plan.banner) : undefined}
        <article class="planner-card" class:planner-folder={isFolderPlan(plan)}>
          {#if banner}
            <div class="planner-banner" style="background-image:url('{banner}')"></div>
          {/if}
          <button class="planner-card-main" onclick={() => openPlan(plan)}>
            <span class="planner-card-top">
              <i class="fa-solid {isFolderPlan(plan) ? 'fa-folder-open' : 'fa-users'}"></i>
              <span class="planner-card-name">{plan.name}</span>
              {#if isFolderPlan(plan)}
                <span class="planner-count">{countRosters(plan)} comps</span>
              {/if}
            </span>
            {#if plan.encounterTag}
              <span class="planner-tag">{plan.encounterTag}</span>
            {/if}
            {#if plan.notes}
              <span class="planner-note-preview">{notesPreview(plan.notes)}</span>
            {/if}
            {#if !isFolderPlan(plan) && plan.subgroups.length}
              <div class="planner-squad-preview">
                {#each plan.subgroups as group, gi (group.id)}
                  <div class="planner-squad-row">
                    <span class="planner-squad-label">SG{gi + 1}</span>
                    {#each group.slots as slot (slot.id)}
                      {#if slotIcon(slot)}
                        <img src={slotIcon(slot)} alt={slotSpecName(slot)} title={slot.playerName ? `${slotSpecName(slot)} — ${slot.playerName}` : slotSpecName(slot)} />
                      {:else}
                        <span class="planner-squad-empty">+</span>
                      {/if}
                    {/each}
                  </div>
                {/each}
              </div>
            {/if}
            <span class="planner-coverage">
              <span class:ok={coverageFor(plan, "Quickness")}>Q</span>
              <span class:ok={coverageFor(plan, "Alacrity")}>A</span>
              <span class:ok={coverageFor(plan, "healer")}>H</span>
              <span class:ok={coverageFor(plan, "portal")}>P</span>
            </span>
          </button>
          <div class="planner-card-actions">
            <button class="planner-icon-btn" aria-label="Edit {plan.name}" onclick={() => openPlan(plan)}><i class="fa-solid fa-pen"></i></button>
            <button class="planner-icon-btn" aria-label="Notes for {plan.name}" onclick={() => openNotes(plan)}><i class="fa-solid fa-note-sticky"></i></button>
            <button class="planner-icon-btn" aria-label="Duplicate {plan.name}" onclick={() => duplicatePlan(plan)}><i class="fa-solid fa-copy"></i></button>
            <button class="planner-icon-btn planner-danger" aria-label="Delete {plan.name}" onclick={() => removePlan(plan)}><i class="fa-solid fa-trash"></i></button>
          </div>
        </article>
      {/each}
    </div>
  {/if}
</div>

{#if compPlan}
  <div class="planner-comp-view">
    <header class="planner-comp-header">
      <div class="planner-comp-title-row">
        <button class="planner-btn" onclick={closeComp}><i class="fa-solid fa-arrow-left"></i> Back</button>
        <div class="planner-comp-fields">
          <input class="planner-comp-name" value={compPlan.name} placeholder="Composition name" oninput={(e) => { if (compPlan) compPlan.name = e.currentTarget.value; planDirty = true; }} />
          <input class="planner-comp-encounter" value={compPlan.encounterTag ?? ""} placeholder="Encounter / wing (optional)" oninput={(e) => { if (compPlan) compPlan.encounterTag = e.currentTarget.value || undefined; planDirty = true; }} />
        </div>
        <div class="planner-comp-actions">
          {#if compDirty}<span class="planner-unsaved">Unsaved</span>{/if}
          <button class="planner-btn planner-primary" onclick={() => void saveComp()} disabled={saving}>
            {saving ? "Saving…" : "Save composition"}
          </button>
        </div>
      </div>
      <div class="planner-comp-meta">
        <span>{compPlan.subgroups.length} subgroup{compPlan.subgroups.length === 1 ? "" : "s"}</span>
        <span>·</span>
        <span>{compPlan.subgroups.reduce((n, g) => n + g.slots.length, 0)} slots</span>
        {#if compPlan.encounterTag}<span class="planner-tag">{compPlan.encounterTag}</span>{/if}
      </div>
    </header>

    <div class="planner-comp-body">
      <section class="planner-comp-roster">
        <div class="planner-comp-section-head">
          <h3>Roster</h3>
          <div class="planner-coverage-strip">
            <span class:ok={coverageFor(compPlan, "Quickness")}>Quickness</span>
            <span class:ok={coverageFor(compPlan, "Alacrity")}>Alacrity</span>
            <span class:ok={coverageFor(compPlan, "healer")}>Healer</span>
            <span class:ok={coverageFor(compPlan, "portal")}>Portal</span>
          </div>
        </div>

        <div class="planner-subgroups">
          {#each compPlan.subgroups as group, gi (group.id)}
            <section class="planner-subgroup">
              <header>Subgroup {gi + 1}</header>
              <div class="planner-slots">
                {#each group.slots as slot, si (slot.id)}
                  <button class="planner-slot" class:selected={selectedSlotId === slot.id} onclick={() => (selectedSlotId = slot.id)}>
                    {#if slot.professionId}
                      <img src={slotIcon(slot)} alt="" />
                      <span class="planner-slot-name">{slot.playerName || slotSpecName(slot) || PROFESSIONS[slot.professionId]?.name}</span>
                    {:else}
                      <i class="fa-solid fa-user-plus"></i>
                      <span class="planner-slot-name">Slot {si + 1}</span>
                    {/if}
                    {#if slot.roles.length}
                      <span class="planner-slot-roles">
                        {#each slotRoleItems(slot) as item (item.key)}
                          {#if item.kind === "icon" && item.src}
                            <img src={item.src} alt={item.title} title={item.title} />
                          {:else}
                            <span class="planner-role-chip">{item.short}</span>
                          {/if}
                        {/each}
                      </span>
                    {/if}
                  </button>
                {/each}
              </div>
            </section>
          {/each}
        </div>

        {#if compPlan.subgroups.length < 2}
          <button class="planner-add-subgroup" onclick={addSubgroup}><i class="fa-solid fa-plus"></i> Add subgroup 2</button>
        {/if}

        {#if selectedSlot}
          <div class="planner-slot-editor">
            <div class="planner-fields">
              <label class="planner-field">
                <span>Profession</span>
                <select value={selectedSlot.professionId ?? ""} onchange={(e) => updateSlot(findGroupId(compPlan, selectedSlot.id), selectedSlot.id, { professionId: Number(e.currentTarget.value) || undefined, eliteSpecId: undefined })}>
                  <option value="">Empty</option>
                  {#each Object.entries(PROFESSIONS) as [id, info]}
                    <option value={id}>{info.name}</option>
                  {/each}
                </select>
              </label>
              <label class="planner-field">
                <span>Elite specialization</span>
                <select value={selectedSlot.eliteSpecId ?? ""} onchange={(e) => updateSlot(findGroupId(compPlan, selectedSlot.id), selectedSlot.id, { eliteSpecId: Number(e.currentTarget.value) || undefined })}>
                  <option value="">Core</option>
                  {#each specOptions(selectedSlot.professionId) as spec}
                    <option value={spec.id}>{spec.name}</option>
                  {/each}
                </select>
              </label>
              <label class="planner-field">
                <span>Player</span>
                <input value={selectedSlot.playerName ?? ""} placeholder="Account or name" oninput={(e) => updateSlot(findGroupId(compPlan, selectedSlot.id), selectedSlot.id, { playerName: e.currentTarget.value })} />
              </label>
            </div>
            <div class="planner-role-palette">
              <span class="planner-palette-label">Roles</span>
              <div class="planner-role-toggles">
                {#each roles as role (role)}
                  <button class="planner-role" class:active={selectedSlot.roles.includes(role)} aria-pressed={selectedSlot.roles.includes(role)} onclick={() => toggleRole(selectedSlot, role)}>
                    {ROLE_LABELS[role]}
                  </button>
                {/each}
              </div>
            </div>
          </div>
        {/if}
      </section>

      <aside class="planner-comp-notes">
        <div class="planner-comp-section-head">
          <h3>Notes</h3>
          <span class="planner-comp-notes-hint">Headings, lists, checklists, links</span>
        </div>
        {#key compPlan.id}
          <NotesEditor
            initialHtml={notesToEditorHtml(compPlan.notes)}
            onUpdate={(html, empty) => {
              notesDirty = !empty || html !== notesBaselineHtml;
              notesHtml = empty ? "" : html;
            }}
          />
        {/key}
      </aside>
    </div>
  </div>
{/if}

{#if folderDraft}
  <button class="planner-backdrop" aria-label="Close folder dialog" onclick={() => (folderDraft = null)}></button>
  <div class="planner-modal planner-small" role="dialog" aria-modal="true" aria-labelledby="planner-folder-title" tabindex="-1"
       onkeydown={(e) => { if (e.key === "Escape") folderDraft = null; }}>
    <header class="planner-modal-head">
      <div>
        <h3 id="planner-folder-title">New folder</h3>
        <p>Name the folder and pick a raid wing or boss for its banner.</p>
      </div>
      <button class="planner-icon-btn" aria-label="Close" onclick={() => (folderDraft = null)}><i class="fa-solid fa-xmark"></i></button>
    </header>
    <div class="planner-modal-body">
      <label class="planner-field">
        <span>Folder name</span>
        <input bind:value={folderDraft.name} placeholder="e.g. Raids" />
      </label>
      <label class="planner-field">
        <span>Wing or boss</span>
        <select bind:value={folderDraft.selection}>
          <optgroup label="Raid wings">
            {#each ENCOUNTERS as group (group.id)}
              <option value={group.label}>{group.label}</option>
            {/each}
          </optgroup>
          <optgroup label="Raid bosses">
            {#each ENCOUNTERS as group (group.id)}
              {#each group.bosses as boss (boss.id)}
                <option value={boss.name}>{boss.name}</option>
              {/each}
            {/each}
          </optgroup>
        </select>
      </label>
      <div class="planner-banner-preview" style={bannerForSelection(folderDraft.selection) ? `background-image:url('/squadcomp/${bannerForSelection(folderDraft.selection)}.png')` : ""}>
        <span>{bannerForSelection(folderDraft.selection) ? "Banner preview" : "No banner yet — boss images coming soon"}</span>
      </div>
    </div>
    <footer class="planner-modal-foot">
      <button class="planner-btn" onclick={() => (folderDraft = null)}>Cancel</button>
      <button class="planner-btn planner-primary" onclick={() => void saveFolderDraft()}>Create folder</button>
    </footer>
  </div>
{/if}

{#if notesModalPlan}
  <button class="planner-backdrop" aria-label="Close notes" onclick={() => (notesModalPlan = null)}></button>
  <div class="planner-modal planner-notes-modal" role="dialog" aria-modal="true" aria-labelledby="planner-notes-title" tabindex="-1"
       onkeydown={(e) => { if (e.key === "Escape") notesModalPlan = null; }}>
    <header class="planner-modal-head">
      <div>
        <h3 id="planner-notes-title">Notes — {notesModalPlan.name}</h3>
        <p>Read-only. Open the composition to edit.</p>
      </div>
      <button class="planner-icon-btn" aria-label="Close" onclick={() => (notesModalPlan = null)}><i class="fa-solid fa-xmark"></i></button>
    </header>
    <div class="planner-modal-body">
      {#if notesModalPlan.notes?.trim()}
        <div class="planner-notes-content">{@html sanitizeNotesHtml(notesModalPlan.notes)}</div>
      {:else}
        <p class="planner-empty">No notes yet.</p>
      {/if}
    </div>
    <footer class="planner-modal-foot">
      <button class="planner-btn" onclick={() => (notesModalPlan = null)}>Close</button>
      <button class="planner-btn" onclick={copyNotes}><i class="fa-solid fa-copy"></i>{notesCopied ? "Copied" : "Copy notes"}</button>
    </footer>
  </div>
{/if}

<style>
  .planner-shell { display: flex; flex-direction: column; gap: 14px; padding: 16px; overflow-y: auto; height: 100%; box-sizing: border-box; }
  .planner-header { display: flex; justify-content: space-between; align-items: flex-start; gap: 12px; }
  .planner-title { margin: 0 0 4px; font-size: 16px; font-weight: 800; color: var(--text); }
  .planner-sub { margin: 0; font-size: 11px; color: var(--text-muted); }
  .planner-crumbs { display: flex; gap: 6px; align-items: center; margin-top: 8px; font-size: 11px; }
  .planner-crumb { background: none; border: none; color: var(--accent); cursor: pointer; font: inherit; padding: 0; }
  .planner-crumb-sep { color: var(--text-muted); }
  .planner-crumb-current { color: var(--text); font-weight: 700; }
  .planner-header-actions { display: flex; gap: 8px; flex: none; }
  .planner-btn {
    background: #ffffff0d; color: var(--text); border: 1px solid var(--border); border-radius: var(--radius);
    padding: 7px 11px; font-size: 11px; font-weight: 700; cursor: pointer;
    display: inline-flex; align-items: center; gap: 6px;
    transition: background-color .18s var(--ease-smooth), transform .18s var(--ease-smooth), border-color .18s;
  }
  .planner-btn:hover { background: #ffffff18; transform: translateY(-1px); }
  .planner-btn:active { transform: translateY(0); }
  .planner-primary { background: color-mix(in srgb, var(--accent) 25%, transparent); border-color: var(--accent); }
  .planner-btn:disabled { opacity: .5; cursor: not-allowed; }
  .planner-error { padding: 9px 11px; border: 1px solid var(--fail); border-radius: var(--radius); color: var(--fail); font-size: 11px; }
  .planner-empty { padding: 28px; text-align: center; color: var(--text-muted); font-size: 12px; background: var(--bg-panel); border: 1px solid var(--border); border-radius: var(--radius); }
  .planner-empty i { font-size: 22px; color: var(--accent); display: block; margin-bottom: 8px; }
  .planner-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(240px, 1fr)); gap: 10px; }
  .planner-card {
    background: var(--bg-panel); border: 1px solid var(--border); border-radius: var(--radius);
    display: flex; flex-direction: column; overflow: hidden;
    transition: transform .18s var(--ease-smooth), border-color .18s, box-shadow .18s;
    animation: planner-in 220ms var(--ease-smooth) backwards;
  }
  .planner-card:hover { transform: translateY(-2px); border-color: color-mix(in srgb, var(--accent) 45%, var(--border)); box-shadow: 0 10px 24px -12px #000a; }
  .planner-folder { border-left: 2px solid var(--accent); }
  .planner-card-main { flex: 1; min-width: 0; text-align: left; background: none; border: none; color: inherit; padding: 12px; display: flex; flex-direction: column; gap: 6px; cursor: pointer; }
  .planner-card-top { display: flex; align-items: center; gap: 8px; }
  .planner-card-top i { color: var(--accent); }
  .planner-card-name { font-size: 12px; font-weight: 800; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .planner-count, .planner-tag { font-size: 9px; color: var(--text-muted); font-weight: 700; text-transform: uppercase; letter-spacing: .06em; }
  .planner-note-preview { font-size: 10px; color: var(--text-muted); line-height: 1.4; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; }
  .planner-squad-preview { display: flex; flex-direction: column; gap: 4px; padding: 6px 0; }
  .planner-squad-row { display: flex; align-items: center; gap: 3px; }
  .planner-squad-label { width: 26px; flex: none; font-size: 8px; font-weight: 800; color: var(--text-muted); letter-spacing: .04em; }
  .planner-squad-row img { width: 26px; height: 26px; border-radius: 6px; border: 1px solid var(--border); }
  .planner-squad-empty { width: 26px; height: 26px; border-radius: 6px; border: 1px dashed var(--border); display: grid; place-items: center; font-size: 12px; color: var(--text-muted); }
  .planner-coverage { display: flex; gap: 4px; }
  .planner-coverage span { width: 18px; height: 18px; border-radius: 5px; display: grid; place-items: center; font-size: 9px; font-weight: 800; color: var(--fail); background: color-mix(in srgb, var(--fail) 12%, transparent); }
  .planner-coverage span.ok { color: var(--success); background: color-mix(in srgb, var(--success) 12%, transparent); }
  .planner-card-actions { display: flex; justify-content: flex-end; gap: 4px; padding: 6px 8px; border-top: 1px solid var(--border); }
  .planner-icon-btn { background: none; border: none; color: var(--text-muted); cursor: pointer; padding: 4px 7px; border-radius: 5px; font-size: 11px; }
  .planner-icon-btn:hover { color: var(--accent); background: #ffffff0d; }
  .planner-danger:hover { color: var(--fail); }
  .planner-backdrop { position: fixed; inset: 0; z-index: 40; background: #0009; border: none; cursor: default; }
  .planner-modal {
    position: fixed; z-index: 41; left: 50%; top: 50%; transform: translate(-50%, -50%);
    width: min(880px, calc(100vw - 40px)); max-height: calc(100vh - 60px); overflow: auto;
    background: var(--bg-card); border: 1px solid var(--border); border-radius: var(--radius);
    box-shadow: 0 24px 70px #000b; animation: planner-modal-in 180ms var(--ease-smooth);
  }
  .planner-modal-head { display: flex; justify-content: space-between; align-items: flex-start; padding: 14px 16px; border-bottom: 1px solid var(--border); }
  .planner-modal-head h3 { margin: 0 0 3px; font-size: 14px; color: var(--text); }
  .planner-modal-head p { margin: 0; font-size: 10px; color: var(--text-muted); }
  .planner-modal-body { padding: 16px; display: flex; flex-direction: column; gap: 14px; }
  .planner-fields { display: flex; flex-wrap: wrap; gap: 10px; }
  .planner-field { display: flex; flex-direction: column; gap: 5px; flex: 1; min-width: 160px; }
  .planner-field > span { font-size: 9px; font-weight: 800; text-transform: uppercase; letter-spacing: .07em; color: var(--text-muted); }
  .planner-field input, .planner-field select {
    background: var(--bg-panel); border: 1px solid var(--border); border-radius: 7px; color: var(--text);
    padding: 7px 9px; font-size: 11px; font-family: inherit; resize: vertical;
  }
  .planner-field input:focus, .planner-field select:focus { outline: none; border-color: var(--accent); box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 18%, transparent); }
  .planner-coverage-strip { display: flex; flex-wrap: wrap; gap: 8px; }
  .planner-coverage-strip span { font-size: 10px; font-weight: 800; color: var(--fail); background: color-mix(in srgb, var(--fail) 12%, transparent); border-radius: 5px; padding: 4px 8px; }
  .planner-coverage-strip span.ok { color: var(--success); background: color-mix(in srgb, var(--success) 12%, transparent); }
  .planner-subgroups { display: grid; grid-template-columns: 1fr; gap: 10px; }
  .planner-subgroup { background: var(--bg-panel); border: 1px solid var(--border); border-radius: var(--radius); padding: 10px; }
  .planner-subgroup header { font-size: 10px; font-weight: 800; color: var(--text-muted); text-transform: uppercase; letter-spacing: .06em; margin-bottom: 8px; }
  .planner-slots { display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); gap: 5px; }
  .planner-slot {
    min-width: 0; background: #ffffff08; border: 1px solid var(--border); border-radius: 7px;
    color: var(--text); padding: 6px 3px; cursor: pointer; display: flex; flex-direction: column; align-items: center; gap: 3px;
    transition: transform .18s var(--ease-spring), border-color .18s, background-color .18s;
  }
  .planner-slot:hover { transform: translateY(-2px); }
  .planner-slot.selected { border-color: var(--accent); background: color-mix(in srgb, var(--accent) 16%, transparent); }
  .planner-slot img { width: 42px; height: 42px; border-radius: 9px; }
  .planner-slot-roles { display: flex; flex-wrap: wrap; justify-content: center; gap: 2px; min-height: 14px; }
  .planner-slot-roles img { width: 20px; height: 20px; border-radius: 5px; }
  .planner-role-chip { font-size: 9px; color: var(--accent); font-weight: 800; }
  .planner-banner { height: 74px; background-size: cover; background-position: center; border-bottom: 1px solid var(--border); }
  .planner-banner-preview { height: 100px; border: 1px solid var(--border); border-radius: var(--radius); background-size: cover; background-position: center; display: grid; place-items: center; color: var(--text-muted); font-size: 10px; }
  .planner-small { width: min(520px, calc(100vw - 40px)); }
  .planner-add-subgroup { align-self: flex-start; background: transparent; border: 1px dashed var(--border); border-radius: var(--radius); color: var(--text-muted); padding: 6px 10px; font-size: 10px; cursor: pointer; }
  .planner-add-subgroup:hover { color: var(--accent); border-color: var(--accent); }
  .planner-slot i { font-size: 14px; color: var(--text-muted); }
  .planner-slot-name { font-size: 8px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 100%; }
  .planner-slot-roles { font-size: 8px; color: var(--accent); font-weight: 800; }
  .planner-slot-editor { background: var(--bg-panel); border: 1px solid var(--border); border-radius: var(--radius); padding: 10px; display: flex; flex-direction: column; gap: 10px; }
  .planner-palette-label { font-size: 9px; font-weight: 800; text-transform: uppercase; letter-spacing: .07em; color: var(--text-muted); }
  .planner-role-toggles { display: flex; flex-wrap: wrap; gap: 5px; }
  .planner-role { background: #ffffff0d; border: 1px solid var(--border); border-radius: 20px; color: var(--text-muted); padding: 4px 9px; font-size: 10px; cursor: pointer; transition: transform .18s var(--ease-spring), background-color .18s, color .18s; }
  .planner-role:hover { color: var(--text); }
  .planner-role.active { background: color-mix(in srgb, var(--accent) 25%, transparent); border-color: var(--accent); color: var(--text); font-weight: 800; transform: scale(1.04); }
  .planner-modal-foot { display: flex; justify-content: flex-end; gap: 8px; padding: 12px 16px; border-top: 1px solid var(--border); }

  .planner-notes-modal { height: min(720px, calc(100vh - 60px)); overflow: hidden; display: flex; flex-direction: column; }
  .planner-notes-modal .planner-modal-body { flex: 1; min-height: 0; overflow: auto; justify-content: flex-start; }
  .planner-notes-content {
    max-width: 820px; margin: 0 auto; color: var(--text); font-size: 13px; line-height: 1.6;
    overflow-wrap: anywhere;
  }
  :global(.planner-notes-content > :first-child) { margin-top: 0; }
  :global(.planner-notes-content > :last-child) { margin-bottom: 0; }
  :global(.planner-notes-content h1),
  :global(.planner-notes-content h2),
  :global(.planner-notes-content h3),
  :global(.planner-notes-content h4) {
    margin: 18px 0 8px; font-size: 15px; font-weight: 800; line-height: 1.3; color: var(--text);
  }
  :global(.planner-notes-content p) { margin: 0 0 10px; }
  :global(.planner-notes-content ul),
  :global(.planner-notes-content ol) { margin: 0 0 10px; padding-left: 22px; }
  :global(.planner-notes-content li) { margin: 4px 0; }
  :global(.planner-notes-content a) { color: var(--accent); text-decoration: underline; text-underline-offset: 2px; }
  :global(.planner-notes-content code) {
    background: #ffffff10; border: 1px solid var(--border); border-radius: 4px; padding: 1px 4px; font-size: 11px;
  }
  :global(.planner-notes-content pre) {
    background: #ffffff08; border: 1px solid var(--border); border-radius: var(--radius);
    padding: 10px 12px; overflow-x: auto;
  }
  :global(.planner-notes-content pre code) { background: none; border: none; padding: 0; }
  :global(.planner-notes-content blockquote) {
    margin: 0 0 10px; padding: 8px 12px; border-left: 3px solid var(--accent);
    color: var(--text-muted);
  }
  :global(.planner-notes-content hr) { border: none; border-top: 1px solid var(--border); margin: 16px 0; }
  :global(.planner-notes-content img) { max-width: 100%; height: auto; border-radius: var(--radius); }
  :global(.planner-notes-content .task-list) { list-style: none; padding-left: 4px; }
  :global(.planner-notes-content .task-list > li) { display: flex; align-items: flex-start; gap: 6px; margin: 4px 0; }
  :global(.planner-notes-content .task-list li[data-checked="true"] > div > ul),
  :global(.planner-notes-content .task-list li[data-checked="false"] > div > ul) { padding-left: 0; }
  :global(.planner-notes-content .task-list > li > div:first-child) { width: 14px; flex: none; margin-top: 3px; font-size: 11px; }
  :global(.planner-notes-content .task-list > li[data-checked="true"] > div:first-child::before) { content: "☐"; }
  :global(.planner-notes-content .task-list > li[data-checked="false"] > div:first-child::before) { content: "☐"; opacity: .45; }

  .planner-comp-view {
    position: fixed; inset: 0; z-index: 30; display: flex; flex-direction: column; background: var(--bg);
  }
  .planner-comp-header {
    padding: 14px 18px; border-bottom: 1px solid var(--border); background: var(--bg-card);
    display: flex; flex-direction: column; gap: 8px; flex: none;
  }
  .planner-comp-title-row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .planner-comp-fields { display: flex; gap: 8px; flex: 1; min-width: 0; flex-wrap: wrap; }
  .planner-comp-name {
    flex: 1 1 220px; min-width: 0; background: var(--bg-panel); border: 1px solid var(--border);
    border-radius: 7px; color: var(--text); padding: 8px 10px; font-size: 14px; font-weight: 800; font-family: inherit;
  }
  .planner-comp-encounter {
    flex: 0 1 260px; min-width: 180px; background: var(--bg-panel); border: 1px solid var(--border);
    border-radius: 7px; color: var(--text-muted); padding: 8px 10px; font-size: 11px; font-family: inherit;
  }
  .planner-comp-actions { display: flex; align-items: center; gap: 8px; flex: none; }
  .planner-unsaved { font-size: 9px; color: var(--text-muted); font-weight: 800; text-transform: uppercase; letter-spacing: .07em; }
  .planner-comp-meta { display: flex; gap: 8px; align-items: center; font-size: 10px; color: var(--text-muted); }
  .planner-tag {
    color: var(--text); background: #ffffff0d; border: 1px solid var(--border);
    border-radius: 5px; padding: 2px 7px; font-weight: 800;
  }
  .planner-comp-body {
    flex: 1; min-height: 0; display: grid; grid-template-columns: minmax(0, 1fr) 360px;
    gap: 14px; padding: 14px 18px 18px; overflow: hidden;
  }
  .planner-comp-roster {
    min-height: 0; overflow: auto; display: flex; flex-direction: column; gap: 12px;
    padding-right: 4px;
  }
  .planner-comp-notes {
    min-height: 0; overflow: auto; background: var(--bg-card); border: 1px solid var(--border);
    border-radius: var(--radius); display: flex; flex-direction: column; padding: 12px 14px 14px;
  }
  .planner-comp-section-head {
    display: flex; justify-content: space-between; align-items: baseline; gap: 8px; flex: none;
  }
  .planner-comp-section-head h3 { margin: 0 0 8px; font-size: 12px; font-weight: 800; color: var(--text); }
  .planner-comp-notes-hint { font-size: 9px; color: var(--text-muted); }

  @media (max-width: 900px) {
    .planner-comp-body { grid-template-columns: 1fr; overflow: auto; }
    .planner-comp-roster { overflow: visible; }
    .planner-comp-notes { overflow: visible; }
    .planner-comp-header { padding: 12px; }
    .planner-comp-body { padding: 12px; }
  }

  @keyframes planner-in { from { opacity: 0; transform: translateY(6px); } to { opacity: 1; transform: none; } }
  @keyframes planner-modal-in { from { opacity: 0; transform: translate(-50%, calc(-50% + 8px)) scale(.98); } to { opacity: 1; transform: translate(-50%, -50%) scale(1); } }

  @media (prefers-reduced-motion: reduce) {
    .planner-card, .planner-modal { animation: none !important; }
    .planner-btn, .planner-card, .planner-slot, .planner-role { transition: none !important; transform: none !important; }
  }
</style>
