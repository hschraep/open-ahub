// OSD page (osd.html): renders the "profile-osd" event the backend emits
// when the active profile changed, and the "charge-osd" event when the
// mouse goes on / off the charging dock. The window itself is owned by the
// backend (position, show, auto-hide) — this script only fills the card and
// restarts the one-shot CSS animation.

import { listen } from "@tauri-apps/api/event";
// Self-hosted fonts (@fontsource variable) — no external font CDN (privacy + offline).
import "@fontsource-variable/inter";
import "@fontsource-variable/jetbrains-mono";
import "@fontsource-variable/oswald";
// Generated pan badge for the PUBG Elite theme (vite bundles this in builds).
import panEliteUrl from "./assets/pan-elite.png";

const card = document.getElementById("card");
const labelEl = document.getElementById("osdLabel");
const nameEl = document.getElementById("osdName");
const metaEl = document.getElementById("osdMeta");
const panImg = document.querySelector(".osd-pan-img");
if (panImg) panImg.src = panEliteUrl;

// Restart the animation: drop the class, force reflow, re-add it.
function restartAnimation() {
  card.classList.remove("show");
  void card.offsetWidth;
  card.classList.add("show");
}

function render(payload) {
  const profile = Number(payload?.profile ?? 0);
  const idx = Math.min(Math.max(profile, 0), 7);
  const name = (payload?.name ?? "").trim() || `Profile ${idx + 1}`;
  // The backend resolves the theme assigned to this profile (theme.json) and
  // ships its id with the event; unknown ids match no palette block in
  // osd.html and simply fall back to the default look.
  const theme = String(payload?.theme ?? "").trim();
  document.documentElement.dataset.theme = theme || "default";
  document.documentElement.dataset.charge = "off";
  document.documentElement.dataset.batt = "off";
  labelEl.textContent = "Profile";
  nameEl.textContent = name;
  metaEl.textContent = `${idx + 1} / 8`;
  restartAnimation();
}

// Charging OSD: ⚡ bolt card when the mouse goes on / off the charging dock
// (status-loop transition in live.rs). Same window + theme as the profile
// OSD; data-charge="on" swaps the card icon to the bolt (osd.html).
function renderCharge(payload) {
  const charging = !!payload?.charging;
  const pct = Math.max(0, Math.min(100, Number(payload?.pct ?? 0)));
  const theme = String(payload?.theme ?? "").trim();
  document.documentElement.dataset.theme = theme || "default";
  document.documentElement.dataset.charge = charging ? "on" : "off";
  document.documentElement.dataset.batt = "off";
  labelEl.textContent = "Battery";
  nameEl.textContent = charging ? "Charging" : "Charging stopped";
  metaEl.textContent = `${pct} %`;
  restartAnimation();
}

// Low-battery OSD: red warning card when the battery drops to <= 20 %
// (status-loop trigger in live.rs, once per discharge cycle). Same window
// + theme; data-batt="low" swaps the card icon to the battery glyph.
// payload.full (>= 90 % while charging): "you can unplug" variant in
// charging-yellow with the bolt icon instead.
function renderBattery(payload) {
  const pct = Math.max(0, Math.min(100, Number(payload?.pct ?? 0)));
  const theme = String(payload?.theme ?? "").trim();
  const full = !!payload?.full;
  document.documentElement.dataset.theme = theme || "default";
  document.documentElement.dataset.batt = full ? "full" : "low";
  labelEl.textContent = full ? "Battery" : "Battery low";
  nameEl.textContent = full ? "You can unplug now" : "Charge the mouse";
  metaEl.textContent = `${pct} %`;
  restartAnimation();
}

// Desktop only: pure web (WebHID) mode has no OSD window.
if (window.__TAURI_INTERNALS__) {
  listen("profile-osd", (e) => render(e.payload)).catch(() => {});
  listen("charge-osd", (e) => renderCharge(e.payload)).catch(() => {});
  listen("battery-osd", (e) => renderBattery(e.payload)).catch(() => {});
}
