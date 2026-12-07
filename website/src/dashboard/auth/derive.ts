// Master password -> auth_key, exactly as the Rust client does it (crates/qubit-vault/src/crypto.rs):
//   master   = Argon2id v0x13(password UTF-8, salt, m/t/p from prelogin, 32 bytes)
//   auth_key = HKDF-SHA-256(ikm = master, salt = "qubit/v1/master-key-split", info = "qubit/v1/auth-key", 32 bytes)
// HKDF is extract-then-expand with that salt (hkdf::Hkdf::new(Some(salt), ikm)). The salt arrives and
// the auth_key leaves as standard padded base64. Plain TypeScript (no enums) so Node runs it as-is.
import { argon2id } from "hash-wasm";

export interface KdfParams {
  algorithm: string;
  memory_kib: number;
  iterations: number;
  parallelism: number;
}

const KEY_LEN = 32;
const HKDF_SPLIT_SALT = "qubit/v1/master-key-split";
const INFO_AUTH = "qubit/v1/auth-key";

// Same bounds as KdfParams::is_acceptable, so a hostile server can't make the browser burn memory.
export function kdfAcceptable(p: KdfParams): boolean {
  return (
    p.algorithm === "argon2id" &&
    p.memory_kib >= 19 * 1024 &&
    p.memory_kib <= 4 * 1024 * 1024 &&
    p.iterations >= 2 &&
    p.iterations <= 64 &&
    p.parallelism >= 1 &&
    p.parallelism <= 16
  );
}

export function b64decode(s: string): Uint8Array {
  const bin = atob(s.trim());
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

export function b64encode(bytes: Uint8Array): string {
  let bin = "";
  for (const b of bytes) {
    bin += String.fromCharCode(b);
  }
  return btoa(bin);
}

export async function deriveMasterKey(password: string, salt: Uint8Array, p: KdfParams): Promise<Uint8Array> {
  if (!kdfAcceptable(p)) {
    throw new Error("unsupported KDF parameters");
  }
  if (salt.length < 16) {
    throw new Error("KDF salt too short");
  }
  return argon2id({
    password,
    salt,
    parallelism: p.parallelism,
    iterations: p.iterations,
    memorySize: p.memory_kib,
    hashLength: KEY_LEN,
    outputType: "binary",
  });
}

export async function hkdfSha256(ikm: Uint8Array, salt: string, info: string): Promise<Uint8Array> {
  const enc = new TextEncoder();
  const key = await crypto.subtle.importKey("raw", ikm as BufferSource, "HKDF", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits(
    { name: "HKDF", hash: "SHA-256", salt: enc.encode(salt), info: enc.encode(info) },
    key,
    KEY_LEN * 8,
  );
  return new Uint8Array(bits);
}

export async function deriveAuthKey(password: string, kdfSalt: string, p: KdfParams): Promise<string> {
  const master = await deriveMasterKey(password, b64decode(kdfSalt), p);
  try {
    return b64encode(await hkdfSha256(master, HKDF_SPLIT_SALT, INFO_AUTH));
  } finally {
    master.fill(0);
  }
}
