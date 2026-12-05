// Compact audit rows: action as a mono pill, who, what, when, from where.
import { useState } from "react";
import { api, ApiError, errorMessage } from "../api/client.ts";
import type { AuditEvent, Org } from "../api/types.ts";
import { SearchField } from "../components/fields.tsx";
import { Card, EmptyState, ErrorLine, PageHeader, RowsSkeleton, useResource } from "../components/page.tsx";
import { ago } from "../lib/format.ts";
import { Tooltip } from "../components/overlay.tsx";

export function AuditPage({ org }: { org: Org }) {
  const events = useResource(() => api<{ events: AuditEvent[] }>(`/orgs/${org.id}/audit?limit=500`).then((p) => p.events), [org.id]);
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const rows = (events.data ?? []).filter((e) => !q || `${e.actor_email} ${e.action} ${e.target} ${e.ip ?? ""}`.toLowerCase().includes(q));
  const forbidden = events.error instanceof ApiError && events.error.status === 403;

  return (
    <>
      <PageHeader title="Audit log">
        <SearchField label="Search events" value={query} onChange={setQuery} />
      </PageHeader>
      <Card>
        {events.loading ? (
          <RowsSkeleton rows={8} avatar={0} twoLines={false} />
        ) : forbidden ? (
          <EmptyState icon="lock" title="Owners and admins only" />
        ) : events.error ? (
          <ErrorLine>{errorMessage(events.error)}</ErrorLine>
        ) : rows.length === 0 ? (
          <EmptyState icon="history" title={q ? "No events match" : "No events yet"} />
        ) : (
          <div className="rows">
            {rows.map((e) => (
              <div key={e.id} className="row row-audit">
                <span className="mono-pill">{e.action}</span>
                <span className="audit-actor">{e.actor_email}</span>
                <span className="audit-target">{e.target}</span>
                <span className="audit-ip">{e.ip ?? ""}</span>
                <Tooltip label={new Date(e.at).toLocaleString()}>
                  <span className="audit-time" tabIndex={0}>
                    {ago(e.at)}
                  </span>
                </Tooltip>
              </div>
            ))}
          </div>
        )}
      </Card>
    </>
  );
}
