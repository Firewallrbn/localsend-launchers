#!/bin/bash
# Installs the prebuilt helper that matches this version of the code.
set -euo pipefail
cd "$(dirname "$0")"

version="$(plutil -extract version raw package.json)"
helper="assets/localsend-helper"
if [[ -x "$helper" && "$("$helper" version 2>/dev/null)" == "$version" ]]; then
  echo "Helper $version is already installed."
  exit 0
fi

release="https://github.com/Firewallrbn/localsend-raycast-tinycast/releases/download/v$version"
work="$(mktemp -d)"
trap 'rm -rf "$work" "$helper.new"' EXIT

echo "Downloading helper $version..."
for file in localsend-helper localsend-helper.sha256; do
  curl -fsSL --proto '=https' --retry 2 -o "$work/$file" "$release/$file" || {
    echo "Could not download the helper. Nothing was installed." >&2
    exit 1
  }
done
(cd "$work" && shasum -a 256 -c localsend-helper.sha256 >/dev/null) || {
  echo "The download is damaged. Nothing was installed." >&2
  exit 1
}
install -m 755 "$work/localsend-helper" "$helper.new"
mv -f "$helper.new" "$helper"
echo "Helper $version installed."
