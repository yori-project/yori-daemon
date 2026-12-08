# S-036's SSH server: a small Linux with OpenSSH's server,
# one user (alice), no systemd and no glibc, so only a static build of
# yori runs there. The harness builds it (`crate::server`), starts one
# container of it per run with a host key and an authorized key made for
# that run, and removes it at the end. It has no fetcher (busybox's wget
# is removed, and curl was never there), so a released `yori connect`
# fetches a server's build on the laptop and copies it over SSH; the
# harness checks it has none.
#
# This one installs OpenSSH's server from Alpine's packages, so building
# it needs the network once (then Docker keeps the image). Where the host
# has an OpenSSH server of its own (the dev server), the harness builds
# Dockerfile.host instead, which needs nothing from the network.
# Alpine 3.24.3, pinned by digest.
ARG BASE=alpine@sha256:be2656061b536c1883c4034790e21d0a09c5aaaf51968b89368a3c0371ea2c9a
FROM ${BASE}
RUN apk add --no-cache openssh-server \
 && rm -f /usr/bin/wget \
 && adduser -D -s /bin/sh alice \
 && sed -i -e 's/^alice:!/alice:*/' /etc/shadow
COPY sshd_config /etc/ssh/sshd_config
COPY start /usr/local/sbin/yori-sshd-start
CMD ["/usr/local/sbin/yori-sshd-start"]
