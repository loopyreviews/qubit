// A new account, made by the vault's own Rust code (qubit_vault::registration, compiled to
// WebAssembly in src/wasm by scripts/build-wasm.sh). Argon2id takes a few seconds, so it runs in a
// short-lived worker; the master password only ever exists in this tab's memory.
import type { RegisterRequest } from "../api/types.ts";

export interface CreatedAccount {
  /** The POST /setup/account (= /auth/register) body. */
  register: RegisterRequest;
  /** QBT1-XXXX-…, as the Mac app shows it. */
  recovery_key: string;
  /** QBT-XXXX-…, the account's key fingerprint. */
  fingerprint: string;
}

export function createAccountInWorker(name: string, email: string, password: string): Promise<CreatedAccount> {
  return new Promise((resolve, reject) => {
    const worker = new Worker(new URL("./account.worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = (e: MessageEvent<{ ok: boolean; account?: CreatedAccount; error?: string }>) => {
      worker.terminate();
      if (e.data.ok && e.data.account) {
        resolve(e.data.account);
      } else {
        reject(new Error(e.data.error ?? "account creation failed"));
      }
    };
    worker.onerror = (e) => {
      worker.terminate();
      reject(new Error(e.message || "account creation failed"));
    };
    worker.postMessage({ name, email, password });
  });
}
