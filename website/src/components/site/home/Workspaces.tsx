// The two halves of the app side by side, each a checklist over its screenshot, with the switch
// between them on a bar underneath.
import Icon from "../Icon";
import Picture from "../Picture";

const sides = [
  {
    id: "kubernetes",
    icon: "k8s",
    solid: true,
    name: "Kubernetes",
    title: "Every resource in every context.",
    items: ["27 resource views, from workloads to RBAC", "Helm releases decoded natively", "Custom resources, live", "Logs, YAML and exec in any container", "Node CPU, memory and pods as it happens"],
    shot: { name: "shot-nodes", alt: "The nodes view with CPU, memory and pod usage bars for each node." },
  },
  {
    id: "ssh",
    icon: "terminal",
    solid: false,
    name: "SSH",
    title: "Every host, key and file.",
    items: ["Hosts, groups, identities and jump hosts", "A Ghostty-powered terminal", "SFTP beside the session", "Local, remote and dynamic port forwards", "Snippets ready in any session"],
    shot: { name: "shot-hosts", alt: "The SSH hosts list, grouped into production, staging and databases." },
  },
];

export default function Workspaces() {
  return (
    <section className="workspaces" aria-labelledby="ws-title">
      <header className="band-head">
        <h2 className="display" id="ws-title">
          One window, two workspaces.
        </h2>
        <p className="lede">Qubit reads your kubeconfig and your vault, so nothing needs importing.</p>
      </header>
      <div className="row">
        {sides.map((s) => (
          <article className="tile ws" id={s.id} key={s.id} aria-labelledby={`ws-${s.id}`}>
            <div className="ws-copy">
              <p className="ws-tag">
                <Icon name={s.icon} kind={s.solid ? "solid" : "line"} />
                {s.name}
              </p>
              <h3 className="title" id={`ws-${s.id}`}>
                {s.title}
              </h3>
              <ul className="checks">
                {s.items.map((item) => (
                  <li key={item}>
                    <Icon name="check" />
                    {item}
                  </li>
                ))}
              </ul>
            </div>
            <figure className="ws-shot">
              <Picture name={s.shot.name} alt={s.shot.alt} className="shot" />
            </figure>
          </article>
        ))}
      </div>
      <div className="tile switch-bar">
        <p>
          <kbd>⌘K</kbd> reaches any context, namespace, pod or host. <kbd>⌘⇧M</kbd> flips between Kubernetes and SSH.
        </p>
        <span className="switch-meta">Rust and GPUI, drawn on the GPU at 120Hz</span>
      </div>
    </section>
  );
}
