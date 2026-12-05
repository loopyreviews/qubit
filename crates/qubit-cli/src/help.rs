//! `qubit help`: written for a coding agent reading it cold, so it leads with what qubit is for,
//! when to reach for it, and runnable examples.

pub const MAIN: &str = r#"qubit — Kubernetes and SSH through the Qubit app, for you and your coding agents.

qubit talks to the running Qubit app. The app holds the SSH keys, passwords, org certificates
and kubeconfig credentials and runs every operation itself; none of them ever reach this
command. The owner decides per host and per Kubernetes context whether agents may act (Off, Ask,
Allow). When the answer is Ask, the command waits while the owner approves or denies it in the
app, so a write can take a moment: wait for it, don't retry.

Use qubit instead of raw ssh / kubectl / scp when:
  - the host is in the owner's Qubit vault (list them with `qubit ssh hosts`), or
  - the cluster is in the owner's kubeconfig and you should go through their approvals.
Read before you write: get, describe, logs and events first; apply, delete, scale, restart and
exec only when the task needs them.

COMMANDS
  qubit status                          Is the app up, the vault unlocked, agent access on?
  qubit ssh hosts                       Hosts in the vault you may use (label, address, access)
  qubit ssh run <host> -- <command>     Run a command (no TTY); its exit code is qubit's
  qubit ssh put <local> <host>:<path>   Upload a file over SFTP
  qubit ssh get <host>:<path> [local]   Download a file over SFTP (local `-` = stdout)
  qubit kube contexts                   Contexts and their access levels
  qubit kube get <kind> [name]          List or show resources (any kind, CRDs included)
  qubit kube describe <kind> <name>     kubectl-describe style text, with events
  qubit kube logs <pod>                 Container logs (no follow; use --tail / --since)
  qubit kube exec <pod> -- <command>    Run a command in a container
  qubit kube events                     Recent events, newest last
  qubit kube apply -f <file|->          Server-side apply a manifest (YAML or JSON, multi-doc)
  qubit kube delete <kind> <name>       Delete a resource
  qubit kube scale <kind> <name> --replicas N
  qubit kube restart <kind> <name>      Rolling restart (deployment, statefulset, daemonset)
  qubit agent install|remove|status     Install this skill into Claude Code, Codex and Muse
  qubit help [ssh|kube|agent|exit-codes]

GLOBAL FLAGS
  --json            Machine-readable output on stdout (errors too)
  --agent <name>    Who is asking (claude, codex, muse, or any name). Detected from the
                    environment when omitted; shown to the owner in the approval prompt.

EXAMPLES
  qubit status --json
  qubit ssh hosts
  qubit ssh run web-1 -- uptime
  qubit ssh run web-1 -- 'journalctl -u nginx --since "10 min ago" | tail -50'
  qubit ssh run db-1 -i -- 'psql -At' < query.sql
  qubit ssh get web-1:/var/log/nginx/error.log ./error.log
  qubit kube get pods -A
  qubit kube get deploy -n prod -o wide --context prod-eu
  qubit kube describe deploy/api -n prod
  qubit kube logs api-7d9f8-x2x4z -n prod --tail 200 --since 15m
  qubit kube apply -f k8s/api.yaml --dry-run
  qubit kube scale deploy/api -n prod --replicas 4

Exit codes: 0 ok, 1 failed, 2 bad usage, 3 denied or turned off, 4 Qubit unavailable,
5 vault locked, 6 not found; `ssh run` and `kube exec` exit with the remote command's code.
"#;

pub const SSH: &str = r#"qubit ssh — hosts from the owner's Qubit vault, with their keys, jump hosts and org
certificates resolved by the app. Name a host by its label (or its address) as `ssh hosts`
prints it.

  qubit ssh hosts [--json]
      Every host, with its address, user, jump host and your access (allow, ask, off).

  qubit ssh run <host> [-i] -- <command…>
      Runs the command without a TTY in the remote user's shell, streams stdout and stderr,
      and exits with the command's exit code. Everything after `--` (or after the host) is the
      command; quote pipes and redirections so they run remotely. -i sends qubit's stdin.
      Interactive programs (vim, top, sudo password prompts) won't work: use non-interactive
      flags (`top -bn1`, `sudo -n`, `systemctl --no-pager`).

  qubit ssh put <local> <host>:<path>
  qubit ssh get <host>:<path> [<local>|-]
      SFTP. Paths are remote paths as the login user sees them (`~` is not expanded; use
      relative paths for the home directory). One file at a time; tar folders first.

  Hosts whose key Qubit has never seen are refused: the owner connects once in the app and
  trusts the key. Every request may wait for the owner's approval.

  Examples:
    qubit ssh run web-1 -- df -h
    qubit ssh run web-1 -- 'sudo -n systemctl status nginx --no-pager'
    qubit ssh run web-1 --json -- cat /etc/os-release
    qubit ssh put ./nginx.conf web-1:/tmp/nginx.conf
    qubit ssh get web-1:/var/log/syslog - | tail -100
"#;

pub const KUBE: &str = r#"qubit kube — the owner's kubeconfig contexts, through the app. Reads (get, describe, logs,
events) and writes (apply, delete, scale, restart, exec, --show-secrets) have separate access
levels; by default reads run and writes wait for the owner's approval.

Flags (kubectl's spelling):
  --context <name>    Kube context (default: the kubeconfig's current one)
  -n, --namespace     Namespace (default: the context's, else `default`)
  -A                  All namespaces
  -l, --selector      Label selector, e.g. -l app=web,tier!=cache
  -o json|yaml|wide|name
  -c, --container     Container for logs / exec

  qubit kube contexts
  qubit kube get <kind> [name] [-n ns|-A] [-l sel] [-o fmt]
      <kind> is a plural, singular or short name (po, deploy, svc, cm, ing, sts, ds, no, ns,
      crd, …) or any CRD's (e.g. certificates.cert-manager.io). Secret values come back
      redacted; add --show-secrets to see them (needs write access, so it usually asks).
  qubit kube describe <kind> <name>        also `kind/name`
  qubit kube logs <pod> [-c c] [--tail N] [--since 5m] [-p|--previous] [--timestamps]
  qubit kube exec <pod> [-c c] [-i] -- <command…>   No TTY; exit code is the command's.
  qubit kube events [-n ns|-A] [--for kind/name]
  qubit kube apply -f <file|-> [--dry-run]   Server-side apply (field manager "qubit").
  qubit kube delete <kind> <name>
  qubit kube scale <kind> <name> --replicas N
  qubit kube restart <kind> <name>

  Examples:
    qubit kube get pods -n prod -l app=api -o wide
    qubit kube get deploy api -n prod -o yaml
    qubit kube describe pod/api-7d9f8-x2x4z -n prod
    qubit kube logs api-7d9f8-x2x4z -n prod -c api --tail 100 --previous
    qubit kube events -n prod --for deploy/api
    cat patch.yaml | qubit kube apply -f - -n prod
    qubit kube exec api-7d9f8-x2x4z -n prod -- env
"#;

pub const AGENT: &str = r#"qubit agent — the Qubit skill in your coding agents.

  qubit agent status              Which agents are installed here and whether they have the skill
  qubit agent install [names…]    Install or update it (claude, codex, muse; default: all found)
  qubit agent remove [names…]     Remove it

Claude Code gets a plugin from a marketplace inside Qubit.app; Codex gets ~/.codex/skills/qubit;
Muse gets it through `muse skills install`. A copy you have edited is yours: it is never updated
or removed. The app's Agents settings do the same with a click.
"#;

pub const EXIT_CODES: &str = r#"Exit codes:
  0  ok
  1  the operation failed (the message says why)
  2  bad usage
  3  denied by the owner, or access is Off for that host or context
  4  Qubit isn't installed or didn't start
  5  the vault is locked and wasn't unlocked in time
  6  no such host, context or resource
  `ssh run` and `kube exec` exit with the remote command's own code.
"#;

pub fn topic(name: Option<&str>) -> &'static str {
    match name.map(|n| n.split_whitespace().next().unwrap_or("")) {
        Some("ssh") => SSH,
        Some("kube" | "k8s" | "k") => KUBE,
        Some("agent" | "agents") => AGENT,
        Some("exit-codes" | "exit") => EXIT_CODES,
        _ => MAIN,
    }
}
