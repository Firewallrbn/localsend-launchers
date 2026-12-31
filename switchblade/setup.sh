#!/bin/bash
# Installs the LocalSend plugin in Switchblade, or removes it with --uninstall.
set -euo pipefail
cd "$(dirname "$0")/.."

label="io.github.firewallrbn.localsend-clipboard"
port=53427
app_dir="$HOME/Library/Application Support/localsend-clipboard"
app="$app_dir/LocalSend Clipboard.app"
agent="$HOME/Library/LaunchAgents/$label.plist"
domain="gui/$(id -u)"
switchblade="$(command -v switchblade || echo /Applications/Switchblade.app/Contents/MacOS/switchblade)"
if [[ ! -x "$switchblade" ]]; then
  echo "Switchblade is not installed." >&2
  exit 1
fi

stop_bridge() {
  launchctl bootout "$domain/$label" 2>/dev/null || true
}

if [[ "${1:-}" == "--uninstall" ]]; then
  stop_bridge
  rm -f "$agent"
  rm -rf "$app"
  rmdir "$app_dir" 2>/dev/null || true
  "$switchblade" ext remove localsend-clipboard --purge
  echo "Removed. The LocalSend identity and log stay in ~/.config/localsend-tinycast."
  exit 0
fi

./get-helper.sh
version="$(plutil -extract version raw package.json)"
plugin="$PWD/switchblade"
if [[ ! -f "$plugin/plugin.wasm" ]]; then
  plugin="$(mktemp -d)"
  trap 'rm -rf "$plugin"' EXIT
  release="https://github.com/Firewallrbn/localsend-raycast-tinycast/releases/download/v$version"
  echo "Downloading plugin $version..."
  for file in switchblade.toml plugin.wasm plugin.sha256; do
    curl -fsSL --proto '=https' --retry 2 -o "$plugin/$file" "$release/$file" || {
      echo "Could not download the plugin. Nothing was installed." >&2
      exit 1
    }
  done
  (cd "$plugin" && shasum -a 256 -c plugin.sha256 >/dev/null) || {
    echo "The download is damaged. Nothing was installed." >&2
    exit 1
  }
fi
"$switchblade" ext install "$plugin" --yes

# launchd listens on the port and starts the helper only while the plugin is using it.
stop_bridge
mkdir -p "$app_dir" "$(dirname "$agent")"
# macOS only offers the Local Network permission to something with a name and a reason.
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
install -m 755 assets/localsend-helper "$app/Contents/MacOS/localsend-helper"
info="$app/Contents/Info.plist"
plutil -create xml1 "$info"
plutil -insert CFBundleIdentifier -string "$label" "$info"
plutil -insert CFBundleName -string "LocalSend Clipboard" "$info"
plutil -insert CFBundleExecutable -string localsend-helper "$info"
plutil -insert CFBundlePackageType -string APPL "$info"
plutil -insert CFBundleShortVersionString -string "$version" "$info"
plutil -insert LSUIElement -bool true "$info"
plutil -insert NSLocalNetworkUsageDescription -string \
  "Finds LocalSend devices on your network and sends them your clipboard when you ask." "$info"
codesign --force --sign - "$app" 2>/dev/null
plutil -create xml1 "$agent"
plutil -insert Label -string "$label" "$agent"
plutil -insert ProgramArguments -json '[]' "$agent"
plutil -insert ProgramArguments.0 -string "$app/Contents/MacOS/localsend-helper" "$agent"
plutil -insert ProgramArguments.1 -string bridge "$agent"
plutil -insert inetdCompatibility -json '{"Wait":false}' "$agent"
plutil -insert Sockets -json \
  "{\"Listener\":{\"SockNodeName\":\"127.0.0.1\",\"SockServiceName\":\"$port\",\"SockFamily\":\"IPv4\"}}" "$agent"
launchctl bootstrap "$domain" "$agent"

if ! curl -fsS --noproxy '*' --max-time 10 -H 'X-LocalSend-Clipboard: 1' "http://127.0.0.1:$port/clipboard" >/dev/null; then
  echo "The plugin is installed, but its helper does not answer on port $port." >&2
  exit 1
fi
# A first scan makes macOS ask for the permission now instead of during the first send.
curl -sS --noproxy '*' --max-time 20 -H 'X-LocalSend-Clipboard: 1' "http://127.0.0.1:$port/devices" >/dev/null || true
echo "Installed. If macOS asks for access to your local network, allow it."
echo "Then open Switchblade and search for \"Send Clipboard\"."
