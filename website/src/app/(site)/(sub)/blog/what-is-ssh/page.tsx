// src/content/blog/what-is-ssh.mdx
import PostPage, { postMetadata } from "@/components/site/PostPage";

export const generateMetadata = () => postMetadata("what-is-ssh");

export default function Page() {
  return <PostPage slug="what-is-ssh" />;
}
