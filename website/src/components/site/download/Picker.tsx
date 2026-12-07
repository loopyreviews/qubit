// The platform picker: our own listbox, opened from a filled pill (DownloadScript).
import { BUILDS, buildUrl } from "@/lib/site/downloads";
import Icon from "../Icon";

export default function Picker() {
  const first = BUILDS[0];
  return (
    <div className="dl-pick">
      <button className="dl-picker" id="dl-picker" type="button" aria-haspopup="listbox" aria-expanded="false" aria-controls="dl-list" aria-label="Platform">
        <span id="dl-picked">
          <Icon name={first.logo} kind="bare" className="dl-logo" />
          <span className="dl-opt-os">{first.os}</span>
          <span className="dl-opt-detail">{first.detail}</span>
        </span>
        <Icon name="chev" className="dl-chev" />
      </button>
      <ul className="dl-list" id="dl-list" role="listbox" aria-label="Platform" tabIndex={-1} hidden>
        {BUILDS.map((b, i) => (
          <li
            key={b.id}
            className="dl-opt"
            role="option"
            id={`opt-${b.id}`}
            aria-selected={i === 0 ? "true" : "false"}
            data-id={b.id}
            data-url={buildUrl(b)}
            data-file={b.file}
            data-steps={b.steps}
            data-req={b.req}
            data-logo={`i-${b.logo}`}
            data-os={b.os}
            data-detail={b.detail}
          >
            <Icon name={b.logo} kind="bare" className="dl-logo" />
            <span className="dl-opt-os">{b.os}</span>
            <span className="dl-opt-detail">{b.detail}</span>
            <Icon name="check" className="dl-tick" />
          </li>
        ))}
      </ul>
    </div>
  );
}
