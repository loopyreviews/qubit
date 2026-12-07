import Feature from "../Feature";
import Picture from "../Picture";

export default function Pitch() {
  return (
    <section className="row" id="kubernetes" aria-labelledby="pitch-title">
      <div className="tile split zoom">
        <Picture name="shot-palette" alt="The ⌘K command palette, listing every view and a switch to SSH." />
      </div>
      <div className="tile split pitch">
        <h2 className="title" id="pitch-title">
          Every cluster and every server, one keystroke away.
        </h2>
        <p className="lede">
          Qubit reads your kubeconfig and your vault, so <kbd>⌘K</kbd> reaches any context, namespace, pod or host.
        </p>
        <div className="pair">
          <Feature icon="k8s" solid title="Kubernetes">
            27 resource views, Helm releases and CRDs, live logs, YAML and exec across every context.
          </Feature>
          <Feature icon="terminal" title="SSH" id="ssh">
            Hosts, keys, snippets, SFTP and port forwarding on a Ghostty-powered terminal.
          </Feature>
        </div>
        <p className="foot-note">
          Press <kbd>⌘⇧M</kbd> to switch between Kubernetes and SSH.
        </p>
      </div>
    </section>
  );
}
