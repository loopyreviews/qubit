// The account's key fingerprint, as crypto::key_fingerprint computes it: SHA-256 over a label and
// each public key (u32 big-endian length, then bytes), first 10 bytes as "QBT-XXXX-XXXX-XXXX-XXXX-XXXX".
import { b64decode } from "./derive.ts";

export interface PublicKeys {
  kem_x25519: string;
  kem_mlkem768: string;
  sig_ed25519: string;
  sig_mldsa65: string;
}

const LABEL = "qubit/v1/fingerprint";

export async function keyFingerprint(pk: PublicKeys): Promise<string> {
  const parts = [pk.kem_x25519, pk.kem_mlkem768, pk.sig_ed25519, pk.sig_mldsa65].map(b64decode);
  const label = new TextEncoder().encode(LABEL);
  const total = label.length + parts.reduce((n, p) => n + 4 + p.length, 0);
  const buf = new Uint8Array(total);
  buf.set(label, 0);
  let at = label.length;
  for (const p of parts) {
    new DataView(buf.buffer).setUint32(at, p.length, false);
    buf.set(p, at + 4);
    at += 4 + p.length;
  }
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", buf));
  const hex = Array.from(digest.slice(0, 10), (b) => b.toString(16).padStart(2, "0").toUpperCase()).join("");
  const groups = [0, 1, 2, 3, 4].map((i) => hex.slice(i * 4, i * 4 + 4));
  return `QBT-${groups.join("-")}`;
}
