// The organization's plan (like Loopy's PlanSummary) over the website's two plan cards.
import { useEffect, useState } from "react";
import { api, errorMessage } from "../api/client.ts";
import type { Billing, Org, UrlResponse } from "../api/types.ts";
import { Badge, Button, type BadgeTone } from "../components/controls.tsx";
import { Icon } from "../components/icon.tsx";
import { useToast } from "../components/overlay.tsx";
import { Bone, Card, ErrorLine, PageHeader, useResource } from "../components/page.tsx";
import { money, plural, shortDate } from "../lib/format.ts";
import { navigate, orgPath } from "../router.ts";
import { Spinner } from "../components/controls.tsx";

const POLL_MS = 1500;
const POLL_FOR_MS = 30_000;

const STATUS: Partial<Record<NonNullable<Billing["status"]>, { label: string; tone: BadgeTone }>> = {
  trialing: { label: "TRIAL", tone: "blue" },
  past_due: { label: "PAST DUE", tone: "orange" },
  unpaid: { label: "UNPAID", tone: "red" },
  incomplete: { label: "INCOMPLETE", tone: "orange" },
  paused: { label: "PAUSED", tone: "grey" },
  canceled: { label: "CANCELED", tone: "red" },
};

export function BillingPage({ org }: { org: Org }) {
  const toast = useToast();
  const billing = useResource(() => api<Billing>(`/orgs/${org.id}/billing`), [org.id]);
  const [confirming, setConfirming] = useState(() => new URLSearchParams(location.search).get("checkout") === "success");
  const [opening, setOpening] = useState(false);

  // Back from Stripe: drop ?checkout=canceled at once; for success, poll until the webhook lands.
  useEffect(() => {
    const result = new URLSearchParams(location.search).get("checkout");
    if (result === "canceled") {
      navigate(orgPath(org.id, "billing"), { replace: true });
    }
  }, [org.id]);

  useEffect(() => {
    if (!confirming) {
      return;
    }
    const started = Date.now();
    let stop = false;
    const tick = async () => {
      if (stop) {
        return;
      }
      try {
        const b = await api<Billing>(`/orgs/${org.id}/billing`);
        billing.set(() => b);
        if (b.plan === "business") {
          finish();
          return;
        }
      } catch {
        // Keep polling; a blip shouldn't end the wait.
      }
      if (Date.now() - started >= POLL_FOR_MS) {
        toast({ kind: "error", message: "Still confirming the payment. Refresh in a minute." });
        finish();
        return;
      }
      window.setTimeout(tick, POLL_MS);
    };
    const finish = () => {
      stop = true;
      setConfirming(false);
      navigate(orgPath(org.id, "billing"), { replace: true });
    };
    const first = window.setTimeout(tick, POLL_MS);
    return () => {
      stop = true;
      window.clearTimeout(first);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [confirming, org.id]);

  useEffect(() => {
    if (billing.data && !billing.data.enabled) {
      navigate(orgPath(org.id, "members"), { replace: true });
    }
  }, [billing.data, org.id]);

  const open = async (kind: "checkout" | "portal") => {
    setOpening(true);
    try {
      const { url } = await api<UrlResponse>(`/orgs/${org.id}/billing/${kind}`, { method: "POST", body: {} });
      // Stripe's hosted pages, or our own page (a self-hosted test double); never anything else.
      const target = new URL(url, location.origin);
      if (target.protocol !== "https:" && target.origin !== location.origin) {
        throw new Error("unexpected billing URL");
      }
      location.assign(target.toString());
    } catch (e) {
      setOpening(false);
      toast({ kind: "error", message: errorMessage(e) });
    }
  };

  const b = billing.data;
  return (
    <>
      <PageHeader title="Billing" />
      {billing.error ? (
        <Card>
          <ErrorLine>{errorMessage(billing.error)}</ErrorLine>
        </Card>
      ) : !b ? (
        <BillingSkeleton />
      ) : (
        <>
          <PlanSummary b={b} confirming={confirming} opening={opening} onOpen={(k) => void open(k)} />
          <PlanCards b={b} />
        </>
      )}
    </>
  );
}

function PlanSummary({ b, confirming, opening, onOpen }: { b: Billing; confirming: boolean; opening: boolean; onOpen: (k: "checkout" | "portal") => void }) {
  const business = b.plan === "business";
  // A subscription that ended has already dropped the org to Free, which says it all.
  const status = b.status && !(b.status === "canceled" && !business) ? STATUS[b.status] : undefined;
  const price = b.price_cents != null ? `${money(b.price_cents, b.currency)}/mo` : null;
  const limit = b.member_limit;

  let line: string | null = null;
  if (business && b.source === "subscription") {
    const when = b.period_end ? shortDate(b.period_end) : null;
    const renews = when && !b.cancel_at_period_end && (b.status === "active" || b.status === "trialing") ? `Renews ${when}` : null;
    line = [price, renews].filter(Boolean).join(" · ") || null;
  } else if (!business) {
    line = limit != null ? `${b.members} of ${plural(limit, "member")}` : plural(b.members, "member");
  }

  let note: string | null = null;
  if (b.source === "override") {
    note = "Qubit set this plan for your organization.";
  } else if (!b.can_manage) {
    note = "Only owners and admins can change the plan.";
  }

  let action = null;
  if (confirming) {
    action = (
      <span className="confirming">
        <Spinner size={13} />
        Confirming
      </span>
    );
  } else if (b.can_manage && b.source !== "override") {
    if (!business) {
      action = (
        <Button tone="primary" busy={opening} onClick={() => onOpen("checkout")}>
          Upgrade
        </Button>
      );
    } else if (b.source === "subscription" && b.has_customer) {
      action = (
        <Button tone="secondary" busy={opening} onClick={() => onOpen("portal")}>
          Manage
        </Button>
      );
    }
  }

  const ratio = !business && limit ? Math.min(1, b.members / limit) : null;
  return (
    <Card className="plan-summary">
      <div className="plan-summary-main">
        <div className="plan-summary-title">
          <h2>{business ? "Business" : "Free"}</h2>
          {status ? <Badge tone={status.tone}>{status.label}</Badge> : null}
          {b.cancel_at_period_end && b.period_end && b.status !== "canceled" ? (
            <Badge tone="orange">{`ENDS ${shortDate(b.period_end).replace(/,.*$/, "").toUpperCase()}`}</Badge>
          ) : null}
        </div>
        {line ? <p className="plan-summary-line">{line}</p> : null}
        {ratio != null ? (
          <span className="meter" aria-hidden="true">
            <span className={`meter-fill ${ratio >= 1 ? "is-full" : ratio >= 0.8 ? "is-high" : ""}`} style={{ width: `${Math.max(ratio, 0.04) * 100}%` }} />
          </span>
        ) : null}
        {note ? <p className="plan-summary-note">{note}</p> : null}
      </div>
      {action ? <div className="plan-summary-action">{action}</div> : null}
    </Card>
  );
}

const FREE_CHECKS = ["Kubernetes and SSH", "Unlimited clusters and hosts", "End-to-end encrypted vault", "Sync across your Macs", "Qubit Cloud or self-hosted"];
const BUSINESS_CHECKS = ["Shared vaults", "Members, invites and roles", "Access policies", "Audit log", "SSH certificate authority"];

function PlanCards({ b }: { b: Billing }) {
  const limit = b.member_limit ?? 1;
  const price = b.price_cents != null ? money(b.price_cents, b.currency) : "$60";
  return (
    <div className="plan-cards">
      <PlanCard
        name="Free"
        forWhom="For personal vaults"
        price="$0"
        per="forever"
        note={`For ${plural(limit, "member")}`}
        checks={FREE_CHECKS}
        current={b.plan === "free"}
      />
      <PlanCard
        name="Business"
        forWhom="For teams and organizations"
        price={price}
        per="per month"
        note={`For ${limit + 1} or more members`}
        plus="Everything in Free, plus"
        checks={BUSINESS_CHECKS}
        current={b.plan === "business"}
      />
    </div>
  );
}

function PlanCard(p: { name: string; forWhom: string; price: string; per: string; note: string; plus?: string; checks: string[]; current: boolean }) {
  return (
    <article className={`plan-card ${p.current ? "is-current" : ""}`}>
      <div className="plan-card-head">
        <h3>{p.name}</h3>
        {p.current ? <Badge tone="green">CURRENT</Badge> : null}
      </div>
      <p className="plan-card-for">{p.forWhom}</p>
      <p className="plan-card-price">
        <b>{p.price}</b>
        <span>{p.per}</span>
      </p>
      <p className="plan-card-note">{p.note}</p>
      {p.plus ? <p className="plan-card-plus">{p.plus}</p> : null}
      <ul className="checks">
        {p.checks.map((c) => (
          <li key={c}>
            <span className="check-dot">
              <Icon name="check" size={12} />
            </span>
            {c}
          </li>
        ))}
      </ul>
    </article>
  );
}

function BillingSkeleton() {
  return (
    <div aria-busy="true" aria-label="Loading">
      <Card className="plan-summary">
        <div className="plan-summary-main">
          <Bone w={120} h={20} />
          <Bone w={160} h={11} />
        </div>
        <Bone w={84} h={30} round />
      </Card>
      <div className="plan-cards">
        {[0, 1].map((i) => (
          <article key={i} className="plan-card">
            <Bone w={90} h={22} />
            <Bone w={160} h={11} />
            <Bone w={110} h={40} />
            {[0, 1, 2, 3, 4].map((j) => (
              <Bone key={j} w={`${70 - j * 6}%`} h={11} />
            ))}
          </article>
        ))}
      </div>
    </div>
  );
}
