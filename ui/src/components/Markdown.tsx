import DOMPurify from "dompurify";
import { Marked } from "marked";
import { memo } from "react";
import { highlight } from "../lib/highlight";

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

const marked = new Marked({
  gfm: true,
  breaks: false,
  renderer: {
    // Raw HTML in agent text is shown as text, so it can't imitate the app's own controls.
    html({ text }) {
      return esc(text);
    },
    // Code blocks: highlighted, with the language shown in the corner.
    code({ text, lang }) {
      const l = (lang ?? "").trim().split(/\s+/)[0];
      const body = highlight(text.replace(/\n$/, ""), l);
      return `<pre${l ? ` data-lang="${esc(l)}"` : ""}><code>${body}\n</code></pre>\n`;
    },
  },
});

marked.use({
  renderer: {
    table(token) {
      const cell = (c: (typeof token.header)[number], tag: "th" | "td") => {
        const align = c.align ? ` align="${c.align}"` : "";
        return `<${tag}${align}>${this.parser.parseInline(c.tokens)}</${tag}>`;
      };
      const head = `<tr>${token.header.map((c) => cell(c, "th")).join("")}</tr>`;
      const rows = token.rows.map((r) => `<tr>${r.map((c) => cell(c, "td")).join("")}</tr>`).join("");
      return `<div class="table-wrap"><table><thead>${head}</thead><tbody>${rows}</tbody></table></div>\n`;
    },
  },
});

// Agent output is untrusted: render Markdown, then sanitise. No raw HTML
// survives, links open in a new tab without referrer, and the only inputs
// kept are task-list checkboxes, read-only.
DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A") {
    node.setAttribute("target", "_blank");
    node.setAttribute("rel", "noopener noreferrer nofollow");
  }
  if (node.tagName === "INPUT") {
    if (node.getAttribute("type") !== "checkbox") node.remove();
    else node.setAttribute("disabled", "");
  }
});

/** Agent Markdown as sanitised HTML. */
export function renderMarkdown(text: string): string {
  return DOMPurify.sanitize(marked.parse(text, { async: false }) as string, {
    FORBID_TAGS: ["style", "img", "iframe", "form", "button", "textarea", "select"],
    FORBID_ATTR: ["style"],
    ALLOWED_ATTR: ["href", "title", "class", "type", "checked", "disabled", "align", "data-lang", "start", "colspan", "rowspan"],
  });
}

export const Markdown = memo(function Markdown({ text, className }: { text: string; className?: string }) {
  return <div className={className ?? "prose-chat"} dangerouslySetInnerHTML={{ __html: renderMarkdown(text) }} />;
});
