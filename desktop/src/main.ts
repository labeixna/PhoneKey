import "./styles.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import QRCode from "qrcode";

interface ServerStatus {
  host: string;
  port: number;
  token: string;
  host_name: string;
  connected_device: string | null;
  accessibility_granted: boolean;
  realtime_composing: boolean;
  relay_url: string;
  relay_status: string;
  room_id: string;
  web_qr_url: string | null;
  qr_payload: string;
}

const statusDot = document.getElementById("status-dot") as HTMLSpanElement;
const statusText = document.getElementById("status-text") as HTMLSpanElement;
const deviceCaption = document.getElementById("device-caption") as HTMLDivElement;
const relayStatusEl = document.getElementById("relay-status") as HTMLSpanElement;
const relayUrlInput = document.getElementById("relay-url-input") as HTMLInputElement;
const btnSaveRelay = document.getElementById("btn-save-relay") as HTMLButtonElement;
const btnRegen = document.getElementById("btn-regen") as HTMLButtonElement;
const accessibilityBanner = document.getElementById("accessibility-banner") as HTMLElement;
const btnOpenAccessibility = document.getElementById("btn-open-accessibility") as HTMLButtonElement;
const qrCanvas = document.getElementById("qr-canvas") as HTMLCanvasElement;
const btnQuit = document.getElementById("btn-quit") as HTMLButtonElement;
const toggleRealtime = document.getElementById("toggle-realtime") as HTMLInputElement;

let lastQrPayload = "";
let relayInputDirty = false;

async function renderStatus(status: ServerStatus) {
  if (status.connected_device) {
    const cleanName = status.connected_device.replace(/\s*\((BLE|Wi-Fi|Web)\)\s*$/i, "");
    statusDot.className = "dot dot-live";
    statusText.textContent = "接続中";
    statusText.className = "status-label live";
    deviceCaption.textContent = `${cleanName} と接続中`;
  } else {
    statusDot.className = "dot dot-idle";
    statusText.textContent = "待機中";
    statusText.className = "status-label";
    deviceCaption.textContent = status.web_qr_url
      ? "スマホのカメラで読み取って接続"
      : "URL を設定するとブラウザから接続できます";
  }

  relayStatusEl.textContent = status.relay_status;
  if (!relayInputDirty && document.activeElement !== relayUrlInput) {
    relayUrlInput.value = status.relay_url;
  }

  if (status.accessibility_granted) {
    accessibilityBanner.classList.add("hidden");
  } else {
    accessibilityBanner.classList.remove("hidden");
  }

  toggleRealtime.checked = status.realtime_composing;

  if (status.qr_payload !== lastQrPayload) {
    lastQrPayload = status.qr_payload;
    await QRCode.toCanvas(qrCanvas, status.qr_payload, {
      width: 164,
      margin: 1,
      color: { dark: "#111111", light: "#ffffff" },
    });
  }
}

async function fetchStatus() {
  try {
    const status = await invoke<ServerStatus>("get_status");
    await renderStatus(status);
  } catch (err) {
    console.error("Failed to fetch status:", err);
  }
}

btnOpenAccessibility.addEventListener("click", async () => {
  await invoke("open_accessibility_settings");
});

btnQuit.addEventListener("click", async () => {
  await invoke("quit_app");
});

relayUrlInput.addEventListener("input", () => {
  relayInputDirty = true;
});

async function saveRelayUrl() {
  try {
    const status = await invoke<ServerStatus>("set_relay_url", {
      url: relayUrlInput.value,
    });
    relayInputDirty = false;
    await renderStatus(status);
  } catch (err) {
    relayStatusEl.textContent = String(err);
  }
}

btnSaveRelay.addEventListener("click", () => {
  void saveRelayUrl();
});

relayUrlInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") {
    void saveRelayUrl();
  }
});

btnRegen.addEventListener("click", async () => {
  const status = await invoke<ServerStatus>("regenerate_token");
  await renderStatus(status);
});

toggleRealtime.addEventListener("change", async () => {
  const status = await invoke<ServerStatus>("set_realtime_composing", {
    enabled: toggleRealtime.checked,
  });
  await renderStatus(status);
});

window.addEventListener("keydown", (e) => {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "q") {
    void invoke("quit_app");
  }
});

async function init() {
  await listen<ServerStatus>("server-status", (event) => {
    void renderStatus(event.payload);
  });
  await fetchStatus();
  setInterval(() => {
    void fetchStatus();
  }, 3000);
}

void init();
