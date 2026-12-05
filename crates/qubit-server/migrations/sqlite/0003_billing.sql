-- Billing: each organization's Stripe customer, the mirrored subscription (re-read from Stripe on
-- every webhook) and an optional plan given by hand. Rows exist only for orgs that touched billing.
CREATE TABLE org_billing (
    org_id               TEXT PRIMARY KEY REFERENCES orgs(id) ON DELETE CASCADE,
    stripe_customer_id   TEXT UNIQUE,
    subscription_id      TEXT,
    subscription_status  TEXT,
    period_end           BIGINT,
    cancel_at_period_end BIGINT NOT NULL DEFAULT 0,
    -- 'business' gives the plan regardless of Stripe; NULL defers to the subscription.
    plan_override        TEXT,
    -- A one-minute lease so only one Checkout opens at a time.
    checkout_started_at  BIGINT,
    updated_at           BIGINT NOT NULL
);
