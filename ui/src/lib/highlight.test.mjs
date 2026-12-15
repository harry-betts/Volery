// node --test ui/src/lib/highlight.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseAnsi } from "./ansi.ts";
import { highlight } from "./highlight.ts";

const strip = (html) => html.replace(/<span class="tok-[a-z]+">|<\/span>/g, "");

test("highlighted code is escaped: only our spans are markup", () => {
  const evil = `<img src=x onerror=alert(1)> "</span><script>x</script>" // <b>`;
  for (const lang of ["js", "rust", "sh", "json", "python", undefined, "nope"]) {
    const html = highlight(evil, lang);
    assert.ok(!/<(?!\/?span)/.test(html), `${lang}: ${html}`);
    assert.equal(
      strip(html)
        .replace(/&lt;/g, "<")
        .replace(/&gt;/g, ">")
        .replace(/&quot;/g, '"')
        .replace(/&amp;/g, "&"),
      evil,
    );
  }
});

test("tokens", () => {
  assert.match(highlight("let x = 42; // hi", "rust"), /tok-keyword">let<.*tok-number">42<.*tok-comment">\/\/ hi</);
  assert.match(highlight('echo "$HOME" # c', "bash"), /tok-string">&quot;\$HOME&quot;<.*tok-comment"># c</);
  assert.match(highlight('{"a": true}', "json"), /tok-attr">&quot;a&quot;<.*tok-literal">true</);
});

test("ansi colours", () => {
  const runs = parseAnsi("plain \u001b[1;32mgreen\u001b[0m done\u001b[K");
  assert.deepEqual(
    runs.map((r) => [r.text, r.fg, !!r.bold]),
    [
      ["plain ", undefined, false],
      ["green", 2, true],
      [" done", undefined, false],
    ],
  );
});
