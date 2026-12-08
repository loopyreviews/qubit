// The page ends on a pale sky tile: the brand over the link groups (folding into rows on a phone,
// FooterScript), then the company's details.
import { FOOTER, type FooterGroup, type FooterLink } from "@/lib/site/config";
import { getPosts } from "@/lib/site/content";
import Brand from "./Brand";
import FooterScript from "./FooterScript";
import Icon from "./Icon";

export default async function Footer({ home = false }: { home?: boolean }) {
  const posts = await getPosts();
  // Only the comparisons, A to Z, as "vs Lens" in two columns; the how-tos are on the blog.
  const compare: FooterGroup = {
    id: "compare",
    title: "Compare",
    split: true,
    links: posts
      .filter((p) => p.id.startsWith("qubit-vs-"))
      .map((p) => ({ label: p.data.title.replace(/^Qubit vs /, "vs "), href: `/blog/${p.id}`, title: p.data.title }))
      .sort((a, b) => a.label.localeCompare(b.label, "en", { sensitivity: "base" })),
  };
  const groups = [FOOTER[0], FOOTER[1], compare, ...FOOTER.slice(2)];
  const href = (h: string) => (!home && h.startsWith("#") ? `/${h}` : h);
  const link = (l: FooterLink) => (
    <a href={href(l.href)} title={l.title}>
      {l.label}
    </a>
  );
  return (
    <>
      <footer className="foot">
        <div className="foot-grid" aria-hidden="true"></div>
        <div className="foot-in">
          <div className="foot-top">
            <Brand />
            <nav className="foot-nav" aria-label="Footer">
              {groups.map((g) => (
                <div className="foot-group" key={g.id}>
                  <p className="foot-h">{g.title}</p>
                  <button className="foot-toggle" type="button" aria-expanded="false" aria-controls={`fg-${g.id}`}>
                    {g.title}
                    <Icon name="chev" />
                  </button>
                  <div className="foot-reveal" id={`fg-${g.id}`}>
                    <ul className={g.split ? "foot-split" : undefined}>
                      {g.links.map((l) =>
                        "links" in l ? (
                          <li className="foot-row" key={l.label}>
                            <span>{l.label}</span>
                            {l.links.map((s) => (
                              <span key={s.href}>{link(s)}</span>
                            ))}
                          </li>
                        ) : (
                          <li key={l.href}>{link(l)}</li>
                        ),
                      )}
                    </ul>
                  </div>
                </div>
              ))}
            </nav>
          </div>

          <div className="foot-bottom">
            <p>© 2026 Breezy Industries, LLC. All rights reserved.</p>
            <address>
              2261 Market Street, STE 31850, San Francisco, CA 94114, US · <a href="tel:+12134938072">(213) 493-8072</a>
            </address>
          </div>
        </div>
      </footer>
      <FooterScript />
    </>
  );
}
