import { DOWNLOAD } from "@/lib/site/config";
import Icon from "../Icon";
import Picture from "../Picture";

export default function Hero() {
  return (
    <section className="hero" aria-labelledby="hero-title">
      <div className="hero-copy">
        <h1 id="hero-title">
          <span>Kubernetes and SSH,</span> <span>in one native app.</span>
        </h1>
        <a className="hero-download" href={DOWNLOAD}>
          <Icon name="apple" kind="solid" />
          Download for Mac
        </a>
        <div className="hero-platforms" aria-label="Supported platforms">
          <span>Supports</span>
          <div className="hero-platform-logos">
            <span className="hero-platform" role="img" aria-label="macOS" title="macOS">
              <Icon name="apple" kind="solid" />
            </span>
            <span className="hero-platform" role="img" aria-label="Windows" title="Windows">
              <Icon name="windows" kind="solid" />
            </span>
            <span className="hero-platform" role="img" aria-label="Linux" title="Linux">
              <Icon name="linux" kind="solid" />
            </span>
          </div>
        </div>
      </div>
      <Picture
        name="shot-overview"
        className="hero-shot"
        priority
        alt="Qubit's cluster overview: memory, disk and CPU over time, node utilization, pods by namespace, workloads needing attention and the live event stream."
      />
    </section>
  );
}
