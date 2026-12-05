// The page frame every screen shares: the title left with the page's action on the same line
// (ssh/widgets.rs page_header without the count), then a card of rows (list_page).
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { Icon, type IconName } from "./icon.tsx";

export function PageHeader({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <header className="page-header">
      <h1 className="page-title">{title}</h1>
      {children ? <div className="page-actions">{children}</div> : null}
    </header>
  );
}

export function Card({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={`card ${className ?? ""}`}>{children}</div>;
}

export function SectionTitle({ children }: { children: ReactNode }) {
  return <h2 className="section-title">{children}</h2>;
}

export function EmptyState({ icon, title, line, action }: { icon: IconName; title: string; line?: string; action?: ReactNode }) {
  return (
    <div className="empty">
      <Icon name={icon} size={26} className="empty-icon" />
      <p className="empty-title">{title}</p>
      {line ? <p className="empty-line">{line}</p> : null}
      {action ? <div className="empty-action">{action}</div> : null}
    </div>
  );
}

export function ErrorLine({ children }: { children: ReactNode }) {
  return (
    <p className="error-line" role="alert">
      {children}
    </p>
  );
}

// ----------------------------------------------------------------------------------- Skeletons

export function Bone({ w, h = 12, round }: { w: number | string; h?: number; round?: boolean }) {
  return <span className={`bone ${round ? "is-round" : ""}`} style={{ width: w, height: h }} />;
}

/** Row skeleton shaped like a member, invite or audit row. */
export function RowsSkeleton({ rows = 4, avatar = 30, twoLines = true }: { rows?: number; avatar?: number; twoLines?: boolean }) {
  return (
    <div className="rows" aria-busy="true" aria-label="Loading">
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="row row-skeleton" style={{ minHeight: twoLines ? 52 : 40 }}>
          <Bone w={avatar} h={avatar} round />
          <span className="row-main">
            <Bone w={`${38 - (i % 3) * 7}%`} h={11} />
            {twoLines ? <Bone w={`${26 - (i % 2) * 6}%`} h={9} /> : null}
          </span>
          <Bone w={56} h={10} />
        </div>
      ))}
    </div>
  );
}

// ------------------------------------------------------------------------------------- Loading

export interface Resource<T> {
  data: T | null;
  error: unknown;
  loading: boolean;
  reload: () => Promise<void>;
  set: (fn: (prev: T | null) => T | null) => void;
}

export function useResource<T>(load: (() => Promise<T>) | null, deps: unknown[]): Resource<T> {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [loading, setLoading] = useState(!!load);
  const gen = useRef(0);
  const loader = useRef(load);
  loader.current = load;

  const reload = useCallback(async () => {
    const fn = loader.current;
    if (!fn) {
      setLoading(false);
      return;
    }
    const mine = ++gen.current;
    try {
      const v = await fn();
      if (mine === gen.current) {
        setData(v);
        setError(null);
      }
    } catch (e) {
      if (mine === gen.current) {
        setError(e);
      }
    } finally {
      if (mine === gen.current) {
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    setData(null);
    setError(null);
    setLoading(!!loader.current);
    void reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  return { data, error, loading, reload, set: (fn) => setData((p) => fn(p)) };
}
