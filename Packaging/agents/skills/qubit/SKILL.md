---
name: qubit
description: Run commands on the owner's SSH hosts and read or change their Kubernetes clusters through the Qubit app, which holds the keys and asks the owner before anything risky. Use it whenever a task touches a server or cluster the owner keeps in Qubit - checking logs, a service's status, pods, deployments, events, copying a file to or from a host, applying a manifest, scaling or restarting a workload - instead of raw ssh, scp or kubectl.
---

# qubit

`qubit` is a command that talks to the Qubit app on this Mac. The app holds the SSH keys,
passwords, org certificates and kubeconfig credentials, and runs each operation itself. You never
see a key, and you don't need one.

The owner sets, per host and per Kubernetes context, whether agents may act: **Off**, **Ask** or
**Allow**. Kubernetes reads and writes have separate levels; by default reads run and writes ask.
When the answer is Ask, the command **waits** while the owner approves it in Qubit. It prints
`Waiting for approval in Qubit…` on stderr. Wait for it; don't retry, don't fall back to raw ssh
or kubectl.

## When to use it

Use `qubit` when:

- the host is in the owner's Qubit vault: `qubit ssh hosts` lists them, or
- the cluster is in the owner's kubeconfig: `qubit kube contexts` lists them.

Use plain `ssh` / `kubectl` only for things that aren't in Qubit (a container you started, a
local kind cluster with its own KUBECONFIG the task gave you).

**Read before you write.** Start with `status`, `get`, `describe`, `logs`, `events` and
read-only shell commands. Only apply, delete, scale, restart, exec into pods or change a host
when the task needs it, and say what you're about to do first: the owner sees the exact command
in the approval prompt.

## Start here

```sh
qubit status                 # app up? vault unlocked? agent access on?
qubit ssh hosts              # hosts you may use, with your access level
qubit kube contexts          # contexts, with read / write access levels
```

Add `--json` to any command for machine-readable output (errors too).

## SSH

Name a host by the label `qubit ssh hosts` prints (or its address).

```sh
qubit ssh run web-1 -- uptime
qubit ssh run web-1 -- df -h /
qubit ssh run web-1 -- 'systemctl status nginx --no-pager'
qubit ssh run web-1 -- 'journalctl -u nginx --since "15 min ago" --no-pager | tail -100'
qubit ssh run web-1 -- 'sudo -n systemctl restart nginx'
qubit ssh run db-1 -i -- 'psql -At' < query.sql      # -i sends your stdin
qubit ssh run web-1 --json -- cat /etc/os-release     # {"exit_code":0,"stdout":"…","stderr":""}
qubit ssh put ./nginx.conf web-1:/tmp/nginx.conf
qubit ssh get web-1:/var/log/nginx/error.log ./error.log
qubit ssh get web-1:/etc/hosts -                      # to stdout
```

- `ssh run` has no TTY: use non-interactive flags (`--no-pager`, `top -bn1`, `sudo -n`,
  `apt-get -y`). Editors and password prompts won't work.
- Quote pipes, globs and redirections so they run on the host, not here.
- Its exit code is the remote command's exit code.
- Remote paths for put/get are as the login user sees them; `~` isn't expanded.
- One file at a time: `tar czf` a folder on the host first, then `get` it.

## Kubernetes

Flags follow kubectl: `--context`, `-n`, `-A`, `-l`, `-o json|yaml|wide|name`, `-c`.
Kinds are plural, singular or short names (`po`, `deploy`, `svc`, `cm`, `sts`, `ds`, `ing`,
`no`, `ns`) or any CRD (`certificates.cert-manager.io`).

```sh
qubit kube get pods -n prod
qubit kube get pods -A -l app=api -o wide
qubit kube get deploy api -n prod -o yaml
qubit kube describe pod/api-7d9f8-x2x4z -n prod
qubit kube logs api-7d9f8-x2x4z -n prod --tail 200 --since 15m
qubit kube logs api-7d9f8-x2x4z -n prod -c api --previous      # the crashed container
qubit kube events -n prod --for deploy/api
qubit kube apply -f k8s/api.yaml --dry-run                      # server-side dry run first
qubit kube apply -f k8s/api.yaml
cat patch.yaml | qubit kube apply -f - -n prod
qubit kube scale deploy/api -n prod --replicas 4
qubit kube restart deploy/api -n prod
qubit kube exec api-7d9f8-x2x4z -n prod -- env
qubit kube delete pod api-7d9f8-x2x4z -n prod
```

- Secret values come back as `<redacted: N bytes>`. `--show-secrets` reveals them, counts as a
  write and usually asks the owner. Don't ask for them unless the task needs the value.
- `logs` doesn't follow; poll with `--since` if you need to watch.
- `apply` is server-side apply with field manager `qubit`; multi-document YAML and JSON work.
- `exec` has no TTY; its exit code is the command's.

## When it says no

| exit | meaning | what to do |
| --- | --- | --- |
| 0 | ok | |
| 1 | the operation failed | read the message: it is the host's or the API server's |
| 2 | bad usage | `qubit help`, `qubit help ssh`, `qubit help kube` |
| 3 | denied, or access is Off | tell the owner what you wanted to run and why; don't work around it |
| 4 | Qubit isn't running or installed | the command tries to open it; ask the owner to open Qubit |
| 5 | the vault is locked | ask the owner to unlock Qubit, then run the command again |
| 6 | no such host, context or resource | check the name with `ssh hosts`, `kube contexts`, `kube get` |

`ssh run` and `kube exec` exit with the remote command's own code instead.

A host whose key Qubit has never seen is refused: ask the owner to connect to it once in Qubit
and trust the key.
