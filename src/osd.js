// Profile OSD page (osd.html): renders the "profile-osd" event the backend
// emits when the active profile changed. The window itself is owned by the
// backend (position, show, auto-hide) — this script only fills the card and
// restarts the one-shot CSS animation.

import { listen } from "@tauri-apps/api/event";

const card = document.getElementById("card");
const nameEl = document.getElementById("osdName");
const metaEl = document.getElementById("osdMeta");

function render(payload) {
  const profile = Number(payload?.profile ?? 0);
  const idx = Math.min(Math.max(profile, 0), 7);
  const name = (payload?.name ?? "").trim() || `Profile ${idx + 1}`;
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