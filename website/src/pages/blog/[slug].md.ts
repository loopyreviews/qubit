import type { GetStaticPaths } from "astro";
import { markdownResponse } from "../../lib/llms";
import { section } from "../../lib/markdown";
import { getPosts, type Post } from "../../lib/posts";

export const getStaticPaths = (async () => (await getPosts()).map((post) => ({ params: { slug: post.id }, props: { post } }))) satisfies GetStaticPaths;

export const GET = ({ props }: { props: { post: Post } }) => {
  const { post } = props;
  const { headline, description } = post.data;
  return markdownResponse(`${section({ title: headline, path: `/blog/${post.id}`, description, body: post.body ?? "" })}\n`);
};
