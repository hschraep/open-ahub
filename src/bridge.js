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

// Live event bridge: each call returns an unsubscribe function.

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

// Backend reopened the device handle after device-lost (re-plug /
// wake-up): reports are coming again. The WebHID mode has no such event.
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

// Firmware update events (desktop mode only): progress during the SMP
// upload + final result/error.
export function onFwProgress(cb) {
  if (!isTauri) return () => {};
  let unlisten = null;
  listen("fw-progress", (e) => cb(e.payload)).then((u) => {
    unlisten = u;
  });
  return () => unlisten && unlisten();
}

export function onFwUpdateDone(cb) {
  if (!isTauri) return () => {};
  let unlisten = null;
  listen("fw-update-done", (e) => cb(e.payload)).then((u) => {
    unlisten = u;
  });
  return () => unlisten && unlisten();
}

export function onFwUpdateFailed(cb) {
  if (!isTauri) return () => {};
  let unlisten = null;
  listen("fw-update-failed", (e) => cb(e.payload)).then((u) => {
    unlisten = u;
  });
  return () => unlisten && unlisten();
}

export { isTauri };
