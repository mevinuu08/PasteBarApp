#!/bin/bash
# Gives the unofficial Linux test packages their own number, so that a newer test version replaces an older
# one of the same PasteBar version. usage: number-linux-packages.sh <bundle folder> <suffix, such as test2>
set -euo pipefail

for deb in "$1"/deb/*.deb; do
  version=$(dpkg-deb -f "$deb" Version)
  folder=$(mktemp -d)
  dpkg-deb -R "$deb" "$folder"
  sed -i "s/^Version: .*/Version: $version-$2/" "$folder/DEBIAN/control"
  # xz: older Debian versions cannot read the default of Ubuntu
  dpkg-deb --root-owner-group -Zxz -b "$folder" "${deb/_${version}_/_$version-$2_}"
  rm -r "$folder" "$deb"
  for image in "$1"/appimage/*_"${version}"_*.AppImage; do
    mv "$image" "${image/_${version}_/_$version-$2_}"
  done
done
