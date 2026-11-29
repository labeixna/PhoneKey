// AES-256-GCM E2EE helper compatible with Rust `aes-gcm` crate.
// Wire format:
//   Text frame:   JSON string `{"e":"<base64(nonce12 || ciphertext+tag)>"}`
//   Binary frame: ArrayBuffer of `nonce12 || ciphertext+tag`

const NONCE_LEN = 12;

export function base64UrlToBytes(input) {
  const padded = input.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((input.length + 3) % 4);
  const bin = atob(padded);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

export function bytesToBase64(bytes) {
  let bin = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
}

export function base64ToBytes(b64) {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

export class E2eeCipher {
  constructor(cryptoKey) {
    this.key = cryptoKey;
  }

  static async fromBase64Url(keyStr) {
    if (!keyStr) return null;
    const raw = base64UrlToBytes(keyStr.trim());
    if (raw.length !== 32) {
      throw new Error("暗号鍵の長さが不正です");
    }
    const key = await crypto.subtle.importKey("raw", raw, { name: "AES-GCM" }, false, [
      "encrypt",
      "decrypt",
    ]);
    return new E2eeCipher(key);
  }

  async encryptBytes(plainBytes) {
    const nonce = crypto.getRandomValues(new Uint8Array(NONCE_LEN));
    const cipherBuf = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv: nonce },
      this.key,
      plainBytes
    );
    const cipherBytes = new Uint8Array(cipherBuf);
    const out = new Uint8Array(NONCE_LEN + cipherBytes.length);
    out.set(nonce, 0);
    out.set(cipherBytes, NONCE_LEN);
    return out;
  }

  async decryptBytes(payloadBytes) {
    if (payloadBytes.length <= NONCE_LEN) {
      throw new Error("暗号化フレームが短すぎます");
    }
    const nonce = payloadBytes.subarray(0, NONCE_LEN);
    const cipher = payloadBytes.subarray(NONCE_LEN);
    const plainBuf = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: nonce },
      this.key,
      cipher
    );
    return new Uint8Array(plainBuf);
  }

  async encryptText(text) {
    const encoded = new TextEncoder().encode(text);
    const encrypted = await this.encryptBytes(encoded);
    return JSON.stringify({ e: bytesToBase64(encrypted) });
  }

  async decryptText(rawText) {
    const parsed = JSON.parse(rawText);
    if (typeof parsed?.e !== "string") {
      throw new Error("暗号化エンベロープが不正です");
    }
    const plain = await this.decryptBytes(base64ToBytes(parsed.e));
    return new TextDecoder().decode(plain);
  }
}
