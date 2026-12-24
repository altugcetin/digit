#!/bin/sh
# Makes Digit's source RPM from a commit: packaging/fedora/srpm.sh [output folder] [commit]
# It is digit-git, versioned by the commit; with RELEASE=1 it is digit, at the spec's version.
# Needs git, make, cargo, zstd, curl and rpm-build, and the network for the crates and fonts.
set -eu

root=$(CDPATH= cd "$(dirname "$0")/../.." && pwd)
out=${1:-$root/target/rpm}
ref=${2:-HEAD}
mkdir -p "$out"
out=$(CDPATH= cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir "$work/sources"
# By date, not by commit count: COPR clones only the last 500 commits.
if [ -z "${RELEASE:-}" ]; then
    TZ=UTC git -C "$root" log -1 --date=format-local:%Y%m%d%H%M%S --abbrev=7 --format='%%global snapshot %cd.git%h' "$ref" >"$work/digit.spec"
fi
git -C "$root" show "$ref:packaging/fedora/digit.spec" >>"$work/digit.spec"
version=$(rpmspec -q --srpm --qf '%{VERSION}' "$work/digit.spec")
version=${version%%^*}
git -C "$root" archive --prefix="digit-$version/" -o "$work/sources/digit-$version.tar.gz" "$ref"
tar -xf "$work/sources/digit-$version.tar.gz" -C "$work"
(cd "$work/digit-$version" && cargo vendor --locked --versioned-dirs vendor >/dev/null)
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 --zstd \
    -cf "$work/sources/digit-$version-vendor.tar.zst" -C "$work/digit-$version" vendor
make --no-print-directory -C "$work/digit-$version" fonts FONTS="$work/sources"
rpmbuild -bs --define "_sourcedir $work/sources" --define "_srcrpmdir $out" "$work/digit.spec"
