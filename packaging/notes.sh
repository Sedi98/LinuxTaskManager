#!/bin/bash
# Writes notes.md and dist/SHA256SUMS.txt for the tag in GITHUB_REF_NAME. Fails if the tag doesn't match.
set -euo pipefail
ver=${GITHUB_REF_NAME#v}
[ "$ver" = "$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)" ] || { echo "Tag $GITHUB_REF_NAME doesn't match Cargo.toml"; exit 1; }
changes=$(awk -v v="$ver" 'index($0, "## [" v "]") == 1 {f=1; next} f && /^## \[/ {exit} f' CHANGELOG.md)
[ -n "${changes//[[:space:]]/}" ] || { echo "CHANGELOG.md has nothing for $ver"; exit 1; }
base="https://github.com/Sedi98/LinuxTaskManager/releases/download/$GITHUB_REF_NAME"
row() {
  local x="LinuxTaskManager-linux-x64.$2" a="LinuxTaskManager-linux-arm64.$2"
  [ -f "dist/$x" ] && [ -f "dist/$a" ] || { echo "missing $x or $a" >&2; exit 1; }
  echo "| $1 | [x64]($base/$x) | [ARM64]($base/$a) |"
}
{
  echo "$changes"
  echo
  echo "## Download"
  echo
  echo "| Package | x64 | ARM64 |"
  echo "| --- | --- | --- |"
  row AppImage AppImage
  row "AppImage update metadata" AppImage.zsync
  row Debian deb
  row RPM rpm
  row Archive tar.gz
  echo
  echo "SHA-256 checksums are in \`SHA256SUMS.txt\`. Needs glibc 2.39 or newer. The ARM64 build has not been tried on a real desktop."
} > notes.md
(cd dist && rm -f SHA256SUMS.txt && sha256sum -- * > SHA256SUMS.txt)
