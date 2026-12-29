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

A device that asks to pair waits for approval. List the devices, then approve
one by the fingerprint shown next to it:

```sh
docker exec rune-server rune-server permission ls
docker exec rune-server rune-server permission modify 'paste the fingerprint here' approved
```

To manage devices from another machine, set a password with
`docker exec -it rune-server rune-server chpwd` and use the server's HTTPS API
under `/panel`.

## Adding music

The server does not scan when it starts and does not watch the folder. After
changing the music, stop the server, scan again and start it:

```sh
docker stop rune-server
docker run --rm --user "$(id -u):$(id -g)" \
  -v ~/rune-config:/config -v ~/Music:/music \
  "$(docker inspect --format '{{.Image}}' rune-server)" rune-cli /music scan
docker start rune-server
```

The scan uses the image the server container was created from. A newer image
could migrate the catalog, and the old container could then not open it.

## Upgrading

A newer version may migrate the catalog, and an older version cannot open a
migrated catalog. To be able to go back, stop the server and copy the catalog
and the configuration first:

```sh
docker stop rune-server
backup=~/rune-backup-$(date +%Y%m%d-%H%M%S)
mkdir "$backup"
cp -a ~/Music/.rune "$backup/catalog"
cp -a ~/rune-config "$backup/config"
```

Then pull the newer image, remove the container and create it again with the
`docker run -d` command from [First run](#first-run):

```sh
docker pull ghcr.io/losses/rune-server:alpha
docker rm rune-server
```

## Building the image

```sh
git lfs pull --include "semantic-tone/weights/*"
docker build -t rune-server .
```
