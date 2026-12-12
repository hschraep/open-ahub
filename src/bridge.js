import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  invoke as webInvoke,
  registerStatusListener,
  registerLostListener,
} from "./hid-web.js";

const isTauri = typeof window !== "undefined" && !!window.__TAURI_INTERNALS__;

export async function invoke(cmd, args = {}) {
  return isTauri ? tauriInvoke(cmd, args) : webInvoke(cmd, args);
}

// Live-Event-Bridge: liefert jeweils eine unsubscribe-Funktion zurück.

export function onDeviceStatus(cb) {
  if (isTauri) {
    let unlisten = null;
    listen("device-status", (e) => cb(e.payload)).then((u) => {
      unlisten = u;
    });
    return () => unlisten && unlisten();
  }
  return registerStatusListener(cb);
}

export function onActiveProfile(cb) {
  if (!isTauri) return () => {};
  let unlisten = null;
  listen("active-profile", (e) => cb(e.payload)).then((u) => {
    unlisten = u;
  });
  return () => unlisten && unlisten();
}

export function onDeviceLost(cb) {
  if (isTauri) {
    let unlisten = null;
    listen("device-lost", () => cb()).then((u) => {
      unlisten = u;
    });
    return () => unlisten && unlisten();
  }
  return registerLostListener(cb);
}

// Backend hat den Gerät-Handle nach device-lost neu geöffnet (Re-Plug /
// Aufwachen): Reports kommen wieder. Im WebHID-Modus gibt es das Event nicht.
export function onDeviceFound(cb) {
  if (isTauri) {
    let unlisten = null;
    listen("device-found", () => cb()).then((u) => {
      unlisten = u;
    });
    return () => unlisten && unlisten();
  }
  return () => {};
}

export function onAutoSwitchFailed(cb) {
  if (!isTauri) return () => {};
  let unlisten = null;
  listen("autoswitch-failed", (e) => cb(e.payload)).then((u) => {
    unlisten = u;
  });
  return () => unlisten && unlisten();
}

export function onAutostartChanged(cb) {
  if (!isTauri) return () => {};
  let unlisten = null;
  listen("autostart-changed", (e) => cb(e.payload)).then((u) => {
    unlisten = u;
  });
  return () => unlisten && unlisten();
}

export { isTauri };
