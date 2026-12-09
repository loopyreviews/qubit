import { image } from "@/lib/site/images";

export default function Intro() {
  const pods = image("shot-pods-dark.webp");
  return (
    <section className="tile dark intro" id="features" aria-label="About Qubit">
      <div className="intro-copy">
        <p className="lede">
          <b>Qubit is a native app for the clusters and servers you run.</b> Browse every Kubernetes resource, stream logs and open a shell in
          any container. Then switch to SSH for your hosts, keys and files without leaving the window.
        </p>
        <p className="lede">All rendered on the GPU, and as fast as it looks.</p>
      </div>
      <div className="tilt" aria-hidden="true">
        <img src={pods.src} width={pods.width} height={pods.height} alt="" loading="lazy" />
      </div>
    </section>
  );
}
