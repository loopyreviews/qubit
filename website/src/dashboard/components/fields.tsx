// Filled pill fields as ssh/widgets.rs field(): optional icon, red ring when invalid, the error as a
// red line directly under the field (a column, never beside it).
import { useEffect, useId, useRef, useState, type InputHTMLAttributes, type ReactNode } from "react";
import { Icon, type IconName } from "./icon.tsx";
import { Menu, MenuOption } from "./overlay.tsx";

interface FieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "onChange"> {
  label: string;
  icon?: IconName;
  error?: string | null;
  value: string;
  onChange: (v: string) => void;
  trailing?: ReactNode;
  hideLabel?: boolean;
}

export function TextField({ label, icon, error, value, onChange, trailing, hideLabel, className, ...rest }: FieldProps) {
  const id = useId();
  const errId = `${id}-err`;
  return (
    <div className={`field ${className ?? ""}`}>
      <label htmlFor={id} className={hideLabel ? "sr-only" : "field-label"}>
        {label}
      </label>
      <div className={`field-box ${error ? "is-invalid" : ""}`}>
        {icon ? <Icon name={icon} size={13} className="field-icon" /> : null}
        <input
          id={id}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          aria-invalid={!!error || undefined}
          aria-describedby={error ? errId : undefined}
          {...rest}
        />
        {trailing}
      </div>
      {error ? (
        <p id={errId} className="field-error">
          {error}
        </p>
      ) : null}
    </div>
  );
}

export function PasswordField(props: Omit<FieldProps, "type" | "trailing">) {
  const [visible, setVisible] = useState(false);
  return (
    <TextField
      {...props}
      type={visible ? "text" : "password"}
      trailing={
        <button
          type="button"
          className="field-trailing"
          aria-label={visible ? "Hide password" : "Show password"}
          aria-pressed={visible}
          onClick={() => setVisible((v) => !v)}
        >
          <Icon name={visible ? "eye-off" : "eye"} size={14} />
        </button>
      }
    />
  );
}

/** The one search field: filled pill with the magnifier at its left edge. */
export function SearchField({ label, value, onChange, placeholder }: { label: string; value: string; onChange: (v: string) => void; placeholder?: string }) {
  return (
    <div className="search">
      <Icon name="search" size={13} className="search-icon" />
      <input type="search" aria-label={label} placeholder={placeholder ?? "Search"} value={value} onChange={(e) => onChange(e.target.value)} />
    </div>
  );
}

export interface PickerOption<T extends string> {
  value: T;
  icon: IconName;
  iconColor?: string;
  title: string;
  desc?: string;
}

/** Dropdown trigger (visible fill at rest, rotating chevron) over our own menu. */
export function Picker<T extends string>({
  label,
  value,
  options,
  onChange,
  searchable = false,
}: {
  label: string;
  value: T;
  options: PickerOption<T>[];
  onChange: (v: T) => void;
  /** A search field on top of the menu, for long lists. */
  searchable?: boolean;
}) {
  const trigger = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const current = options.find((o) => o.value === value) ?? options[0];
  const id = useId();
  const q = query.trim().toLowerCase();
  const shown = q ? options.filter((o) => o.title.toLowerCase().includes(q) || o.desc?.toLowerCase().includes(q)) : options;
  const choose = (v: T) => {
    onChange(v);
    setOpen(false);
    trigger.current?.focus();
  };

  useEffect(() => {
    if (!open || !searchable) {
      return;
    }
    setQuery("");
    // After the menu has placed itself and focused its first option.
    const raf = requestAnimationFrame(() => requestAnimationFrame(() => search.current?.focus({ preventScroll: true })));
    return () => cancelAnimationFrame(raf);
  }, [open, searchable]);

  return (
    <div className="field">
      <span id={id} className="field-label">
        {label}
      </span>
      <button
        ref={trigger}
        type="button"
        className={`picker ${open ? "is-open" : ""}`}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-labelledby={id}
        onClick={() => setOpen((o) => !o)}
      >
        <span className="picker-value">
          <span style={current.iconColor ? { color: current.iconColor } : undefined} className="picker-icon">
            <Icon name={current.icon} size={13} />
          </span>
          {current.title}
        </span>
        <Icon name="chevron-down" size={12} className="picker-chev" />
      </button>
      <Menu anchor={trigger} open={open} onClose={() => setOpen(false)} label={label} width={Math.max(300, trigger.current?.offsetWidth ?? 0)}>
        {searchable ? (
          <div className="menu-search">
            <div className="search">
              <Icon name="search" size={13} className="search-icon" />
              <input
                ref={search}
                type="search"
                aria-label={`Search ${label.toLowerCase()}`}
                placeholder="Search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && shown[0]) {
                    e.preventDefault();
                    choose(shown[0].value);
                  }
                }}
              />
            </div>
          </div>
        ) : null}
        {shown.map((o) => (
          <MenuOption
            key={o.value}
            icon={o.icon}
            iconColor={o.iconColor}
            title={o.title}
            desc={o.desc}
            selected={o.value === value}
            onSelect={() => choose(o.value)}
          />
        ))}
        {searchable && !shown.length ? <span className="menu-empty">No matches</span> : null}
      </Menu>
    </div>
  );
}

/** A segmented switch: one pill slides to the chosen tab. */
export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: T;
  options: { value: T; label: string; icon?: ReactNode }[];
  onChange: (v: T) => void;
}) {
  const i = Math.max(
    0,
    options.findIndex((o) => o.value === value),
  );
  return (
    <div
      className="segmented"
      role="tablist"
      aria-label={label}
      style={{
        ["--seg-n" as string]: options.length,
        ["--seg-i" as string]: i,
      }}
    >
      <span className="segmented-pill" aria-hidden="true" />
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="tab"
          aria-selected={o.value === value}
          className={`segmented-tab ${o.value === value ? "is-active" : ""}`}
          onClick={() => onChange(o.value)}
          onKeyDown={(e) => {
            if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
              e.preventDefault();
              const next = options[(i + (e.key === "ArrowRight" ? 1 : options.length - 1)) % options.length];
              onChange(next.value);
              const tabs = e.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>("[role=tab]");
              tabs?.[options.indexOf(next)]?.focus();
            }
          }}
        >
          {o.icon}
          <span>{o.label}</span>
        </button>
      ))}
    </div>
  );
}

/** Our own checkbox: a row with a drawn check, never the browser's. */
export function CheckRow({ checked, onChange, children }: { checked: boolean; onChange: (v: boolean) => void; children: ReactNode }) {
  return (
    <button type="button" role="checkbox" aria-checked={checked} className={`check-row ${checked ? "is-checked" : ""}`} onClick={() => onChange(!checked)}>
      <span className="check-box" aria-hidden="true">
        {checked ? <Icon name="check" size={11} /> : null}
      </span>
      <span>{children}</span>
    </button>
  );
}
