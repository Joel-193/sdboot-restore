#!/usr/bin/bash
# Builds the RPMs with the crates packaged in Fedora.
# Installs packages: run it as root in a disposable Fedora container.
set -euo pipefail

source_tarball="$(readlink -f "${1:?usage: $0 SOURCE_TARBALL OUTPUT_DIR}")"
output="${2:?usage: $0 SOURCE_TARBALL OUTPUT_DIR}"
spec="$(readlink -f packaging/sdboot-restore.spec)"
top="$(mktemp -d)"
rpmbuild=(rpmbuild --define "_topdir $top")

# The Fedora image skips documentation, but some crates include their README
# when they are compiled.
dnf=(dnf -y --setopt=tsflags= --setopt=install_weak_deps=False)

"${dnf[@]}" install rpm-build cargo-rpm-macros systemd-rpm-macros dnf5-plugins
mkdir -p "$top/SOURCES" "$output"
cp "$source_tarball" "$top/SOURCES/"

# Exit status 11: it wrote the list of missing crates for builddep.
status=0
"${rpmbuild[@]}" -br "$spec" || status=$?
if (( status == 11 )); then
    "${dnf[@]}" builddep "$top"/SRPMS/*.buildreqs.nosrc.rpm
elif (( status != 0 )); then
    exit "$status"
fi

"${rpmbuild[@]}" -ba "$spec"
# Without the debug packages.
cp "$top"/RPMS/*/sdboot-restore-[0-9]*.rpm "$top"/SRPMS/*.src.rpm "$output/"
