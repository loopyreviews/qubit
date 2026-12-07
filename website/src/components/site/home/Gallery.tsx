import Picture from "../Picture";

// `fit` shots sit inside their tile; `bleed` ones run off its edge and fade before the caption.
const shots = [
  { name: "shot-hosts", fit: true, alt: "The SSH hosts list, grouped into production, staging and databases.", lead: "Every server, in one list.", copy: "Hosts, groups, identities and jump hosts, synced to every computer you sign in on." },
  { name: "shot-nodes", fit: false, alt: "The nodes view with CPU, memory and pod usage bars for each node.", lead: "Live cluster telemetry.", copy: "CPU, memory and pods for every node, updated as it happens." },
  { name: "shot-members", fit: false, alt: "An organization's members with their roles and key fingerprints.", lead: "Teams with real roles.", copy: "Invite people, check their key fingerprint, then decide who can see and change what." },
  { name: "shot-sftp", fit: true, alt: "The SFTP browser on a connected host, with an upload in progress.", lead: "Files over SFTP.", copy: "Browse, upload and download on the host you're connected to, right next to its terminal." },
];

export default function Gallery() {
  return (
    <section className="row gallery" id="teams" aria-label="Screenshots">
      {shots.map((s) => (
        <div className="tile" key={s.name}>
          <figure className={s.fit ? undefined : "fade"}>
            <Picture name={s.name} alt={s.alt} className={s.fit ? "shot fit" : "shot bleed"} />
          </figure>
          <figcaption>
            <p className="lede">
              <b>{s.lead}</b> {s.copy}
            </p>
          </figcaption>
        </div>
      ))}
    </section>
  );
}
