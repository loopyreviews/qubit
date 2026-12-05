//! The one-time macOS setup that gives every forward its own address and a `.qubit` name.
//!
//! Two things need root, once: loopback aliases 127.77.0.1–254 (re-added at boot by a small
//! LaunchDaemon) and `/etc/resolver/qubit`, which sends `*.qubit` lookups to Qubit's responder.
//! [`install`] asks for an administrator password through the standard macOS prompt; until then
//! forwards fall back to 127.0.0.1.

use anyhow::{Result, bail};
use std::net::Ipv4Addr;

pub const RESOLVER: &str = "/etc/resolver/qubit";
pub const DAEMON: &str = "/Library/LaunchDaemons/app.tryloopy.qubit.loopback.plist";
const LABEL: &str = "app.tryloopy.qubit.loopback";

/// The address for forward slot `n` (1–254).
pub fn address(n: u8) -> Ipv4Addr {
    Ipv4Addr::new(127, 77, 0, n)
}

/// Whether the aliases and the resolver are in place.
pub fn ready() -> bool {
    std::path::Path::new(RESOLVER).exists() && std::net::UdpSocket::bind((address(254), 0)).is_ok()
}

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

fn run_as_admin(script: &str, prompt: &str) -> Result<()> {
    if !cfg!(target_os = "macos") {
        bail!("only available on macOS");
    }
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
pub fn install() -> Result<()> {
    run_as_admin(&script(), "Qubit wants to give port forwards their own .qubit addresses.")
}

/// Remove everything [`install`] added.
pub fn uninstall() -> Result<()> {
    let s = format!(
        "launchctl bootout system/{LABEL} 2>/dev/null || true\n\
         rm -f {DAEMON} {RESOLVER}\n\
         i=1; while [ $i -le 254 ]; do /sbin/ifconfig lo0 -alias 127.77.0.$i 2>/dev/null; i=$((i+1)); done; true\n"
    );
    run_as_admin(&s, "Qubit wants to remove its .qubit port forward addresses.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn script_writes_resolver_and_daemon() {
        let s = super::script();
        assert!(s.contains("port 53535"));
        assert!(s.contains("launchctl bootstrap system"));
        assert!(s.contains("ifconfig lo0 alias 127.77.0.$i"));
    }
}
