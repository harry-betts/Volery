# 0002 — UI stack details

- **Status:** accepted, 2026-12-15 (M0)

- React 19 + Vite 8 + TypeScript 7 + Tailwind CSS 4, static SPA.
- Routing: `react-router` (library mode) instead of TanStack Router named in DESIGN.md §5.2 — simpler for a handful of routes; revisit if typed search params become important.
- Fonts: **Inter** (UI, with cv01/cv05/cv08/cv11/ss03/zero for unambiguous 1/l/I/0) and **JetBrains Mono** (commands/output), both self-hosted via `@fontsource-variable` (no third-party font requests). Base 15px; chat text 15.5px / 1.7 line height, capped at 72 characters per line for readability.
- Themes: semantic CSS variables (`--bg`, `--surface`, `--fg`, `--muted`, `--accent`…) with dark (default) and light sets; components never use raw colours.
- The Rust core runs in a Web Worker (`ui/src/core/`); the UI only talks to the `Core` interface so Tauri can provide a native implementation later.
