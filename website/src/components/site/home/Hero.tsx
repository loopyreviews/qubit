import { DOWNLOAD, GITHUB } from "@/lib/site/config";
import Icon from "../Icon";
import Picture from "../Picture";

export default function Hero() {
  return (
    <section className="hero" aria-labelledby="hero-title">
      <div className="tile hero-copy">
        <h1 id="hero-title">
          Meet{" "}
          <svg className="hero-mark" role="img" aria-label="Qubit">
            <use href="#wordmark" />
          </svg>{" "}
          <span className="muted">Kubernetes and SSH, in one native app.</span>
        </h1>
        <div className="cta">
          <a className="btn btn-mac" href={DOWNLOAD}>
            <Icon name="down" className="ico-down" />
            Download
          </a>
          <a className="btn btn-grey" href={GITHUB}>
            GitHub
          </a>
        </div>
        <p className="hero-note">macOS, Windows and Linux</p>
      </div>
      <div className="tile pearl hero-stage">
        <Picture
          name="shot-overview"
          className="shot rise"
          priority
          alt="Qubit's cluster overview: memory, disk and CPU over time, node utilization, pods by namespace, workloads needing attention and the live event stream."
        />
      </div>
      <div className="tile pearl warm hero-side">
        <Picture name="shot-inspector" className="shot rise d1" eager alt="A shell open inside a pod's container, in the pod inspector." />
      </div>
    </section>
  );
}
