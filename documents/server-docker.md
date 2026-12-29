# Running rune-server in Docker

Each release publishes `ghcr.io/losses/rune-server` for `linux/amd64` and
`linux/arm64`. It contains `rune-server`, `rune-cli` and `rune-client`.

Tags:

- `2.0.0`, `2.0.0-alpha.31`, …: one release each.
- `alpha`: the newest alpha release.
- `latest`: the newest release without a pre-release suffix. It appears with
  the first such release.

## First run

The container takes two folders:

- `/music`, your music. It must be writable: Rune keeps its catalog in
  `/music/.rune`.
- `/config`, the server's certificate, settings and paired devices.

Scan the music, then start the server:

```sh
mkdir -p ~/rune-config

docker run --rm --user "$(id -u):$(id -g)" \
  -v ~/rune-config:/config -v ~/Music:/music \
  ghcr.io/losses/rune-server:alpha rune-cli /music scan

docker run -d --name rune-server --restart unless-stopped \
  --user "$(id -u):$(id -g)" --network host \
  -v ~/rune-config:/config -v ~/Music:/music \
  ghcr.io/losses/rune-server:alpha
```

The server listens on TCP port 7863 over HTTPS, with a certificate it generates
on first start.

With `--network host`, Rune on the same network can discover the server. Without
it, publish the port with `-p 7863:7863` and add the server in Rune by its
address ("Add manually").

## Approving devices

A device that asks to pair waits for approval:

```sh
docker exec rune-server rune-server permission ls
docker exec rune-server rune-server permission modify 1 approved
```

`1` is the index shown by `permission ls`. The order of the list can change from
one run to the next, so when it has more than one device, run `permission ls`
again afterwards and check which one changed.

To set the password for managing the server remotely:

```sh
docker exec -it rune-server rune-server chpwd
```

## Adding music

The server does not scan when it starts and does not watch the folder. After
changing the music, stop the server, scan again and start it:

```sh
docker stop rune-server
docker run --rm --user "$(id -u):$(id -g)" \
  -v ~/rune-config:/config -v ~/Music:/music \
  ghcr.io/losses/rune-server:alpha rune-cli /music scan
docker start rune-server
```

## Upgrading

A newer version may migrate the catalog, and an older version cannot open a
migrated catalog. To be able to go back, stop the server and copy
`/music/.rune` and `/config` before upgrading.

## Building the image

```sh
git lfs pull --include "semantic-tone/weights/*"
docker build -t rune-server .
```
