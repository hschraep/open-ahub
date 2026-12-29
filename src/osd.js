// Profile OSD page (osd.html): renders the "profile-osd" event the backend
// emits when the active profile changed. The window itself is owned by the
// backend (position, show, auto-hide) — this script only fills the card and
// restarts the one-shot CSS animation.

import { listen } from "@tauri-apps/api/event";
// Generated pan badge for the PUBG Elite theme (vite bundles this in builds).
import panEliteUrl from "./assets/pan-elite.png";

const card = document.getElementById("card");
const nameEl = document.getElementById("osdName");
const metaEl = document.getElementById("osdMeta");
const panImg = document.querySelector(".osd-pan-img");
if (panImg) panImg.src = panEliteUrl;

function render(payload) {
  const profile = Number(payload?.profile ?? 0);
  const idx = Math.min(Math.max(profile, 0), 7);
  const name = (payload?.name ?? "").trim() || `Profile ${idx + 1}`;
  // The backend resolves the theme assigned to this profile (theme.json) and
  // ships its id with the event; unknown ids match no palette block in
  // osd.html and simply fall back to the default look.
  const theme = String(payload?.theme ?? "").trim();
  document.documentElement.dataset.theme = theme || "default";
  nameEl.textContent = name;
  metaEl.textContent = `${idx + 1} / 8`;
  // Restart the animation: drop the class, force reflow, re-add it.
  card.classList.remove("show");
  void card.offsetWidth;
  card.classList.add("show");
}

// Desktop only: pure web (WebHID) mode has no OSD window.
if (window.__TAURI_INTERNALS__) {
  listen("profile-osd", (e) => render(e.payload)).catch(() => {});
}