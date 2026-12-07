// Every build of the desktop app, in the download page's picker order. `steps` names the set of
// install steps it shows (components/site/download/InstallSteps.tsx).
const BASE = "https://downloads.usequbit.app/latest";

export type StepsKind = "mac" | "windows" | "deb" | "appimage";

export interface Build {
  id: string;
  os: string;
  detail: string;
  arch: string;
  type: string;
  logo: string;
  file: string;
  steps: StepsKind;
  req: string;
}

export const BUILDS: Build[] = [
  { id: "mac", os: "macOS", detail: "Apple silicon", arch: "Apple silicon", type: "DMG", logo: "apple", file: "Qubit-macOS-arm64.dmg", steps: "mac", req: "macOS 13 or later" },
  { id: "windows", os: "Windows", detail: "x64", arch: "x64", type: "EXE", logo: "windows", file: "Qubit-windows-x64-setup.exe", steps: "windows", req: "Windows 10 or 11" },
  { id: "deb", os: "Ubuntu, Debian", detail: "x86_64", arch: "x86_64", type: "DEB", logo: "ubuntu", file: "qubit_amd64.deb", steps: "deb", req: "Ubuntu 22.04, Debian 12 or later" },
  { id: "appimage", os: "Linux", detail: "AppImage, x86_64", arch: "x86_64", type: "AppImage", logo: "linux", file: "Qubit-linux-x86_64.AppImage", steps: "appimage", req: "Ubuntu 22.04, Fedora 36 or later" },
  { id: "deb-arm64", os: "Ubuntu, Debian", detail: "ARM64", arch: "ARM64", type: "DEB", logo: "ubuntu", file: "qubit_arm64.deb", steps: "deb", req: "Ubuntu 22.04, Debian 12 or later" },
  { id: "appimage-arm64", os: "Linux", detail: "AppImage, ARM64", arch: "ARM64", type: "AppImage", logo: "linux", file: "Qubit-linux-aarch64.AppImage", steps: "appimage", req: "Ubuntu 22.04, Fedora 36 or later" },
];

export const buildUrl = (b: Build) => `${BASE}/${b.file}`;
export const STEPS_KINDS: StepsKind[] = ["mac", "windows", "deb", "appimage"];
