#!/bin/bash
# Docker containers that bind the mounted workspace or the backing directory and write from
# inside. Uses only an image that is already present (--pull never); nothing is downloaded. The
# containers are named amber-compat-* and only those are removed.
#   tests/compat/containers.sh AMBER RESULTS [IMAGE]
# IMAGE defaults to the first local image among a few small ones that have /bin/sh.
source "$(dirname "$(realpath "$0")")/lib.sh"
image=${1:-}   # lib.sh has taken AMBER and RESULTS off the arguments
if [[ -z $image ]]; then
    for candidate in alpine:latest busybox:latest debian:stable-slim postgres:16.16-alpine3.24 postgres:17.12-alpine3.24; do
        docker image inspect "$candidate" > /dev/null 2>&1 && { image=$candidate; break; }
    done
fi
echo "docker: $(docker --version 2>&1)" >> "$LOG"
echo "docker root dir and rootless: $(docker info --format '{{.DockerRootDir}} {{.SecurityOptions}}' 2>&1)" >> "$LOG"
if [[ -z $image ]]; then
    echo "no usable local image; nothing tested" >> "$LOG"
    exit 0
fi
echo "image: $image" >> "$LOG"
setup_workspace
grep -E 'user_allow_other' /etc/fuse.conf > /dev/null 2>&1 && echo "fuse.conf: user_allow_other is set" >> "$LOG" || echo "fuse.conf: user_allow_other is not set" >> "$LOG"
grep " $MNT " /proc/mounts | sed "s#$WORK#\$WORK#g" >> "$LOG"
tag=amber-compat-$$
names=()
CLEANUP_HOOKS+=('for n in "${names[@]}"; do docker rm -f "$n" > /dev/null 2>&1; done')
# run NAME DOCKER-ARGS... -- SCRIPT: one container, logged; removed afterwards.
run() {
    local name=$tag-$1
    shift
    names+=("$name")
    ev docker run --pull never --name "$name" --network none --entrypoint /bin/sh "$@"
    docker rm -f "$name" > /dev/null 2>&1
}

note "container binds the mounted workspace, as root (the image's default user)"
run mnt-root -v "$MNT:/work" "$image" -c 'id; ls /work; echo from-container-root >> /work/notes.txt; echo exit=$?'
note "container binds the mounted workspace, as the mounting user's uid"
run mnt-user --user "$(id -u):$(id -g)" -v "$MNT:/work" "$image" -c 'id; ls /work; echo from-container-user >> /work/notes.txt; echo exit=$?'
am history notes.txt
snap

note "container binds the backing directory and writes as the user's uid while the workspace is mounted"
run backing-user --user "$(id -u):$(id -g)" -v "$REPO:/work" "$image" -c 'echo from-container-backing >> /work/notes.txt; printf "made in container\n" > /work/src/container_new.txt; echo exit=$?'
am history notes.txt
am status "$WS"
am check
am status "$WS"
am history notes.txt
am history src/container_new.txt
snap
am coverage
