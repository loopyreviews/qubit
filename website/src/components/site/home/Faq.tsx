// Common questions, each one a disclosure.
import { DOCS } from "@/lib/site/config";
import Icon from "../Icon";

const faq = [
  { q: "Is Qubit free?", a: "Yes, for one person: Kubernetes, SSH, unlimited clusters and hosts, and an encrypted vault synced across your devices. Teams of two or more use Business, which is $60 a month on Qubit Cloud." },
  { q: "Where does my vault live?", a: "On Qubit Cloud by default, or on a sync server you run yourself. Either way it is encrypted on your computer first, so the server only ever holds ciphertext." },
  { q: "What does self-hosting take?", a: "One small container on SQLite or Postgres. There are guides for Docker, Docker Compose and a Helm chart for Kubernetes." },
  { q: "Which platforms does it run on?", a: "macOS, Windows and Linux, as a native app written in Rust and drawn on the GPU." },
  { q: "Does it work with my existing kubeconfig?", a: "Yes. Qubit reads your kubeconfig as it is, every context included, so there is nothing to import." },
];

export default function Faq() {
  return (
    <section className="tile faq" id="faq" aria-labelledby="faq-title">
      <div className="faq-side">
        <h2 className="display" id="faq-title">
          Questions
        </h2>
        <a className="btn btn-sm btn-grey" href={DOCS}>
          Read the docs
          <Icon name="arrow" />
        </a>
      </div>
      <div className="faq-list">
        {faq.map((f) => (
          <details key={f.q}>
            <summary>
              {f.q}
              <Icon name="chev" kind="bare" className="chev ico-line" />
            </summary>
            <p>{f.a}</p>
          </details>
        ))}
      </div>
    </section>
  );
}
