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

A device that asks to pair waits for approval. While it is the only device
listed, approve it by its index:

```sh
docker exec rune-server rune-server permission ls
docker exec rune-server rune-server permission modify 1 approved
```

With more than one device listed, do not use the index. The order of the list
changes from one run to the next, so `permission modify` can act on another
device. Use the server's HTTPS API, which takes the fingerprint. Set a password
for it once:

```sh
docker exec -it rune-server rune-server chpwd
```

Then, on the Docker host (this needs `curl` and `jq`; `-k` accepts the server's
own certificate):

```sh
read -rsp 'Password: ' password
token=$(jq -n --arg password "$password" '{password: $password}' |
  curl -ks -H 'Content-Type: application/json' -d @- \
    https://127.0.0.1:7863/panel/auth/login | jq -r .token)

curl -ks -H "Authorization: Bearer $token" https://127.0.0.1:7863/panel/users |
  jq -r '.[] | [.status, .alias, .fingerprint] | @tsv'

fingerprint='paste the fingerprint here'
curl -ks -X PUT -H "Authorization: Bearer $token" \
  -H 'Content-Type: application/json' -d '{"status":"Approved"}' \
  "https://127.0.0.1:7863/panel/users/$(jq -rn --arg f "$fingerprint" '$f|@uri')/status"
```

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
cp -a ~/Music/.rune ~/rune-catalog-backup
cp -a ~/rune-config ~/rune-config-backup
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
