// The site's icons as <symbol>s, drawn once per page and used with <use href="#…">. The home page
// carries every symbol; other pages only the ones they use, so the sprite doesn't outweigh their
// text (an SEO audit flagged the ratio). npm test checks every <use> on every page has its symbol.
import { SYMBOLS } from "./sprite-symbols";

// What pages other than the home page use: the header and footer, post and landing bodies, the
// download page, plus the account menu's icons, which account-menu.ts adds after load.
const SUB_PAGE_ICONS = new Set([
  "mark",
  "wordmark",
  "i-apple",
  "i-windows",
  "i-linux",
  "i-ubuntu",
  "i-github",
  "i-arrow",
  "i-check",
  "i-chev",
  "i-down",
  "i-file-code",
  "i-rocket",
  "i-user",
  "i-logout",
]);

const compact = (s: string) => s.replace(/>\s+</g, "><").trim();
const full = compact(SYMBOLS);
const sub = [...SYMBOLS.matchAll(/<symbol id="([\w-]+)"[\s\S]*?<\/symbol>/g)]
  .filter((m) => SUB_PAGE_ICONS.has(m[1]))
  .map((m) => compact(m[0]))
  .join("");

export default function Sprite({ home = false }: { home?: boolean }) {
  return (
    <svg className="sprite" aria-hidden="true" focusable="false" dangerouslySetInnerHTML={{ __html: home ? full : sub }} />
  );
}
