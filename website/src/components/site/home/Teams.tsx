// What a team gets, as a strip of cards: the words first, the screenshot under them.
import Picture from "../Picture";

const cards: { name: string; alt: string; lead: string; copy: string; fill?: boolean }[] = [
  { name: "shot-members", alt: "An organization's members with their roles and key fingerprints.", lead: "Teams with real roles", copy: "Invite people, check their key fingerprint, then decide who can see and change what." },
  { name: "shot-sftp", alt: "The SFTP browser on a connected host, with an upload in progress.", lead: "Files over SFTP", copy: "Browse, upload and download on the host you're connected to, right next to its terminal." },
  { name: "shot-palette", alt: "The ⌘K command palette, listing every view and a switch to SSH.", fill: true, lead: "One palette for everything", copy: "Every view, context, namespace and host behind a single shortcut." },
];

export default function Teams() {
  return (
    <section className="teams" id="teams" aria-labelledby="teams-title">
      <header className="band-head">
        <h2 className="display" id="teams-title">
          Shared by the whole team.
        </h2>
        <p className="lede">Hosts, keys and access live in shared vaults, synced to every computer each member signs in on.</p>
      </header>
      <div className="team-row">
        {cards.map((c) => (
          <article className="tile team-card" key={c.name}>
            <div className="team-copy">
              <h3>{c.lead}</h3>
              <p>{c.copy}</p>
            </div>
            <figure className={c.fill ? "fill" : undefined}>
              <Picture name={c.name} alt={c.alt} className="shot" />
            </figure>
          </article>
        ))}
      </div>
    </section>
  );
}
