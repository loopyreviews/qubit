// src/content/blog/oomkilled.mdx
import PostPage, { postMetadata } from "@/components/site/PostPage";

export const generateMetadata = () => postMetadata("oomkilled");

export default function Page() {
  return <PostPage slug="oomkilled" />;
}
