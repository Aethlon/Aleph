# Remote servers and secure credentials

HARU has two different "remote" surfaces:

| Surface | What it connects to | Who authenticates |
|---|---|---|
| **SSH servers** | A user-owned host, VM, NAS or bastion | The user's private key or password |
| **This machine → browser** | HARU's own loopback API, opened on a phone/laptop | A per-device pairing token |

They are deliberately separate. SSH credentials never enter the browser-link
token, and the browser console never sees the vault.

## SSH server profiles

A profile stores only routing data: name, host, port, username, auth kind,
project/global scope, tags and the trusted host-key fingerprint. The credential
is stored in a separate table, encrypted with HARU's AES-GCM key:

```
remote_servers        id, name, host, port, username, auth_kind,
                      project_dir, tags, fingerprint, status,
                      last_error, last_connected_ms, timestamps
remote_credentials    server_id, value_encrypted, updated_at_ms
```

- Private keys are validated with `ssh-key` before they are stored; encrypted
  OpenSSH keys require their passphrase.
- The plaintext is never returned by a list command and never enters the model
  prompt. The agent references a server by name/id.
- Changing the host, port, username, auth kind or project scope clears the old
  credential, the fingerprint and the status. A key for one machine is never
  silently reused for another.
- Deleting a profile deletes its credential in the same transaction.

### Authentication

- **Private key**: OpenSSH/PEM keys. Ed25519 and ECDSA are supported and
  recommended. RSA keys are not enabled in this build (`russh`'s `rsa` feature
  currently resolves to a prerelease `pkcs1`; enabling it needs a pinned
  prerelease). Encrypted keys use the stored passphrase only inside the SSH
  client.
- **OpenSSH certificate**: a key credential can carry a user certificate. The
  certificate is validated against the private key before storage and used with
  `authenticate_openssh_cert`; the server still enforces its CA policy.
- **Password**: sent only inside the SSH transport. It is never placed on a
  command line, in an environment variable, or in a log.
- Keyboard-interactive and hardware tokens are not implemented yet.

### Host-key verification

The first connection is trust-on-first-use with an explicit fingerprint:

1. The client completes the SSH handshake and receives the server host key.
2. If no fingerprint is stored, HARU returns `host_key_unverified` and shows the
   SHA-256 fingerprint in the secure card / Settings preview.
3. The user checks it against the server (`ssh-keygen -lf /etc/ssh/ssh_host_*`)
   and clicks **Trust & test**.
4. Later connections compare the stored fingerprint. A mismatch fails closed;
   it is never auto-accepted.

This is the same model as `known_hosts`, but scoped to the profile and visible in
the UI.

## Transport choice

The client uses **`russh` with the `ring` backend**:

- Pure Rust, no OpenSSL/Perl build step on Windows (the ssh2/libssh2 route
  required vendored OpenSSL and Perl).
- Async, so a slow host cannot block the Tauri runtime.
- Supports password, public-key, negotiated algorithms and channel execution.

`ssh2`/libssh2 and a system `ssh.exe` were considered. `ssh.exe` is simple for
keys but cannot do password auth non-interactively; `ssh2` adds a C toolchain
and OpenSSL. `russh` is the best fit for a desktop app that must build with the
existing Windows GNU toolchain.

Each `remote exec` opens a fresh connection, authenticates, runs one command,
then disconnects. That is slightly slower than a pooled session, but it keeps
credential lifetime short and avoids idle privileged sockets. Connection reuse
can be added later behind an explicit "keep alive" toggle.

## Project secrets (environment files)

Settings → **Secrets** is separate from server profiles. It lists every
registered project; selecting one scans its root for `.env` and `.env.*` files
and opens the first match. Opening a file shows a table of keys with
filled/empty state. Values are masked until **Show values**, and the table is
editable: rename keys, change values, add or remove rows, then **Save changes**.
Writes preserve comments and blank lines and update existing keys in place.

**Use in agent** imports the file into the project-scoped encrypted vault. The
agent tool `env` then exposes key names and filled/empty status only:

```json
{"op":"list"}
{"op":"has","key":"VITE_URL"}
```

`run_command` and Code Mode `haru.run` receive the decrypted values in their
process environment, so a command can use `$VITE_URL` without the value ever
entering the prompt. `.env` files that are not imported remain local files; the
agent sees them only through the normal file tools.

## Adding a server or VM

Settings → **Servers** keeps a left-hand list of saved hosts and the connection
canvas on the right. **New server or VM** opens a three-step wizard:

1. **Machine** — paste `user@host` or `ssh user@host -p 2222`; HARU fills the
   username and any explicit port. Plain `root@10.0.0.9` is enough, and the port
   defaults to 22 without asking.
2. **Sign in** — choose a password or a private key (`.pem`). Keys can carry a
   passphrase and an optional OpenSSH certificate.
3. **Review** — optional jump host, tags and project scope, then **Save and
   connect**. HARU stores the credential encrypted, tests the connection, and
   shows the host-key fingerprint for trust on first use.

The canvas is a pan/zoom map of the local machine and saved hosts. Selecting a
host in the list or the canvas opens a floating detail panel; clicking empty
space, the local-machine card, or pressing Escape closes it.

## Importing hosts from `~/.ssh/config`

When `~/.ssh` exists, Settings → **Servers** and the agent composer's
This computer / SSH picker show literal `Host` aliases from the user's OpenSSH
config in a clearly labelled **SSH config** group. Discovery runs automatically
on mount/open and on Refresh. On Windows the home directory comes from
`USERPROFILE` first (the normal OpenSSH location), then `HOME`; on Unix it is
`HOME` first. `Include config.d/*` resolves from `~/.ssh`;
`Include ~/.ssh/config.d/*` is expanded from the user's home.

Discovery is read-only and bounded:

- It reads only canonical paths inside the user's canonical `~/.ssh` (six
  Include levels, 32 files, 256 KB per file, 512 directory entries examined)
  and skips files that look like key material (`id_*`, `*.pub`, `*.pem`,
  `known_hosts`, `authorized_keys`).
- Relative user-config `Include` paths resolve from `~/.ssh` as OpenSSH
  documents, not from the parent of the including file. Absolute or `..`
  includes that escape `~/.ssh`, external `/etc/ssh` includes, symlinked
  includes/targets, and directory-wildcard recursive includes are not followed.
- An unreadable, oversized, non-text or symlink-escaped primary config is
  reported as an **SSH config** error state; its contents and raw path fragments
  are not copied into diagnostics.
- It understands `HostName`, `User`, `Port` and `IdentityFile` (as a flag only),
  with OpenSSH's first-value-wins rule and simple wildcard option matching.
- It does not list wildcard aliases, does not read key contents, does not
  evaluate `Match` predicates, and never runs `ssh`, `ProxyCommand`, or a
  network probe.
- `ProxyJump`/`ProxyCommand` aliases are shown as **Manual only** and are not
  imported, because HARU does not silently turn them into a direct route.

**Import** writes a normal global profile with key authentication through the
existing save path: no credential and no trusted fingerprint are copied. The
first connection still needs the user's key and the normal trust-on-first-use
fingerprint check. Expiring `HostName` aliases are imported only when they are
literal hostnames; `%h`/`%l`-style tokens are skipped.

SSH profiles are for remote commands, SFTP and forwarding. **Agent sessions
still run on this computer** and cannot run on an SSH host; selecting a profile
in the composer locks the send action and says so.

## Agent contract

`remote` is a deferred tool:

```json
{"op":"servers"}
{"op":"test","server":"production"}
{"op":"exec","server":"production","command":"systemctl status nginx"}
```

- `servers` lists global + current-project hosts. It never includes credentials.
- `test` connects and runs `true`.
- `exec` resolves the credential inside Rust and returns stdout/stderr/exit code.
- If a credential or trusted host key is missing, the tool publishes
  `remote.credential_required` and returns `credential_required` /
  `host_key_unverified`. The agent stops; the agent window opens the secure card.
- After the card is saved, the card sends a normal follow-up ("Retry the last
  remote command"), so the next run has the prior thread context.

The tool is classified `Confirm` for `test`/`exec` (network + remote execution),
`Safe` for `servers`. Saved permission rules can target the tool or the server
name. The existing approval policy still applies when the user enables it.

## Browser link (this machine)

The standalone console is a dependency-free PWA served at `/remote`.

- `Create browser link` starts the loopback server on port 4318 (if needed) and
  creates one pairing token. The link contains the token in the URL **fragment**
  (`/remote/#token=...`), which is never sent to the server or its logs.
- The console consumes the fragment once, stores the token in `localStorage`,
  and strips it from the address bar.
- Scanning the QR code opens the console already connected. The QR is rendered
  locally from the same URL + token as **Copy link**; it is never sent to a QR
  service. When the listener is loopback-only the QR is labelled local-only: it
  opens on this computer, and a phone needs the LAN toggle or your own tunnel.
- Tokens are shown once and stay valid until revoked; there is no automatic
  expiry.
- **Allow phones on this LAN** binds `0.0.0.0` for that session and uses the
  machine's LAN IPv4 in the QR link. Every data route still requires the bearer
  token; the console shell is public but inert without one. The LAN toggle is
  offered because a phone cannot reach `127.0.0.1`; leave it off to keep the
  listener loopback-only. Windows may ask to allow the port through the firewall.
- For access beyond the LAN, use the user's own tunnel (Tailscale, WireGuard,
  SSH `-L`, a reverse proxy).
- Tokens are stored hashed. Revoke them under Settings → Remote; stopping the
  server invalidates nothing, so revoke when a device is lost.

The browser console does not get SSH credentials or environment secrets. It only
drives the authenticated harness API.

## Ways to reach different servers

| Pattern | Use |
|---|---|
| Direct TCP | Public host or same LAN. |
| Jump host / ProxyJump | A profile can name another profile as `via`; HARU opens a `direct-tcpip` tunnel through the authenticated jump host and runs SSH over it. One jump hop is supported; nested chains are rejected in the UI. |
| Tunnel (Tailscale/WireGuard/SSH `-L`) | No inbound firewall rule; user-managed and often the safest. |
| Cloud SSM / IAP | Provider-issued short-lived credentials; needs a provider adapter. |
| Container exec | Kubernetes/Docker API, not SSH. Separate tool. |
| SFTP | Upload, download and directory listing over the same SSH transport (`remote_sftp_*` and the Files browser). |
| Local port forward | `remote_forward_*` binds `127.0.0.1:<port>` and tunnels each accepted connection to a target reachable from the SSH host. |

## Operational guidance

- Prefer a dedicated deploy key per server, not a personal key.
- Give the key the smallest command scope the host allows (forced command,
  `command=`, restricted shell).
- Keep the LAN toggle off unless the phone is on a trusted network.
- Check fingerprints out of band before trusting them.
- Rotate keys by replacing the credential; old material is overwritten.
- The vault is only as strong as the OS account. Use full-disk encryption and a
  locked desktop session.

## Future work

- Multi-hop jump chains (currently one jump host).
- Remote port forwarding (`tcpip_forward`) and SOCKS.
- SSH certificates issued by HARU for hosts, not only user certs.
- Hardware-backed keys and optional OS-keychain wrapping of the app key.
- Session reuse with an explicit idle timeout.
