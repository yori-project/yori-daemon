#!/usr/bin/env bash
# Build a verified Debian minimal ARM64 guest image (vmlinux, initrd.img,
# rootfs.img, manifest.json) for Yori's macOS Virtualization.framework sandbox.
# Builds the ext4 filesystem INSIDE the Linux container so Linux root/UID/GID
# ownership and setuid bits (e.g. /usr/bin/sudo) are preserved accurately.
#
# Usage: crates/sandbox/guest/build-image.sh <output-dir> <yori-linux-aarch64>

set -euo pipefail

if [ "$#" -lt 2 ]; then
  echo "usage: $0 <output-dir> <yori-linux-aarch64>" >&2
  exit 2
fi

here="$(cd "$(dirname "$0")" && pwd)"
out_dir="$(mkdir -p "$1" && cd "$1" && pwd)"
yori_linux_bin="$2"
if [ ! -f "$yori_linux_bin" ]; then
  echo "error: static Linux ARM64 yori binary not found at $yori_linux_bin" >&2
  exit 2
fi

work="$(mktemp -d "${TMPDIR:-/tmp}/yori-sandbox-img.XXXXXX")"
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/ctx"
cp "$here/yori-sandbox-init" "$work/ctx/yori-sandbox-init"
cp "$here/yori_sandbox_config.py" "$work/ctx/yori_sandbox_config.py"
cp "$here/yori_sandbox_vsock.py" "$work/ctx/yori_sandbox_vsock.py"
cp "$here/yori_sandbox_clone.py" "$work/ctx/yori_sandbox_clone.py"
cp "$here/yori_sandbox_git.py" "$work/ctx/yori_sandbox_git.py"
cp "$yori_linux_bin" "$work/ctx/yori-linux-aarch64"
chmod 0755 "$work/ctx/yori-sandbox-init" "$work/ctx/yori-linux-aarch64"
chmod 0644 "$work/ctx/yori_sandbox_config.py" "$work/ctx/yori_sandbox_vsock.py" "$work/ctx/yori_sandbox_clone.py" "$work/ctx/yori_sandbox_git.py"

cat > "$work/ctx/init-bottom-yori-dev" <<'HOOK'
#!/bin/sh
[ "${1:-}" = prereqs ] && exit 0
PATH=/bin:/sbin:/usr/bin:/usr/sbin
. /scripts/functions
[ -e "${rootmnt}/dev/console" ] || mount -t devtmpfs devtmpfs "${rootmnt}/dev"
modprobe virtio_balloon 2>/dev/null || true
modprobe binfmt_misc 2>/dev/null || true
fail_upgrade() {
  echo "yori-sandbox: FATAL: $1" >&2
  rm -f "${rootmnt}/usr/local/sbin/yori-sandbox-init.tmp" "${rootmnt}/usr/local/sbin/yori_sandbox_config.py.tmp" "${rootmnt}/usr/local/sbin/yori_sandbox_vsock.py.tmp" "${rootmnt}/usr/local/sbin/yori_sandbox_clone.py.tmp" "${rootmnt}/usr/local/sbin/yori_sandbox_git.py.tmp"
  umount "${rootmnt}/dev" 2>/dev/null || true
  umount "${rootmnt}" 2>/dev/null || true
  poweroff -f 2>/dev/null || true
  panic "yori-sandbox: $1"
}
install_boot_file() {
  src="$1"; dst="$2"; mode="$3"
  [ -f "$src" ] || fail_upgrade "missing initramfs bootstrap file $src"
  cp -p "$src" "${dst}.tmp" || fail_upgrade "failed to copy $src to $dst"
  chmod "$mode" "${dst}.tmp" || fail_upgrade "failed to chmod $dst"
  mv -f "${dst}.tmp" "$dst" || fail_upgrade "failed to install $dst"
}
if command -v resize2fs >/dev/null 2>&1; then
  resize2fs /dev/vda 2>/dev/null || true
fi
mkdir -p "${rootmnt}/usr/local/sbin" || fail_upgrade "cannot create ${rootmnt}/usr/local/sbin"
install_boot_file /usr/local/sbin/yori-sandbox-init "${rootmnt}/usr/local/sbin/yori-sandbox-init" 0755
install_boot_file /usr/local/sbin/yori_sandbox_config.py "${rootmnt}/usr/local/sbin/yori_sandbox_config.py" 0644
install_boot_file /usr/local/sbin/yori_sandbox_vsock.py "${rootmnt}/usr/local/sbin/yori_sandbox_vsock.py" 0644
install_boot_file /usr/local/sbin/yori_sandbox_clone.py "${rootmnt}/usr/local/sbin/yori_sandbox_clone.py" 0644
install_boot_file /usr/local/sbin/yori_sandbox_git.py "${rootmnt}/usr/local/sbin/yori_sandbox_git.py" 0644
HOOK
chmod 0755 "$work/ctx/init-bottom-yori-dev"

cat > "$work/ctx/Dockerfile" <<'EOF'
FROM --platform=linux/arm64 debian:bookworm-slim AS rootfs

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    linux-image-arm64 \
    initramfs-tools \
    busybox-static \
    e2fsprogs \
    file \
    iproute2 \
    isc-dhcp-client \
    ca-certificates \
    curl \
    git \
    jq \
    openssh-client \
    python3 \
    ripgrep \
    sudo \
    build-essential \
    less \
    procps \
    locales \
  && rm -rf /var/lib/apt/lists/* \
  && useradd -m -s /bin/bash -G sudo yori \
  && echo "yori ALL=(ALL) NOPASSWD:ALL" > /etc/sudoers.d/yori \
  && chmod 0440 /etc/sudoers.d/yori \
  && printf 'virtio_blk\nvirtio_net\nvirtio_pci\nvirtio_console\nvirtiofs\nvirtio_balloon\nbinfmt_misc\nvsock\nvmw_vsock_virtio_transport\next4\n' >> /etc/initramfs-tools/modules

COPY yori-sandbox-init /usr/local/sbin/yori-sandbox-init
COPY yori_sandbox_config.py /usr/local/sbin/yori_sandbox_config.py
COPY yori_sandbox_vsock.py /usr/local/sbin/yori_sandbox_vsock.py
COPY yori_sandbox_clone.py /usr/local/sbin/yori_sandbox_clone.py
COPY yori_sandbox_git.py /usr/local/sbin/yori_sandbox_git.py
COPY init-bottom-yori-dev /etc/initramfs-tools/scripts/init-bottom/yori-dev
RUN install -d -o yori -g yori -m 0755 /home/yori/.local /home/yori/.local/bin
COPY --chown=yori:yori yori-linux-aarch64 /home/yori/.local/bin/yori
RUN chmod 0755 /usr/local/sbin/yori-sandbox-init /home/yori/.local/bin/yori /etc/initramfs-tools/scripts/init-bottom/yori-dev \
  && chmod 0644 /usr/local/sbin/yori_sandbox_config.py /usr/local/sbin/yori_sandbox_vsock.py /usr/local/sbin/yori_sandbox_clone.py /usr/local/sbin/yori_sandbox_git.py \
  && ln -sf /home/yori/.local/bin/yori /usr/local/bin/yori \
  && printf 'export PATH="$HOME/.local/bin:$HOME/.yori/bin:$PATH"\n' > /etc/profile.d/yori-path.sh \
  && printf '\nexport PATH="$HOME/.local/bin:$HOME/.yori/bin:$PATH"\n' >> /home/yori/.bashrc \
  && chown yori:yori /home/yori/.bashrc \
  && printf '#!/bin/sh\n[ "${1:-}" = prereqs ] && exit 0\n. /usr/share/initramfs-tools/hook-functions\nmkdir -p "${DESTDIR}/usr/local/sbin"\ncp -p /usr/local/sbin/yori-sandbox-init "${DESTDIR}/usr/local/sbin/yori-sandbox-init"\ncp -p /usr/local/sbin/yori_sandbox_config.py "${DESTDIR}/usr/local/sbin/yori_sandbox_config.py"\ncp -p /usr/local/sbin/yori_sandbox_vsock.py "${DESTDIR}/usr/local/sbin/yori_sandbox_vsock.py"\ncp -p /usr/local/sbin/yori_sandbox_clone.py "${DESTDIR}/usr/local/sbin/yori_sandbox_clone.py"\ncp -p /usr/local/sbin/yori_sandbox_git.py "${DESTDIR}/usr/local/sbin/yori_sandbox_git.py"\nresize2fs_bin="$(command -v resize2fs)"\ncopy_exec "$resize2fs_bin" /sbin\n' > /etc/initramfs-tools/hooks/yori-init \
  && chmod 0755 /etc/initramfs-tools/hooks/yori-init \
  && printf 'BUSYBOX=y\n' > /etc/initramfs-tools/conf.d/yori-busybox \
  && update-initramfs -u -k all \
  && initrd_check="$(ls /boot/initrd.img-* | sort -V | tail -n 1)" \
  && lsinitramfs "$initrd_check" | grep -Eq '(^|/)busybox$' \
  && lsinitramfs "$initrd_check" | grep -Eq '(^|/)resize2fs$' \
  && lsinitramfs "$initrd_check" | grep -Eq '(^|/)virtio_balloon\.ko(\.[^/]+)?$' \
  && ( ! find /lib/modules -name 'binfmt_misc.ko*' | grep -q . || lsinitramfs "$initrd_check" | grep -Eq '(^|/)binfmt_misc\.ko(\.[^/]+)?$' ) \
  && lsinitramfs "$initrd_check" | grep -Eq '(^|/)usr/local/sbin/yori-sandbox-init$' \
  && lsinitramfs "$initrd_check" | grep -Eq '(^|/)usr/local/sbin/yori_sandbox_config\.py$' \
  && lsinitramfs "$initrd_check" | grep -Eq '(^|/)usr/local/sbin/yori_sandbox_vsock\.py$' \
  && lsinitramfs "$initrd_check" | grep -Eq '(^|/)usr/local/sbin/yori_sandbox_clone\.py$' \
  && lsinitramfs "$initrd_check" | grep -Eq '(^|/)usr/local/sbin/yori_sandbox_git\.py$'

FROM --platform=linux/arm64 debian:bookworm-slim AS pack
RUN apt-get update && apt-get install -y --no-install-recommends e2fsprogs file gzip && rm -rf /var/lib/apt/lists/*
COPY --from=rootfs / /rootfs
RUN mkdir -p /out \
  && vmlinuz="$(ls /rootfs/boot/vmlinuz-* | sort -V | tail -n 1)" \
  && initrd="$(ls /rootfs/boot/initrd.img-* | sort -V | tail -n 1)" \
  && if file "$vmlinuz" | grep -qi gzip; then gzip -dc "$vmlinuz" > /out/vmlinux; else cp "$vmlinuz" /out/vmlinux; fi \
  && cp "$initrd" /out/initrd.img \
  && truncate -s 1536M /out/rootfs.img \
  && mke2fs -t ext4 -d /rootfs -L yori-sandbox -F /out/rootfs.img
EOF

iid_file="$work/image.iid"
docker build --platform linux/arm64 --iidfile "$iid_file" "$work/ctx"
image_id="$(tr -d '[:space:]' < "$iid_file")"
if [ -z "$image_id" ]; then
  echo "error: docker build did not write an image ID to $iid_file" >&2
  exit 1
fi

cid="$(docker create --platform linux/arm64 "$image_id")"
trap 'docker rm -f "$cid" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT

docker cp "$cid:/out/vmlinux" "$out_dir/vmlinux"
docker cp "$cid:/out/initrd.img" "$out_dir/initrd.img"
docker cp "$cid:/out/rootfs.img" "$out_dir/rootfs.img"
docker rm -f "$cid" >/dev/null

sha() { shasum -a 256 "$1" | awk '{print $1}'; }
k_sha="$(sha "$out_dir/vmlinux")"
i_sha="$(sha "$out_dir/initrd.img")"
r_sha="$(sha "$out_dir/rootfs.img")"

cat > "$out_dir/manifest.json" <<EOF
{
  "version": "0.3.0-debian12",
  "arch": "aarch64",
  "kernel": "vmlinux",
  "kernel_sha256": "$k_sha",
  "initrd": "initrd.img",
  "initrd_sha256": "$i_sha",
  "rootfs": "rootfs.img",
  "rootfs_sha256": "$r_sha"
}
EOF

printf 'sandbox base image ready in %s (for local unsigned testing, set YORI_SANDBOX_ALLOW_UNSIGNED=1)\n' "$out_dir"
