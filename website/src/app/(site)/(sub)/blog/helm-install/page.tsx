// src/content/blog/helm-install.mdx
import PostPage, { postMetadata } from "@/components/site/PostPage";

export const generateMetadata = () => postMetadata("helm-install");

export default function Page() {
  return <PostPage slug="helm-install" />;
}
