#!/bin/bash

# @raycast.schemaVersion 1
# @raycast.title Send Clipboard with LocalSend
# @raycast.mode compact
# @raycast.packageName LocalSend
# @raycast.description Send the clipboard to a LocalSend device by name
# @raycast.argument1 { "type": "text", "placeholder": "Device", "optional": true }

helper="$(cd "$(dirname "$0")/.." && pwd)/assets/localsend-helper"
if [[ ! -x "$helper" ]]; then
  echo "Build the helper first: npm run helper" >&2
  exit 1
fi
exec "$helper" quick --to "${1:-}"
