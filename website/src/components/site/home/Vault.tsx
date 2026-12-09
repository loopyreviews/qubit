// The vault: the copy on the left, and on the right the path a secret takes from one computer to a
// teammate's, with the algorithm used at each step.
import Feature from "../Feature";
import Icon from "../Icon";

const path = [
  { icon: "lock", where: "On your computer", what: "Sealed before it leaves", algo: "XChaCha20-Poly1305 · Argon2id" },
  { icon: "server", where: "On the sync server", what: "Stored as ciphertext only", algo: "No keys, no plaintext" },
  { icon: "key", where: "On a teammate's computer", what: "Opened with their own key", algo: "X25519 + ML-KEM-768" },
  { icon: "shield", where: "Every change", what: "Signed by its author", algo: "Ed25519 + ML-DSA-65" },
];

export default function Vault() {
  return (
    <section className="tile dark vault" id="security" aria-labelledby="vault-title">
      <div className="vault-copy">
        <h2 className="display" id="vault-title">
          Post-quantum, end to end.
        </h2>
        <p className="lede">
          Your vault is encrypted on your computer before it syncs, with classical and post-quantum algorithms together. The server only
          ever stores ciphertext.
        </p>
        <div className="pair">
          <Feature icon="shield" title="Certificate authority">
            Short-lived SSH certificates from your organization&apos;s CA, granted by access policy.
          </Feature>
          <Feature icon="history" title="Audit log">
            Invites, role changes and certificates, all on record.
          </Feature>
        </div>
      </div>
      <ol className="path" aria-label="How a secret travels">
        {path.map((p) => (
          <li key={p.where}>
            <span className="path-dot">
              <Icon name={p.icon} />
            </span>
            <div>
              <p className="path-where">{p.where}</p>
              <p className="path-what">{p.what}</p>
              <code>{p.algo}</code>
            </div>
          </li>
        ))}
      </ol>
    </section>
  );
}
