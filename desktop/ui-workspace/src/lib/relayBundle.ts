import { hasTauriInternals, invokeDesktopCommand } from './tauriBridge';

export const RELAY_BUNDLE_PREFIX = 'vsp-relay://enc1/';
export const RELAY_BUNDLE_AAD = 'vsp-relay-bundle-enc1';
export const RELAY_BUNDLE_VERSION = 1;
export const PBKDF2_ITERATIONS = 210_000;
export const MAX_BUNDLE_LEN = 4096;

export interface RelayServerPin {
  name?: string;
  uri: string;
  server_pubkey_hex?: string;
}

export interface RelayBundlePayload {
  v: number;
  mesh?: string;
  room?: string;
  secret?: string;
  peers?: string[];
  servers?: RelayServerPin[];
}

const HEX64_LOWER = /^[0-9a-f]{64}$/;
const PASSPHRASE_ALPHABET = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789';

export function isValidServerPubkeyHex(value: string): boolean {
  return HEX64_LOWER.test(value);
}

export function generateSharePassphrase(): string {
  const bytes = new Uint8Array(12);
  if (typeof crypto !== 'undefined' && crypto.getRandomValues) {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) bytes[i] = Math.floor(Math.random() * 256);
  }
  let out = '';
  for (let i = 0; i < 12; i += 1) {
    if (i > 0 && i % 4 === 0) out += '-';
    out += PASSPHRASE_ALPHABET[bytes[i] % PASSPHRASE_ALPHABET.length];
  }
  return out;
}

function validatePassphrase(passphrase: string): Uint8Array {
  if (!passphrase || passphrase.length > 256 || /[\u0000-\u001f\u007f]/.test(passphrase)) {
    throw new Error('Invalid passphrase');
  }
  return new TextEncoder().encode(passphrase);
}

function validatePayload(payload: RelayBundlePayload): void {
  if (payload.v !== RELAY_BUNDLE_VERSION) throw new Error('Unsupported bundle version');
  if ((payload.peers?.length ?? 0) > 8 || (payload.servers?.length ?? 0) > 8) {
    throw new Error('Too many servers in bundle');
  }
  for (const s of payload.servers ?? []) {
    if (!s.uri?.trim() || s.uri.length > 256) throw new Error('Invalid server URI');
    if (s.server_pubkey_hex !== undefined && !isValidServerPubkeyHex(s.server_pubkey_hex)) {
      throw new Error('Invalid server_pubkey_hex');
    }
  }
}

function toBase64Url(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 1) binary += String.fromCharCode(bytes[i]);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function fromBase64Url(str: string): Uint8Array {
  if (!str || !/^[A-Za-z0-9_-]+$/.test(str) || str.length % 4 === 1) {
    throw new Error('Invalid base64url encoding');
  }
  const padded = str.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (str.length % 4)) % 4);
  const binary = atob(padded);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) out[i] = binary.charCodeAt(i);
  return out;
}

async function deriveAesKey(passBytes: Uint8Array, salt: Uint8Array, usage: KeyUsage): Promise<CryptoKey> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) throw new Error('WebCrypto unavailable');
  const keyMaterial = await subtle.importKey('raw', passBytes.slice(), 'PBKDF2', false, ['deriveKey']);
  return subtle.deriveKey(
    { name: 'PBKDF2', salt: salt.slice(), iterations: PBKDF2_ITERATIONS, hash: 'SHA-256' },
    keyMaterial,
    { name: 'AES-GCM', length: 256 },
    false,
    [usage],
  );
}

async function encodeLocal(payload: RelayBundlePayload, passphrase: string): Promise<string> {
  const passBytes = validatePassphrase(passphrase);
  validatePayload(payload);
  const salt = new Uint8Array(16);
  const nonce = new Uint8Array(12);
  globalThis.crypto.getRandomValues(salt);
  globalThis.crypto.getRandomValues(nonce);
  const aesKey = await deriveAesKey(passBytes, salt, 'encrypt');
  const plaintext = new TextEncoder().encode(JSON.stringify(payload));
  const aad = new TextEncoder().encode(RELAY_BUNDLE_AAD);
  const ciphertext = new Uint8Array(
    await globalThis.crypto.subtle.encrypt(
      { name: 'AES-GCM', iv: nonce, additionalData: aad, tagLength: 128 },
      aesKey,
      plaintext,
    ),
  );
  const envelope = new Uint8Array(16 + 12 + ciphertext.length);
  envelope.set(salt, 0);
  envelope.set(nonce, 16);
  envelope.set(ciphertext, 28);
  const encoded = RELAY_BUNDLE_PREFIX + toBase64Url(envelope);
  if (encoded.length > MAX_BUNDLE_LEN) throw new Error('Relay bundle exceeds maximum size');
  return encoded;
}

async function decodeLocal(bundle: string, passphrase: string): Promise<RelayBundlePayload> {
  const passBytes = validatePassphrase(passphrase);
  const trimmed = bundle.trim();
  if (trimmed.length > MAX_BUNDLE_LEN || !trimmed.startsWith(RELAY_BUNDLE_PREFIX)) {
    throw new Error('Invalid relay bundle prefix');
  }
  const envelope = fromBase64Url(trimmed.slice(RELAY_BUNDLE_PREFIX.length));
  if (envelope.length <= 16 + 12 + 16) throw new Error('Truncated relay bundle');
  const salt = envelope.slice(0, 16);
  const nonce = envelope.slice(16, 28);
  const ciphertext = envelope.slice(28);
  const aesKey = await deriveAesKey(passBytes, salt, 'decrypt');
  const aad = new TextEncoder().encode(RELAY_BUNDLE_AAD);
  let plaintext: ArrayBuffer;
  try {
    plaintext = await globalThis.crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: nonce, additionalData: aad, tagLength: 128 },
      aesKey,
      ciphertext,
    );
  } catch {
    throw new Error('Failed to decrypt or authenticate relay bundle');
  }
  const payload = JSON.parse(new TextDecoder().decode(plaintext)) as RelayBundlePayload;
  validatePayload(payload);
  return payload;
}

export async function encodeRelayBundle(payload: RelayBundlePayload, passphrase: string): Promise<string> {
  validatePassphrase(passphrase);
  validatePayload(payload);
  if (hasTauriInternals()) {
    return invokeDesktopCommand<string>('encode_relay_bundle', { payload, passphrase });
  }
  return encodeLocal(payload, passphrase);
}

export async function decodeRelayBundle(bundle: string, passphrase: string): Promise<RelayBundlePayload> {
  validatePassphrase(passphrase);
  if (hasTauriInternals()) {
    const decoded = await invokeDesktopCommand<RelayBundlePayload>('decode_relay_bundle', { bundle, passphrase });
    validatePayload(decoded);
    return decoded;
  }
  return decodeLocal(bundle, passphrase);
}
