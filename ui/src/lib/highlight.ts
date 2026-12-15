// A small syntax highlighter for code blocks: comments, strings, numbers,
// keywords and a few more per language family. Output is escaped HTML with
// `tok-*` classes (styled in styles.css); it never passes code through as HTML.

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

type Lang = { kw: Set<string>; lit?: Set<string>; line?: string[]; block?: [string, string][]; str: string[]; types?: boolean; vars?: boolean; json?: boolean };

const words = (s: string) => new Set(s.split(/\s+/).filter(Boolean));

const C_LIKE = "if else for while do switch case break continue return goto default struct enum union typedef static const extern sizeof void";
const JS_KW =
  "async await break case catch class const continue debugger default delete do else export extends finally for from function get if import in instanceof interface let new of return set static super switch this throw try type typeof var void while with yield implements enum declare readonly as satisfies keyof namespace abstract private protected public";
const LANGS: Record<string, Lang> = {
  js: { kw: words(JS_KW), lit: words("true false null undefined NaN Infinity"), line: ["//"], block: [["/*", "*/"]], str: ['"', "'", "`"], types: true },
  rust: {
    kw: words(
      "as async await break const continue crate dyn else enum extern fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait type unsafe use where while",
    ),
    lit: words("true false None Some Ok Err"),
    line: ["//"],
    block: [["/*", "*/"]],
    str: ['"'],
    types: true,
  },
  py: {
    kw: words(
      "and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield match case",
    ),
    lit: words("True False None self"),
    line: ["#"],
    str: ['"', "'"],
    types: true,
  },
  go: {
    kw: words("break case chan const continue default defer else fallthrough for func go goto if import interface map package range return select struct switch type var"),
    lit: words("true false nil iota"),
    line: ["//"],
    block: [["/*", "*/"]],
    str: ['"', "'", "`"],
    types: true,
  },
  c: {
    kw: words(
      C_LIKE + " auto register volatile inline restrict class public private protected virtual template typename namespace using new delete try catch throw nullptr this operator",
    ),
    lit: words("true false NULL nullptr"),
    line: ["//"],
    block: [["/*", "*/"]],
    str: ['"', "'"],
    types: true,
  },
  java: {
    kw: words(
      "abstract assert break case catch class const continue default do else enum extends final finally for if implements import instanceof interface native new package private protected public return static super switch synchronized this throw throws try void volatile while var val fun when object override data sealed",
    ),
    lit: words("true false null"),
    line: ["//"],
    block: [["/*", "*/"]],
    str: ['"', "'"],
    types: true,
  },
  sh: {
    kw: words("if then else elif fi for while until do done case esac in function return local export readonly unset shift exit set source alias sudo"),
    line: ["#"],
    str: ['"', "'"],
    vars: true,
  },
  sql: {
    kw: words(
      "select from where and or not insert into values update set delete create table index view drop alter add join left right inner outer on group by order having limit offset as distinct union all primary key foreign references null is in like between case when then else end",
    ),
    line: ["--"],
    block: [["/*", "*/"]],
    str: ["'", '"'],
  },
  yaml: { kw: new Set(), lit: words("true false null yes no on off"), line: ["#"], str: ['"', "'"] },
  toml: { kw: new Set(), lit: words("true false"), line: ["#"], str: ['"', "'"] },
  json: { kw: new Set(), lit: words("true false null"), str: ['"'], json: true },
  css: { kw: new Set(), line: [], block: [["/*", "*/"]], str: ['"', "'"] },
};
const ALIAS: Record<string, string> = {
  javascript: "js",
  jsx: "js",
  ts: "js",
  tsx: "js",
  typescript: "js",
  mjs: "js",
  cjs: "js",
  rs: "rust",
  python: "py",
  golang: "go",
  cpp: "c",
  "c++": "c",
  h: "c",
  hpp: "c",
  cs: "c",
  csharp: "c",
  kotlin: "java",
  kt: "java",
  scala: "java",
  swift: "java",
  bash: "sh",
  shell: "sh",
  zsh: "sh",
  console: "sh",
  shellsession: "sh",
  fish: "sh",
  powershell: "sh",
  ps1: "sh",
  dockerfile: "sh",
  yml: "yaml",
  jsonc: "json",
  json5: "json",
  scss: "css",
  less: "css",
  postgres: "sql",
  sqlite: "sql",
  mysql: "sql",
};

export function languageOf(lang: string | undefined): string | null {
  const l = (lang ?? "").toLowerCase().trim();
  if (!l) return null;
  return LANGS[l] ? l : (ALIAS[l] ?? null);
}

const wrap = (cls: string, s: string) => `<span class="tok-${cls}">${esc(s)}</span>`;

/** Highlighted HTML for `code` in `lang`, or escaped plain text for languages it doesn't know. */
export function highlight(code: string, lang: string | undefined): string {
  const key = languageOf(lang);
  const L = key ? LANGS[key] : undefined;
  if (!L) return esc(code);
  let out = "";
  let i = 0;
  const n = code.length;
  const at = (s: string) => code.startsWith(s, i);
  while (i < n) {
    const ch = code[i];
    // Comments
    const lc = L.line?.find(at);
    if (lc && !(key === "sh" && lc === "#" && i > 0 && /[^\s;|&(]/.test(code[i - 1]))) {
      const end = code.indexOf("\n", i);
      const e = end < 0 ? n : end;
      out += wrap("comment", code.slice(i, e));
      i = e;
      continue;
    }
    const bc = L.block?.find(([o]) => at(o));
    if (bc) {
      const end = code.indexOf(bc[1], i + bc[0].length);
      const e = end < 0 ? n : end + bc[1].length;
      out += wrap("comment", code.slice(i, e));
      i = e;
      continue;
    }
    // Strings (a Rust lifetime like 'a isn't one: Rust only quotes with ")
    if (L.str.includes(ch)) {
      let j = i + 1;
      while (j < n && code[j] !== ch && !(ch !== "`" && code[j] === "\n")) j += code[j] === "\\" && !(key === "sh" && ch === "'") ? 2 : 1;
      const s = code.slice(i, Math.min(j + 1, n));
      // JSON keys read better in another colour than values.
      const isKey = L.json && /^\s*:/.test(code.slice(j + 1, j + 8));
      out += wrap(isKey ? "attr" : "string", s);
      i = Math.min(j + 1, n);
      continue;
    }
    // Shell variables
    if (L.vars && ch === "$") {
      const m = /^\$(\{[^}]*\}|[A-Za-z_][A-Za-z0-9_]*|[0-9@#?*!$-])/.exec(code.slice(i));
      if (m) {
        out += wrap("var", m[0]);
        i += m[0].length;
        continue;
      }
    }
    // Numbers
    if (/[0-9]/.test(ch) && !/[A-Za-z0-9_]/.test(code[i - 1] ?? "")) {
      const m = /^(0x[0-9a-fA-F_]+|[0-9][0-9_]*(\.[0-9_]+)?([eE][+-]?[0-9]+)?)[a-zA-Z0-9]*/.exec(code.slice(i))!;
      out += wrap("number", m[0]);
      i += m[0].length;
      continue;
    }
    // Words
    if (/[A-Za-z_@]/.test(ch)) {
      const m = /^[@A-Za-z_][A-Za-z0-9_]*!?/.exec(code.slice(i))!;
      const w = m[0];
      const next = code.slice(i + w.length).match(/^\s*\(/);
      const kw = key === "sql" ? L.kw.has(w.toLowerCase()) : L.kw.has(w);
      if (kw) out += wrap("keyword", w);
      else if (L.lit?.has(w)) out += wrap("literal", w);
      else if (key === "yaml" || key === "toml" ? /^\s*[:=]/.test(code.slice(i + w.length)) && /(^|\n)\s*(- )?$/.test(code.slice(0, i)) : false) out += wrap("attr", w);
      else if (next || w.endsWith("!")) out += wrap("fn", w);
      else if (L.types && /^[A-Z][A-Za-z0-9]*[a-z]/.test(w)) out += wrap("type", w);
      else out += esc(w);
      i += w.length;
      continue;
    }
    out += esc(ch);
    i++;
  }
  return out;
}
