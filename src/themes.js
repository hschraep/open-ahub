// Theme registry + apply logic. The palettes themselves live in style.css
// (html[data-theme="..."] blocks) and osd.html — this module only names the
// themes for the UI and maps ids onto the document attribute. Adding a theme:
// new entry here + palette block in style.css/osd.html (+ a font link if the
// theme needs one). Persistence is id-based (theme.rs / theme.json), so a new
// theme never requires a backend change.

export const THEMES = [
  {
    id: "default",
    name: "Default",
    desc: "Dark carbon with cyan accents",
    swatch: ["#0a0d13", "#00d4ff"],
  },
  {
    id: "pubg",
    name: "PUBG",
    desc: "Tactical warm dark with amber accents",
    swatch: ["#131009", "#ffa31a"],
  },
  {
    id: "synthwave",
    name: "Synthwave",
    desc: "Neon pink on deep purple",
    swatch: ["#0d0217", "#ff2e97"],
  },
];

export function themeById(id) {
  return THEMES.find((t) => t.id === id) || null;
}

/// Theme id active for a profile: its own assignment, else the default.
/// Mirrors theme::resolve in the Rust backend.
export function resolveThemeId(cfg, profile) {
  if (!cfg) return "default";
  const own = Array.isArray(cfg.profiles) ? cfg.profiles[profile] : "";
  return own || cfg.default_theme || "default";
}

/// Applies a theme to the document. Unknown ids fall back to the default
/// palette (style.css only defines blocks for known themes).
export function applyTheme(id) {
  const known = themeById(id) ? id : "default";
  document.documentElement.dataset.theme = known;
  return known;
}