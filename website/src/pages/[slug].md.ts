import type { GetStaticPaths } from "astro";
import { markdownResponse } from "../lib/llms";
import { section } from "../lib/markdown";
import { getLanding, type Landing } from "../lib/posts";

export const getStaticPaths = (async () => (await getLanding()).map((page) => ({ params: { slug: page.id }, props: { page } }))) satisfies GetStaticPaths;

export const GET = ({ props }: { props: { page: Landing } }) => {
  const { page } = props;
  const { headline, description, faq } = page.data;
  return markdownResponse(`${section({ title: headline, path: `/${page.id}`, description, body: page.body ?? "", faq })}\n`);
};
