// src/content/blog/helm-chart.mdx
import PostPage, { postMetadata } from "@/components/site/PostPage";

export const generateMetadata = () => postMetadata("helm-chart");

export default function Page() {
  return <PostPage slug="helm-chart" />;
}
