// The site's icons as <symbol>s, drawn once per page and used with <use href="#…">. The home page
// carries every symbol; other pages only the ones they use, so the sprite doesn't outweigh their
// text (an SEO audit flagged the ratio). npm test checks every <use> on every page has its symbol.
import { SYMBOLS } from "./sprite-symbols";

// What every page other than the home page uses: the header and footer, post and landing bodies,
// plus the account menu's icons, which account-menu.ts adds after load. A page that needs more,
// like the download page's platform logos, passes them as `extra`.
const SUB_PAGE_ICONS = ["mark", "wordmark", "i-arrow", "i-check", "i-chev", "i-down", "i-user", "i-logout"];

const compact = (s: string) => s.replace(/>\s+</g, "><").trim();
const full = compact(SYMBOLS);
const byId = new Map(
  [...SYMBOLS.matchAll(/<symbol id="([\w-]+)"[\s\S]*?<\/symbol>/g)].map((m) => [m[1], compact(m[0])] as const),
);

export default function Sprite({ home = false, extra = [] }: { home?: boolean; extra?: string[] }) {
  const html = home ? full : [...new Set([...SUB_PAGE_ICONS, ...extra])].map((id) => byId.get(id) ?? "").join("");
  return <svg className="sprite" aria-hidden="true" focusable="false" dangerouslySetInnerHTML={{ __html: html }} />;
}
