import { headers } from "next/headers";

// The request's CSP nonce, set by src/proxy.ts. Reading it also makes the page render per request,
// which Next needs to put the nonce on its own scripts.
export async function nonce(): Promise<string | undefined> {
  return (await headers()).get("x-nonce") ?? undefined;
}
