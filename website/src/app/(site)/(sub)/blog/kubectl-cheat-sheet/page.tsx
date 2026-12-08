// src/content/blog/kubectl-cheat-sheet.mdx
import PostPage, { postMetadata } from "@/components/site/PostPage";

export const generateMetadata = () => postMetadata("kubectl-cheat-sheet");

export default function Page() {
  return <PostPage slug="kubectl-cheat-sheet" />;
}
