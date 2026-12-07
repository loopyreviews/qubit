// The call to action that closes the blog and landing pages.
import { DOCS, DOWNLOAD } from "@/lib/site/config";
import Icon from "./Icon";

export default function TryQubit() {
  return (
    <section className="tile dark post-cta" aria-labelledby="cta-title">
      <div>
        <h2 className="title" id="cta-title">
          Try Qubit
        </h2>
        <p className="lede">Free for one person. $60 a month for a team on Qubit Cloud, and free on your own server.</p>
      </div>
      <div className="cta">
        <a className="btn btn-sm btn-light" href={DOWNLOAD}>
          <Icon name="down" className="ico-down" />
          Download
        </a>
        <a className="btn btn-sm btn-ghost" href={`${DOCS}/quickstart`}>
          Quickstart
          <Icon name="arrow" />
        </a>
      </div>
    </section>
  );
}
