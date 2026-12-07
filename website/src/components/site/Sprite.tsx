// Every icon on the site as <symbol>s, drawn once per page and used with <use href="#…">.
import { SYMBOLS } from "./sprite-symbols";

const html = SYMBOLS.replace(/>\s+</g, "><").trim();

export default function Sprite() {
  return <svg className="sprite" aria-hidden="true" focusable="false" dangerouslySetInnerHTML={{ __html: html }} />;
}
