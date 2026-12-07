// Parity check for the dashboard's account creation (src/wasm, built from crates/qubit-wasm by
// scripts/build-wasm.sh): creates an account with the WebAssembly build exactly as the setup
// wizard's worker does, then checks the RegisterRequest is what the server takes:
//   - the shape and lengths POST /auth/register checks (mock/api.mjs registerProblem),
//   - auth_key equals what the browser's sign-in derives from the password (src/auth/derive.ts,
//     itself checked against the Rust client by verify-kdf.mjs), so the admin can sign in,
//   - the fingerprint equals src/auth/fingerprint.ts over the public keys,
//   - the recovery key has the app's QBT1-XXXX-… format, short passwords are refused.
// The signature and key checks the server runs are a Rust test (qubit-vault registration.rs).
// Run: npm run verify-wasm   (after npm run wasm)
import { readFile } from "node:fs/promises";
import { deriveAuthKey } from "../src/dashboard/auth/derive.ts";
import { keyFingerprint } from "../src/dashboard/auth/fingerprint.ts";
import { MIN_PASSWORD_LEN } from "../src/dashboard/lib/validation.ts";
import { initSync, create_account, min_password_len } from "../src/dashboard/wasm/qubit_wasm.js";
import { registerProblem } from "../mock/api.mjs";

initSync({ module: await readFile(new URL("../src/dashboard/wasm/qubit_wasm_bg.wasm", import.meta.url)) });

let failed = 0;
const check = (name, ok, detail = "") => {
  failed += ok ? 0 : 1;
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok || !detail ? "" : `  (${detail})`}`);
};

const password = "correct horse battery staple";
const started = performance.now();
const acct = create_account("  Ada Lovelace ", " Ada@Example.COM ", password);
const ms = Math.round(performance.now() - started);
const r = acct.register;
console.log(`created in ${ms} ms (Argon2id m=${r.kdf.memory_kib} t=${r.kdf.iterations} p=${r.kdf.parallelism})`);

check("RegisterRequest passes the server's shape checks", registerProblem(r) === null, registerProblem(r));
check("email normalized, name trimmed", r.email === "ada@example.com" && r.name === "Ada Lovelace", `${r.email} ${r.name}`);
check("client default KDF (argon2id 64 MiB, 3 passes, 4 lanes)", JSON.stringify(r.kdf) === JSON.stringify({ algorithm: "argon2id", memory_kib: 65536, iterations: 3, parallelism: 4 }));
check("personal vault 'Personal' with one self-signed grant", r.personal_vault.name === "Personal" && r.personal_vault.grants.length === 1 && r.personal_vault.grants[0].granted_by === r.user_id);
const authKey = await deriveAuthKey(password, r.kdf_salt, r.kdf);
check("auth_key = browser sign-in derivation of the password", authKey === r.auth_key, `${authKey} vs ${r.auth_key}`);
const fp = await keyFingerprint(r.public_keys);
check("fingerprint = keyFingerprint(public_keys)", fp === acct.fingerprint, `${fp} vs ${acct.fingerprint}`);
check("recovery key in the app's format", /^QBT1(-[A-Z2-7]{4}){14}$/.test(acct.recovery_key), acct.recovery_key);
check("min_password_len() matches src/lib/validation.ts", min_password_len() === MIN_PASSWORD_LEN, `${min_password_len()} vs ${MIN_PASSWORD_LEN}`);
let refused = false;
try {
  create_account("A", "a@example.com", "x".repeat(MIN_PASSWORD_LEN - 1));
} catch (e) {
  refused = /at least/.test(String(e?.message ?? e));
}
check("a short password is refused with the vault's message", refused);
const again = create_account("Ada", "ada@example.com", password);
check("every account gets fresh ids, salt and keys", again.register.user_id !== r.user_id && again.register.kdf_salt !== r.kdf_salt && again.recovery_key !== acct.recovery_key);

process.exit(failed ? 1 : 0);
