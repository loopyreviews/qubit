// A post's or landing page's opening: a crumb back, the headline and summary (and a byline), beside
// its cover screenshot on a gradient.
import type { ReactNode } from "react";
import Icon from "./Icon";
import Picture from "./Picture";

export interface HeroProps {
  crumb: { label: string; href: string };
  headline: string;
  description: string;
  gradient: string;
  cover: string;
  coverAlt: string;
  children?: ReactNode;
}

export default function ArticleHero({ crumb, headline, description, gradient, cover, coverAlt, children }: HeroProps) {
  return (
    <section className="post-hero" aria-labelledby="page-title">
      <div className="tile post-hero-copy">
        <a className="crumb" href={crumb.href}>
          <Icon name="chev" />
          {crumb.label}
        </a>
        <h1 id="page-title">{headline}</h1>
        <p className="lede">{description}</p>
        {children}
      </div>
      <div className={`tile cover cover-hero pearl g-${gradient}`}>
        <Picture name={`blog-${cover}`} alt={coverAlt} className="shot rise" eager />
      </div>
    </section>
  );
}
