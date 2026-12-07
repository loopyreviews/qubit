// A blog post or landing page: its hero, the article, Try Qubit, then more posts.
import type { ReactNode } from "react";
import type { Post } from "@/lib/site/content";
import ArticleHero, { type HeroProps } from "./ArticleHero";
import Base from "./Base";
import MorePosts from "./MorePosts";
import TryQubit from "./TryQubit";

interface Props {
  hero: Omit<HeroProps, "children">;
  byline?: ReactNode;
  more: { title: string; posts: Post[] };
  children: ReactNode;
}

export default function Article({ hero, byline, more, children }: Props) {
  return (
    <Base>
      <main>
        <ArticleHero {...hero}>{byline}</ArticleHero>
        <article className="tile prose">{children}</article>
        <TryQubit />
        <MorePosts {...more} />
      </main>
    </Base>
  );
}
