// Runs the vault's account creation (WebAssembly) off the main thread so the spinner keeps turning.
import init, { create_account } from "../wasm/qubit_wasm.js";
import type { CreatedAccount } from "./account.ts";

interface Job {
  name: string;
  email: string;
  password: string;
}

self.onmessage = async (e: MessageEvent<Job>) => {
  try {
    await init();
    const account = create_account(e.data.name, e.data.email, e.data.password) as CreatedAccount;
    self.postMessage({ ok: true, account });
  } catch (err) {
    self.postMessage({ ok: false, error: err instanceof Error ? err.message : String(err) });
  }
};
