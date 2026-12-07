// A tile of post cards under a title: whole rows only.
import { fullRows, type Post } from "@/lib/site/content";
import PostCard from "./PostCard";

export default function MorePosts({ title, posts }: { title: string; posts: Post[] }) {
  return (
    <section className="tile more" aria-labelledby="more-title">
      <h2 className="title" id="more-title">
        {title}
      </h2>
      <div className="post-grid">
        {fullRows(posts).map((post) => (
          <PostCard post={post} key={post.id} />
        ))}
      </div>
    </section>
  );
}
