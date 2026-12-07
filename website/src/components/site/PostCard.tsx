// A post's card: its cover (a screenshot on the post's gradient), title, summary and date.
import { dateLabel, type Post } from "@/lib/site/content";
import Picture from "./Picture";

interface Props {
  post: Post;
  level?: "h2" | "h3";
  eager?: boolean;
}

export default function PostCard({ post, level: Title = "h3", eager = false }: Props) {
  const { title, description, date, gradient, cover } = post.data;
  return (
    <a className="post-card" href={`/blog/${post.id}`}>
      <div className={`cover pearl g-${gradient}`} aria-hidden="true">
        <Picture name={`blog-${cover}`} alt="" className="shot" eager={eager} />
      </div>
      <div className="post-card-body">
        <Title>{title}</Title>
        <p>{description}</p>
        <p className="post-meta">
          <time dateTime={date}>{dateLabel(date)}</time>
        </p>
      </div>
    </a>
  );
}
