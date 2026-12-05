// Runs Argon2id + HKDF off the main thread so the sign-in button's spinner keeps turning.
import { deriveAuthKey, type KdfParams } from "./derive.ts";

interface Job {
  password: string;
  kdfSalt: string;
  kdf: KdfParams;
}

self.onmessage = async (e: MessageEvent<Job>) => {
  try {
    const authKey = await deriveAuthKey(e.data.password, e.data.kdfSalt, e.data.kdf);
    self.postMessage({ ok: true, authKey });
  } catch (err) {
    self.postMessage({ ok: false, error: err instanceof Error ? err.message : String(err) });
  }
};
