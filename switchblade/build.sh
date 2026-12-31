#!/bin/bash
# Compiles plugin.wasm with the Blood toolchain that Switchblade pins.
# Needs `brew install llvm lld`, or BLOOD_CC and BLOOD_WASM_LD pointing to them.
set -euo pipefail
cd "$(dirname "$0")"

tag="v0.1.22"
commit="05a12580bd83a700ac58c52e257238fc7b6af131"
source="${SWITCHBLADE_SOURCE:-$HOME/Library/Caches/localsend-clipboard/switchblade-$tag}"
if [[ ! -d "$source" ]]; then
  git clone --quiet --depth 1 --branch "$tag" https://github.com/anomalyco/switchblade "$source"
fi
if [[ "$(git -C "$source" rev-parse HEAD)" != "$commit" ]]; then
  echo "$source is not Switchblade $tag." >&2
  exit 1
fi
ROOT="$source" # Read by toolchain.sh.
. "$ROOT/scripts/toolchain.sh"
[[ -x "$BLOOD" ]] || "$source/scripts/install-toolchain.sh"
"$source/scripts/build-plugin.sh" "$PWD"
shasum -a 256 switchblade.toml plugin.wasm > plugin.sha256
