// The three install steps for one kind of build. DownloadScript shows the chosen build's set.
import type { ReactNode } from "react";
import type { StepsKind } from "@/lib/site/downloads";
import Icon from "../Icon";

/** One install step: its picture in a card, the number and caption under it. */
function Step({ n, caption, children }: { n: number; caption: ReactNode; children: ReactNode }) {
  return (
    <li className="dl-step">
      <div className="dl-card">{children}</div>
      <p>
        <span className="dl-num">{n}</span>
        {caption}
      </p>
    </li>
  );
}

function AppIcon({ className = "ill-app" }: { className?: string }) {
  return <img className={className} src="/icon.svg" width="64" height="64" alt="" />;
}

/** A file in a Downloads stack, its type on a band. */
function FileIll({ type, name }: { type: string; name: string }) {
  return (
    <div className="ill ill-file">
      <span className="ill-tip">Downloads</span>
      <span className="ill-doc">
        <span className="ill-band">{type}</span>
      </span>
      <span className="ill-name dl-file">{name}</span>
    </div>
  );
}

/** A terminal window. */
function TermIll({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="ill ill-term">
      <div className="ill-term-win">
        <div className="ill-bar">
          <i></i>
          <i></i>
          <i></i>
          <span>{title}</span>
        </div>
        <pre>{children}</pre>
      </div>
    </div>
  );
}

const Prompt = () => <span className="t-p">$</span>;
const File = ({ name }: { name: string }) => <span className="dl-file">{name}</span>;

function Mac() {
  return (
    <>
      <Step
        n={1}
        caption={
          <>
            Open the <b>.dmg</b> from <b>Downloads</b>
          </>
        }
      >
        <FileIll type="DMG" name="Qubit-macOS-arm64.dmg" />
      </Step>
      <Step
        n={2}
        caption={
          <>
            Drag <b>Qubit</b> into <b>Applications</b>
          </>
        }
      >
        <div className="ill ill-drag">
          <span className="ill-drag-app">
            <AppIcon />
            <svg className="ill-cursor" viewBox="0 0 24 24" aria-hidden="true">
              <path d="M5 3.5v15.2l4.1-3.9 2.6 6 2.7-1.2-2.6-5.9h5.7z" />
            </svg>
            <span>Qubit</span>
          </span>
          <svg className="ill-dash" viewBox="0 0 120 40" aria-hidden="true">
            <path d="M6 30C40 4 80 4 112 26" />
            <path d="m104 16 8 10-12 3" />
          </svg>
          <span className="ill-folder">
            <svg viewBox="0 0 80 64" aria-hidden="true">
              <path className="f-back" d="M4 10a6 6 0 0 1 6-6h18l7 7h35a6 6 0 0 1 6 6v6H4z" />
              <path className="f-front" d="M4 18h72v36a6 6 0 0 1-6 6H10a6 6 0 0 1-6-6z" />
              <path className="f-glyph" d="M40 28 31 48M40 28l9 20M33.5 42h13" />
            </svg>
            <span>Applications</span>
          </span>
        </div>
      </Step>
      <Step
        n={3}
        caption={
          <>
            Open <b>Qubit</b> from <b>Applications</b>
          </>
        }
      >
        <div className="ill ill-finder">
          <div className="ill-win">
            <div className="ill-bar">
              <i></i>
              <i></i>
              <i></i>
              <span>Applications</span>
            </div>
            <ul>
              {["Mail", "Notes", "Preview"].map((app) => (
                <li key={app}>
                  <span className="ill-dot"></span>
                  {app}
                </li>
              ))}
              <li className="on">
                <AppIcon className="ill-mini" />
                Qubit
              </li>
              {["Safari", "Terminal"].map((app) => (
                <li key={app}>
                  <span className="ill-dot"></span>
                  {app}
                </li>
              ))}
            </ul>
          </div>
        </div>
      </Step>
    </>
  );
}

function Windows() {
  return (
    <>
      <Step
        n={1}
        caption={
          <>
            Run the <b>setup</b> from <b>Downloads</b>
          </>
        }
      >
        <FileIll type="EXE" name="Qubit-windows-x64-setup.exe" />
      </Step>
      <Step
        n={2}
        caption={
          <>
            Installs for you, <b>no admin</b>
          </>
        }
      >
        <div className="ill ill-setup">
          <div className="ill-win">
            <div className="ill-bar ill-bar-win">
              <span>Qubit Setup</span>
              <i></i>
              <i></i>
              <i></i>
            </div>
            <div className="ill-setup-body">
              <AppIcon />
              <span className="ill-setup-copy">
                <b>Installing</b>
                <span className="ill-progress">
                  <span></span>
                </span>
              </span>
            </div>
          </div>
        </div>
      </Step>
      <Step
        n={3}
        caption={
          <>
            Open <b>Qubit</b> from <b>Start</b>
          </>
        }
      >
        <div className="ill ill-start">
          <div className="ill-start-panel">
            <span className="ill-search">
              <svg className="ico ico-line" viewBox="0 0 24 24" aria-hidden="true">
                <circle cx="11" cy="11" r="6" />
                <path d="m20 20-4.5-4.5" />
              </svg>
              Qubit
            </span>
            <span className="ill-result">
              <AppIcon className="ill-mini" />
              <span>
                <b>Qubit</b>
                <small>App</small>
              </span>
            </span>
          </div>
          <span className="ill-taskbar">
            <Icon name="windows" kind="bare" className="ill-win-logo" />
          </span>
        </div>
      </Step>
    </>
  );
}

function Deb() {
  return (
    <>
      <Step
        n={1}
        caption={
          <>
            Download the <b>.deb</b>
          </>
        }
      >
        <FileIll type="DEB" name="qubit_amd64.deb" />
      </Step>
      <Step
        n={2}
        caption={
          <>
            Install it with <b>apt</b>
          </>
        }
      >
        <TermIll title="~/Downloads">
          <Prompt /> sudo apt install ./<File name="qubit_amd64.deb" />
          {"\n"}
          <span className="t-m">Setting up qubit …</span>
          {"\n"}
          <Prompt /> <span className="t-caret"></span>
        </TermIll>
      </Step>
      <Step
        n={3}
        caption={
          <>
            Open <b>Qubit</b> from your apps
          </>
        }
      >
        <div className="ill ill-grid">
          <span className="ill-tile"></span>
          <span className="ill-tile"></span>
          <span className="ill-tile"></span>
          <span className="ill-tile"></span>
          <span className="ill-tile on">
            <AppIcon />
          </span>
          <span className="ill-tile"></span>
          <span className="ill-grid-label">Qubit</span>
        </div>
      </Step>
    </>
  );
}

function AppImage() {
  return (
    <>
      <Step
        n={1}
        caption={
          <>
            Download the <b>AppImage</b>
          </>
        }
      >
        <FileIll type="AppImage" name="Qubit-linux-x86_64.AppImage" />
      </Step>
      <Step
        n={2}
        caption={
          <>
            Make it <b>executable</b> and run it
          </>
        }
      >
        <TermIll title="~/Downloads">
          <Prompt /> chmod +x <File name="Qubit-linux-x86_64.AppImage" />
          {"\n"}
          <Prompt /> ./<File name="Qubit-linux-x86_64.AppImage" />
        </TermIll>
      </Step>
      <Step
        n={3}
        caption={
          <>
            <b>Qubit</b> opens
          </>
        }
      >
        <div className="ill ill-app-win">
          <div className="ill-win">
            <div className="ill-bar ill-bar-win">
              <span>Qubit</span>
              <i></i>
              <i></i>
              <i></i>
            </div>
            <div className="ill-app-body">
              <span className="ill-side">
                <i></i>
                <i></i>
                <i></i>
                <i></i>
              </span>
              <span className="ill-main">
                <svg className="ill-mark" aria-hidden="true">
                  <use href="#mark" />
                </svg>
              </span>
            </div>
          </div>
        </div>
      </Step>
    </>
  );
}

const STEPS: Record<StepsKind, () => ReactNode> = { mac: Mac, windows: Windows, deb: Deb, appimage: AppImage };

export default function InstallSteps({ kind, active = false }: { kind: StepsKind; active?: boolean }) {
  const Steps = STEPS[kind];
  return (
    <ol className="dl-steps" data-steps={kind} hidden={!active} aria-label="Install steps">
      <Steps />
    </ol>
  );
}
