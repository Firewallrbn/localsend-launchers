# LocalSend for Raycast, Tinycast and Switchblade

Send your Mac clipboard to any phone or computer running [LocalSend](https://localsend.org), without leaving your launcher. Copy something, pick the device, press `↵`. It works with iPhone, Android, Windows, Linux and other Macs, over your own network.

- Text, images, files and whole folders (subfolders included).
- Finds devices on your local network.
- Sends to one device or, in Raycast and Switchblade, to all of them with `⌘⇧↵`.
- Transfers are encrypted, and the device certificate must match the one found during discovery.
- The clipboard is only sent if it has not changed since the list was shown.

This is an unofficial project, not affiliated with LocalSend, Raycast, Tinycast or Switchblade.

| App | Available as |
| --- | --- |
| Raycast for macOS | Extension, with a device list |
| Tinycast | Script command, where you type the device name |
| Switchblade for macOS | Plugin written in Blood, with a device list |

The receiving device needs LocalSend open, with encryption enabled.

## Get the code

```sh
git clone https://github.com/Firewallrbn/localsend-raycast-tinycast.git
cd localsend-raycast-tinycast
```

The setup below downloads a small helper app (Apple Silicon and Intel) from this repository's [releases](https://github.com/Firewallrbn/localsend-raycast-tinycast/releases) and checks that the file arrived intact. You can also [build it yourself](#build-the-helper-yourself).

## Raycast

![Send Clipboard in Raycast, listing a Windows laptop, an iPhone and a Samsung phone](docs/raycast.png)

You need [Node.js](https://nodejs.org).

```sh
npm ci
npm run dev
```

Once "Send Clipboard" appears in Raycast, stop the command with `⌃C`. The extension stays installed.

Open "Send Clipboard", pick a device and press `↵`. The line above the list shows what is about to be sent.

## Tinycast

![Send Clipboard with LocalSend in Tinycast, with the device name typed next to the command](docs/tinycast.png)

**There is no Tinycast extension for now.** Tinycast 0.23.0 removed support for Raycast extensions, and its own native extensions are not open to other developers yet. Until then, a script command does the same job without the device list.

```sh
./get-helper.sh
```

1. In Settings → Commands, turn on custom commands.
2. Choose Import Raycast Scripts and pick the `scripts` folder.
3. Search for "Send Clipboard with LocalSend", type part of the device name and press `↵`.

A small window shows when it is waiting for the device and when it has finished. With only one device on the network you can leave the name empty. If the name matches none or several, nothing is sent and the message lists the devices.

Keep the cloned folder, because the command runs from it. To update, run `git pull && ./get-helper.sh`.

Still on Tinycast 0.22.0? That version can load the Raycast extension: run `npm ci && npm run build`, then use Settings → Extensions → Install → Add from folder and choose `dist`.

## Switchblade

![Send Clipboard in Switchblade, with a device in the list](docs/switchblade.png)

```sh
./switchblade/setup.sh
```

Allow access to your local network when macOS asks. Then search for "Send Clipboard", pick a device and press `↵`. Use `⌘⇧↵` to send to all of them and `⌘R` to refresh.

Switchblade plugins run in a sandbox that cannot read copied files or images, scan the network or accept LocalSend's certificates. The plugin asks the helper to do it, through a port that only your Mac can reach (`127.0.0.1:53427`). macOS starts the helper when the plugin needs it, so nothing stays running. Web pages cannot use that port, but other programs on your Mac can.

You can delete the cloned folder afterwards. To update, run `git pull && ./switchblade/setup.sh`. To remove it, run `./switchblade/setup.sh --uninstall`.

## Limits

- Someone has to accept the transfer on the device within two minutes, unless LocalSend's Quick Save is on.
- After an unanswered request, some LocalSend versions stay busy until you close the cancelled message on the device.
- PIN-protected devices are not supported.
- Hidden files and symbolic links inside folders are skipped, and empty folders cannot be sent.
- Discovery scans your local /24 network on the LocalSend port (53317 by default). It does not use multicast.
- For text, the phone may keep the transfer open until you close the message. The list shows "Awaiting confirmation" until then.

## Build the helper yourself

GitHub Actions builds every release from the public source, after running the tests on both kinds of Mac. The helper is not notarized by Apple. To confirm a download came from this repository, use the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify assets/localsend-helper --repo Firewallrbn/localsend-raycast-tinycast
```

`plugin.wasm`, the Switchblade plugin, is built and attested the same way.

To skip the download, install [Rust](https://rustup.rs) and Node.js, then run `npm run build-helper` before the setup steps. They keep a helper that is already there.

To build the Switchblade plugin, run `brew install llvm lld` and `npm run build-plugin`. The setup script uses that build instead of downloading one.

## Development

`npm test` needs Rust and Node.js. It builds the extension and runs all tests. Transfers are tested against a receiver on `127.0.0.1` and a separate pasteboard, so your clipboard is never touched.

The log at `~/.config/localsend-tinycast/debug.log` records status codes and counts, never clipboard content or file names.

## License

MIT. The LocalSend icon belongs to the LocalSend project.
