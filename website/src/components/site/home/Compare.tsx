import { fullRows, getPosts } from "@/lib/site/content";
import PostCard from "../PostCard";

export default async function Compare() {
  const posts = fullRows(await getPosts());
  return (
    <section className="tile home-blog" id="compare" aria-labelledby="compare-title">
      <div className="section-head">
        <h2 className="title" id="compare-title">
          Compare Qubit
        </h2>
        <a className="btn btn-sm btn-grey" href="/blog">
          All posts
        </a>
      </div>
      <div className="post-grid">
        {posts.map((post) => (
          <PostCard post={post} key={post.id} />
        ))}
      </div>
    </section>
  );
}
