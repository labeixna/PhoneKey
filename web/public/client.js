import { E2eeCipher } from "./crypto.js";

const MAX_IN_FLIGHT = 1024 * 1024; // 1 MiB flow control window (docs/protocol.md 5.3)
const DEFAULT_CHUNK_SIZE = 256 * 1024;

export class PhoneKeyboardClient {
  constructor(handlers) {
    this.handlers = handlers;
    this.ws = null;
    this.cipher = null;
    this.config = null;
    this.authenticated = false;
    this.closedByUser = false;
    this.reconnectTimer = null;
    this.heartbeatTimer = null;
    this.nextTransferId = 1;
    this.activeUploads = new Map(); // id -> { resolveReady, reject, received, notifyProgress }
    this.incomingImage = null; // { id, mime, size, received, chunks }
  }

  get isEncrypted() {
    return this.cipher !== null;
  }

  async connect({ roomId, token, key, deviceName }) {
    this.disconnect(false);
    this.closedByUser = false;
    this.config = {
      roomId: roomId.trim(),
      token: token.trim(),
      key: (key || "").trim(),
      deviceName: deviceName || detectDeviceLabel(),
    };
    this.cipher = this.config.key ? await E2eeCipher.fromBase64Url(this.config.key) : null;
    this._openSocket();
  }

  disconnect(byUser = true) {
    this.closedByUser = byUser;
    this.authenticated = false;
    clearTimeout(this.reconnectTimer);
    clearInterval(this.heartbeatTimer);
    this.reconnectTimer = null;
    this.heartbeatTimer = null;

    for (const up of this.activeUploads.values()) {
      up.reject?.(new Error("接続が切断されました"));
    }
    this.activeUploads.clear();
    this.incomingImage = null;

    if (this.ws) {
      try {
        this.ws.close(1000, "Client disconnect");
      } catch {
        // ignore
      }
      this.ws = null;
    }
  }

  _openSocket() {
    if (!this.config) return;
    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    const wsUrl = `${proto}//${location.host}/ws/room/${encodeURIComponent(
      this.config.roomId
    )}?role=mobile`;

    this.handlers.onStateChange?.("connecting", "中継サーバーへ接続中...");
    const ws = new WebSocket(wsUrl);
    ws.binaryType = "arraybuffer";
    this.ws = ws;

    ws.addEventListener("open", () => {
      this.heartbeatTimer = setInterval(() => {
        if (ws.readyState === WebSocket.OPEN) {
          ws.send('{"relay":"ping"}');
        }
      }, 25000);
    });

    ws.addEventListener("message", async (ev) => {
      if (typeof ev.data === "string") {
        await this._handleTextFrame(ev.data);
      } else if (ev.data instanceof ArrayBuffer) {
        await this._handleBinaryFrame(new Uint8Array(ev.data));
      }
    });

    ws.addEventListener("close", () => {
      clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
      this.authenticated = false;
      if (!this.closedByUser && this.config) {
        this.handlers.onStateChange?.("connecting", "再接続中...");
        this.reconnectTimer = setTimeout(() => this._openSocket(), 2000);
      } else {
        this.handlers.onStateChange?.("disconnected", "切断されました");
      }
    });

    ws.addEventListener("error", () => {
      // close event handles reconnect
    });
  }

  async _handleTextFrame(raw) {
    // Check unencrypted relay control frames first
    let relayControl = null;
    try {
      const obj = JSON.parse(raw);
      if (obj && typeof obj.relay === "string") {
        relayControl = obj;
      }
    } catch {
      return;
    }

    if (relayControl) {
      if (relayControl.relay === "pong") return;
      if (relayControl.relay === "waiting_for_pc") {
        this.authenticated = false;
        this.handlers.onStateChange?.("connecting", "PC クライアントの待機中...");
        return;
      }
      if (relayControl.relay === "peer_joined") {
        this.handlers.onStateChange?.("connecting", "PC を認証中...");
        await this.sendJson({
          type: "auth",
          token: this.config.token,
          device_name: this.config.deviceName,
        });
        return;
      }
      if (relayControl.relay === "peer_left") {
        this.authenticated = false;
        this.handlers.onStateChange?.("connecting", "PC が切断されました（再接続待ち）");
        return;
      }
      return;
    }

    let plainText = raw;
    if (this.cipher) {
      try {
        plainText = await this.cipher.decryptText(raw);
      } catch (err) {
        this.handlers.onError?.("暗号鍵が一致しません（QR を読み直してください）");
        return;
      }
    }

    let msg;
    try {
      msg = JSON.parse(plainText);
    } catch {
      return;
    }

    switch (msg.type) {
      case "auth_ok":
        this.authenticated = true;
        this.handlers.onAuthOk?.(msg);
        this.handlers.onStateChange?.("live", "接続中");
        break;
      case "auth_error":
        this.authenticated = false;
        this.handlers.onError?.(`認証エラー: ${msg.reason || "トークンが一致しません"}`);
        this.disconnect(true);
        break;
      case "status":
        this.handlers.onStatus?.(msg);
        break;
      case "field_sync":
        this.handlers.onFieldSync?.(msg.text || "");
        break;
      case "transfer_ready": {
        const up = this.activeUploads.get(msg.id);
        up?.resolveReady?.(msg.chunk_size || DEFAULT_CHUNK_SIZE);
        break;
      }
      case "transfer_progress": {
        const up = this.activeUploads.get(msg.id);
        if (up) {
          up.received = msg.received;
          up.onProgress?.(msg.received);
          up.notifyProgress?.();
        }
        break;
      }
      case "transfer_done": {
        const up = this.activeUploads.get(msg.id);
        if (up) {
          this.activeUploads.delete(msg.id);
          up.resolveDone?.(msg);
        }
        break;
      }
      case "transfer_error": {
        const up = this.activeUploads.get(msg.id);
        if (up) {
          this.activeUploads.delete(msg.id);
          up.reject?.(new Error(msg.message || msg.code));
        }
        break;
      }
      case "clipboard_set_ok":
        this.handlers.onClipboardSetOk?.();
        break;
      case "clipboard_data":
        if (msg.kind === "image" && msg.id != null) {
          this.incomingImage = {
            id: msg.id,
            mime: msg.mime || "image/png",
            size: msg.size || 0,
            received: 0,
            chunks: [],
          };
        } else {
          this.handlers.onClipboardData?.(msg);
        }
        break;
      case "clipboard_error":
        this.handlers.onError?.(msg.message || "クリップボードエラー");
        break;
      default:
        break;
    }
  }

  async _handleBinaryFrame(rawBytes) {
    let payload = rawBytes;
    if (this.cipher) {
      try {
        payload = await this.cipher.decryptBytes(rawBytes);
      } catch {
        return;
      }
    }
    if (payload.length < 12 || !this.incomingImage) return;
    const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
    const id = view.getUint32(0, false);
    if (id !== this.incomingImage.id) return;

    const data = payload.subarray(12);
    this.incomingImage.chunks.push(data);
    this.incomingImage.received += data.byteLength;

    if (this.incomingImage.received >= this.incomingImage.size) {
      const blob = new Blob(this.incomingImage.chunks, { type: this.incomingImage.mime });
      const result = { kind: "image", mime: this.incomingImage.mime, blob };
      this.incomingImage = null;
      this.handlers.onClipboardData?.(result);
    }
  }

  async sendJson(obj) {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) return false;
    const json = JSON.stringify(obj);
    const frame = this.cipher ? await this.cipher.encryptText(json) : json;
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(frame);
      return true;
    }
    return false;
  }

  async sendBinary(bytes) {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) return false;
    const frame = this.cipher ? await this.cipher.encryptBytes(bytes) : bytes;
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(frame);
      return true;
    }
    return false;
  }

  async sendFile(file, mode, onProgress) {
    if (!this.authenticated) throw new Error("PC に接続されていません");
    const id = this.nextTransferId++;

    let resolveReady;
    let resolveDone;
    let rejectAll;
    const readyPromise = new Promise((res, rej) => {
      resolveReady = res;
      rejectAll = rej;
    });
    const donePromise = new Promise((res, rej) => {
      resolveDone = res;
      const prevRej = rejectAll;
      rejectAll = (err) => {
        prevRej(err);
        rej(err);
      };
    });

    const state = {
      received: 0,
      resolveReady,
      resolveDone,
      reject: rejectAll,
      onProgress,
      notifyProgress: null,
    };
    this.activeUploads.set(id, state);

    await this.sendJson({
      type: "file_begin",
      id,
      name: file.name,
      mime: file.type || "application/octet-stream",
      size: file.size,
      mode: mode || "save",
    });

    const chunkSize = await readyPromise;
    let sent = 0;

    while (sent < file.size) {
      while (sent - state.received >= MAX_IN_FLIGHT) {
        await new Promise((res) => {
          state.notifyProgress = res;
        });
        state.notifyProgress = null;
      }
      const end = Math.min(sent + chunkSize, file.size);
      const sliceBuf = await file.slice(sent, end).arrayBuffer();
      const sliceBytes = new Uint8Array(sliceBuf);

      const frame = new Uint8Array(12 + sliceBytes.byteLength);
      const dv = new DataView(frame.buffer);
      dv.setUint32(0, id, false);
      dv.setBigUint64(4, BigInt(sent), false);
      frame.set(sliceBytes, 12);

      const ok = await this.sendBinary(frame);
      if (!ok) {
        this.activeUploads.delete(id);
        throw new Error("送信中に接続が切れました");
      }
      sent = end;
    }

    await this.sendJson({ type: "file_end", id });
    return donePromise;
  }
}

function detectDeviceLabel() {
  const ua = navigator.userAgent || "";
  if (/iPhone/i.test(ua)) return "iPhone (Browser)";
  if (/iPad/i.test(ua)) return "iPad (Browser)";
  if (/Android/i.test(ua)) return "Android (Browser)";
  return "Browser";
}
