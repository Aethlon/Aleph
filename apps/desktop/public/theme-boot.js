// Pre-paint theme bootstrap for both entry points.
//
// This used to live as an inline <script> in index.html and agent.html. Tauri
// injects the CSP from tauri.conf.json as a meta tag, and its script-src is
// `'self' 'wasm-unsafe-eval'` with no 'unsafe-inline', so in the packaged app
// those inline blocks were silently refused and the borderless transparent
// window flashed white on every launch. A classic (non-module, non-async)
// external script still runs before first paint and is allowed by 'self'.
(function () {
  try {
    var stored = localStorage.getItem("haru-storage");
    var state = stored ? JSON.parse(stored).state : null;
    var theme = (state && state.theme) || "dark";
    var isLight =
      theme === "light" ||
      theme.endsWith("-light") ||
      theme.endsWith("-latte") ||
      theme.endsWith("-day") ||
      theme.endsWith("-dawn");

    var bg = isLight ? "#f4f4f5" : "#09090B";
    var text = isLight ? "#18181b" : "#E4E4E7";
    var dim = isLight ? "#a1a1aa" : "#52525B";
    var surface = isLight ? "#ffffff" : "#121214";
    var border = isLight ? "rgba(0,0,0,0.06)" : "rgba(255,255,255,0.06)";
    var bar = isLight ? "rgba(0,0,0,0.12)" : "rgba(255,255,255,0.12)";

    var root = document.documentElement;
    root.style.background = bg;
    root.style.color = text;
    root.style.colorScheme = isLight ? "light" : "dark";

    var splash = document.getElementById("haru-splash");
    if (splash) {
      splash.style.background = bg;
      splash.style.color = text;
    }

    var s = document.createElement("style");
    s.textContent =
      "#haru-splash { background:" +
      bg +
      "; color:" +
      text +
      "; }" +
      ".splash-title { color:" +
      text +
      "; }" +
      ".splash-sub { color:" +
      dim +
      "; }" +
      ".splash-surface { background:" +
      surface +
      "; border-color:" +
      border +
      "; }" +
      ".splash-bar { background:" +
      bar +
      "; }";
    document.head.appendChild(s);
  } catch (e) {
    // A malformed or unavailable store must never block boot.
  }
})();
