import { useEffect, useState } from "react";
import { api, errorMessage } from "../api/client.ts";
import type { Billing, Org, UrlResponse } from "../api/types.ts";
import { Badge, Button, Spinner, type BadgeTone } from "../components/controls.tsx";
import { Icon } from "../components/icon.tsx";
import { useToast } from "../components/overlay.tsx";
import { Bone, Card, ErrorLine, PageHeader, useResource } from "../components/page.tsx";
import { money, plural, shortDate } from "../lib/format.ts";
import { navigate, orgPath } from "../router.ts";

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
      // Keep polling after a transient failure, but ignore responses after leaving this organization.
      const b = await api<Billing>(`/orgs/${org.id}/billing`).catch(() => null);
      if (stop) {
        return;
      }
      if (b) {
        billing.set(() => b);
        if (b.plan === "business") {
          finish();
          return;
        }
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
    <div className="billing">
      <PageHeader title="Billing" />
      {billing.error ? (
        <Card className="billing-row">
          <ErrorLine>{errorMessage(billing.error)}</ErrorLine>
          <Button onClick={() => void billing.reload()} busy={billing.loading}>Retry</Button>
        </Card>
      ) : !b?.enabled ? (
        <BillingSkeleton />
      ) : (
        <PlanSummary org={org} b={b} confirming={confirming} opening={opening} onOpen={open} />
      )}
    </div>
  );
}

const FREE_FEATURES = ["Kubernetes and SSH", "Unlimited clusters and hosts", "End-to-end encrypted vault", "Sync across devices", "Qubit Cloud or self-hosted"];
const TEAM_FEATURES = ["Shared vaults", "Member invites and roles", "Access policies", "Audit log", "SSH certificate authority"];

function Features({ items }: { items: string[] }) {
  return (
    <ul className="billing-features">
      {items.map((item) => (
        <li key={item}><Icon name="check" size={15} />{item}</li>
      ))}
    </ul>
  );
}

interface PlanProps {
  org: Org;
  b: Billing;
  confirming: boolean;
  opening: boolean;
  onOpen: (kind: "checkout" | "portal") => void;
}

function PlanSummary({ org, b, confirming, opening, onOpen }: PlanProps) {
  const business = b.plan === "business";
  const override = b.source === "override";
  const portal = b.can_manage && b.source === "subscription" && b.has_customer;
  const currency = b.currency ?? "usd";
  const price = b.price_cents != null ? money(b.price_cents, currency) : null;
  const status = !override && b.status && !(b.status === "canceled" && !business) ? STATUS[b.status] : undefined;
  const ending = b.cancel_at_period_end && b.status !== "canceled";
  const renews = b.status === "active" || b.status === "trialing";
  const paymentIssue = b.status === "past_due" || b.status === "unpaid" || b.status === "incomplete";
  const members = !business && b.member_limit != null ? `${b.members} of ${b.member_limit}` : plural(b.members, "member");

  return (
    <>
      <Card className="plan-summary">
        <div className="billing-facts">
          <div>
            <h2>Current plan</h2>
            <div className="billing-value">
              <Icon name={business ? "building" : "user"} size={17} />
              {business ? "Business" : "Free"}
              {status ? <Badge tone={status.tone}>{status.label}</Badge> : null}
            </div>
          </div>
          {!override && (!business || price) ? (
            <div>
              <p>Monthly cost</p>
              <div className="billing-value">{business ? price : money(0, currency)}</div>
            </div>
          ) : null}
          <div>
            <p>Members</p>
            <button type="button" className="billing-value" onClick={() => navigate(orgPath(org.id))} aria-label={`View members, ${members}`}>
              {members}<Icon name="chevron-right" />
            </button>
          </div>
          {business && !override && b.period_end && (ending || renews) ? (
            <div>
              <p>{ending ? "Plan ends" : b.status === "trialing" ? "Trial ends" : "Renews"}</p>
              <div className="billing-value">{shortDate(b.period_end)}</div>
            </div>
          ) : null}
        </div>
        {override || !b.can_manage ? (
          <p className="billing-note">{override ? "Qubit set this plan for your organization." : "Only owners and admins can change the plan."}</p>
        ) : null}
        {business && !override && paymentIssue ? (
          <p className="billing-note billing-warning" role="alert">
            <Icon name="alert-triangle" size={16} />
            {portal ? "Check your payment method in Stripe to keep Business active." : "Ask an owner or admin to check the payment method."}
          </p>
        ) : null}
        {business && (portal || confirming) ? (
          <div className="billing-row">
            <div>
              <h3>Payment method and invoices</h3>
              <p>Update your card, download invoices or change your subscription in Stripe.</p>
            </div>
            {confirming ? <Confirming /> : (
              <Button tone="primary" busy={opening} onClick={() => onOpen("portal")}>Manage billing</Button>
            )}
          </div>
        ) : null}
        <details className="billing-details">
          <summary>What’s included in {business ? "Business" : "Free"}<Icon name="chevron-down" /></summary>
          <Features items={business ? [...FREE_FEATURES, ...TEAM_FEATURES] : FREE_FEATURES} />
        </details>
      </Card>
      {!business ? (
        <Card className="billing-upgrade">
          <div className="billing-offer">
            <h2>Business</h2>
            <p>Everything in Free, plus tools for your team.</p>
            <Features items={TEAM_FEATURES} />
          </div>
          <div className="billing-row">
            {price ? (
              <p className="billing-price"><strong>{price}</strong> per month per organization</p>
            ) : (
              <p>See the monthly price at checkout.</p>
            )}
            {confirming ? <Confirming /> : b.can_manage && !override ? (
              <Button tone="primary" busy={opening} onClick={() => onOpen("checkout")}>Upgrade to Business</Button>
            ) : null}
          </div>
        </Card>
      ) : null}
    </>
  );
}

function Confirming() {
  return <span className="billing-confirming" role="status"><Spinner size={14} />Confirming payment</span>;
}

function BillingSkeleton() {
  return (
    <div aria-busy="true" aria-label="Loading billing">
      <Card className="plan-summary">
        <div className="billing-facts">
          {[0, 1, 2].map((i) => (
            <div key={i}>
              <Bone w={80} />
              <Bone w={55} h={16} />
            </div>
          ))}
        </div>
        <div className="billing-row"><Bone w={160} /></div>
      </Card>
    </div>
  );
}
