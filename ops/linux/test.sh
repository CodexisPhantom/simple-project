#!/usr/bin/env bash
# Tries a package on a clean Ubuntu with systemd, in a container, by the commands of the guide in it.
# usage: ops/linux/test.sh <package.tar.gz> <sixm-bot>, the bot of the same processor and static or built for 24.04
set -euo pipefail
archive=$1
bot=$2
here=$(cd "$(dirname "$0")" && pwd)
container=${CONTAINER:-sixm-package-test}

docker build --quiet --tag "$container" - <<'DOCKERFILE'
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends systemd dbus sudo ufw procps
RUN useradd --create-home owner && echo 'owner ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/owner
CMD ["/lib/systemd/systemd"]
DOCKERFILE

trap 'docker rm --force --volumes "$container" > /dev/null' EXIT
# systemd needs the privileges. The cgroups stay the container's own.
docker run --detach --privileged --name "$container" --tmpfs /run --tmpfs /run/lock "$container" > /dev/null
docker cp "$archive" "$container:/home/owner/"
docker cp "$bot" "$container:/usr/local/bin/sixm-bot"
docker cp "$here/../../docs/guide/examples/phone" "$container:/home/owner/phone"
docker cp "$here/test-in-container.sh" "$container:/test.sh"
timeout 60 sh -c "until docker exec $container systemctl is-system-running 2> /dev/null |
    grep -qE 'running|degraded'; do sleep 1; done"
docker exec --user owner --workdir /home/owner --env HOME=/home/owner \
    --env SUDO_EDITOR=true --env SYSTEMD_PAGER=cat "$container" bash /test.sh
