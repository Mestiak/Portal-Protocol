import DOMPurify from "dompurify";

// Small helpers for the squad-comp notes surface.
// Notes are stored as HTML produced by the Tiptap editor; older plain-text
// notes are escaped and wrapped in paragraphs so they keep working.

export function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

export function looksLikeRichHtml(value: string): boolean {
  return /^\s*<(p|div|ul|ol|li|h[1-6]|blockquote|a|strong|em|del|code|input|br)\b/i.test(value);
}

export function notesToEditorHtml(value: string | null | undefined): string {
  if (!value) return "<p></p>";
  const trimmed = value.trim();
  if (!trimmed) return "<p></p>";
  if (looksLikeRichHtml(trimmed)) return trimmed;

  const escaped = escapeHtml(value);
  return escaped
    .split(/\r?\n/)
    .map((line) => `<p>${line || "<br>"}</p>`)
    .join("");
}

export function normalizeNotesHtml(html: string): string {
  const text = html
    .replace(/<(script|style)\b[^>]*>[\s\S]*?<\/\1>/gi, "")
    .replace(/<[^>]+>/g, "")
    .replace(/&nbsp;/g, " ")
    .trim();
  return text ? html : "";
}

export function sanitizeNotesHtml(value: string | null | undefined): string {
  if (!value) return "";
  const html = looksLikeRichHtml(value) ? value : escapeHtml(value).replace(/\r?\n/g, "<br>");
  return DOMPurify.sanitize(html, {
    USE_PROFILES: { html: true },
    ADD_ATTR: ["target", "rel"],
  });
}

export function notesToPlainText(value: string | null | undefined): string {
  if (!value) return "";
  if (!looksLikeRichHtml(value)) return value.replace(/\r\n/g, "\n");

  const div = document.createElement("div");
  div.innerHTML = sanitizeNotesHtml(value);
  return div.textContent ?? "";
}

export function notesPreview(value: string | null | undefined, max = 180): string {
  const text = notesToPlainText(value).replace(/\s+/g, " ").trim();
  return text.length > max ? `${text.slice(0, Math.max(0, max - 1)).trimEnd()}…` : text;
}