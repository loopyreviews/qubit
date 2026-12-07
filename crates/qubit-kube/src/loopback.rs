//! The one-time macOS setup that gives every forward its own address and a `.qubit` name.
//!
//! Two things need root, once: loopback aliases 127.77.0.1–254 (re-added at boot by a small
//! LaunchDaemon) and `/etc/resolver/qubit`, which sends `*.qubit` lookups to Qubit's responder.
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

/// Whether the aliases and the resolver are in place.
#[cfg(target_os = "macos")]
pub fn ready() -> bool {
    std::path::Path::new(RESOLVER).exists() && std::net::UdpSocket::bind((address(254), 0)).is_ok()
}

#[cfg(target_os = "macos")]
fn script() -> String {
    let aliases = "i=1; while [ $i -le 254 ]; do /sbin/ifconfig lo0 alias 127.77.0.$i up; i=$((i+1)); done";
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>/bin/sh</string><string>-c</string><string>{aliases}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
    );
    format!(
        "set -e\n\
         mkdir -p /etc/resolver\n\
         printf 'nameserver 127.0.0.1\\nport {port}\\n' > {RESOLVER}\n\
         cat > {DAEMON} <<'QUBIT_PLIST'\n{plist}QUBIT_PLIST\n\
         chown root:wheel {DAEMON}\n\
         chmod 644 {DAEMON} {RESOLVER}\n\
         launchctl bootout system/{LABEL} 2>/dev/null || true\n\
         launchctl bootstrap system {DAEMON}\n\
         {aliases}\n",
        port = crate::dns::DNS_PORT,
    )
}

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

/// Install the aliases, the boot daemon and the resolver. Blocks on the password prompt.
#[cfg(target_os = "macos")]
pub fn install() -> Result<()> {
    run_as_admin(&script(), "Qubit wants to give port forwards their own .qubit addresses.")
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
         i=1; while [ $i -le 254 ]; do /sbin/ifconfig lo0 -alias 127.77.0.$i 2>/dev/null; i=$((i+1)); done; true\n"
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

    #[test]
    #[cfg(target_os = "macos")]
    fn script_writes_resolver_and_daemon() {
        let s = super::script();
        assert!(s.contains("port 53535"));
        assert!(s.contains("launchctl bootstrap system"));
        assert!(s.contains("ifconfig lo0 alias 127.77.0.$i"));
    }
}
