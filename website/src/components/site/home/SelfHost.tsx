// The sync server's four ways to run, one open at a time, each showing its commands in the
// terminal beside them (SelfHostScript).
import { Fragment } from "react";
import { DOCS } from "@/lib/site/config";
import Icon from "../Icon";
import SelfHostScript from "./SelfHostScript";

const ways = [
  { id: "docker", label: "Docker", copy: "One container. Data stays in a volume, the root filesystem is read-only." },
  { id: "compose", label: "Docker Compose", copy: "SQLite by default, or add the Postgres file for several replicas." },
  { id: "helm", label: "Kubernetes", copy: "A Helm chart with SQLite or Postgres, ingress and a ServiceMonitor." },
  { id: "cloud", label: "Qubit Cloud", copy: "Nothing to run. Sign up from the app, which uses Qubit Cloud by default." },
];

// Each way's terminal, as HTML: `p` is the prompt, `c` a comment, `ok` the output.
const terms: Record<string, string> = {
  docker: `<span class="p">$</span> docker run -d --name qubit \\
    -p 8787:8787 -v qubit-data:/data \\
    -e QUBIT_SECRET_KEY="$(openssl rand -base64 32)" \\
    -e QUBIT_PUBLIC_URL=https://qubit.example.com \\
    --read-only ghcr.io/loopyreviews/qubit-server

<span class="p">$</span> curl https://qubit.example.com/readyz
<span class="ok">ready</span>`,
  compose: `<span class="p">$</span> cat deploy/.env
QUBIT_SECRET_KEY=…
QUBIT_PUBLIC_URL=https://qubit.example.com

<span class="c"># SQLite</span>
<span class="p">$</span> docker compose -f deploy/docker-compose.yml up -d

<span class="c"># or PostgreSQL</span>
<span class="p">$</span> docker compose -f deploy/docker-compose.yml \\
    -f deploy/docker-compose.postgres.yml up -d`,
  helm: `<span class="p">$</span> kubectl create secret generic qubit-secret-key \\
    --from-literal=secret-key="$(openssl rand -base64 32)"

<span class="p">$</span> helm install qubit deploy/helm/qubit-server \\
    --set publicUrl=https://qubit.example.com \\
    --set secretKey.existingSecret=qubit-secret-key \\
    --set ingress.enabled=true \\
    --set 'ingress.hosts[0].host=qubit.example.com'`,
  cloud: `<span class="p">$</span> curl https://cloud.usequbit.app/readyz
<span class="ok">ready</span>

<span class="c"># In Qubit: SSH, then Sign up.</span>
<span class="c"># Server: https://cloud.usequbit.app</span>`,
};

export default function SelfHost() {
  return (
    <section className="tile dark selfhost" id="self-host" aria-labelledby="host-title">
      <div>
        <h2 className="title" id="host-title">
          Your vault, on your server.
        </h2>
        <p className="lede gap">The sync server is one small container on SQLite or Postgres. Run it yourself, or let Qubit Cloud run it for you.</p>
        <div className="steps" data-steps="">
          {ways.map((w, i) => (
            <Fragment key={w.id}>
              <button className="step-btn" type="button" aria-expanded={i === 0 ? "true" : "false"} aria-controls={`step-${w.id}`} data-term={w.id}>
                <Icon name="chev" kind="bare" className="chev ico-line" />
                {w.label}
              </button>
              <div className="step-body" id={`step-${w.id}`}>
                <div>
                  <p>{w.copy}</p>
                </div>
              </div>
            </Fragment>
          ))}
        </div>
        <div className="links">
          <a className="btn btn-sm btn-ghost" href={`${DOCS}/self-hosting/overview`}>
            Self-hosting guide
            <Icon name="arrow" />
          </a>
          <a className="btn btn-sm btn-ghost" href={`${DOCS}/cloud/plans`}>
            Qubit Cloud
            <Icon name="arrow" />
          </a>
        </div>
      </div>
      <div className="term" aria-live="polite">
        <div className="term-bar" aria-hidden="true">
          <i></i>
          <i></i>
          <i></i>
          <span id="term-title">docker</span>
        </div>
        {ways.map((w, i) => (
          <pre id={`term-${w.id}`} key={w.id} hidden={i !== 0} dangerouslySetInnerHTML={{ __html: terms[w.id] }} />
        ))}
      </div>
      <SelfHostScript />
    </section>
  );
}
