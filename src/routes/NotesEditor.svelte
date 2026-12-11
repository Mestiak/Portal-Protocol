<script lang="ts">
  import { onMount } from "svelte";
  import { Editor } from "@tiptap/core";
  import StarterKit from "@tiptap/starter-kit";
  import Link from "@tiptap/extension-link";
  import { TaskItem } from "@tiptap/extension-list/task-item";
  import { TaskList } from "@tiptap/extension-list/task-list";

  type UpdateHandler = (html: string, empty: boolean) => void;

  let {
    initialHtml = "<p></p>",
    onUpdate = () => {},
  }: {
    initialHtml?: string;
    onUpdate?: UpdateHandler;
  } = $props();

  let host = $state<HTMLDivElement | null>(null);
  let editor = $state<Editor | null>(null);

  let activeBold = $state(false);
  let activeItalic = $state(false);
  let activeUnderline = $state(false);
  let activeStrike = $state(false);
  let activeBullet = $state(false);
  let activeOrdered = $state(false);
  let activeTask = $state(false);
  let activeLink = $state(false);
  let currentHeading = $state(0);

  function syncToolbar(target: Editor | null = editor) {
    if (!target) return;
    activeBold = target.isActive("bold");
    activeItalic = target.isActive("italic");
    activeUnderline = target.isActive("underline");
    activeStrike = target.isActive("strike");
    activeBullet = target.isActive("bulletList");
    activeOrdered = target.isActive("orderedList");
    activeTask = target.isActive("taskList");
    activeLink = target.isActive("link");
    currentHeading = target.isActive("heading") ? Number(target.getAttributes("heading").level) || 0 : 0;
  }

  function normalizeUrl(value: string): string {
    const trimmed = value.trim();
    if (/^(https?:|mailto:|tel:)/i.test(trimmed)) return trimmed;
    return `https://${trimmed}`;
  }

  function applyHeading(level: number) {
    if (!editor) return;
    if (level <= 0) {
      editor.chain().focus().setParagraph().run();
    } else {
      editor.chain().focus().setMark("heading", { level }).run();
    }
    syncToolbar();
  }

  function applyLink() {
    if (!editor) return;
    const previous = String(editor.getAttributes("link").href ?? "");

    if (editor.isActive("link")) {
      const input = window.prompt("Link URL (leave blank to remove)", previous);
      if (input === null) return;
      if (!input.trim()) {
        editor.chain().focus().unsetLink().run();
      } else {
        editor.chain().focus().setLink({ href: normalizeUrl(input) }).run();
      }
      syncToolbar();
      return;
    }

    if (!window.getSelection()?.toString()) {
      window.alert("Select the text you want to turn into a link first.");
      return;
    }

    const input = window.prompt("Link URL", "https://");
    if (input === null || !input.trim()) return;
    editor.chain().focus().setLink({ href: normalizeUrl(input) }).run();
    syncToolbar();
  }

  onMount(() => {
    if (!host) return;

    const instance = new Editor({
      element: host,
      content: initialHtml,
      injectCSS: false,
      editable: true,
      extensions: [
        StarterKit,
        Link.configure({
          openOnClick: false,
          HTMLAttributes: { rel: "noopener noreferrer", target: "_blank" },
        }),
        TaskList,
        TaskItem.configure({ nested: true }),
      ],
      onUpdate: ({ editor: inst }) => {
        const html = inst.getHTML();
        const empty = !inst.getText().trim();
        onUpdate(html, empty);
        syncToolbar();
      },
      onSelectionUpdate: ({ editor: inst }) => syncToolbar(inst),
    });

    editor = instance;
        syncToolbar();

        return () => instance.destroy();
  });
</script>

<div class="notes-editor">
  <div class="notes-toolbar" role="toolbar" aria-label="Notes formatting">
    <div class="custom-tooltip-container">
      <button type="button" class:active={activeBold} onclick={() => editor?.chain().focus().toggleBold().run()} aria-pressed={activeBold} aria-label="Bold"><i class="fa-solid fa-bold"></i></button>
      <div class="custom-tooltip">Bold</div>
    </div>
    <div class="custom-tooltip-container">
      <button type="button" class:active={activeItalic} onclick={() => editor?.chain().focus().toggleItalic().run()} aria-pressed={activeItalic} aria-label="Italic"><i class="fa-solid fa-italic"></i></button>
      <div class="custom-tooltip">Italic</div>
    </div>
    <div class="custom-tooltip-container">
      <button type="button" class:active={activeUnderline} onclick={() => editor?.chain().focus().toggleUnderline().run()} aria-pressed={activeUnderline} aria-label="Underline"><i class="fa-solid fa-underline"></i></button>
      <div class="custom-tooltip">Underline</div>
    </div>
    <div class="custom-tooltip-container">
      <button type="button" class:active={activeStrike} onclick={() => editor?.chain().focus().toggleStrike().run()} aria-pressed={activeStrike} aria-label="Strikethrough"><i class="fa-solid fa-strikethrough"></i></button>
      <div class="custom-tooltip">Strikethrough</div>
    </div>

    <span class="notes-toolbar-sep"></span>

    <div class="custom-tooltip-container">
          <label class="notes-heading-picker">
            <span class="sr-only">Text style</span>
            <select value={currentHeading} onchange={(e) => applyHeading(Number(e.currentTarget.value))}>
              <option value={0}>Normal text</option>
              <option value={1}>Heading 1</option>
              <option value={2}>Heading 2</option>
              <option value={3}>Heading 3</option>
              <option value={4}>Heading 4</option>
            </select>
          </label>
          <div class="custom-tooltip">Text style</div>
        </div>

    <span class="notes-toolbar-sep"></span>

    <div class="custom-tooltip-container">
      <button type="button" class:active={activeBullet} onclick={() => editor?.chain().focus().toggleBulletList().run()} aria-pressed={activeBullet} aria-label="Bullet list"><i class="fa-solid fa-list-ul"></i></button>
      <div class="custom-tooltip">Bullet list</div>
    </div>
    <div class="custom-tooltip-container">
      <button type="button" class:active={activeOrdered} onclick={() => editor?.chain().focus().toggleOrderedList().run()} aria-pressed={activeOrdered} aria-label="Numbered list"><i class="fa-solid fa-list-ol"></i></button>
      <div class="custom-tooltip">Numbered list</div>
    </div>
    <div class="custom-tooltip-container">
      <button type="button" class:active={activeTask} onclick={() => editor?.chain().focus().toggleTaskList().run()} aria-pressed={activeTask} aria-label="Checklist"><i class="fa-solid fa-list-check"></i></button>
      <div class="custom-tooltip">Checklist</div>
    </div>

    <span class="notes-toolbar-sep"></span>

    <div class="custom-tooltip-container">
      <button type="button" class:active={activeLink} onclick={applyLink} aria-pressed={activeLink} aria-label="Link"><i class="fa-solid fa-link"></i></button>
      <div class="custom-tooltip">Link</div>
    </div>
  </div>

  <div class="notes-editor-surface" bind:this={host}></div>

  <p class="notes-editor-hint">
    <i class="fa-solid fa-circle-info"></i>
    Select text, then use the toolbar. Headings, lists, checklists and links are kept when you save.
  </p>
</div>

<style>
  .notes-editor {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }

  .notes-toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    padding: 6px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--card, #181818) 82%, transparent);
  }

  .notes-toolbar button,
  .notes-heading-picker select {
    appearance: none;
    border: 1px solid transparent;
    border-radius: 7px;
    background: transparent;
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }

  .notes-toolbar button {
    width: 28px;
    height: 28px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-size: 12px;
  }

  .notes-toolbar button:hover {
    background: color-mix(in srgb, var(--text) 10%, transparent);
  }

  .notes-toolbar button.active {
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    border-color: color-mix(in srgb, var(--accent) 55%, transparent);
    color: var(--accent);
  }

  /* The toolbar sits above the editor, so keep its tooltips below the bar
     instead of clipping them against the top of the notes panel. */
  .notes-toolbar .custom-tooltip-container {
    cursor: default;
  }

  .notes-toolbar .custom-tooltip {
    top: calc(100% + 6px);
    bottom: auto;
  }

  .notes-heading-picker select {
      height: 28px;
      max-width: 140px;
      padding: 0 24px 0 8px;
      font-size: 11px;
      font-weight: 700;
      border-color: var(--border);
      background: color-mix(in srgb, var(--text) 5%, transparent);
      color-scheme: dark;
    }

    .notes-heading-picker select option {
      background: var(--bg-card, #18181c);
      color: var(--text);
    }

    .notes-heading-picker select option:checked,
    .notes-heading-picker select option:hover {
      background: color-mix(in srgb, var(--accent) 24%, var(--bg-card, #18181c));
      color: var(--text);
    }

  .notes-heading-picker select:focus,
  .notes-toolbar button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .notes-toolbar-sep {
    width: 1px;
    height: 18px;
    margin: 0 3px;
    background: var(--border);
  }

  .notes-editor-surface {
      border: 1px solid var(--border);
      border-radius: var(--radius);
      background: color-mix(in srgb, var(--text) 3%, transparent);
      box-sizing: border-box;
    }

    .notes-editor-surface :global(.tiptap) {
      min-height: 220px;
      max-height: 62vh;
      overflow: auto;
      box-sizing: border-box;
      padding: 12px 14px 18px;
      color: var(--text);
      font-size: 13px;
      line-height: 1.55;
      outline: none;
      overflow-wrap: anywhere;
    }

  :global(.notes-editor-surface .tiptap p),
  :global(.notes-editor-surface .tiptap ul),
  :global(.notes-editor-surface .tiptap ol),
  :global(.notes-editor-surface .tiptap blockquote),
  :global(.notes-editor-surface .tiptap pre){
    margin: 0 0 8px;
  }

  :global(.notes-editor-surface .tiptap > *:last-child){
    margin-bottom: 0;
  }

  :global(.notes-editor-surface .tiptap h1){
    font-size: 22px;
    line-height: 1.2;
    font-weight: 800;
    margin: 12px 0 8px;
  }

  :global(.notes-editor-surface .tiptap h2){
    font-size: 18px;
    line-height: 1.25;
    font-weight: 800;
    margin: 11px 0 7px;
  }

  :global(.notes-editor-surface .tiptap h3){
    font-size: 15px;
    line-height: 1.3;
    font-weight: 800;
    margin: 10px 0 6px;
  }

  :global(.notes-editor-surface .tiptap h4){
    font-size: 13px;
    line-height: 1.35;
    font-weight: 800;
    margin: 9px 0 5px;
  }

  :global(.notes-editor-surface .tiptap ul),
  :global(.notes-editor-surface .tiptap ol){
    padding-left: 20px;
  }

  :global(.notes-editor-surface .tiptap li){
    margin: 2px 0;
  }

  :global(.notes-editor-surface .tiptap li > p){
    margin: 0;
  }

  :global(.notes-editor-surface .tiptap a){
    color: var(--accent);
    text-decoration: underline;
    text-underline-offset: 2px;
    cursor: pointer;
  }

  :global(.notes-editor-surface .tiptap blockquote){
    padding-left: 10px;
    border-left: 3px solid color-mix(in srgb, var(--accent) 60%, transparent);
    color: var(--text-muted);
  }

  :global(.notes-editor-surface .tiptap code){
    padding: 1px 4px;
    border-radius: 4px;
    background: color-mix(in srgb, var(--text) 10%, transparent);
    font-size: 0.92em;
  }

  :global(.notes-editor-surface .tiptap pre){
    padding: 10px 12px;
    border-radius: 8px;
    background: color-mix(in srgb, var(--text) 7%, transparent);
    overflow-x: auto;
  }

  :global(.notes-editor-surface .tiptap pre code){
    padding: 0;
    background: transparent;
  }

  :global(.notes-editor-surface .tiptap hr){
    margin: 10px 0;
    border: none;
    border-top: 1px solid var(--border);
  }

  .notes-editor-surface :global(.tiptap ul[data-type="taskList"]) {
    list-style: none;
    padding-left: 0;
  }

  .notes-editor-surface :global(.tiptap li[data-type="taskItem"]) {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    list-style: none;
  }

  .notes-editor-surface :global(.tiptap li[data-type="taskItem"] > label) {
    display: inline-flex;
    align-items: flex-start;
    gap: 7px;
    min-width: 0;
    cursor: pointer;
  }

  .notes-editor-surface :global(.tiptap li[data-type="taskItem"] input[type="checkbox"]) {
    margin: 3px 0 0;
    accent-color: var(--accent);
    flex: none;
  }

  .notes-editor-surface :global(.tiptap li[data-type="taskItem"] > label > div) {
    min-width: 0;
  }

  .notes-editor-surface :global(.tiptap li[data-type="taskItem"][data-checked="true"] > label > div) {
    color: var(--text-muted);
    text-decoration: line-through;
    text-decoration-thickness: 1px;
  }

  .notes-editor-surface :global(.tiptap li[data-type="taskItem"] ul),
  .notes-editor-surface :global(.tiptap li[data-type="taskItem"] ol) {
    margin: 3px 0 0;
  }

  .notes-editor-hint {
    margin: 0;
    display: flex;
    align-items: center;
    gap: 5px;
    color: var(--text-muted);
    font-size: 10px;
    line-height: 1.4;
  }

  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }

  @media (max-width: 640px) {
    .notes-toolbar {
      gap: 3px;
    }

    .notes-toolbar button {
      width: 26px;
      height: 26px;
    }

    .notes-heading-picker select {
      max-width: 118px;
    }
  }
</style>