// Applies the saved theme before first paint (no flash). A separate file, not
// an inline script, so the strict Content-Security-Policy (script-src 'self')
// in deploy/Caddyfile allows it.
try {
  document.documentElement.dataset.theme = localStorage.getItem("volery-theme") ?? "dark";
} catch {
  document.documentElement.dataset.theme = "dark";
}
