import { PhoneKeyboardClient } from "./client.js";

// ==================== DOM References ====================
const viewPc = document.getElementById("view-pc");
const viewConnect = document.getElementById("view-connect");
const viewController = document.getElementById("view-controller");

const pcCurrentUrl = document.getElementById("pc-current-url");
const btnCopyOrigin = document.getElementById("btn-copy-origin");
const btnSwitchToMobile = document.getElementById("btn-switch-to-mobile");
const btnSwitchToPc = document.getElementById("btn-switch-to-pc");

const btnStartScan = document.getElementById("btn-start-scan");
const btnStopScan = document.getElementById("btn-stop-scan");
const scannerWrap = document.getElementById("scanner-wrap");
const qrVideo = document.getElementById("qr-video");
const qrScanCanvas = document.getElementById("qr-scan-canvas");
const scanStatus = document.getElementById("scan-status");
const connectError = document.getElementById("connect-error");

const connDot = document.getElementById("conn-dot");
const pcNameLabel = document.getElementById("pc-name-label");
const connSubLabel = document.getElementById("conn-sub-label");
const e2eeBadge = document.getElementById("e2ee-badge");
const btnModeToggle = document.getElementById("btn-mode-toggle");
const btnDisconnect = document.getElementById("btn-disconnect");

const textInput = document.getElementById("text-input");
const btnClearInput = document.getElementById("btn-clear-input");
const btnSyncField = document.getElementById("btn-sync-field");
const btnBulkSend = document.getElementById("btn-bulk-send");
const keybar = document.getElementById("keybar");

const trackpad = document.getElementById("trackpad");
const panelSensitivity = document.getElementById("panel-sensitivity");
const panelShare = document.getElementById("panel-share");
const btnToggleSensitivity = document.getElementById("btn-toggle-sensitivity");
const btnToggleShare = document.getElementById("btn-toggle-share");
const btnCloseShare = document.getElementById("btn-close-share");
const sensitivitySlider = document.getElementById("sensitivity-slider");
const sensitivityValue = document.getElementById("sensitivity-value");
const scrollSlider = document.getElementById("scroll-slider");
const scrollValue = document.getElementById("scroll-value");

const btnMouseLeft = document.getElementById("btn-mouse-left");
const btnMouseDrag = document.getElementById("btn-mouse-drag");
const btnMouseRight = document.getElementById("btn-mouse-right");
const btnFocusKeyboard = document.getElementById("btn-focus-keyboard");

const fileModeSelect = document.getElementById("file-mode-select");
const fileInput = document.getElementById("file-input");
const progressWrap = document.getElementById("transfer-progress-wrap");
const progressFill = document.getElementById("transfer-progress-fill");
const progressText = document.getElementById("transfer-progress-text");
const btnClipSend = document.getElementById("btn-clip-send");
const btnClipGet = document.getElementById("btn-clip-get");
const clipboardResult = document.getElementById("clipboard-result");
const toastEl = document.getElementById("toast");

// ==================== State ====================
let realtimeMode = true;
let isComposing = false;
let lastSyncedText = "";
let dragLocked = false;
let mouseSensitivity = Number(localStorage.getItem("pk_sens") || "1.6");
let scrollSpeed = Number(localStorage.getItem("pk_scroll") || "1.0");
let scanStream = null;
let scanTimer = null;
let toastTimer = null;
let lastObjectUrl = null;

sensitivitySlider.value = String(mouseSensitivity);
sensitivityValue.textContent = `${mouseSensitivity.toFixed(1)}×`;
scrollSlider.value = String(scrollSpeed);
scrollValue.textContent = `${scrollSpeed.toFixed(1)}×`;

// ==================== Helpers ====================
function showToast(msg) {
  toastEl.textContent = msg;
  toastEl.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toastEl.classList.add("hidden"), 2400);
}

function showView(name) {
  viewPc.classList.toggle("hidden", name !== "pc");
  viewConnect.classList.toggle("hidden", name !== "connect");
  viewController.classList.toggle("hidden", name !== "controller");
  if (name !== "connect") {
    stopScanner();
  }
}

function isMobileDevice() {
  const ua = navigator.userAgent || "";
  if (/Android|iPhone|iPad|iPod|Mobile/i.test(ua)) return true;
  if (navigator.maxTouchPoints > 1 && window.innerWidth <= 1024) return true;
  return window.matchMedia("(pointer: coarse)").matches && window.innerWidth <= 900;
}

function parseConnectionParams(input) {
  const trimmed = (input || "").trim();
  if (!trimmed) return null;

  // Try URL or hash fragment: https://.../#r=...&t=...&k=...
  if (trimmed.includes("#") || trimmed.includes("?") || trimmed.startsWith("http")) {
    try {
      const u = trimmed.startsWith("http")
        ? new URL(trimmed)
        : new URL(trimmed, location.origin);
      const hashParams = new URLSearchParams(u.hash.replace(/^#/, ""));
      const queryParams = u.searchParams;
      const roomId = hashParams.get("r") || queryParams.get("r");
      const token = hashParams.get("t") || queryParams.get("t");
      const key = hashParams.get("k") || queryParams.get("k") || "";
      if (roomId && token) {
        return { roomId, token, key };
      }
    } catch {
      // fall through
    }
  }

  // Try bare hash/query string: r=...&t=...&k=...
  if (trimmed.includes("r=") && trimmed.includes("t=")) {
    const params = new URLSearchParams(trimmed.replace(/^[#?]/, ""));
    const roomId = params.get("r");
    const token = params.get("t");
    const key = params.get("k") || "";
    if (roomId && token) return { roomId, token, key };
  }

  // Try JSON QR payload
  if (trimmed.startsWith("{")) {
    try {
      const obj = JSON.parse(trimmed);
      if (obj.r && obj.t) return { roomId: obj.r, token: obj.t, key: obj.k || "" };
      if (obj.room && obj.token) return { roomId: obj.room, token: obj.token, key: obj.key || "" };
    } catch {
      // ignore
    }
  }

  return null;
}

// Grapheme cluster segmentation for safe CJK / emoji diffing
const segmenter =
  typeof Intl !== "undefined" && Intl.Segmenter
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;

function splitGraphemes(str) {
  if (!str) return [];
  if (segmenter) {
    return Array.from(segmenter.segment(str), (s) => s.segment);
  }
  return Array.from(str);
}

function computeDiff(prev, next) {
  const a = splitGraphemes(prev);
  const b = splitGraphemes(next);
  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) {
    prefix++;
  }
  let suffix = 0;
  while (
    suffix < a.length - prefix &&
    suffix < b.length - prefix &&
    a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix++;
  }
  const backspaces = a.length - prefix - suffix;
  const insertText = b.slice(prefix, b.length - suffix).join("");
  return { backspaces, text: insertText, suffix_offset: suffix };
}

// ==================== Client Setup ====================
const client = new PhoneKeyboardClient({
  onStateChange(state, label) {
    connDot.className = `status-dot ${state}`;
    connSubLabel.textContent = label;
  },
  onAuthOk(msg) {
    pcNameLabel.textContent = msg.host_name || "PC";
    e2eeBadge.classList.toggle("hidden", !client.isEncrypted);
    if (msg.accessibility_granted === false) {
      showToast("PC 側でアクセシビリティ許可が必要です");
    }
  },
  onStatus(msg) {
    if (msg.accessibility_granted === false) {
      connSubLabel.textContent = "PC で権限許可が必要";
    }
  },
  onFieldSync(text) {
    if (!realtimeMode || isComposing) return;
    textInput.value = text;
    lastSyncedText = text;
    autoResizeTextarea();
  },
  onClipboardSetOk() {
    showToast("PC のクリップボードに送信しました");
  },
  onClipboardData(data) {
    clipboardResult.classList.remove("hidden");
    clipboardResult.innerHTML = "";
    if (lastObjectUrl) {
      URL.revokeObjectURL(lastObjectUrl);
      lastObjectUrl = null;
    }

    if (data.kind === "empty") {
      clipboardResult.textContent = "PC のクリップボードは空です";
      return;
    }
    if (data.kind === "text") {
      const pre = document.createElement("div");
      pre.textContent = data.text || "";
      const copyBtn = document.createElement("button");
      copyBtn.className = "pill-btn";
      copyBtn.style.marginTop = "8px";
      copyBtn.textContent = "このテキストをコピー";
      copyBtn.addEventListener("click", async () => {
        try {
          await navigator.clipboard.writeText(data.text || "");
          showToast("コピーしました");
        } catch {
          showToast("コピーに失敗しました");
        }
      });
      clipboardResult.append(pre, copyBtn);
      return;
    }
    if (data.kind === "image" && data.blob) {
      lastObjectUrl = URL.createObjectURL(data.blob);
      const img = document.createElement("img");
      img.src = lastObjectUrl;
      const dl = document.createElement("a");
      dl.href = lastObjectUrl;
      dl.download = data.mime === "image/jpeg" ? "clipboard.jpg" : "clipboard.png";
      dl.className = "pill-btn";
      dl.textContent = "画像を保存";
      clipboardResult.append(img, dl);
    }
  },
  onError(msg) {
    connectError.textContent = msg;
    connectError.classList.remove("hidden");
    showToast(msg);
  },
});

async function startConnection(params) {
  connectError.classList.add("hidden");
  showView("controller");
  pcNameLabel.textContent = "接続中...";
  textInput.value = "";
  lastSyncedText = "";
  try {
    await client.connect(params);
  } catch (err) {
    showView("connect");
    connectError.textContent = err instanceof Error ? err.message : "接続に失敗しました";
    connectError.classList.remove("hidden");
  }
}

// ==================== PC View ====================
pcCurrentUrl.textContent = location.origin;
btnCopyOrigin.addEventListener("click", async () => {
  try {
    await navigator.clipboard.writeText(location.origin);
    showToast("URL をコピーしました");
  } catch {
    showToast("コピーに失敗しました");
  }
});
btnSwitchToMobile.addEventListener("click", () => showView("connect"));
btnSwitchToPc.addEventListener("click", () => showView("pc"));

// ==================== QR Scanner ====================
async function openCameraStream() {
  if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
    throw new Error("カメラ API が利用できません（HTTPS でアクセスしてください）");
  }
  try {
    return await navigator.mediaDevices.getUserMedia({
      video: {
        facingMode: { ideal: "environment" },
        width: { ideal: 1280 },
        height: { ideal: 720 },
      },
      audio: false,
    });
  } catch {
    // Fallback for Safari / devices that reject ideal constraints
    return await navigator.mediaDevices.getUserMedia({
      video: true,
      audio: false,
    });
  }
}

async function startScanner() {
  connectError.classList.add("hidden");
  scanStatus.classList.remove("hidden");
  scanStatus.textContent = "カメラを起動中...";

  const hasNativeDetector = "BarcodeDetector" in window;
  const hasJsQr = typeof window.jsQR === "function";
  if (!hasNativeDetector && !hasJsQr) {
    scanStatus.textContent = "QR スキャナーを読み込めませんでした。ページを再読み込みしてください。";
    return;
  }

  try {
    const detector = hasNativeDetector
      ? new window.BarcodeDetector({ formats: ["qr_code"] })
      : null;
    const ctx = qrScanCanvas.getContext("2d", { willReadFrequently: true });

    scanStream = await openCameraStream();
    qrVideo.setAttribute("playsinline", "true");
    qrVideo.setAttribute("autoplay", "true");
    qrVideo.muted = true;
    qrVideo.srcObject = scanStream;
    scannerWrap.classList.remove("hidden");
    await qrVideo.play();
    scanStatus.textContent = "PC 画面の QR コードを枠内に合わせてください";

    let lastDecodeAt = 0;
    const tick = async (now) => {
      if (!scanStream) return;
      if (qrVideo.readyState >= 2 && now - lastDecodeAt >= 120) {
        lastDecodeAt = now;
        let rawValue = null;

        try {
          if (detector) {
            const codes = await detector.detect(qrVideo);
            if (codes.length > 0) {
              rawValue = codes[0].rawValue;
            }
          } else if (ctx && qrVideo.videoWidth > 0 && qrVideo.videoHeight > 0) {
            const scale = Math.min(1, 640 / Math.max(qrVideo.videoWidth, qrVideo.videoHeight));
            const w = Math.floor(qrVideo.videoWidth * scale);
            const h = Math.floor(qrVideo.videoHeight * scale);
            if (qrScanCanvas.width !== w || qrScanCanvas.height !== h) {
              qrScanCanvas.width = w;
              qrScanCanvas.height = h;
            }
            ctx.drawImage(qrVideo, 0, 0, w, h);
            const imageData = ctx.getImageData(0, 0, w, h);
            const result = window.jsQR(imageData.data, w, h, {
              inversionAttempts: "dontInvert",
            });
            if (result && result.data) {
              rawValue = result.data;
            }
          }
        } catch {
          // ignore single frame error
        }

        if (rawValue) {
          const parsed = parseConnectionParams(rawValue);
          if (parsed) {
            stopScanner();
            await startConnection(parsed);
            return;
          }
        }
      }
      scanTimer = requestAnimationFrame(tick);
    };
    scanTimer = requestAnimationFrame(tick);
  } catch (err) {
    stopScanner();
    scanStatus.textContent =
      "カメラへのアクセスが許可されませんでした。ブラウザの設定でカメラを許可するか、標準カメラアプリで QR コードを読み取ってください。";
  }
}

function stopScanner() {
  if (scanTimer) {
    cancelAnimationFrame(scanTimer);
    scanTimer = null;
  }
  if (scanStream) {
    for (const t of scanStream.getTracks()) t.stop();
    scanStream = null;
  }
  qrVideo.srcObject = null;
  scannerWrap.classList.add("hidden");
}

btnStartScan.addEventListener("click", startScanner);
btnStopScan.addEventListener("click", stopScanner);

// ==================== Controller: Text Input ====================
function autoResizeTextarea() {
  textInput.style.height = "auto";
  textInput.style.height = `${Math.min(textInput.scrollHeight, 130)}px`;
}

function updateModeUi() {
  btnModeToggle.textContent = realtimeMode ? "リアルタイム" : "まとめて送信";
  btnModeToggle.classList.toggle("active", !realtimeMode);
  btnBulkSend.classList.toggle("hidden", realtimeMode);
}

btnModeToggle.addEventListener("click", () => {
  realtimeMode = !realtimeMode;
  lastSyncedText = textInput.value;
  updateModeUi();
});

btnClearInput.addEventListener("click", () => {
  textInput.value = "";
  lastSyncedText = "";
  autoResizeTextarea();
  void client.sendJson({ type: "reset_composing" });
});

btnSyncField.addEventListener("click", () => {
  void client.sendJson({ type: "request_field_sync" });
});

btnBulkSend.addEventListener("click", () => {
  const val = textInput.value;
  if (!val) return;
  void client.sendJson({ type: "text", text: val });
  textInput.value = "";
  lastSyncedText = "";
  autoResizeTextarea();
});

textInput.addEventListener("compositionstart", () => {
  isComposing = true;
});

textInput.addEventListener("compositionupdate", () => {
  autoResizeTextarea();
  if (!realtimeMode) return;
  syncDiffNow();
});

textInput.addEventListener("compositionend", () => {
  isComposing = false;
  autoResizeTextarea();
  if (!realtimeMode) return;
  syncDiffNow();
});

textInput.addEventListener("input", () => {
  autoResizeTextarea();
  if (!realtimeMode) return;
  syncDiffNow();
});

textInput.addEventListener("keydown", (ev) => {
  if (!realtimeMode) return;
  if (ev.key === "Backspace" && textInput.value.length === 0) {
    ev.preventDefault();
    void client.sendJson({ type: "key", key: "backspace" });
  } else if (ev.key === "Enter" && !isComposing) {
    ev.preventDefault();
    void client.sendJson({ type: "key", key: "enter" });
    textInput.value = "";
    lastSyncedText = "";
    autoResizeTextarea();
  }
});

function syncDiffNow() {
  const next = textInput.value;
  if (next === lastSyncedText) return;
  const diff = computeDiff(lastSyncedText, next);
  lastSyncedText = next;
  if (diff.backspaces > 0 || diff.text.length > 0) {
    void client.sendJson({
      type: "diff",
      backspaces: diff.backspaces,
      text: diff.text,
      suffix_offset: diff.suffix_offset,
    });
  }
}

// ==================== Special Keys ====================
keybar.addEventListener("click", (ev) => {
  const btn = ev.target.closest("button");
  if (!btn) return;
  const key = btn.dataset.key;
  const shortcut = btn.dataset.shortcut;
  if (key) {
    void client.sendJson({ type: "key", key });
  } else if (shortcut) {
    void client.sendJson({ type: "shortcut", key: shortcut, modifiers: ["meta"] });
  }
});

// ==================== Trackpad Gestures ====================
const pointers = new Map();
let gestureStartTime = 0;
let gestureMoved = false;
let maxPointersInGesture = 0;
let lastTapTime = 0;
let tapDragActive = false;
let lastPinchDist = null;
let pinchFired = false;
let swipe3Start = null;
let swipe3Fired = false;

function getCentroid() {
  let x = 0;
  let y = 0;
  for (const p of pointers.values()) {
    x += p.x;
    y += p.y;
  }
  const n = pointers.size || 1;
  return { x: x / n, y: y / n };
}

function getTwoFingerDistance() {
  const pts = Array.from(pointers.values());
  if (pts.length < 2) return 0;
  return Math.hypot(pts[0].x - pts[1].x, pts[0].y - pts[1].y);
}

trackpad.addEventListener("pointerdown", (ev) => {
  ev.preventDefault();
  trackpad.setPointerCapture(ev.pointerId);
  pointers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });

  if (pointers.size === 1) {
    gestureStartTime = performance.now();
    gestureMoved = false;
    maxPointersInGesture = 1;
    pinchFired = false;
    swipe3Fired = false;

    if (gestureStartTime - lastTapTime < 280 && !dragLocked) {
      tapDragActive = true;
      trackpad.classList.add("dragging");
      void client.sendJson({ type: "mouse_down", button: "left" });
    }
  } else {
    maxPointersInGesture = Math.max(maxPointersInGesture, pointers.size);
    if (pointers.size === 2) {
      lastPinchDist = getTwoFingerDistance();
    } else if (pointers.size === 3) {
      swipe3Start = getCentroid();
    }
  }
});

trackpad.addEventListener("pointermove", (ev) => {
  if (!pointers.has(ev.pointerId)) return;
  ev.preventDefault();

  const prev = pointers.get(ev.pointerId);
  const dx = ev.clientX - prev.x;
  const dy = ev.clientY - prev.y;
  pointers.set(ev.pointerId, { x: ev.clientX, y: ev.clientY });

  if (Math.hypot(dx, dy) > 2.5) {
    gestureMoved = true;
  }

  if (pointers.size === 1) {
    if (dx !== 0 || dy !== 0) {
      void client.sendJson({
        type: "mouse_move",
        dx: dx * mouseSensitivity,
        dy: dy * mouseSensitivity,
      });
    }
  } else if (pointers.size === 2) {
    const dist = getTwoFingerDistance();
    if (lastPinchDist !== null && !pinchFired) {
      const deltaDist = dist - lastPinchDist;
      if (Math.abs(deltaDist) > 48) {
        pinchFired = true;
        void client.sendJson({
          type: "gesture",
          name: deltaDist > 0 ? "pinch_out" : "pinch_in",
        });
        return;
      }
    }
    if (!pinchFired) {
      void client.sendJson({
        type: "mouse_scroll",
        dx: dx * scrollSpeed * 0.5,
        dy: dy * scrollSpeed * 0.5,
      });
    }
  } else if (pointers.size === 3 && swipe3Start && !swipe3Fired) {
    const cur = getCentroid();
    const sdx = cur.x - swipe3Start.x;
    const sdy = cur.y - swipe3Start.y;
    if (Math.hypot(sdx, sdy) > 48) {
      swipe3Fired = true;
      const name =
        Math.abs(sdx) > Math.abs(sdy)
          ? sdx > 0
            ? "swipe3_right"
            : "swipe3_left"
          : sdy > 0
            ? "swipe3_down"
            : "swipe3_up";
      void client.sendJson({ type: "gesture", name });
    }
  }
});

function handlePointerEnd(ev) {
  if (!pointers.has(ev.pointerId)) return;
  pointers.delete(ev.pointerId);

  if (pointers.size < 2) {
    lastPinchDist = null;
  }
  if (pointers.size === 0) {
    const elapsed = performance.now() - gestureStartTime;
    if (tapDragActive) {
      tapDragActive = false;
      trackpad.classList.remove("dragging");
      void client.sendJson({ type: "mouse_up", button: "left" });
    } else if (!gestureMoved && elapsed < 260) {
      if (maxPointersInGesture === 1) {
        lastTapTime = performance.now();
        void client.sendJson({ type: "mouse_click", button: "left", count: 1 });
      } else if (maxPointersInGesture === 2) {
        void client.sendJson({ type: "mouse_click", button: "right", count: 1 });
      } else if (maxPointersInGesture === 3) {
        void client.sendJson({ type: "gesture", name: "tap3" });
      }
    }
  }
}

trackpad.addEventListener("pointerup", handlePointerEnd);
trackpad.addEventListener("pointercancel", handlePointerEnd);

// ==================== Bottom Bar & Panels ====================
btnMouseLeft.addEventListener("click", () => {
  void client.sendJson({ type: "mouse_click", button: "left", count: 1 });
});

btnMouseRight.addEventListener("click", () => {
  void client.sendJson({ type: "mouse_click", button: "right", count: 1 });
});

btnMouseDrag.addEventListener("click", () => {
  dragLocked = !dragLocked;
  btnMouseDrag.classList.toggle("active", dragLocked);
  trackpad.classList.toggle("dragging", dragLocked);
  void client.sendJson({ type: dragLocked ? "mouse_down" : "mouse_up", button: "left" });
});

btnFocusKeyboard.addEventListener("click", () => {
  textInput.focus();
});

btnToggleSensitivity.addEventListener("click", () => {
  const show = panelSensitivity.classList.contains("hidden");
  panelSensitivity.classList.toggle("hidden", !show);
  panelShare.classList.add("hidden");
  btnToggleSensitivity.classList.toggle("active", show);
  btnToggleShare.classList.remove("active");
});

btnToggleShare.addEventListener("click", () => {
  const show = panelShare.classList.contains("hidden");
  panelShare.classList.toggle("hidden", !show);
  panelSensitivity.classList.add("hidden");
  btnToggleShare.classList.toggle("active", show);
  btnToggleSensitivity.classList.remove("active");
});

btnCloseShare.addEventListener("click", () => {
  panelShare.classList.add("hidden");
  btnToggleShare.classList.remove("active");
});

sensitivitySlider.addEventListener("input", () => {
  mouseSensitivity = Number(sensitivitySlider.value);
  sensitivityValue.textContent = `${mouseSensitivity.toFixed(1)}×`;
  localStorage.setItem("pk_sens", String(mouseSensitivity));
});

scrollSlider.addEventListener("input", () => {
  scrollSpeed = Number(scrollSlider.value);
  scrollValue.textContent = `${scrollSpeed.toFixed(1)}×`;
  localStorage.setItem("pk_scroll", String(scrollSpeed));
});

btnDisconnect.addEventListener("click", () => {
  if (dragLocked) {
    dragLocked = false;
    btnMouseDrag.classList.remove("active");
    trackpad.classList.remove("dragging");
    void client.sendJson({ type: "mouse_up", button: "left" });
  }
  client.disconnect(true);
  history.replaceState(null, "", location.pathname);
  showView("connect");
});

// ==================== File & Clipboard Sharing ====================
fileInput.addEventListener("change", async () => {
  const file = fileInput.files?.[0];
  fileInput.value = "";
  if (!file) return;

  progressWrap.classList.remove("hidden");
  progressFill.style.width = "0%";
  progressText.textContent = `送信中: ${file.name}`;

  try {
    const done = await client.sendFile(file, fileModeSelect.value, (received) => {
      const pct = file.size > 0 ? Math.min(100, Math.round((received / file.size) * 100)) : 100;
      progressFill.style.width = `${pct}%`;
      progressText.textContent = `${file.name} (${pct}%)`;
    });
    progressFill.style.width = "100%";
    progressText.textContent = done.pasted
      ? "送信して貼り付けました"
      : done.copied
        ? "送信してコピーしました"
        : "PC に保存しました";
    showToast("ファイル送信が完了しました");
  } catch (err) {
    progressText.textContent = err instanceof Error ? err.message : "送信に失敗しました";
    showToast("ファイル送信に失敗しました");
  }
});

btnClipSend.addEventListener("click", async () => {
  try {
    const text = await navigator.clipboard.readText();
    if (!text) {
      showToast("クリップボードにテキストがありません");
      return;
    }
    await client.sendJson({ type: "clipboard_set_text", text });
  } catch {
    showToast("クリップボード読み取りが許可されませんでした");
  }
});

btnClipGet.addEventListener("click", async () => {
  await client.sendJson({ type: "clipboard_get", accept: ["text", "image"] });
});

// ==================== Initial Routing ====================
function bootstrap() {
  updateModeUi();
  const fromUrl = parseConnectionParams(location.href);
  if (fromUrl) {
    void startConnection(fromUrl);
    return;
  }
  if (isMobileDevice()) {
    showView("connect");
  } else {
    showView("pc");
  }
}

window.addEventListener("hashchange", () => {
  const fromUrl = parseConnectionParams(location.href);
  if (fromUrl) {
    void startConnection(fromUrl);
  }
});

bootstrap();
