import { DOWNLOAD } from "@/lib/site/config";
import Icon from "../Icon";

const free = ["Kubernetes and SSH", "Unlimited clusters and hosts", "End-to-end encrypted vault", "Sync across your devices", "Qubit Cloud or self-hosted"];
const business = ["Shared vaults", "Members, invites and roles", "Access policies", "Audit log", "SSH certificate authority"];
const features = [
  { icon: "bolt", title: "Native", copy: "Rust and GPUI, drawn on the GPU at 120Hz." },
  { icon: "command", title: "Keyboard first", copy: "Every view and host, one shortcut away." },
  { icon: "stack", title: "Every resource", copy: "Workloads, network, config, storage and RBAC." },
  { icon: "helm", title: "Helm and CRDs", copy: "Releases decoded natively, custom resources live." },
  { icon: "route", title: "Port forwarding", copy: "Local, remote and dynamic, saved per host." },
  { icon: "snippet", title: "Snippets", copy: "Saved commands, ready in any session." },
  { icon: "key", title: "Keychain", copy: "Keys and passwords stored once, used everywhere." },
  { icon: "server", title: "Self-hostable", copy: "Run the sync server yourself, or use Qubit Cloud." },
];

const Checks = ({ items }: { items: string[] }) => (
  <ul className="checks">
    {items.map((item) => (
      <li key={item}>
        <Icon name="check" />
        {item}
      </li>
    ))}
  </ul>
);

export default function Pricing() {
  return (
    <section className="tile plans-row" id="pricing" aria-label="Pricing and features">
      <div className="plans">
        <article className="plan plan-free" aria-labelledby="plan-free">
          <h3 id="plan-free">Free</h3>
          <p className="plan-for">For personal vaults</p>
          <p className="price">
            <b>$0</b>
            <span>forever</span>
          </p>
          <a className="btn btn-sm btn-mac" href={DOWNLOAD}>
            <Icon name="down" className="ico-down" />
            Download
          </a>
          <p className="plan-note">For 1 member</p>
          <Checks items={free} />
        </article>
        <article className="plan plan-business" aria-labelledby="plan-business">
          <h3 id="plan-business">Business</h3>
          <p className="plan-for">For teams and organizations</p>
          <p className="price">
            <b>$60</b>
            <span>per month</span>
          </p>
          <a className="btn btn-sm btn-blue" href="/signin?next=billing">
            Get Business
          </a>
          <p className="plan-note">For 2 or more members</p>
          <p className="plus">Everything in Free, plus</p>
          <Checks items={business} />
        </article>
      </div>
      <div className="features" aria-label="Features">
        {features.map((f) => (
          <div key={f.title}>
            <Icon name={f.icon} />
            <h3>{f.title}</h3>
            <p>{f.copy}</p>
          </div>
        ))}
      </div>
    </section>
  );
}
