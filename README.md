# LocalSend Clipboard

Send whatever is on your Mac clipboard to a [LocalSend](https://localsend.org) device, from Raycast or Tinycast.

- Text, images, files and whole folders (subfolders included).
- Finds devices on your local network and remembers them for the next launch.
- Sends to one device, or to all of them with `⌘⇧↵`.
- Transfers are encrypted, and the device certificate must match the one found during discovery.
- The clipboard is only sent if it has not changed since the list was shown.

This is an unofficial project, not affiliated with LocalSend, Raycast or Tinycast.

## Compatibility

| App | How it works |
| --- | --- |
| Raycast for macOS | Extension, with the device list |
| Tinycast 0.22.0 | Extension, with the device list |
| Tinycast 0.23.0 and later | Script command: you type the device name |

Tinycast 0.23.0 removed Raycast-format extensions, and its own native extensions are not open to other developers yet. Until they are, the script command does the same job without the list.

The receiving device needs LocalSend open, with encryption enabled.

## Install

You need macOS, Node.js and [Rust](https://rustup.rs). The native helper is built on your Mac, so there are no prebuilt binaries to trust.

```sh
git clone https://github.com/Firewallrbn/localsend-clipboard.git
cd localsend-clipboard
npm ci
```

**Raycast:** run `npm run dev`. Once "Send Clipboard" appears in Raycast, stop it with `⌃C`; the extension stays installed.

**Tinycast 0.22.0:** run `npm run build`, then open Settings → Extensions → Install → Add from folder and choose the `dist` folder.

**Tinycast 0.23.0 and later:** run `npm run helper`, then:

1. In Settings → Commands, turn on custom commands.
2. Choose Import Raycast Scripts and pick the `scripts` folder.
3. Search for "Send Clipboard with LocalSend", type part of the device name and press `↵`.

With only one device on the network you can leave the name empty. If the name matches none or several, nothing is sent and the message lists the devices. A small window shows when it is waiting for the device and when it has finished. Keep the cloned folder, because the command runs from it.

## Limits

- Someone has to accept the transfer on the device within two minutes, unless LocalSend's Quick Save is on.
- After an unanswered request, some LocalSend versions stay busy until you close the cancelled message on the device.
- PIN-protected devices are not supported.
- Hidden files and symbolic links inside folders are skipped, and empty folders cannot be sent.
- Discovery scans your local /24 network on the LocalSend port (53317 by default). It does not use multicast.
- For text, the phone may keep the transfer open until you close the message. The list shows "Awaiting confirmation" until then.

## Development

`npm test` builds the extension and runs all tests. Transfers are tested against a receiver on `127.0.0.1` and a separate pasteboard, so your clipboard is never touched.

The log at `~/.config/localsend-tinycast/debug.log` records status codes and counts, never clipboard content or file names.

## License

MIT. The LocalSend icon belongs to the LocalSend project.
