// An icon from <Sprite />. `line` icons are stroked (most of them); `solid` ones are filled
// (platform and brand marks); `bare` takes only the classes you pass.
interface Props {
  name: string;
  kind?: "line" | "solid" | "bare";
  className?: string;
  label?: string;
}

export default function Icon({ name, kind = "line", className, label }: Props) {
  const base = kind === "line" ? "ico ico-line" : kind === "solid" ? "ico" : null;
  const cls = [base, className].filter(Boolean).join(" ");
  return (
    <svg className={cls || undefined} role={label ? "img" : undefined} aria-label={label} aria-hidden={label ? undefined : "true"}>
      <use href={`#i-${name}`} />
    </svg>
  );
}
