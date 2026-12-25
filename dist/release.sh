#!/bin/bash
# Makes the packages for a GitHub release from the last commit of this branch:
#   dist/release.sh 2.0.0 <new folder>
# They are those of arch/PKGBUILD, without what makepkg notes about the computer
# they were built on.
set -euo pipefail
version=$1
out=$(realpath -m "$2")
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
mkdir "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cp "$repo"/dist/arch/{PKGBUILD,angrysearch.install} "$work"
cd "$work"
sed -i -e "s/^pkgver=.*/pkgver=$version/" -e '/^pkgver() {/,/^}/d' \
  -e "s|^source=.*|source=(\"\$pkgbase::git+file://$repo#commit=$(git -C "$repo" rev-parse HEAD)\")|" PKGBUILD
env -u PKGDEST -u SRCDEST -u BUILDDIR PACKAGER='Unknown Packager' PKGEXT=.pkg.tar.zst makepkg -f

for package in angry angrysearch; do
  file=$package-$version-1-x86_64.pkg.tar.zst
  mkdir "$work/new-$package"
  fakeroot bash -euo pipefail -c '
    cd "$1"
    bsdtar -xpf "$2"
    rm .BUILDINFO .MTREE
    shopt -s nullglob
    files=(.PKGINFO .INSTAL[L] usr)
    LC_ALL=C bsdtar -czf .MTREE --format=mtree \
      --options="!all,use-set,type,uid,gid,mode,time,size,sha256,link" "${files[@]}"
    LC_ALL=C bsdtar --no-fflags -cf - .MTREE "${files[@]}" | zstd -q -19 -o "$3"
  ' - "$work/new-$package" "$work/$file" "$out/$file"
done
cd "$out"
sha256sum ./*
