// A screenshot in the visitor's theme: `<name>-light.webp`, swapped for `<name>-dark.webp` in dark
// mode. Lazy unless `eager`.
import { themed } from "@/lib/site/images";

interface Props {
  name: string;
  alt: string;
  className?: string;
  eager?: boolean;
  priority?: boolean;
}

export default function Picture({ name, alt, className, eager = false, priority = false }: Props) {
  const { light, dark } = themed(name);
  return (
    <picture>
      <source srcSet={dark.src} media="(prefers-color-scheme: dark)" />
      <img
        className={className}
        src={light.src}
        width={light.width}
        height={light.height}
        alt={alt}
        loading={eager || priority ? undefined : "lazy"}
        fetchPriority={priority ? "high" : undefined}
      />
    </picture>
  );
}
