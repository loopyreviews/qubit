import type { KdfParams } from "./derive.ts";

// One short-lived worker per sign-in; the password only ever exists in this tab's memory.
export function deriveInWorker(password: string, kdfSalt: string, kdf: KdfParams): Promise<string> {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL("./kdf.worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = (e: MessageEvent<{ ok: boolean; authKey?: string; error?: string }>) => {
      worker.terminate();
      if (e.data.ok && e.data.authKey) {
        resolve(e.data.authKey);
      } else {
        reject(new Error(e.data.error ?? "key derivation failed"));
      }
    };
    worker.onerror = (e) => {
      worker.terminate();
      reject(new Error(e.message || "key derivation failed"));
    };
    worker.postMessage({ password, kdfSalt, kdf });
  });
}
