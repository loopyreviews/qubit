// Every picture in src/assets, by file name. Astro copies each one the build uses to /assets/ with
// a content hash in its name.
import type { ImageMetadata } from "astro";

const files = import.meta.glob<{ default: ImageMetadata }>("../assets/*.{webp,jpg}", { eager: true });

export function image(file: string): ImageMetadata {
  const found = files[`../assets/${file}`];
  if (!found) throw new Error(`No picture src/assets/${file}`);
  return found.default;
}

export const hasImage = (file: string) => `../assets/${file}` in files;

/** A screenshot drawn for both themes: `<name>-light.webp` and `<name>-dark.webp`. */
export function themed(name: string) {
  return { light: image(`${name}-light.webp`), dark: image(`${name}-dark.webp`) };
}
