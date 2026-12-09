// Centred copy over a wide pearl stage: the overview window rises out of the stage's floor with the
// pod shell overlapping its corner.
import { DOWNLOAD, GITHUB } from "@/lib/site/config";
import Icon from "../Icon";
import Picture from "../Picture";

export default function Hero() {
  return (
    <section className="hero" aria-labelledby="hero-title">
      <div className="hero-copy">
        <p className="eyebrow">
          <span>Kubernetes</span>
          <span>SSH</span>
          <span>Team vault</span>
        </p>
        <h1 id="hero-title">Your clusters and your servers, in one native app.</h1>
        <p className="hero-sub">
          Browse every Kubernetes resource, stream logs and exec into any container, then switch to your SSH hosts, keys and files without
          leaving the window.
        </p>
        <div className="cta">
          <a className="btn btn-mac" href={DOWNLOAD}>
            <Icon name="down" className="ico-down" />
            Download Qubit
          </a>
          <a className="btn btn-grey" href={GITHUB}>
            <Icon name="github" kind="solid" />
            GitHub
          </a>
        </div>
        <p className="hero-note">
          <Icon name="apple" kind="solid" />
          <Icon name="windows" kind="solid" />
          <Icon name="linux" kind="solid" />
          Free for macOS, Windows and Linux
        </p>
      </div>
      <div className="tile pearl hero-stage">
        <Picture
          name="shot-overview"
          className="shot rise"
          priority
          alt="Qubit's cluster overview: memory, disk and CPU over time, node utilization, pods by namespace, workloads needing attention and the live event stream."
        />
        <Picture name="shot-inspector" className="shot rise d1 hero-float" eager alt="A shell open inside a pod's container, in the pod inspector." />
      </div>
    </section>
  );
}
