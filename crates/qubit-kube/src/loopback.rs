//! The one-time macOS setup that gives every forward its own address and a `.qubit` name.
//!
//! Two things need root, once: `/etc/resolver/qubit`, which sends `*.qubit` lookups to Qubit's
//! responder, and a small LaunchDaemon that adds or removes one loopback alias in 127.77.0.1–254
//! when Qubit asks over a socket only this user can open. [`claim`] adds a forward's address when
//! it starts and [`release`] removes it when it stops, so lo0 carries only the addresses in use
//! and none after a reboot. (Every alias on lo0 is another address mDNSResponder answers for
//! this Mac's `.local` name; 254 of them made each mDNS packet slow enough to stall all DNS.)
//! [`install`] asks for an administrator password through the standard macOS prompt; until then
//! forwards fall back to 127.0.0.1.
//!
//! Windows answers on all of 127.0.0.0/8 already, so only the name needs setup: a Name Resolution
//! Policy Table rule sends `*.qubit` to Qubit's responder at [`crate::dns::DNS_ADDR`] (NRPT can't
//! name a port, so it listens on 53; Windows has no privileged ports). Adding the rule takes one
//! UAC prompt.
//!
//! Linux also answers on all of 127.0.0.0/8. A systemd-resolved drop-in ([`RESOLVED_DROPIN`])
//! routes `~qubit` to the responder on 127.0.0.1:[`crate::dns::DNS_PORT`]; writing it takes one
//! polkit (`pkexec`) prompt.

use anyhow::Result;
#[cfg(target_os = "macos")]
use anyhow::bail;
use std::net::Ipv4Addr;

pub const RESOLVER: &str = "/etc/resolver/qubit";
pub const DAEMON: &str = "/Library/LaunchDaemons/app.tryloopy.qubit.loopback.plist";
/// The daemon's socket: a request is one line, `add <n>` or `del <n>`; the answer is `ok`.
#[cfg(target_os = "macos")]
pub const SOCKET: &str = "/var/run/app.tryloopy.qubit.loopback.sock";
pub const RESOLVED_DROPIN: &str = "/etc/systemd/resolved.conf.d/qubit.conf";
#[cfg(target_os = "macos")]
const LABEL: &str = "app.tryloopy.qubit.loopback";

/// The address for forward slot `n` (1–254).
pub fn address(n: u8) -> Ipv4Addr {
    Ipv4Addr::new(127, 77, 0, n)
}

/// In the browser there is no machine to set up: never ready, and installing says why.
#[cfg(target_arch = "wasm32")]
pub fn ready() -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
pub fn install() -> Result<()> {
    Err(anyhow::anyhow!(crate::remote::DESKTOP_ONLY))
}

#[cfg(target_arch = "wasm32")]
pub fn uninstall() -> Result<()> {
    Err(anyhow::anyhow!(crate::remote::DESKTOP_ONLY))
}

/// Whether the aliases and the resolver are in place.
#[cfg(windows)]
pub fn ready() -> bool {
    windows::rule_exists()
}

/// Whether systemd-resolved routes `.qubit` to Qubit.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn ready() -> bool {
    std::path::Path::new(RESOLVED_DROPIN).exists()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn linux_script() -> String {
    format!(
        "set -e\n\
         command -v resolvectl >/dev/null || {{ echo 'needs systemd-resolved' >&2; exit 3; }}\n\
         mkdir -p /etc/systemd/resolved.conf.d\n\
         printf '[Resolve]\\nDNS=127.0.0.1:{port}\\nDomains=~qubit\\n' > {RESOLVED_DROPIN}\n\
         chmod 644 {RESOLVED_DROPIN}\n\
         systemctl restart systemd-resolved\n",
        port = crate::dns::DNS_PORT,
    )
}

/// Whether the resolver and the alias daemon are in place for this user. An install from
/// before the daemon took requests has no socket, so it shows as not set up and [`install`]
/// replaces it. The socket belongs to the user who ran setup: on a Mac with several accounts,
/// only that one can connect, so the others see setup as not done (running it moves the helper
/// to them).
#[cfg(target_os = "macos")]
pub fn ready() -> bool {
    std::path::Path::new(RESOLVER).exists() && std::os::unix::net::UnixStream::connect(SOCKET).is_ok()
}

/// What launchd runs, as root, for each connection to [`SOCKET`] (stdin and stdout are the
/// connection). `add <n>` and `del <n>` take one slot number, 1–254 without leading zeros;
/// `clear` removes every 127.77.0.x alias. So it can only touch 127.77.0.0/24. No `&`, `<` or
/// `>`: it goes into the plist as is. The first line names `ifconfig` so tests can stub it.
#[cfg(target_os = "macos")]
const HELPER: &str = r#"IFC=/sbin/ifconfig
read -r op n
case "$op" in
clear)
  failed=0
  for a in $($IFC lo0 | awk '$1 == "inet" { print $2 }'); do
    case "$a" in 127.77.0.*) $IFC lo0 -alias "$a" || failed=1 ;; esac
  done
  if [ $failed = 1 ]; then exit 1; fi
  echo ok
  exit 0 ;;
add|del) ;;
*) exit 1 ;;
esac
case "$n" in ""|0*|*[!0-9]*) exit 1 ;; esac
if [ "$n" -gt 254 ]; then exit 1; fi
if [ "$op" = add ]; then $IFC lo0 alias 127.77.0.$n up; else $IFC lo0 -alias 127.77.0.$n; fi || exit 1
echo ok
"#;

/// The setup script. `uid` owns the socket, so only that user can ask for aliases.
#[cfg(target_os = "macos")]
fn script(uid: u32) -> String {
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>/bin/sh</string><string>-c</string><string>{HELPER}</string></array>
<key>inetdCompatibility</key><dict><key>Wait</key><false/></dict>
<key>Sockets</key><dict><key>Listeners</key><dict>
<key>SockPathName</key><string>{SOCKET}</string>
<key>SockPathOwner</key><integer>{uid}</integer>
<key>SockPathMode</key><integer>384</integer>
</dict></dict>
</dict></plist>
"#
    );
    // The 254 aliases an older install added at boot come off now rather than at the next reboot.
    format!(
        "set -e\n\
         mkdir -p /etc/resolver\n\
         printf 'nameserver 127.0.0.1\\nport {port}\\n' > {RESOLVER}\n\
         cat > {DAEMON} <<'QUBIT_PLIST'\n{plist}QUBIT_PLIST\n\
         chown root:wheel {DAEMON}\n\
         chmod 644 {DAEMON} {RESOLVER}\n\
         launchctl bootout system/{LABEL} 2>/dev/null || true\n\
         {REMOVE_ALL}\n\
         launchctl bootstrap system {DAEMON}\n",
        port = crate::dns::DNS_PORT,
    )
}

/// Removes every 127.77.0.x alias, present or not.
#[cfg(target_os = "macos")]
const REMOVE_ALL: &str =
    "i=1; while [ $i -le 254 ]; do /sbin/ifconfig lo0 -alias 127.77.0.$i 2>/dev/null; i=$((i+1)); done; true";

/// The 127.77.0.x slot `ip` is, if it is one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn slot(ip: Ipv4Addr) -> Option<u8> {
    match ip.octets() {
        [127, 77, 0, n @ 1..=254] => Some(n),
        _ => None,
    }
}

/// Requests to the alias daemon go through one thread, in the order they were made, so a
/// slot's removal can't overtake its addition (or the other way round). The thread starts by
/// clearing aliases a crashed or killed Qubit left behind.
#[cfg(target_os = "macos")]
mod aliases {
    use anyhow::{Result, bail};
    use std::io::{Read, Write};
    use std::sync::OnceLock;
    use std::sync::mpsc::{Sender, channel};
    use std::time::Duration;

    pub enum Job {
        Add(u8, Sender<Result<()>>),
        Del(u8),
        Clear(Sender<()>),
    }

    pub fn send(job: Job) {
        static QUEUE: OnceLock<Sender<Job>> = OnceLock::new();
        let queue = QUEUE.get_or_init(|| {
            let (tx, rx) = channel::<Job>();
            std::thread::Builder::new()
                .name("qubit-loopback".into())
                .spawn(move || {
                    if std::path::Path::new(super::SOCKET).exists() {
                        logged(request("clear", None));
                    }
                    for job in rx {
                        match job {
                            Job::Add(n, reply) => {
                                let res = request("add", Some(n));
                                if res.is_err() {
                                    // It may have been added anyway (a timeout after the
                                    // script ran); the forward won't use it, so take it off.
                                    let _ = request("del", Some(n));
                                }
                                let _ = reply.send(res);
                            }
                            Job::Del(n) => logged(request("del", Some(n))),
                            Job::Clear(done) => {
                                logged(request("clear", None));
                                let _ = done.send(());
                            }
                        }
                    }
                })
                .expect("spawn loopback thread");
            tx
        });
        let _ = queue.send(job);
    }

    fn logged(r: Result<()>) {
        if let Err(e) = r {
            log::warn!("loopback: {e:#}");
        }
    }

    fn request(op: &str, n: Option<u8>) -> Result<()> {
        let line = match n {
            Some(n) => format!("{op} {n}\n"),
            None => format!("{op}\n"),
        };
        let mut s = std::os::unix::net::UnixStream::connect(super::SOCKET)?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        s.write_all(line.as_bytes())?;
        s.shutdown(std::net::Shutdown::Write)?;
        let mut out = String::new();
        s.read_to_string(&mut out)?;
        if out.lines().last() != Some("ok") {
            bail!("{}: {}", line.trim(), out.trim());
        }
        Ok(())
    }
}

/// A pending [`claim`]: the request is already queued, [`Claim::wait`] gets its answer.
pub struct Claim(#[cfg(target_os = "macos")] Option<std::sync::mpsc::Receiver<Result<()>>>);

impl Claim {
    /// Blocks for the daemon's answer (a few milliseconds, at most about five seconds).
    #[cfg(target_os = "macos")]
    pub fn wait(self) -> Result<()> {
        match self.0 {
            Some(rx) => rx.recv().map_err(|_| anyhow::anyhow!("loopback helper stopped"))?,
            None => Ok(()),
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn wait(self) -> Result<()> {
        Ok(())
    }
}

/// Add `ip`'s loopback alias so a forward can listen on it. The request is queued before this
/// returns, so a later [`release`] of the same address is handled after it. Anything but a
/// 127.77.0.x address needs nothing.
#[cfg(target_os = "macos")]
pub fn claim(ip: Ipv4Addr) -> Claim {
    Claim(slot(ip).map(|n| {
        let (tx, rx) = std::sync::mpsc::channel();
        aliases::send(aliases::Job::Add(n, tx));
        rx
    }))
}

/// Remove `ip`'s alias once nothing listens on it. Doesn't block.
#[cfg(target_os = "macos")]
pub fn release(ip: Ipv4Addr) {
    if let Some(n) = slot(ip) {
        aliases::send(aliases::Job::Del(n));
    }
}

/// Remove every 127.77.0.x alias, for quitting. Waits up to `timeout` for it to finish.
#[cfg(target_os = "macos")]
pub fn release_all(timeout: std::time::Duration) {
    if !std::path::Path::new(SOCKET).exists() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    aliases::send(aliases::Job::Clear(tx));
    let _ = rx.recv_timeout(timeout);
}

/// Elsewhere all of 127.0.0.0/8 answers already.
#[cfg(not(target_os = "macos"))]
pub fn claim(_ip: Ipv4Addr) -> Claim {
    Claim()
}

#[cfg(not(target_os = "macos"))]
pub fn release(_ip: Ipv4Addr) {}

#[cfg(not(target_os = "macos"))]
pub fn release_all(_timeout: std::time::Duration) {}

#[cfg(target_os = "macos")]
fn run_as_admin(script: &str, prompt: &str) -> Result<()> {
    let dir = std::env::temp_dir().join(format!("qubit-helper-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let path = dir.join("setup.sh");
    std::fs::write(&path, script)?;
    let apple = format!(
        "do shell script \"/bin/sh {}\" with prompt \"{prompt}\" with administrator privileges",
        path.display()
    );
    let out = std::process::Command::new("/usr/bin/osascript").arg("-e").arg(apple).output()?;
    let _ = std::fs::remove_dir_all(&dir);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("-128") {
            bail!("cancelled");
        }
        bail!("{}", err.trim());
    }
    Ok(())
}

/// Install the aliases, the boot daemon and the resolver. Blocks on the password prompt.
#[cfg(windows)]
pub fn install() -> Result<()> {
    windows::elevated(&format!(
        "Get-DnsClientNrptRule | Where-Object {{ $_.Namespace -contains '.qubit' }} | Remove-DnsClientNrptRule -Force; \
         Add-DnsClientNrptRule -Namespace '.qubit' -NameServers '{}' -Comment 'Qubit port forwards'",
        crate::dns::DNS_ADDR
    ))
}

/// Route `.qubit` through systemd-resolved. Blocks on the polkit prompt.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn install() -> Result<()> {
    linux::pkexec(&linux_script())
}

/// Remove the systemd-resolved drop-in.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn uninstall() -> Result<()> {
    linux::pkexec(&format!("rm -f {RESOLVED_DROPIN}\nsystemctl restart systemd-resolved\n"))
}

#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    use anyhow::{Result, bail};

    /// Runs `script` as root through polkit's password prompt, and waits.
    pub fn pkexec(script: &str) -> Result<()> {
        let out = std::process::Command::new("pkexec").args(["/bin/sh", "-c", script]).output();
        let out = match out {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!("needs pkexec (polkit)"),
            Err(e) => return Err(e.into()),
        };
        match out.status.code() {
            Some(0) => Ok(()),
            // 126: the prompt was dismissed; 127: not authorized.
            Some(126) | Some(127) => bail!("cancelled"),
            _ => bail!("{}", String::from_utf8_lossy(&out.stderr).trim()),
        }
    }
}

/// Install the alias daemon and the resolver. Blocks on the password prompt.
#[cfg(target_os = "macos")]
pub fn install() -> Result<()> {
    let out = std::process::Command::new("/usr/bin/id").arg("-u").output()?;
    let uid: u32 = String::from_utf8_lossy(&out.stdout).trim().parse()?;
    run_as_admin(&script(uid), "Qubit wants to give port forwards their own .qubit addresses.")
}

/// Remove everything [`install`] added.
#[cfg(windows)]
pub fn uninstall() -> Result<()> {
    windows::elevated("Get-DnsClientNrptRule | Where-Object { $_.Namespace -contains '.qubit' } | Remove-DnsClientNrptRule -Force")
}

/// Remove everything [`install`] added.
#[cfg(target_os = "macos")]
pub fn uninstall() -> Result<()> {
    let s = format!(
        "launchctl bootout system/{LABEL} 2>/dev/null || true\n\
         rm -f {DAEMON} {RESOLVER}\n\
         {REMOVE_ALL}\n"
    );
    run_as_admin(&s, "Qubit wants to remove its .qubit port forward addresses.")
}

#[cfg(windows)]
mod windows {
    use anyhow::{Result, bail};
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const POLICIES: &str = r"HKLM\SYSTEM\CurrentControlSet\Services\Dnscache\Parameters\DnsPolicyConfig";

    /// Whether an NRPT rule names `.qubit` (read from the registry: no PowerShell, no prompt).
    pub fn rule_exists() -> bool {
        Command::new("reg.exe")
            .args(["query", POLICIES, "/s", "/f", ".qubit", "/d"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains(".qubit"))
    }

    /// Runs PowerShell `script` as administrator through the UAC prompt, and waits.
    pub fn elevated(script: &str) -> Result<()> {
        let inner = script.replace('\'', "''");
        let outer = format!(
            "try {{ $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -WindowStyle Hidden \
             -ArgumentList '-NoProfile','-NonInteractive','-Command','{inner}'; exit $p.ExitCode }} \
             catch {{ exit 1223 }}"
        );
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &outer])
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        match out.status.code() {
            Some(0) => Ok(()),
            // ERROR_CANCELLED: the UAC prompt was declined.
            Some(1223) => bail!("cancelled"),
            _ => bail!("{}", String::from_utf8_lossy(&out.stderr).trim()),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn linux_script_routes_qubit() {
        let s = super::linux_script();
        assert!(s.contains("DNS=127.0.0.1:53535"));
        assert!(s.contains("Domains=~qubit"));
    }

    use std::net::Ipv4Addr;

    #[test]
    fn slots_are_127_77_0_1_to_254() {
        assert_eq!(super::slot(Ipv4Addr::new(127, 77, 0, 1)), Some(1));
        assert_eq!(super::slot(Ipv4Addr::new(127, 77, 0, 254)), Some(254));
        assert_eq!(super::slot(Ipv4Addr::new(127, 77, 0, 0)), None);
        assert_eq!(super::slot(Ipv4Addr::new(127, 77, 0, 255)), None);
        assert_eq!(super::slot(Ipv4Addr::LOCALHOST), None);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn script_writes_resolver_and_daemon() {
        let s = super::script(501);
        assert!(s.contains("port 53535"));
        assert!(s.contains("launchctl bootstrap system"));
        assert!(s.contains("<key>SockPathOwner</key><integer>501</integer>"));
        // Nothing at boot: the daemon runs only when Qubit connects.
        assert!(!s.contains("RunAtLoad"));
    }

    /// The plist the script writes is one launchd will load.
    #[test]
    #[cfg(target_os = "macos")]
    fn plist_is_valid() {
        let s = super::script(501);
        let start = s.find("<?xml").unwrap();
        let end = s.rfind("QUBIT_PLIST").unwrap();
        let path = std::env::temp_dir().join(format!("qubit-plist-test-{}.plist", std::process::id()));
        std::fs::write(&path, &s[start..end]).unwrap();
        let out = std::process::Command::new("/usr/bin/plutil").arg("-lint").arg(&path).output().unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    }

    /// The daemon's script, with `ifconfig` stubbed out, takes only well-formed slots, and
    /// `clear` removes exactly the 127.77.0.x aliases.
    #[test]
    #[cfg(target_os = "macos")]
    fn helper_takes_only_slots() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("qubit-helper-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stub = dir.join("ifconfig");
        std::fs::write(
            &stub,
            "#!/bin/sh\nif [ \"$#\" = 1 ]; then printf '\\tinet 127.0.0.1 netmask 0xff000000\\n\\tinet 127.77.0.3 netmask 0xff000000\\n\\tinet 127.77.0.12 netmask 0xff000000\\n'; else echo \"$@\"; fi\n",
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let script = super::HELPER.replacen("IFC=/sbin/ifconfig", &format!("IFC={}", stub.display()), 1);
        let run = |input: &str| {
            let mut child = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(&script)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        assert_eq!(run("add 5\n"), "lo0 alias 127.77.0.5 up\nok\n");
        assert_eq!(run("del 254\n"), "lo0 -alias 127.77.0.254\nok\n");
        assert_eq!(run("clear\n"), "lo0 -alias 127.77.0.3\nlo0 -alias 127.77.0.12\nok\n");
        // A removal that fails means no `ok`, so the failure is logged.
        std::fs::write(
            &stub,
            "#!/bin/sh\nif [ \"$#\" = 1 ]; then printf '\\tinet 127.77.0.3 netmask 0xff000000\\n'; else exit 1; fi\n",
        )
        .unwrap();
        assert_eq!(run("clear\n"), "");
        for bad in ["add 0\n", "add 255\n", "add 010\n", "add 5;reboot\n", "add\n", "up 5\n", "add 1.2\n"] {
            assert_eq!(run(bad), "", "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
