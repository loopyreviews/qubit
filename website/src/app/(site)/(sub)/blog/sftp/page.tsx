// src/content/blog/sftp.mdx
import PostPage, { postMetadata } from "@/components/site/PostPage";

export const generateMetadata = () => postMetadata("sftp");

export default function Page() {
  return <PostPage slug="sftp" />;
}
