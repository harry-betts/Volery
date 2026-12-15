// Applies the theme before first paint (no flash): the one picked in this
// browser, otherwise the system's. Same rule as src/lib/theme.ts. A separate
// file, not an inline script, so the strict Content-Security-Policy
// (script-src 'self') in deploy/Caddyfile allows it.
(function () {
  var t = null;
  try {
    t = localStorage.getItem("volery-theme");
  } catch (e) {}
  if (t !== "light" && t !== "dark") t = matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
  document.documentElement.dataset.theme = t;
  var m = document.querySelector('meta[name="theme-color"]');
  if (m) m.setAttribute("content", t === "light" ? "#ffffff" : "#161920");
})();
