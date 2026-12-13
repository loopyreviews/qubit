// Our own menu, submenu, tooltip, modal and toast. Never the browser's select, confirm, alert or
// title tooltip. Surfaces follow ssh/widgets.rs menu_panel() and ssh/modal.rs sheet_frame().
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { Icon, type IconName } from "./icon.tsx";

// ------------------------------------------------------------------------------------------- Menu

interface MenuProps {
  anchor: RefObject<HTMLElement | null>;
  open: boolean;
  onClose: () => void;
  width?: number;
  variant?: "default" | "account";
  align?: "start" | "end";
  label: string;
  children: ReactNode;
}

const MARGIN = 8;

function useAnchoredPosition(anchor: RefObject<HTMLElement | null>, panel: RefObject<HTMLElement | null>, open: boolean, align: "start" | "end") {
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);
  const place = useCallback(() => {
    const a = anchor.current?.getBoundingClientRect();
    const p = panel.current;
    if (!a || !p) {
      return;
    }
    const w = p.offsetWidth;
    const h = p.offsetHeight;
    let left = align === "end" ? a.right - w : a.left;
    left = Math.min(Math.max(MARGIN, left), window.innerWidth - w - MARGIN);
    let top = a.bottom + 6;
    if (top + h > window.innerHeight - MARGIN && a.top - h - 6 > MARGIN) {
      top = a.top - h - 6;
    }
    setPos({ top, left });
  }, [anchor, panel, align]);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [open, place]);
  return pos;
}

function focusables(root: HTMLElement | null) {
  return root ? Array.from(root.querySelectorAll<HTMLElement>("[role^=menuitem]:not([aria-disabled=true])")) : [];
}

function moveFocus(root: HTMLElement | null, dir: 1 | -1) {
  const items = focusables(root);
  if (!items.length) {
    return;
  }
  const i = items.indexOf(document.activeElement as HTMLElement);
  items[(i + dir + items.length) % items.length].focus();
}

export function Menu({ anchor, open, onClose, width, variant = "default", align = "start", label, children }: MenuProps) {
  const panel = useRef<HTMLDivElement>(null);
  const pos = useAnchoredPosition(anchor, panel, open, align);

  useEffect(() => {
    if (!open) {
      return;
    }
    const down = (e: PointerEvent) => {
      const t = e.target as Node;
      if (panel.current?.contains(t) || anchor.current?.contains(t) || (t as Element).closest?.(".menu-flyout")) {
        return;
      }
      onClose();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        onClose();
        anchor.current?.focus();
      }
    };
    document.addEventListener("pointerdown", down);
    document.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("pointerdown", down);
      document.removeEventListener("keydown", key);
    };
  }, [open, onClose, anchor]);

  useEffect(() => {
    if (open && pos) {
      focusables(panel.current)[0]?.focus({ preventScroll: true });
    }
  }, [open, pos]);

  if (!open) {
    return null;
  }
  return createPortal(
    <div
      ref={panel}
      role="menu"
      aria-label={label}
      className={variant === "account" ? `acct-menu ${pos ? "is-open" : ""}` : `menu ${pos ? "is-placed" : ""}`}
      style={{ width: width ?? (variant === "account" ? undefined : 240), top: pos?.top ?? -9999, left: pos?.left ?? -9999 }}
      onKeyDown={(e) => {
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          e.preventDefault();
          moveFocus(panel.current, e.key === "ArrowDown" ? 1 : -1);
        }
      }}
    >
      {children}
    </div>,
    document.body,
  );
}

interface OptionProps {
  icon: IconName;
  iconColor?: string;
  title: string;
  desc?: string;
  selected?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}

export function MenuOption({ icon, iconColor, title, desc, selected, disabled, onSelect }: OptionProps) {
  return (
    <button
      type="button"
      role="menuitemradio"
      aria-checked={!!selected}
      aria-disabled={disabled || undefined}
      className={`menu-option ${selected ? "is-selected" : ""}`}
      onClick={() => !disabled && onSelect()}
    >
      <span className="menu-option-icon" style={iconColor ? { color: iconColor } : undefined}>
        <Icon name={icon} size={14} />
      </span>
      <span className="menu-option-text">
        <span className="menu-option-title">{title}</span>
        {desc ? <span className="menu-option-desc">{desc}</span> : null}
      </span>
      {selected ? <Icon name="check" size={13} className="menu-check" /> : null}
    </button>
  );
}

export function MenuRow({ icon, label, danger, onSelect }: { icon: IconName; label: string; danger?: boolean; onSelect: () => void }) {
  return (
    <button type="button" role="menuitem" className={`menu-row ${danger ? "is-danger" : ""}`} onClick={onSelect}>
      <Icon name={icon} size={13.5} />
      <span>{label}</span>
    </button>
  );
}

export function MenuSeparator() {
  return <div className="menu-sep" role="separator" />;
}

/** A row that opens a side panel: on hover with a mouse, on click or tap otherwise. */
export function Submenu({ icon, label, width = 220, children }: { icon: IconName; label: string; width?: number; children: ReactNode }) {
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number; width?: number } | null>(null);
  const closeTimer = useRef<number | undefined>(undefined);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const a = trigger.current?.getBoundingClientRect();
    const p = panel.current;
    if (!a || !p) {
      return;
    }
    const menu = trigger.current?.closest(".menu")?.getBoundingClientRect() ?? a;
    const w = p.offsetWidth;
    let left = menu.right + 4;
    if (left + w > window.innerWidth - MARGIN) {
      left = menu.left - w - 4;
    }
    if (left < MARGIN) {
      // No room either side (a phone): stack it under the row, as wide as the menu it came from.
      setPos({ top: a.bottom + 4, left: menu.left, width: menu.width });
      return;
    }
    const top = Math.min(a.top - 6, window.innerHeight - p.offsetHeight - MARGIN);
    setPos({ top, left });
  }, [open]);

  const hoverOpen = (e: React.PointerEvent) => {
    if (e.pointerType === "mouse") {
      window.clearTimeout(closeTimer.current);
      setOpen(true);
    }
  };
  const hoverClose = (e: React.PointerEvent) => {
    if (e.pointerType === "mouse") {
      closeTimer.current = window.setTimeout(() => setOpen(false), 160);
    }
  };

  return (
    <div className="menu-group" onPointerEnter={hoverOpen} onPointerLeave={hoverClose}>
      <button
        ref={trigger}
        type="button"
        role="menuitem"
        aria-haspopup="menu"
        aria-expanded={open}
        className={`menu-row ${open ? "is-open" : ""}`}
        onClick={() => setOpen((o) => !o)}
        onKeyDown={(e) => {
          if (e.key === "ArrowRight" || e.key === "Enter") {
            e.preventDefault();
            setOpen(true);
            requestAnimationFrame(() => focusables(panel.current)[0]?.focus());
          }
        }}
      >
        <Icon name={icon} size={13.5} />
        <span>{label}</span>
        <Icon name="chevron-right" size={12} className="menu-row-chev" />
      </button>
      {open
        ? createPortal(
            <div
              ref={panel}
              role="menu"
              aria-label={label}
              className={`menu menu-flyout ${pos ? "is-placed" : ""}`}
              style={{ width: pos?.width ?? width, top: pos?.top ?? -9999, left: pos?.left ?? -9999 }}
              onPointerEnter={hoverOpen}
              onPointerLeave={hoverClose}
              onKeyDown={(e) => {
                if (e.key === "ArrowLeft" || e.key === "Escape") {
                  e.stopPropagation();
                  setOpen(false);
                  trigger.current?.focus();
                } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                  e.preventDefault();
                  moveFocus(panel.current, e.key === "ArrowDown" ? 1 : -1);
                }
              }}
            >
              {children}
            </div>,
            document.body,
          )
        : null}
    </div>
  );
}

// ---------------------------------------------------------------------------------------- Tooltip

/** Our own hover and focus hint, portalled so a clipping parent never cuts it. */
export function Tooltip({ label, children }: { label: string; children: ReactElement }) {
  const wrap = useRef<HTMLSpanElement>(null);
  const [at, setAt] = useState<{ x: number; y: number; below: boolean } | null>(null);
  const show = () => {
    const r = wrap.current?.getBoundingClientRect();
    if (r) {
      const below = r.top < 64;
      setAt({ x: r.left + r.width / 2, y: below ? r.bottom + 6 : r.top - 6, below });
    }
  };
  const hide = () => setAt(null);
  return (
    <span ref={wrap} className="tip-anchor" onPointerEnter={show} onPointerLeave={hide} onFocus={show} onBlur={hide}>
      {children}
      {at
        ? createPortal(
            <span role="tooltip" className={`tooltip ${at.below ? "is-below" : ""}`} style={{ left: clampX(at.x), top: at.y }}>
              {label}
            </span>,
            document.body,
          )
        : null}
    </span>
  );
}

function clampX(x: number) {
  return Math.min(Math.max(x, 170), window.innerWidth - 170);
}

// ------------------------------------------------------------------------------------------ Modal

interface ModalProps {
  open: boolean;
  onClose: () => void;
  title?: string;
  /** Kept for screen readers when the visible heading is part of the body (result screens). */
  srTitle?: string;
  line?: ReactNode;
  width?: number;
  children?: ReactNode;
  footer?: ReactNode;
}

export function Modal({ open, onClose, title, srTitle, line, width = 420, children, footer }: ModalProps) {
  const card = useRef<HTMLDivElement>(null);
  const [shown, setShown] = useState(false);

  useEffect(() => {
    if (!open) {
      setShown(false);
      return;
    }
    const prev = document.activeElement as HTMLElement | null;
    const raf = requestAnimationFrame(() => setShown(true));
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !document.querySelector(".menu")) {
        onClose();
      }
      if (e.key === "Tab" && card.current) {
        trapTab(e, card.current);
      }
    };
    document.addEventListener("keydown", key);
    document.body.classList.add("has-modal");
    requestAnimationFrame(() => {
      const root = card.current;
      const first = root?.querySelector<HTMLElement>("[data-autofocus]") ?? root?.querySelector<HTMLElement>("input") ?? root?.querySelector<HTMLElement>("button");
      first?.focus();
    });
    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener("keydown", key);
      document.body.classList.remove("has-modal");
      prev?.focus?.();
    };
  }, [open, onClose]);

  if (!open) {
    return null;
  }
  return createPortal(
    <div className={`modal-backdrop ${shown ? "is-shown" : ""}`} onPointerDown={(e) => e.target === e.currentTarget && onClose()}>
      <div ref={card} className="modal" role="dialog" aria-modal="true" aria-label={title || srTitle} style={{ width }}>
        {title ? (
          <div className="modal-head">
            <h2 className="modal-title">{title}</h2>
            {line ? <p className="modal-line">{line}</p> : null}
          </div>
        ) : null}
        {children}
        {footer ? <div className="modal-foot">{footer}</div> : null}
      </div>
    </div>,
    document.body,
  );
}

function trapTab(e: KeyboardEvent, root: HTMLElement) {
  const items = Array.from(root.querySelectorAll<HTMLElement>("button:not(:disabled), input, a[href], [tabindex='0']"));
  if (!items.length) {
    return;
  }
  const first = items[0];
  const last = items[items.length - 1];
  if (e.shiftKey && document.activeElement === first) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && document.activeElement === last) {
    e.preventDefault();
    first.focus();
  }
}

// ------------------------------------------------------------------------------------------ Toast

interface ToastData {
  id: number;
  message: string;
  kind: "ok" | "error";
  action?: { label: string; onClick: () => void };
}

const ToastContext = createContext<(t: Omit<ToastData, "id">) => void>(() => {});

export function useToast() {
  return useContext(ToastContext);
}

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toast, setToast] = useState<ToastData | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const show = useCallback((t: Omit<ToastData, "id">) => {
    window.clearTimeout(timer.current);
    setToast({ ...t, id: Date.now() });
    timer.current = window.setTimeout(() => setToast(null), t.action ? 8000 : 4000);
  }, []);
  return (
    <ToastContext.Provider value={show}>
      {children}
      {toast
        ? createPortal(
            <div key={toast.id} className="toast" role={toast.kind === "error" ? "alert" : "status"}>
              <span className={`toast-mark ${toast.kind === "error" ? "is-error" : ""}`}>
                <Icon name={toast.kind === "error" ? "alert-triangle" : "check"} size={12} />
              </span>
              <span className="toast-text">{toast.message}</span>
              {toast.action ? (
                <button
                  type="button"
                  className="btn btn-primary btn-chip"
                  onClick={() => {
                    toast.action?.onClick();
                    setToast(null);
                  }}
                >
                  <span>{toast.action.label}</span>
                </button>
              ) : null}
              <button type="button" className="toast-close" aria-label="Dismiss" onClick={() => setToast(null)}>
                <Icon name="x" size={11.5} />
              </button>
            </div>,
            document.body,
          )
        : null}
    </ToastContext.Provider>
  );
}
