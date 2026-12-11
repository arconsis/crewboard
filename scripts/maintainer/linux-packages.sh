#!/bin/sh
# linux-packages.sh - make the .deb and the .rpm of crewboard from a Linux release tarball.
#
# Usage: scripts/maintainer/linux-packages.sh <tarball> <out dir>
#
# The tarball is crewboard-<version>-<target>.tar.gz of build.yml, for x86_64-unknown-linux-gnu
# or aarch64-unknown-linux-gnu. The packages hold the same files as the tarball, so a package and
# a tarball of one release never differ:
#
#   <out dir>/crewboard_<version>_<amd64|arm64>.deb       (dpkg-deb)
#   <out dir>/crewboard-<version>-1.<x86_64|aarch64>.rpm  (rpmbuild)
#
# build.yml runs it on the Ubuntu runner of the target, after the tarball is made. It needs
# dpkg-deb, rpmbuild (apt package `rpm`), objdump, tar and awk. Tools from the Ubuntu archive
# only: no third-party packaging tool reads the binary.
#
# Contents of both packages:
#   /usr/bin/crewboard                            0755
#   .deb: /usr/share/doc/crewboard/{README.md,LICENSE,NOTICE,THIRD-PARTY-LICENSES.md,copyright}
#   .rpm: /usr/share/doc/crewboard/README.md (%doc) and
#         /usr/share/licenses/crewboard/{LICENSE,NOTICE,THIRD-PARTY-LICENSES.md} (%license)
#
# Dependencies: git, glibc 2.35 or newer (the binary is built on Ubuntu 22.04) and libgcc_s.
# Both packages declare the glibc minimum explicitly; the .rpm also has the automatic requires.
# The script checks the libraries and glibc symbol versions of the binary, so the declared
# dependencies stay true. gh is not
# a dependency: not every distribution has it in its archive. The description says that
# crewboard needs gh 2.17 or newer.
set -eu

die() { echo "linux-packages.sh: $*" >&2; exit 1; }

[ $# -eq 2 ] || die "usage: scripts/maintainer/linux-packages.sh <tarball> <out dir>"
TGZ=$1
OUT=$2
[ -f "$TGZ" ] || die "$TGZ does not exist"
for c in dpkg-deb rpmbuild objdump tar awk; do command -v "$c" >/dev/null || die "$c not found"; done

# crewboard-<version>-<target>.tar.gz
name=$(basename "$TGZ" .tar.gz)
case "$name" in
  crewboard-*-x86_64-unknown-linux-gnu) target=x86_64-unknown-linux-gnu; deb_arch=amd64; rpm_arch=x86_64 ;;
  crewboard-*-aarch64-unknown-linux-gnu) target=aarch64-unknown-linux-gnu; deb_arch=arm64; rpm_arch=aarch64 ;;
  *) die "$TGZ is not a Linux tarball crewboard-<version>-<target>.tar.gz" ;;
esac
VERSION=${name#crewboard-}
VERSION=${VERSION%-"$target"}
printf '%s\n' "$VERSION" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+' || die "version '$VERSION' is not X.Y.Z"

# The short form of the description in Cargo.toml: a deb synopsis and an rpm Summary have no
# final period.
SUMMARY="Lightweight software factory for small projects with AI coding agents"
HOMEPAGE="https://github.com/arconsis/crewboard"
MAINTAINER="crewboard maintainers <noreply@arconsis.com>"
GLIBC_MIN=2.35
DOCS="README.md LICENSE NOTICE THIRD-PARTY-LICENSES.md"

mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
W=$(mktemp -d "${TMPDIR:-/tmp}/crewboard-pkg.XXXXXX")
trap 'rm -rf "$W"' EXIT

tar -C "$W" -xzf "$TGZ"
src="$W/$name"
[ -f "$src/crewboard" ] || die "$TGZ has no $name/crewboard"
for f in $DOCS; do [ -f "$src/$f" ] || die "$TGZ has no $name/$f"; done

# The declared dependencies must match the binary: only glibc libraries, and no glibc symbol
# version above GLIBC_MIN. A new library or a newer build host stops the build here.
objdump -p "$src/crewboard" | awk '/NEEDED/ {print $2}' > "$W/needed"
echo "needed libraries:"; cat "$W/needed"
while read -r lib; do
  case "$lib" in
    libc.so.6|libm.so.6|libdl.so.2|libpthread.so.0|librt.so.1|libgcc_s.so.1|ld-linux-*.so.*) ;;
    *) die "the binary needs $lib, which the packages do not declare" ;;
  esac
done < "$W/needed"
glibc=$(objdump -T "$src/crewboard" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/^GLIBC_//' | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)
echo "highest glibc symbol version: $glibc"
[ "$(printf '%s\n%s\n' "$glibc" "$GLIBC_MIN" | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)" = "$GLIBC_MIN" ] \
  || die "the binary needs glibc $glibc, the packages declare $GLIBC_MIN"

# --- .deb -------------------------------------------------------------------------------------
root="$W/deb"
install -d -m 0755 "$root/DEBIAN" "$root/usr/bin" "$root/usr/share/doc/crewboard"
install -m 0755 "$src/crewboard" "$root/usr/bin/crewboard"
for f in $DOCS; do install -m 0644 "$src/$f" "$root/usr/share/doc/crewboard/$f"; done
# Debian policy: a machine-readable copyright file next to the docs. It points to the full texts.
copyright=$(grep -m 1 '^Copyright ' "$src/NOTICE" | sed 's/^Copyright //')
[ -n "$copyright" ] || die "NOTICE has no line 'Copyright <year> <holder>'"
cat > "$root/usr/share/doc/crewboard/copyright" <<COPYRIGHT
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: crewboard
Source: $HOMEPAGE

Files: *
Copyright: $copyright
License: Apache-2.0
 The full license text is in /usr/share/doc/crewboard/LICENSE and the notice
 in /usr/share/doc/crewboard/NOTICE. The licenses of the third-party code in
 the binary are in /usr/share/doc/crewboard/THIRD-PARTY-LICENSES.md.
COPYRIGHT
chmod 0644 "$root/usr/share/doc/crewboard/copyright"
size=$(du -sk "$root/usr" | awk '{print $1}')
cat > "$root/DEBIAN/control" <<EOF
Package: crewboard
Version: $VERSION
Architecture: $deb_arch
Maintainer: $MAINTAINER
Installed-Size: $size
Depends: libc6 (>= $GLIBC_MIN), libgcc-s1, git
Section: devel
Priority: optional
Homepage: $HOMEPAGE
Description: $SUMMARY
 crewboard is a command line tool for AI agents that work as a crew. The agents
 coordinate only through a GitHub Project board and signed issue comments.
 .
 crewboard needs gh (GitHub CLI) 2.17 or newer. Install it from
 https://cli.github.com, because not every distribution has it.
EOF
chmod 0644 "$root/DEBIAN/control"
deb="$OUT/crewboard_${VERSION}_${deb_arch}.deb"
# xz, not the zstd default of Ubuntu: dpkg on Debian before 12 cannot read zstd members.
dpkg-deb -Zxz --root-owner-group --build "$root" "$deb"

# --- .rpm -------------------------------------------------------------------------------------
top="$W/rpm"
mkdir -p "$top/SOURCES" "$top/SPECS" "$top/BUILD" "$top/RPMS" "$top/SRPMS"
for f in crewboard $DOCS; do cp "$src/$f" "$top/SOURCES/"; done
cat > "$top/SPECS/crewboard.spec" <<EOF
# The binary is prebuilt: no debuginfo package, no strip and no other post-processing, so the
# packaged binary is the binary of the tarball. No build-id links under /usr/lib/.build-id.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none

Name:           crewboard
Version:        $VERSION
Release:        1
Summary:        $SUMMARY
License:        Apache-2.0
URL:            $HOMEPAGE
Packager:       $MAINTAINER
# The automatic requires add the glibc symbol versions of the binary (libc.so.6(GLIBC_x)); the
# explicit glibc line states the minimum of the build host.
Requires:       glibc >= $GLIBC_MIN
Requires:       git
AutoReqProv:    yes

%description
crewboard is a command line tool for AI agents that work as a crew. The agents
coordinate only through a GitHub Project board and signed issue comments.

crewboard needs gh (GitHub CLI) 2.17 or newer and glibc $GLIBC_MIN or newer.
Install gh from https://cli.github.com, because not every distribution has it.

%install
install -D -m 0755 %{_sourcedir}/crewboard %{buildroot}%{_bindir}/crewboard
install -D -m 0644 %{_sourcedir}/README.md %{buildroot}%{_docdir}/%{name}/README.md
for f in LICENSE NOTICE THIRD-PARTY-LICENSES.md; do
  install -D -m 0644 %{_sourcedir}/\$f %{buildroot}%{_datadir}/licenses/%{name}/\$f
done

%files
%{_bindir}/crewboard
%doc %{_docdir}/%{name}/README.md
%license %{_datadir}/licenses/%{name}/LICENSE
%license %{_datadir}/licenses/%{name}/NOTICE
%license %{_datadir}/licenses/%{name}/THIRD-PARTY-LICENSES.md
EOF
# gzip payload: every rpm version reads it.
rpmbuild -bb --target "$rpm_arch" \
  --define "_topdir $top" \
  --define "_binary_payload w9.gzdio" \
  "$top/SPECS/crewboard.spec"
rpm="crewboard-$VERSION-1.$rpm_arch.rpm"
[ -f "$top/RPMS/$rpm_arch/$rpm" ] || die "rpmbuild made no $rpm_arch/$rpm"
cp "$top/RPMS/$rpm_arch/$rpm" "$OUT/$rpm"

echo "made $deb"
echo "made $OUT/$rpm"
