// Code blocks are highlighted on the server with shiki, but the CSP blocks style attributes, so a
// token carries its colours as classes instead: `l-<hex>` for the light theme and `d-<hex>` for the
// dark one. src/styles/docs/code-colors.css defines every class the two themes can produce; it is
// generated from these themes by `node src/lib/docs/generate-code-css.ts`, so rerun that after
// changing them.

export const THEMES = { light: "github-light-default", dark: "github-dark-default" } as const;

export function colorClass(theme: "l" | "d", color: string): string {
  return `${theme}-${color.replace("#", "").toLowerCase()}`;
}
