// The page ends on a pale sky tile: the brand over the link groups (folding into rows on a phone,
// FooterScript), then the company's details.
import { FOOTER, type FooterGroup } from "@/lib/site/config";
import { getPosts, isComparison } from "@/lib/site/content";
import Brand from "./Brand";
import FooterScript from "./FooterScript";
import Icon from "./Icon";

export default async function Footer({ home = false }: { home?: boolean }) {
  const posts = await getPosts();
  const compare: FooterGroup = {
    id: "compare",
    title: "Compare",
    links: posts.filter(isComparison).map((p) => ({ label: p.data.title, href: `/blog/${p.id}` })),
  };
  const guides: FooterGroup = {
    id: "guides",
    title: "Guides",
    links: posts.filter((p) => !isComparison(p)).map((p) => ({ label: p.data.title, href: `/blog/${p.id}` })),
  };
  const groups = [FOOTER[0], FOOTER[1], compare, ...(guides.links.length ? [guides] : []), ...FOOTER.slice(2)];
  const href = (h: string) => (!home && h.startsWith("#") ? `/${h}` : h);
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
                    <ul>
                      {g.links.map((l) => (
                        <li key={l.href}>
                          <a href={href(l.href)}>{l.label}</a>
                        </li>
                      ))}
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
