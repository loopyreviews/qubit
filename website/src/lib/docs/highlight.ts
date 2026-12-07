import type { Element, ElementContent, Root } from "hast";
import { toString } from "hast-util-to-string";
import { createHighlighterCore, type HighlighterCore } from "shiki/core";
import { createJavaScriptRegexEngine } from "shiki/engine/javascript";
import { visit } from "unist-util-visit";
import { THEMES, colorClass } from "./code-theme";

// The languages the docs use. Anything else renders as plain text.
const LANGS: Record<string, string> = { bash: "bash", sh: "bash", shell: "bash", json: "json", yaml: "yaml", yml: "yaml" };

let highlighter: Promise<HighlighterCore> | undefined;

function getHighlighter() {
  highlighter ??= createHighlighterCore({
    themes: [import("shiki/themes/github-light-default.mjs"), import("shiki/themes/github-dark-default.mjs")],
    langs: [import("shiki/langs/bash.mjs"), import("shiki/langs/json.mjs"), import("shiki/langs/yaml.mjs")],
    engine: createJavaScriptRegexEngine(),
  }).catch((error) => {
    highlighter = undefined;
    throw error;
  });
  return highlighter;
}

const ITALIC = 1;
const BOLD = 2;

// One line of tokens as spans whose colours are classes (see code-theme.ts), merging neighbours
// that look the same.
function tokenize(h: HighlighterCore, code: string, lang: string): ElementContent[][] {
  const lines = h.codeToTokensWithThemes(code, { lang, themes: { light: THEMES.light, dark: THEMES.dark } });
  const lightFg = h.getTheme(THEMES.light).fg.toLowerCase();
  const darkFg = h.getTheme(THEMES.dark).fg.toLowerCase();
  return lines.map((tokens) => {
    const out: { cls: string; text: string }[] = [];
    for (const token of tokens) {
      const light = token.variants.light;
      const dark = token.variants.dark;
      const l = (light.color ?? lightFg).toLowerCase();
      const d = (dark.color ?? darkFg).toLowerCase();
      const cls: string[] = [];
      // A token in both themes' default colour inherits it; otherwise it names both colours, so
      // the light one never shows through in the dark theme.
      if (l !== lightFg || d !== darkFg) cls.push(colorClass("l", l), colorClass("d", d));
      const style = light.fontStyle ?? 0;
      if (style > 0 && style & ITALIC) cls.push("i");
      if (style > 0 && style & BOLD) cls.push("b");
      const key = cls.join(" ");
      const last = out[out.length - 1];
      if (last && last.cls === key) last.text += token.content;
      else out.push({ cls: key, text: token.content });
    }
    return out.map(({ cls, text }) =>
      cls
        ? ({ type: "element", tagName: "span", properties: { className: cls.split(" ") }, children: [{ type: "text", value: text }] } as Element)
        : { type: "text", value: text },
    );
  });
}

/**
 * Rehype plugin: highlights every fenced code block. The `pre` keeps its raw code in `data-code`
 * (for the copy button), its language in `data-lang` and the fence's title, if any
 * (```bash deploy/.env), in `data-title`. No style attributes anywhere.
 */
export function rehypeCode() {
  return async (tree: Root) => {
    const pres: Element[] = [];
    visit(tree, "element", (node) => {
      if (node.tagName === "pre") pres.push(node);
    });
    if (pres.length === 0) return;
    const h = await getHighlighter();
    for (const pre of pres) {
      const code = pre.children.find((c): c is Element => c.type === "element" && c.tagName === "code");
      if (!code) continue;
      const classes = (code.properties.className as string[] | undefined) ?? [];
      const lang = classes.find((c) => c.startsWith("language-"))?.slice("language-".length) ?? "text";
      const meta = ((code.data as { meta?: string } | undefined)?.meta ?? "").trim();
      const raw = toString(code).replace(/\n$/, "");
      const grammar = LANGS[lang];
      const lines: ElementContent[][] = grammar ? tokenize(h, raw, grammar) : raw.split("\n").map((t) => [{ type: "text", value: t }]);
      const children: ElementContent[] = [];
      lines.forEach((tokens, i) => {
        children.push({ type: "element", tagName: "span", properties: { className: ["line"] }, children: tokens });
        if (i < lines.length - 1) children.push({ type: "text", value: "\n" });
      });
      pre.properties = { dataCode: raw, dataLang: lang, dataLines: String(lines.length), ...(meta ? { dataTitle: meta } : {}) };
      pre.children = [{ type: "element", tagName: "code", properties: {}, children }];
    }
  };
}
