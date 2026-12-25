#!/usr/bin/env bash
# Tries the package of the services on a clean Ubuntu with systemd and PostgreSQL, in a container, by the
# commands of the guide in it. The certificates come from Pebble, the test server of Let's Encrypt, in the
# same container: nothing is asked of Let's Encrypt itself.
# usage: ops/services/test.sh <package.tar.gz>
set -euo pipefail
archive=$1
here=$(cd "$(dirname "$0")" && pwd)
container=${CONTAINER:-sixm-services-test}

docker build --quiet --tag "$container" - <<'DOCKERFILE'
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends systemd dbus sudo ufw procps curl ca-certificates postgresql
RUN useradd --create-home owner && echo 'owner ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/owner
# Pebble 2.x, by its digest.
COPY --from=ghcr.io/letsencrypt/pebble@sha256:0c81f05db371f436c97fb894bd6d2ab8fc9c8e2ce40f8bef8a8e15941bcd75ef /app /usr/local/bin/pebble
COPY --from=ghcr.io/letsencrypt/pebble@sha256:0c81f05db371f436c97fb894bd6d2ab8fc9c8e2ce40f8bef8a8e15941bcd75ef /test/certs /pebble/certs
CMD ["/lib/systemd/systemd"]
DOCKERFILE

trap 'docker rm --force --volumes "$container" > /dev/null' EXIT
# systemd needs the privileges. The cgroups stay the container's own.
docker run --detach --privileged --name "$container" --tmpfs /run --tmpfs /run/lock "$container" > /dev/null
docker cp "$archive" "$container:/home/owner/"
docker cp "$here/pebble.json" "$container:/pebble/pebble.json"
docker cp "$here/test-in-container.sh" "$container:/test.sh"
timeout 60 sh -c "until docker exec $container systemctl is-system-running 2> /dev/null |
    grep -qE 'running|degraded'; do sleep 1; done"
docker exec --user owner --workdir /home/owner --env HOME=/home/owner \
    --env SUDO_EDITOR=true --env SYSTEMD_PAGER=cat "$container" timeout 900 bash /test.sh
