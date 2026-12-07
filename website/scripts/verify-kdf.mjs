// Checks the browser's sign-in derivation against vectors printed by the Rust client
// (qubit_vault::crypto::derive_password_keys and key_fingerprint, see kdf-vectors.json).
// Run: npm run verify-kdf   (Node 23.6+ runs the TypeScript sources directly)
import { readFile } from "node:fs/promises";
import { deriveAuthKey } from "../src/dashboard/auth/derive.ts";
import { keyFingerprint } from "../src/dashboard/auth/fingerprint.ts";

const vectors = JSON.parse(await readFile(new URL("./kdf-vectors.json", import.meta.url), "utf8"));
let failed = 0;

for (const v of vectors.auth_keys) {
  const started = performance.now();
  const js = await deriveAuthKey(v.password, v.kdf_salt, v.kdf);
  const ms = Math.round(performance.now() - started);
  const ok = js === v.auth_key;
  failed += ok ? 0 : 1;
  console.log(`${ok ? "ok  " : "FAIL"} auth_key m=${v.kdf.memory_kib} t=${v.kdf.iterations} p=${v.kdf.parallelism} (${ms} ms)`);
  console.log(`     rust ${v.auth_key}`);
  console.log(`     js   ${js}`);
}

const fp = await keyFingerprint(vectors.fingerprint.public_keys);
const fpOk = fp === vectors.fingerprint.fingerprint;
failed += fpOk ? 0 : 1;
console.log(`${fpOk ? "ok  " : "FAIL"} fingerprint rust ${vectors.fingerprint.fingerprint} js ${fp}`);

process.exit(failed ? 1 : 0);
