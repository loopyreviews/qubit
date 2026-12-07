import Feature from "../Feature";

// The keycaps' icons and colours, left to right, top to bottom; the first cap is blank.
const caps: [string, string][] = [
  ["key", "sky"], ["terminal", "mint"], ["cube", "glass"], ["route", "peach"], ["lock", "navy"],
  ["server", "blue"], ["helm", "sky"], ["shield", "mint"], ["folder", "blue"], ["snippet", "peach"],
  ["org", "glass"], ["command", "navy"], ["activity", "sky"], ["history", "mint"], ["bolt", "blue"],
  ["stack", "navy"], ["file-code", "peach"], ["key", "glass"], ["lock", "sky"],
];

export default function Vault() {
  return (
    <section className="tile dark vault" id="security" aria-labelledby="vault-title">
      <div className="vault-copy">
        <p className="lede" id="vault-title">
          <b>Post-quantum, end to end.</b> Your vault is encrypted on your computer before it syncs, with classical and post-quantum algorithms
          together. The server only ever stores ciphertext.
        </p>
        <p className="spec">
          <code>X25519 + ML-KEM-768</code>
          <code>Ed25519 + ML-DSA-65</code>
          <code>XChaCha20-Poly1305</code>
          <code>Argon2id</code>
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
      <div className="caps" aria-hidden="true">
        <ul>
          <li className="cap off"></li>
          {caps.map(([icon, colour], i) => (
            <li className={`cap c-${colour}`} key={i}>
              <svg className="ico-line">
                <use href={`#i-${icon}`} />
              </svg>
            </li>
          ))}
        </ul>
      </div>
    </section>
  );
}
