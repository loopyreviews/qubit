// src/content/blog/kustomize.mdx
import PostPage, { postMetadata } from "@/components/site/PostPage";

export const generateMetadata = () => postMetadata("kustomize");

export default function Page() {
  return <PostPage slug="kustomize" />;
}
