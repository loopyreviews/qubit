# Self-hosting the Qubit sync server

Qubit syncs your SSH hosts, keys, snippets and credentials between devices and teammates through
`qubit-server`. You can use **Qubit Cloud** at <https://cloud.usequbit.app> (see
<https://usequbit.app>), or run the same server yourself. This guide covers the self-hosted path.

The server is **zero-knowledge** for vault contents: everything you store is encrypted on your
device before it is uploaded, and the server never sees your password or your keys. It does see
some metadata, and it holds one real secret of its own (the org SSH certificate authority). Both are
spelled out in [Security and threat model](#security-and-threat-model).

- Image: `ghcr.io/loopyreviews/qubit-server` (linux/amd64 and linux/arm64). Tags: the full git
  commit SHA for every build of `main`, plus `latest`. Pin a SHA in production.
- Storage: SQLite (single instance, zero setup) or PostgreSQL (several replicas).
- Ports: `8787` for the app and API, `9787` for Prometheus metrics. Keep `9787` private.

## Quick start

### 1. Generate the secret key

```sh
openssl rand -base64 32
# or: docker run --rm ghcr.io/loopyreviews/qubit-server gen-secret
```

Store it in your password manager **and** your backup system. It is the one value you cannot lose:
see [Backups](#backups).

### 2a. Docker, one container

```sh
docker run -d --name qubit \
  -p 8787:8787 -p 127.0.0.1:9787:9787 \
  -v qubit-data:/data \
  -e QUBIT_SECRET_KEY='<the key from step 1>' \
  -e QUBIT_PUBLIC_URL='https://qubit.example.com' \
  --read-only --tmpfs /tmp --restart unless-stopped \
  ghcr.io/loopyreviews/qubit-server:latest
```

The container runs as uid 65532 on a distroless base, works with a read-only root filesystem, and
writes only to `/data`. It has a built-in Docker `HEALTHCHECK`.

### 2b. Docker Compose

Files are in [`deploy/`](../deploy). Put your settings in `deploy/.env`:

```sh
QUBIT_SECRET_KEY=<the key from step 1>
QUBIT_PUBLIC_URL=https://qubit.example.com
```

SQLite (one container, data in the `qubit-data` volume):

```sh
docker compose -f deploy/docker-compose.yml up -d
```

PostgreSQL (adds a `postgres:17-alpine` service; also set `POSTGRES_PASSWORD` in `.env`):

```sh
docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.postgres.yml up -d
```

### 2c. Kubernetes (Helm)

The chart is in [`deploy/helm/qubit-server`](../deploy/helm/qubit-server).

```sh
kubectl create secret generic qubit-secret-key \
  --from-literal=secret-key="$(openssl rand -base64 32)"

helm install qubit deploy/helm/qubit-server \
  --set publicUrl=https://qubit.example.com \
  --set secretKey.existingSecret=qubit-secret-key \
  --set ingress.enabled=true --set 'ingress.hosts[0].host=qubit.example.com'
```

If you leave out `secretKey.existingSecret`, the chart generates a key on first install and keeps
it across upgrades and uninstalls. Back it up anyway (`kubectl get secret ... -o yaml`).

With SQLite the chart runs exactly one replica on a PersistentVolumeClaim and refuses
`replicaCount > 1`. To scale out, use PostgreSQL:

```sh
kubectl create secret generic qubit-db \
  --from-literal=database-url='postgres://qubit:...@postgres:5432/qubit'
helm upgrade --install qubit deploy/helm/qubit-server \
  --set database.type=postgres --set database.postgres.existingSecret=qubit-db \
  --set replicaCount=2 ...
```

Set `metrics.serviceMonitor.enabled=true` if you run the Prometheus Operator.

### 3. Put TLS in front

The server speaks plain HTTP. Terminate TLS at a reverse proxy, ingress or load balancer, set
`QUBIT_PUBLIC_URL` to the external `https://` address, and set `QUBIT_TRUST_PROXY=true` so audit
logs and rate limits see real client IPs. Always use HTTPS on the public internet: the payloads are
end-to-end encrypted, but session tokens and metadata are not.

### 4. Run first-run setup

The image includes the web dashboard. On first start, with no accounts yet, the server logs a
one-time setup link:

```
First-run setup: open https://qubit.example.com/setup#token=qbsetup_… to create the administrator account
```

Find it with `docker compose logs qubit-server | grep setup` (or `kubectl logs`), or print it again
with `qubit-server setup-link`. The setup wizard then:

1. creates the **administrator account** in your browser. The keys are made by the same Rust code as
   the app, compiled to WebAssembly, so your master password never leaves the browser;
2. shows the account's **recovery key**, to save before you continue;
3. connects an **email provider** (Amazon SES or any SMTP server; see [Email](#email)), which sends
   sign-in links and organization invites. You can skip this and do it later under Server;
4. sends a **test email**.

Until setup is done, sign-up is closed, so nobody else can take the first account. The link stops
working once the administrator exists. On a server that was already in use before this version,
its first account becomes the administrator; `qubit-server make-admin <email>` adds more.

### 5. Connect the app

In Qubit's sync settings, choose a self-hosted server and enter your `QUBIT_PUBLIC_URL`, then sign
in with the administrator account or create accounts for your team. When everyone has signed up,
you can set `QUBIT_ALLOW_SIGNUPS=false`. Invited users can still join an org, but they need an
existing account, so create accounts before you turn signups off.

## Configuration

Everything is set with environment variables. Only `QUBIT_SECRET_KEY` is required.

| Variable | Default | Meaning |
|---|---|---|
| `QUBIT_SECRET_KEY` | **required** | Base64 of 32 random bytes (standard or URL-safe). It encrypts the org SSH CA private keys, pending invite tokens, TOTP secrets and the email provider's credentials at rest. |
| `QUBIT_SECRET_KEY_PREVIOUS` | unset | Comma-separated older keys. They are used only to decrypt, during a [key rotation](#rotating-the-secret-key). |
| `QUBIT_LISTEN` | `0.0.0.0:8787` | Address for the app and API. |
| `QUBIT_METRICS_LISTEN` | `0.0.0.0:9787` | Address for Prometheus `/metrics`. Set it to `off` to disable. Metrics are never served on the public port. |
| `DATABASE_URL` | `sqlite:///data/qubit.db` | `sqlite://<path>`, or `postgres://...` or `postgresql://...`. Postgres TLS options such as `?sslmode=require` work. |
| `QUBIT_DB_MAX_CONNECTIONS` | `10` | Database pool size per replica. |
| `QUBIT_PUBLIC_URL` | unset | External base URL, for example `https://qubit.example.com`. It is used for invite links (`<url>/invite/<token>`) and as the default SMTP EHLO name. |
| `QUBIT_ALLOW_SIGNUPS` | `true` | Whether new accounts can be registered. |
| `QUBIT_TRUST_PROXY` | `false` | When `true`, the client IP is the **last** `X-Forwarded-For` entry, which is the one your own proxy appended. Enable it only behind a proxy that you control. |
| `QUBIT_SMTP_URL` | unset | Email through the environment instead of the dashboard (it then shows email as read-only). Without any email, invites still work and admins copy the link. See [Email](#email). |
| `QUBIT_SMTP_FROM` | unset | Sender mailbox, for example `Qubit <noreply@usequbit.app>`. Required with `QUBIT_SMTP_URL`. |
| `QUBIT_SMTP_HELO` | host of `QUBIT_PUBLIC_URL` | The EHLO/HELO name to announce. Use a fully qualified domain name. |
| `QUBIT_WEB_URL` | `QUBIT_PUBLIC_URL` | Where the web dashboard lives: sign-in links and Stripe return links point there. |
| `QUBIT_WEB_DIR` | `/usr/share/qubit/web` in the image | A built dashboard (`app.html`, `app-assets/`) that the server serves itself, with first-run setup, email sign-in and the Server page. Unset it to serve only the API. |
| `QUBIT_SESSION_TTL_HOURS` | `720` | How long a sign-in session lasts (30 days). Email-link sessions last at most a day. |
| `QUBIT_INVITE_TTL_HOURS` | `168` | How long an org invite stays valid (7 days). |
| `QUBIT_LOGIN_ATTEMPTS_PER_15MIN` | `10` | Failed sign-in or recovery attempts allowed per (client IP, email) pair before the server answers `429`. |
| `RUST_LOG` | `info` | Log filter, for example `info,qubit_server=debug`. |

### Email

Email sends sign-in links for the web dashboard and organization invites. Set it up in the setup
wizard or later under **Server → Email** in the dashboard; the server logs in to the provider before
it saves anything, and stores the credentials encrypted under `QUBIT_SECRET_KEY`.

**Amazon SES** is built in: choose the region and enter an IAM access key and the From address.
The server derives the SES SMTP password from the secret access key itself and sends through
`email-smtp.<region>.amazonaws.com:465`. Before that, in AWS:

1. In SES, verify the sending domain (add the DKIM CNAME records it shows) or a single address.
2. Request production access, or SES only delivers to verified addresses (the sandbox).
3. Create an IAM user with only `ses:SendRawEmail`, and an access key for it.

**Any other SMTP server** works too: host, port, TLS (implicit TLS on 465, STARTTLS on 587, or none
for a relay on a trusted network), username and password.

#### Email from the environment

`QUBIT_SMTP_URL` and `QUBIT_SMTP_FROM` take precedence over the dashboard. Two URL forms are
supported:

**Implicit TLS, port 465.** This is the right form for Amazon SES:

```sh
QUBIT_SMTP_URL='smtps://AKIAEXAMPLE:<percent-encoded password>@email-smtp.us-east-1.amazonaws.com:465'
QUBIT_SMTP_FROM='Qubit <noreply@usequbit.app>'
```

**STARTTLS, port 587** (most other providers):

```sh
QUBIT_SMTP_URL='smtp://user:<percent-encoded password>@smtp.example.com:587?tls=required'
```

Percent-encode the username and password, because SES secrets often contain `/`, `+` or `=`. For
example: `python3 -c 'import urllib.parse,sys;print(urllib.parse.quote(sys.argv[1],safe=""))' 'secret'`.
The sender domain must be verified with your provider.

The server announces `QUBIT_SMTP_HELO` in EHLO, or the host of `QUBIT_PUBLIC_URL` when it is not
set. Some relays reject `localhost`, so set one of the two.

#### Email sign-in

With email set up, the dashboard's sign-in page offers **Email me a link**. The link works once, for
15 minutes, and with two-factor on it also asks for the code. It signs in to the **web dashboard
only**: managing organizations, members, invites and billing. It can't unlock the vault (that needs
the master password, in the app), sync, issue SSH certificates, change two-factor or change the email
provider; those answer `403 password_required`.

Invite emails contain `QUBIT_PUBLIC_URL/invite/<token>`. That page opens the app through a
`qubit://invite/<token>?server=<url>` deep link and also shows the token, so the invitee can paste
it into the app.

### Billing

A self-hosted server has no billing: every organization can have as many members as it likes,
and the web dashboard hides the Billing page. Leave the variables below unset.

Qubit Cloud turns billing on with them. Organizations on the free plan are limited to
`QUBIT_FREE_MEMBER_LIMIT` members; the paid plan is a Stripe subscription opened through Checkout
and managed in Stripe's customer portal.

| Variable | Default | Meaning |
|---|---|---|
| `QUBIT_STRIPE_SECRET_KEY` | unset | Turns billing on. A restricted key needs write access to Customers, Checkout Sessions and Customer portal, and read access to Prices and Subscriptions. |
| `QUBIT_STRIPE_WEBHOOK_SECRET` | unset | Signing secret of the webhook endpoint `QUBIT_PUBLIC_URL/webhooks/stripe`. Required with the key. Subscribe it to `checkout.session.completed`, `customer.subscription.created`, `.updated`, `.deleted`, `.paused`, `.resumed`, `invoice.payment_failed` and `invoice.payment_succeeded`. |
| `QUBIT_STRIPE_PRICE_LOOKUP_KEY` | `qubit_business_monthly` | Lookup key of the paid plan's monthly price. |
| `QUBIT_STRIPE_PORTAL_CONFIGURATION` | unset | A `bpc_…` customer-portal configuration; Stripe's default when unset. |
| `QUBIT_FREE_MEMBER_LIMIT` | `1` | Members an organization may have without the paid plan. |

`qubit-server billing-plan <org-id> business` gives an organization the paid plan by hand, ahead
of anything in Stripe; `none` hands it back to Stripe.

## Endpoints and ports

| Port | Path | Purpose |
|---|---|---|
| 8787 | `GET /healthz` | Liveness: the process is up. |
| 8787 | `GET /readyz` | Readiness. Returns 200 when the database answers **and** `QUBIT_SECRET_KEY` matches the database. Otherwise 503. |
| 8787 | `GET /invite/<token>` | Landing page for emailed invite links. |
| 8787 | `POST /webhooks/stripe` | Stripe's webhook, when billing is on. 404 otherwise. |
| 8787 | `/`, `/setup`, `/signin`, `/admin`, `/orgs/...` | The web dashboard, when `QUBIT_WEB_DIR` is set (the image sets it). |
| 8787 | `/api/v1/...` | The sync API used by the app and the dashboard. |
| 8787 | `GET /api/v1/orgs/<org>/ca.pub` | An org's SSH CA public key. No authentication needed. |
| 9787 | `GET /metrics` | Prometheus metrics: requests by status class, logins, pushes, certificates issued, and so on. |

Sync request bodies are limited to 32 MB. Other requests use the default 2 MB limit.

On `SIGTERM` the server stops accepting connections and gives in-flight requests up to 25 seconds
to finish. Give it a grace period of at least 30 seconds: the compose file and Helm chart already
do. The server never times out idle keep-alive connections; your proxy or load balancer decides
when to close them, so pooled connections don't get reset under it.

### Subcommands

```
qubit-server                     serve (default)
qubit-server migrate             apply database migrations and exit
qubit-server rotate-secret-key   re-encrypt server-held secrets under QUBIT_SECRET_KEY
qubit-server billing-plan ORG business|none
                                 give an organization the paid plan by hand, or take it back
qubit-server setup-link          print the first-run setup link (while there are no accounts)
qubit-server make-admin EMAIL    make an account a server administrator
qubit-server gen-secret          print a fresh QUBIT_SECRET_KEY
qubit-server healthcheck [URL]   exit 0 if URL (default http://127.0.0.1:8787/healthz) answers 200
```

With Docker, add the subcommand after the image name, for example
`docker run --rm -e ... ghcr.io/loopyreviews/qubit-server:<tag> migrate`.

## Using the SSH CA

Every org gets its own Ed25519 SSH certificate authority. Admins define **access policies**: which
roles can get a certificate, for which principals (remote usernames), for which host patterns, and
for how long (up to 7 days). Members then request short-lived certificates from the app.

To make a host accept them:

```sh
curl -fsS https://qubit.example.com/api/v1/orgs/<org-id>/ca.pub \
  | sudo tee /etc/ssh/qubit_user_ca.pub
echo 'TrustedUserCAKeys /etc/ssh/qubit_user_ca.pub' | sudo tee /etc/ssh/sshd_config.d/qubit.conf
sudo systemctl reload sshd
```

Each certificate's key ID is the member's email address, so it appears in `sshd` logs. Its serial
number is random, and every issued or denied request is recorded in the org audit log.

## Backups

Back up **two** things, and keep them in separate places:

1. **The database.**
2. **`QUBIT_SECRET_KEY`** (and any previous keys that are still in use).

Without the secret key, a restored database still holds all vault data: that data is encrypted by
the users' own keys, not the server's. But the org SSH CA keys, pending invites and TOTP secrets
become unreadable. Hosts that trust the old CA would then need a new CA, and two-step sign-in would
fail for the users who enabled it. The server notices this at startup: it logs a loud error and
`/readyz` returns 503.

**SQLite.** The database is `/data/qubit.db`, in WAL mode. You have two options:

- Take a consistent online copy with SQLite's backup command, from a throwaway container that
  mounts the same volume:

  ```sh
  docker run --rm -v qubit-data:/data -v "$PWD":/backup alpine \
    sh -c 'apk add -q sqlite && sqlite3 /data/qubit.db ".backup /backup/qubit-$(date +%F).db"'
  ```

- Stop the container and copy `qubit.db`, `qubit.db-wal` and `qubit.db-shm` together.

Never copy only the `.db` file while the server is running.

**PostgreSQL.** Use `pg_dump` or your provider's snapshots, as for any other database.

**Restore.** Restore the database, start the server with the same `QUBIT_SECRET_KEY`, and check
that `/readyz` returns 200.

## Upgrading

1. Back up first (see above).
2. Pull the new image or tag and restart. Migrations run automatically at startup. On PostgreSQL
   they take an advisory lock, so several replicas starting at once is safe: one migrates and the
   others wait. To run migrations as a separate step, for example in a CI job or a Kubernetes Job
   before rollout, run `qubit-server migrate` with the same environment.
3. Check `/readyz`.

Migrations only move forward. To roll back to an older image after a schema change, restore the
backup you took in step 1.

With SQLite, use the `Recreate` strategy (the Helm chart does): two processes must not write to the
same file over a network volume.

## Qubit in a browser (optional)

`ghcr.io/loopyreviews/qubit-app-web` serves the Qubit app as WebAssembly and runs its Kubernetes
calls in the container, with a mounted kubeconfig or, in a pod, its ServiceAccount. Read-only unless
`QUBIT_WEB_ALLOW_WRITES=true`. Kubernetes-only with `QUBIT_WEB_KUBE_ONLY=true` (the `qubit-web
--kube-only` flag; Helm: `appWeb.kubeOnly`): the web app then has no SSH mode — no mode switch, no
SSH actions or sign-in, and the shortcut refuses. The host only ever served the Kubernetes API; the
flag locks the interface to match. (`?kube-only=1` does the same for one page load, for trying it
out; it can only lock further, never unlock a host that set the flag. On the desktop,
`QUBIT_KUBE_ONLY=1` / `QUBIT_APP_MODE=kube` and Settings ▸ General ▸ Kubernetes only do the same.)
It has no accounts: it trusts one header set by the auth proxy in
front (`QUBIT_WEB_LOGIN_HEADER`: `X-Forwarded-Email` for oauth2-proxy,
`Cf-Access-Authenticated-User-Email` for Cloudflare Access, `Tailscale-User-Login` by default), so
only that proxy may be able to reach it.

- Docker Compose: `docker compose -f docker-compose.yml -f docker-compose.app-web.yml up -d`
  (binds `127.0.0.1:8788`; see the file's header for `.env`).
- Helm: `--set appWeb.enabled=true --set appWeb.loginHeader=<header>`; a read-only ClusterRole is
  bound to its ServiceAccount (`appWeb.allowWrites`, `appWeb.rbac.*`, `appWeb.networkPolicy.*`).
- On a Mac: `scripts/build-web.sh`, `cargo run --release -p qubit-web -- --static dist/web`, then
  `tailscale serve --bg 8787`.

Full guide: <https://usequbit.app/docs/self-hosting/web-app>.

## Rotating the secret key

Rotate the key if it might have leaked, or on a schedule if you prefer. The procedure has no
downtime beyond a restart:

1. Generate a new key: `qubit-server gen-secret`.
2. Deploy with `QUBIT_SECRET_KEY=<new>` and `QUBIT_SECRET_KEY_PREVIOUS=<old>`. The server reads
   data sealed under either key. Until rotation finishes it logs a warning that data is still under
   a previous key.
3. Run the rotation once, with the same environment:

   ```sh
   docker run --rm -v qubit-data:/data \
     -e QUBIT_SECRET_KEY=<new> -e QUBIT_SECRET_KEY_PREVIOUS=<old> \
     ghcr.io/loopyreviews/qubit-server:<tag> rotate-secret-key
   ```

   This re-encrypts every org CA key, pending invite, TOTP secret and saved email setting under the new key, in one
   transaction. It prints what it re-encrypted. If anything cannot be decrypted with the configured
   keys, it changes nothing and exits with an error.
4. Remove `QUBIT_SECRET_KEY_PREVIOUS` and restart.
5. Destroy the old key.

With SQLite, run step 3 while the server is stopped, or at a quiet moment. The rotation takes the
write lock briefly.

Rotating `QUBIT_SECRET_KEY` does **not** change the org SSH CA keys themselves. It only changes
how they are encrypted at rest. If you think a CA private key leaked, remove that CA from your
hosts' `TrustedUserCAKeys`.

## Security and threat model

Here is what protects your data, and what does not.

### What is end-to-end encrypted

Your password never leaves your device. The app runs it through **Argon2id** (64 MiB of memory,
3 passes by default) and splits the result with **HKDF** into two keys:

- An **authentication key**. It is sent to the server, which stores only another Argon2id hash
  of it.
- An **encryption key**. It never leaves the device and unwraps your account key.

Vault contents (hosts, passwords, private keys, snippets) are encrypted with
**XChaCha20-Poly1305** under per-vault 256-bit keys. Each item is bound to its ID, vault, kind and
key generation, so the server can't swap or replay items between vaults without detection. The
local copy on your disk is encrypted the same way.

When you share a vault with someone, the vault key is wrapped to their public key and signed by
the member who granted access. The server stores and relays those grants, but can't open them.

### What "hybrid post-quantum" means here

- **Key exchange.** Vault keys are wrapped with **X25519 and ML-KEM-768 (FIPS 203) together**. The
  two shared secrets are combined with SHA3-256 in the style of X-Wing. An attacker must break
  **both** to unwrap a key. That covers today's attackers, and someone who records traffic now
  and has a quantum computer later ("harvest now, decrypt later").
- **Signatures.** Grants are signed with **Ed25519 and ML-DSA-65 (FIPS 204) together**. Both
  signatures must verify, so a forgery needs both broken.
- **Symmetric crypto** (XChaCha20-Poly1305, 256-bit keys, SHA-2/3, Argon2id) is already considered
  safe against quantum computers at these sizes.

"Hybrid" does **not** mean everything is post-quantum:

- **SSH certificates** are plain Ed25519, because OpenSSH doesn't support post-quantum certificate
  signatures. SSH connections themselves use whatever key exchange your OpenSSH negotiates.
  Recent versions default to a hybrid post-quantum exchange (`mlkem768x25519-sha256`).
- **TLS** to the server is whatever your proxy negotiates.
- The ML-KEM and ML-DSA code comes from the RustCrypto project. It follows the final FIPS
  standards and is checked against them in tests, but it has not had an independent audit yet. The
  hybrid design exists so that a flaw in either the classical half or the post-quantum half alone
  does not expose anything.

### The one secret the server holds: the SSH CA

The SSH certificate authority only works if the server can sign certificates, so each org's CA
private key is stored on the server, encrypted with `QUBIT_SECRET_KEY`. This is the same model as
Teleport or Smallstep. It has two consequences:

- **The server operator, or anyone who compromises the running server, can mint SSH certificates**
  for any org on that server. Run it on infrastructure you trust, limit who can reach it, and use
  short TTLs. A host only trusts an org's CA if you add it to `TrustedUserCAKeys`.
- **Host patterns in policies are checked only when a certificate is issued.** A certificate
  carries principals (remote usernames), not hostnames, so a certificate issued "for `db-*`" with
  principal `deploy` works on **any** host that trusts the CA and accepts `deploy`. To really
  separate hosts, give each group of hosts its own principal (for example `deploy-db`,
  `deploy-web`), with `AuthorizedPrincipalsFile` on the host.

Vault contents do **not** depend on the server's secrets. Losing or leaking `QUBIT_SECRET_KEY`
does not expose any vault.

### Trusting teammates' keys

The server hands out public keys, so a malicious server could try to substitute its own key when
you add a member. To prevent that:

- Each account has a **key fingerprint** (`QBT-XXXX-XXXX-XXXX-XXXX-XXXX`). The app computes it
  from the public keys itself and never trusts the server's copy.
- Joining an org takes two steps: the invitee accepts, then an admin **confirms** them. Only then
  are vault keys shared. Admins should compare the fingerprint with the new member out of band (in
  person, on a call, in chat) before confirming.
- After the first sighting, the app **pins** each person's fingerprint (trust on first use). If the
  server later serves a different key for the same person, the app refuses to use it.

### Removing members

Removing a member revokes their access on the server. It also **rotates** the keys of every vault
in the org: the admin's app generates new keys, re-encrypts all items, and re-shares the new keys
with the remaining members, in one atomic step. The removed person can't decrypt anything written
afterwards. As with any system, they may still have copies of what they could already see, so
rotate the passwords and keys that matter.

### What the server can see

The server can't read vault contents, but it does see:

- account email addresses, display names, org names and vault names;
- who belongs to which org, with which role;
- how many items each vault holds, their kinds (host, key, snippet and so on), sizes, and when
  they change;
- IP addresses, sign-in times, and the org audit log (member changes, invites, item update
  counts, certificate issuance);
- which certificates were issued, to whom, for which principals.

### Other details worth knowing

- **Passwords.** A database leak exposes Argon2id hashes. Strong passwords hold up; weak ones can
  still be guessed offline, slowly. Use a long passphrase.
- **Recovery key.** Each account has a recovery key (`QBT1-...`). The recovery key and the
  password are the only ways to unwrap your data. If you lose both, the data is gone, and the
  server operator cannot help. That is the cost of zero knowledge.
- **Account probing.** The sign-in pre-check returns a stable fake salt for unknown emails, so it
  doesn't reveal which accounts exist. Registration does reveal an existing email, so turn off
  signups when you don't need them.
- **Rate limits** on sign-in and recovery are counted per (client IP, email) pair and kept in
  memory **per replica**. With N replicas behind a load balancer, an attacker gets up to N times
  the configured attempts, and more by switching IPs. Argon2id keeps each guess expensive. Add
  limits at your proxy if that matters to you.
- **TOTP.** Two-step sign-in codes are checked with a ±30-second window, and each code works only
  once.
- **Sessions** are random bearer tokens. The server stores only their SHA-256 hashes. Password
  recovery revokes all sessions.
