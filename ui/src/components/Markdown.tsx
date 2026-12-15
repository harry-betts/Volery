import DOMPurify from "dompurify";
import { marked } from "marked";
import { memo } from "react";

marked.setOptions({ gfm: true, breaks: false });

// Agent output is untrusted: render Markdown, then sanitise. No raw HTML
// survives, links open in a new tab without referrer.
DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (node.tagName === "A") {
    node.setAttribute("target", "_blank");
    node.setAttribute("rel", "noopener noreferrer nofollow");
  }
});

export const Markdown = memo(function Markdown({ text }: { text: string }) {
  const html = DOMPurify.sanitize(marked.parse(text, { async: false }) as string, {
    FORBID_TAGS: ["style", "img", "iframe", "form", "input", "button"],
    FORBID_ATTR: ["style"],
  });
  return <div className="prose-chat" dangerouslySetInnerHTML={{ __html: html }} />;
});
