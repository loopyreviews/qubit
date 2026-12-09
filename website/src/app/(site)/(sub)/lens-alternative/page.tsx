// src/content/landing/lens-alternative.mdx
import LandingPage, { landingMetadata } from "@/components/site/LandingPage";

export const generateMetadata = () => landingMetadata("lens-alternative");

export default function Page() {
  return <LandingPage slug="lens-alternative" />;
}
