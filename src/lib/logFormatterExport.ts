// Helpers around the pure formatter builder: Discord splitting, omission
// reporting, and a safe rendered preview for the composer modal.

import {
  buildLogFormatter,
  type FormatterContext,
  type FormatterLog,
  type LogFormatterOptions,
} from "./logFormatter.ts";

export interface OmittedLog {
  log: FormatterLog;
  reason: string;
}

export interface FormatterAnalysis {
  text: string;
  omitted: OmittedLog[];
}

/**
 * Split text into Discord message-sized chunks (default 2000 chars).
 *
 * Prefers a newline, then a space, near the limit so messages don't start
 * mid-sentence; falls back to a hard split for single very long lines (e.g. a
 * URL with no whitespace). Concatenating the chunks returns the original text
 * exactly, including the break character.
 */
export function splitForDiscord(text: string, limit = 2000): string[] {
  const max = Math.max(1, Math.floor(limit));
  if (text.length <= max) return [text];

  const chunks: string[] = [];
  let rest = text;
  while (rest.length > max) {
    const floor = Math.floor(max * 0.5);
    let end = rest.lastIndexOf("\n", max - 1);
    if (end === -1 || end < floor) {
      const space = rest.lastIndexOf(" ", max - 1);
      if (space > floor) end = space;
    }
    if (end === -1 || end < floor) end = max - 1;

    const breakLen = rest[end] === "\n" || rest[end] === " " ? 1 : 0;
    chunks.push(rest.slice(0, end + breakLen));
    rest = rest.slice(end + breakLen);
  }
  if (rest.length > 0) chunks.push(rest);
  return chunks;
}

/**
 * Build the formatter output and report anything the builder silently leaves
 * out: logs without an upload link, and raid logs whose boss is not mapped to
 * a wing (the builder drops those rather than emitting an "unmapped" section).
 *
 * The returned text is exactly what buildLogFormatter produces; this only adds
 * the omission list so the modal can show it instead of hiding it.
 */
export function analyzeLogFormatter(
  logs: FormatterLog[],
  options: LogFormatterOptions,
  ctx: FormatterContext
): FormatterAnalysis {
  const text = buildLogFormatter(logs, options, ctx);
  const reasons = new Map<FormatterLog, string>();

  for (const log of logs) {
    if (!log.url) reasons.set(log, "No upload link");
  }
  for (const log of logs) {
    if (reasons.has(log)) continue;
    if (ctx.getEncounterType(log.boss_name, log.num_players, log.is_convergence) !== "raid") continue;
    const clean = ctx.clean(log.boss_name);
    const wing = ctx.wings[ctx.bossToWing[clean] ?? -1];
    if (!wing || !wing.bosses.includes(clean)) {
      reasons.set(log, "Raid boss not mapped to a wing");
    }
  }

  return {
    text,
    omitted: [...reasons].map(([log, reason]) => ({ log, reason })),
  };
}

function escapeHtml(value: string): string {
  return value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

function inlineMarkdown(text: string, placeholders: string[]): string {
  let counter = placeholders.length;
  const take = (html: string) => {
    placeholders.push(html);
    return `\u0000${counter++}\u0000`;
  };

  // Code spans and links first, so their contents aren't re-parsed by bold/italic.
  text = text.replace(/`([^`]*)`/g, (_match, code: string) => take(`<code>${code}</code>`));
  text = text.replace(
    /\[([^\]]*)\]\((https?:\/\/[^)\s]+)\)/g,
    (_match, label: string, url: string) => take(`<a href="${url}">${label}</a>`)
  );
  text = text.replace(/(https?:\/\/[^\s<>"']+)/g, (_match, url: string) =>
    take(`<a href="${url}">${url}</a>`)
  );

  // Bold, then italic (__…__ and *…*).
  text = text.replace(/\*\*(.+?)\*\*/g, "<strong>$1</strong>");
  text = text.replace(/__(.+?)__/g, "<em>$1</em>");
  text = text.replace(/(^|[^\w*])\*([^\n*]+)\*(?!\*)/g, "$1<em>$2</em>");

  return text.replace(/\u0000(\d+)\u0000/g, (_match, index: string) => placeholders[Number(index)] ?? "");
}

/**
 * Render the formatter output as a small, safe Discord-like subset: headings,
 * paragraphs, blockquotes, lists, bold/italic/code, links and raw URLs. All
 * input HTML is escaped, so a custom header can't inject markup.
 */
export function renderDiscordMarkdown(source: string): string {
  const placeholders: string[] = [];
  const out: string[] = [];
  let inQuote = false;
  let inList = false;

  const closeQuote = () => {
    if (inQuote) {
      out.push("</blockquote>");
      inQuote = false;
    }
  };
  const closeList = () => {
    if (inList) {
      out.push("</ul>");
      inList = false;
    }
  };

  for (const rawLine of source.split("\n")) {
    const line = rawLine.replace(/\r$/, "");

    if (line.startsWith("> ")) {
      closeList();
      if (!inQuote) {
        out.push("<blockquote>");
        inQuote = true;
      }
      out.push(`<p>${inlineMarkdown(escapeHtml(line.slice(2)), placeholders)}</p>`);
      continue;
    }

    if (line.startsWith("- ")) {
      closeQuote();
      if (!inList) {
        out.push("<ul>");
        inList = true;
      }
      out.push(`<li>${inlineMarkdown(escapeHtml(line.slice(2)), placeholders)}</li>`);
      continue;
    }

    closeQuote();
    closeList();

    if (line.trim() === "") {
      out.push("");
      continue;
    }
    if (line.startsWith("# ")) out.push(`<h1>${inlineMarkdown(escapeHtml(line.slice(2)), placeholders)}</h1>`);
    else if (line.startsWith("## ")) out.push(`<h2>${inlineMarkdown(escapeHtml(line.slice(3)), placeholders)}</h2>`);
    else out.push(`<p>${inlineMarkdown(escapeHtml(line), placeholders)}</p>`);
  }

  closeQuote();
  closeList();
  return out.join("\n");
}