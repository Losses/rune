# Rune Server Deployment Guide

Rune Server (`rune-server`) is the headless server binary for Rune, serving your music library, device discovery, and remote control over HTTPS/WSS on TCP port `7863` (and optional LAN multicast discovery on UDP port `57863`).

Both the standalone release archives and the Docker image bundle **`rune-server`** and **`rune-client`**.

## Supported Platforms & Artifacts

| Artifact | Platform / Architecture | Archive / Image Name |
| --- | --- | --- |
| Standalone archive | Linux (`amd64`, `arm64`, `riscv64`) | `Rune-Server-<tag>-linux-<arch>.tar.gz` |
| Standalone archive | macOS (Universal) | `Rune-Server-<tag>-macOS.tar.gz` |
| Standalone archive | Windows (`amd64`, `arm64`) | `Rune-Server-<tag>-windows-<arch>.zip` |
| Docker image | `linux/amd64`, `linux/arm64`, `linux/riscv64` | `ghcr.io/losses/rune-server:latest` |

### Verify Downloads

Check release archives against the published `SHA256SUMS.txt`.

On Linux:

```sh
sha256sum -c --ignore-missing SHA256SUMS.txt
```

On macOS (replace `<tag>` with the release version you downloaded):

```sh
grep -F "Rune-Server-<tag>-macOS.tar.gz" SHA256SUMS.txt | shasum -a 256 -c -
```

On Windows (PowerShell; the wildcard assumes a single downloaded archive, otherwise substitute `<tag>` and `<arch>`):

```powershell
Get-FileHash .\Rune-Server-*-windows-*.zip -Algorithm SHA256
```

Compare the printed SHA-256 hash against the matching entry in `SHA256SUMS.txt`.

### Extract Archives

On Linux:

```sh
tar -xzf Rune-Server-<tag>-linux-<arch>.tar.gz
```

On macOS:

```sh
tar -xzf Rune-Server-<tag>-macOS.tar.gz
```

On Windows (PowerShell):

```powershell
Expand-Archive -Path .\Rune-Server-<tag>-windows-<arch>.zip -DestinationPath .\rune-server
```

## Configuration Directory

`rune-server` resolves its configuration directory via `directories::ProjectDirs::from("ci", "not", "rune").config_dir()`:

| Platform | Default Path |
| --- | --- |
| Linux | `$XDG_CONFIG_HOME/rune` (fallback: `~/.config/rune`) |
| macOS | `~/Library/Application Support/ci.not.rune` |
| Windows | `%APPDATA%\not\rune\config` |

The directory is created automatically if it does not exist. In the Docker image, `HOME=/config` and `XDG_CONFIG_HOME=/config`, so the configuration directory is `/config/rune`.

## CLI Reference

| Command | Description |
| --- | --- |
| `rune-server server [-a, --addr <ADDR>] <lib_path>` | Start the server serving `<lib_path>`. Default `--addr` is `127.0.0.1:7863`. |
| `rune-server chpwd` | **Initialize** the root password interactively. Refuses to overwrite an existing `root_password.hash`. |
| `rune-server broadcast` | Broadcast server presence to the local network (every 3 seconds). |
| `rune-server permission ls` | List all known devices/users and their permission statuses. |
| `rune-server permission modify <INDEX\|FINGERPRINT> <STATUS>` | Update a user's status (`approved`, `pending`, or `blocked`) by the 1-based number or fingerprint shown by `rune-server permission ls`. |
| `rune-server permission delete <INDEX\|FINGERPRINT>` | Remove a user's permission and trusted certificate by the 1-based number or fingerprint shown by `rune-server permission ls`. |

### Root Password Initialization & Reset

`rune-server chpwd` only **initializes** the root password. If `root_password.hash` already exists in the configuration directory, `chpwd` exits with `Root password already initialized` instead of overwriting it.

To reset a forgotten root password:

1. Stop `rune-server`.
2. Delete `root_password.hash` from the configuration directory.
3. Re-run `rune-server chpwd` (use `umask 077` or follow with `chmod 0600` on `root_password.hash`).
4. Start `rune-server` again.

## Quick Start (Standalone Binary)

1. Initialize the root password before starting or exposing the server:

   ```sh
   umask 077
   rune-server chpwd
   ```

2. Start the server for your music library (binds to loopback `127.0.0.1:7863` by default; if running in a new shell, set `umask 077` first so auto-generated TLS/JWT secrets are created `0600`):

   ```sh
   rune-server server /path/to/music
   ```

   > **Opt-in LAN exposure:** To accept connections from other hosts on your network, pass `--addr 0.0.0.0:7863` explicitly. Review the firewall and LAN exposure caveats in [TLS, Ports, Security & Reverse Proxy](#tls-ports-security--reverse-proxy) before binding to `0.0.0.0`.

3. Pair and connect using `rune-client` (bundled alongside `rune-server`; replace `127.0.0.1:7863` with `<server-ip>:7863` if you enabled LAN exposure):

   ```sh
   # Register/pair this device with the server
   rune-client remote register 127.0.0.1:7863

   # Open an interactive REPL connected to a library
   rune-client repl 127.0.0.1:7863 --library-id <UUID>
   ```

   In portable storage, you can find the library `<UUID>` in `<lib_path>/.rune/library.json`. In redirected storage, `<lib_path>/.rune/.redirect` holds only the `storage_key` (not `library_id`), so obtain `<UUID>` from the server startup log (`Resolved library id: <UUID>`), `GET /libraries`, or the config-directory library registry.

## Docker & Docker Compose

Image: `ghcr.io/losses/rune-server:latest` (supports `linux/amd64`, `linux/arm64`, and `linux/riscv64`; pin an explicit release tag such as `:v2.x.y` in production).

### Storage & Ownership Requirements

- **Music library must be mounted read-write (`/music`)**: By default, Rune uses portable storage and writes its library descriptor and SQLite catalog under `<lib_path>/.rune/` (`library.json`, `.0.db`, and SQLite journal files). Only mount `/music:ro` if `<lib_path>/.rune/.redirect` already exists with a valid UUID (redirected storage stores `.0.db` inside the config directory instead). Because a read-write media mount increases the blast radius if the container is compromised, prefer switching to `/music:ro` when redirected storage is already configured.
- **Container UID/GID `1000:1000` and config permissions**: The image runs as the non-root `rune` user (`UID=1000`, `GID=1000`). Pre-create the host directories, assign ownership to `1000:1000`, and restrict the config directory to `0700`:

  ```sh
  mkdir -p /path/to/config /path/to/music
  sudo chown -R 1000:1000 /path/to/config /path/to/music
  sudo chmod 0700 /path/to/config
  ```

### Docker Run

1. Initialize the root password **before** exposing port `7863`:

   ```sh
   docker run --rm -it \
     -v /path/to/config:/config \
     ghcr.io/losses/rune-server:latest chpwd
   ```

2. Start the container (bind to `127.0.0.1:7863:7863` for localhost / reverse-proxy access, or `7863:7863` to listen on all host interfaces):

   ```sh
   docker run -d \
     --name rune-server \
     -p 127.0.0.1:7863:7863 \
     -v /path/to/config:/config \
     -v /path/to/music:/music \
     ghcr.io/losses/rune-server:latest
   ```

   If the container is already running and `root_password.hash` does not yet exist, you can also run:

   ```sh
   docker exec -it rune-server rune-server chpwd
   ```

   After initialization, restrict the secret files on the host (host `umask 077` does not propagate into the container):

   ```sh
   sudo chmod 0600 /path/to/config/rune/{private_key.pem,jwt_secret.key,root_password.hash}
   ```

### Docker Compose

Save the following as `docker-compose.yml` (abbreviated from `packaging/server/docker-compose.yml`, which also includes commented optional `container_name` and `user` settings):

```yaml
services:
  rune-server:
    # Pin an explicit release version tag (e.g., :v2.x.y) in production.
    image: ghcr.io/losses/rune-server:latest
    restart: unless-stopped
    stop_signal: SIGINT
    cap_drop:
      - ALL
    security_opt:
      - no-new-privileges:true
    read_only: true
    tmpfs:
      - /tmp:rw,noexec,nosuid,nodev,size=128m,mode=1777
    mem_limit: 1g
    pids_limit: 256
    logging:
      driver: json-file
      options:
        max-size: "10m"
        max-file: "3"
    ports:
      - "127.0.0.1:7863:7863"
    # Optional: replace the `ports` mapping above with `network_mode: host`
    # if you want UDP multicast LAN discovery (224.0.0.167:57863) to work
    # without container bridge NAT isolating multicast packets.
    # network_mode: host
    volumes:
      - ./config:/config
      # By default, Rune uses portable storage and writes <lib_path>/.rune/
      # (library.json, .0.db, and SQLite journal files), so /music must be
      # read-write. Security trade-off: a read-write media mount increases the
      # blast radius if compromised; only switch to `./music:/music:ro` if
      # <lib_path>/.rune/.redirect already exists with a valid UUID.
      - ./music:/music
```

> **Notes:**
> - `packaging/server/docker-compose.yml` defaults to loopback (`"127.0.0.1:7863:7863"`), `stop_signal: SIGINT` (required because the server CLI handles `SIGINT` rather than `SIGTERM`), `cap_drop: [ALL]`, `read_only: true`, `mem_limit: 1g`, `pids_limit: 256`, and `tmpfs: [/tmp:rw,noexec,nosuid,nodev,size=128m,mode=1777]` for temporary cover art files.
> - **Host networking warning:** Enabling `network_mode: host` bypasses container network isolation and exposes the image's default `0.0.0.0:7863` listener directly on all host interfaces unless you override `command:` with `--addr 127.0.0.1:7863` (for example, `command: ["server", "--addr", "127.0.0.1:7863", "/music"]`).

Pre-create `./config` and `./music`, set ownership and permissions, initialize the root password, and start the service:

```sh
mkdir -p ./config ./music
sudo chown -R 1000:1000 ./config ./music
sudo chmod 0700 ./config
docker compose run --rm rune-server chpwd
docker compose up -d
sudo chmod 0600 ./config/rune/{private_key.pem,jwt_secret.key,root_password.hash}
```

## Linux `systemd` Service

1. Create the dedicated `rune` system user and required directories:

   ```sh
   sudo useradd --system --user-group --home-dir /var/lib/rune --shell /usr/sbin/nologin rune
   sudo install -d -o rune -g rune -m 0700 /var/lib/rune /var/lib/rune/config
   sudo install -d -o rune -g rune -m 0755 /var/lib/rune/music
   sudo install -d -m 0755 /etc/rune
   ```

2. Install the `rune-server` binary (and optionally `rune-client`) to `/usr/local/bin/`:

   ```sh
   sudo install -m 0755 rune-server /usr/local/bin/rune-server
   # Optional:
   sudo install -m 0755 rune-client /usr/local/bin/rune-client
   ```

3. Install the unit file `rune-server.service` into `/etc/systemd/system/`:

   ```sh
   sudo install -m 0644 rune-server.service /etc/systemd/system/rune-server.service
   ```

   By default, the bundled `rune-server.service` runs with `HOME=/var/lib/rune/config`, `XDG_CONFIG_HOME=/var/lib/rune/config`, `UMask=0077`, `KillSignal=SIGINT` (required because the server CLI handles `SIGINT` rather than `SIGTERM`), and the following `Environment=` defaults with an optional `EnvironmentFile=-/etc/rune/rune-server.env`:

   - `RUNE_ADDR=127.0.0.1:7863`
   - `RUNE_MUSIC_DIR=/var/lib/rune/music`

   To change the bind address (for example, to `0.0.0.0:7863` after initializing the root password) or use a different library path, override `RUNE_ADDR` or `RUNE_MUSIC_DIR` in `/etc/rune/rune-server.env` (create it with mode `0600` and owner `root:root`; note that the leading `-` in `EnvironmentFile=-/etc/rune/rune-server.env` silently ignores a missing or unreadable file). If `RUNE_MUSIC_DIR` points outside `/var/lib/rune`, also add a `systemd` drop-in (`sudo systemctl edit rune-server.service`):

   ```ini
   [Service]
   ReadWritePaths=/path/to/music
   ```

4. Initialize the root password as the `rune` user (using `umask 077` so `root_password.hash` is created with `0600` permissions):

   ```sh
   sudo -u rune sh -c 'umask 077 && HOME=/var/lib/rune/config XDG_CONFIG_HOME=/var/lib/rune/config /usr/local/bin/rune-server chpwd'
   ```

   If you ran `chpwd` without `umask 077`, restrict the generated file afterward:

   ```sh
   sudo chmod 0600 /var/lib/rune/config/rune/root_password.hash
   ```

5. Reload `systemd`, enable, and start the service:

   ```sh
   sudo systemctl daemon-reload
   sudo systemctl enable --now rune-server.service
   sudo systemctl status rune-server.service
   ```

## TLS, Ports, Security & Reverse Proxy

### TLS & Sensitive State Files

TCP port `7863` serves **HTTPS/WSS** using an auto-generated 10-year (3650-day) self-signed certificate. Inside the configuration directory, `rune-server` stores:

- `certificate.pem` — self-signed TLS certificate
- `private_key.pem` — TLS private key (secret)
- `jwt_secret.key` — secret used to sign authentication tokens (secret)
- `root_password.hash` — bcrypt hash of the root password (secret)

Set the configuration directory to **`0700`** and secret files (`private_key.pem`, `jwt_secret.key`, `root_password.hash`) to **`0600`**. `rune-server` writes these files using the process `umask`, so:

- Standalone users should run with `umask 077` or run `chmod 0600` on those three secret files after initialization.
- Host `umask 077` does **not** propagate into Docker containers; after initialization, Docker users should run `sudo chmod 0600 /path/to/config/rune/{private_key.pem,jwt_secret.key,root_password.hash}`.
- Manual `systemd` `chpwd` invocations should run with `umask 077` or be followed by `chmod 0600`.

Back up the configuration directory securely; regenerating `certificate.pem` / `private_key.pem` breaks pinned trust on previously paired clients.

### Network Ports

| Port | Protocol | Purpose |
| --- | --- | --- |
| `7863` | TCP | HTTPS/WSS API and remote control |
| `57863` | UDP | Optional IPv4 multicast (`224.0.0.167`) LAN device discovery |

In Docker, bridge networking isolates multicast traffic. Use `network_mode: host` only if you need UDP `57863` LAN device discovery to work across your local network (and note the host-networking exposure warning above).

### Binding, Firewalls & Reverse Proxies

- **`0.0.0.0` vs. `127.0.0.1`**: Prefer binding to `127.0.0.1:7863` when running locally or behind a reverse proxy. Docker's published ports (`-p 7863:7863`) manipulate `iptables` directly and can bypass host firewall rules such as `ufw`.
- **Firewall rules**: Allow `7863/tcp` only from trusted networks (and optionally `57863/udp` on LANs if using multicast discovery).
- **Reverse proxy upstream**: Configure your reverse proxy to connect to `rune-server` over **HTTPS** (`https://127.0.0.1:7863`). Strongly prefer leaf/public-key pinning of the server's `certificate.pem` for that upstream; because the auto-generated certificate has `CA:FALSE` and no `127.0.0.1` IP SAN (see [Troubleshooting](#troubleshooting)), standard CA validation against `127.0.0.1` fails. Disabling upstream TLS verification disables verification for **all** certificates on that upstream and should only be used as a last resort on loopback (`127.0.0.1`).
- **Rate limiting caveat**: Server rate limiting uses the socket peer IP (`PeerIpKeyExtractor`). Placing a reverse proxy in front of `rune-server` causes all clients to share the proxy's IP and collapse into a single rate-limit bucket.

### Device Trust & Revocation

Paired devices transition through three permission states:

- `pending` — awaiting approval by an administrator
- `approved` — allowed to connect and control the server
- `blocked` — explicitly denied access

Inspect devices with `rune-server permission ls`, change state with `rune-server permission modify <INDEX|FINGERPRINT> <STATUS>`, and immediately revoke a lost or compromised device with (selecting by the 1-based number or fingerprint shown by `rune-server permission ls`):

```sh
rune-server permission delete <INDEX|FINGERPRINT>
```

## Troubleshooting

- **`Root password already initialized`**: `rune-server chpwd` refuses to overwrite an existing `root_password.hash`. Stop the server, delete `root_password.hash` from the configuration directory, re-run `rune-server chpwd` (with `umask 077`, or follow with `chmod 0600` on `root_password.hash`), and start the server again.
- **Container or service hangs on stop (`SIGINT` vs. `SIGTERM`)**: The `rune-server` CLI handles `SIGINT`, not `SIGTERM`. Ensure Docker uses `stop_signal: SIGINT` and `systemd` uses `KillSignal=SIGINT`; otherwise stopping the process hangs until the timeout kills it with `SIGKILL`.
- **Permission denied on Docker bind mounts (`1000:1000`)**: The container runs as UID/GID `1000:1000`. Run `mkdir -p`, `sudo chown -R 1000:1000` on host `/config` and `/music`, and `sudo chmod 0700` on host `/config` before running `chpwd` or starting the container (or set `user:` in Compose to match your host UID/GID).
- **Read-only errors when mounting `/music:ro`**: Portable storage writes `<lib_path>/.rune/` (`library.json`, `.0.db`, and SQLite journal files). Mount `/music` read-write, or create `<lib_path>/.rune/.redirect` (containing a valid UUID) while writable before switching to `:ro`.
- **LAN discovery (`UDP 57863`) does not see Docker container**: Docker bridge NAT isolates IPv4 multicast (`224.0.0.167:57863`). Switch to `network_mode: host` if multicast discovery is required, and override `command:` with `--addr 127.0.0.1:7863` if you do not want to expose `0.0.0.0:7863` on all interfaces.
- **Unexpected HTTP 429 rate-limit responses behind a reverse proxy**: Rate limiting uses the peer socket IP (`PeerIpKeyExtractor`), so all proxied clients share one rate-limit bucket.
- **Post-start TLS health check**: The auto-generated self-signed certificate has `CA:FALSE` and no `127.0.0.1` IP SAN, so `curl --cacert` against `127.0.0.1` fails verification. Strictly on loopback, check `/ping` (returns `{"message":"pong"}`), matching the `Dockerfile` health check, or verify against the certificate's public key / fingerprint (`--pinnedpubkey`):

  ```sh
  curl -fsSk https://127.0.0.1:7863/ping
  ```

## Linux Bare-Metal Runtime Libraries

The prebuilt Linux binaries dynamically link against the following system libraries:

- `glibc`
- `libstdc++6`
- `ca-certificates`
- `libdbus-1-3`
- **Debian Trixie** (time64 packages): `libssl3t64`, `libasound2t64`
- **Debian Bookworm**: `libssl3`, `libasound2`

Architecture note: `riscv64` builds target **Debian Trixie** (`glibc` 2.41+).
