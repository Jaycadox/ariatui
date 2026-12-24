# Firefox Extension

A Firefox-only WebExtension for sending downloads and torrents to local or remote AriaTUI instances, and for watching them.

- **Right-click** a link, image, video, or audio element and choose **Download with AriaTUI**. With more than one remote, pick which one from the submenu.
- The **toolbar button** shows everything the remote is downloading, live, with buttons to pause, start, and remove. Click a torrent to choose its files, or hover over a time left to see when it will be done. Behind a Starlink dish, a **Starlink** tab shows the connection, sky, devices, and events. Paste a link or magnet at the top to add it.
- The dialog is bundled with the extension, so it opens instantly. The server lookups start the moment you click the menu, while the window is still opening.
- Press **Enter** to download. The window closes right away. If AriaTUI rejects the download, the dialog reopens with your edits and the reason. **Esc** cancels.

## The Dialog

**File name.** The best guess fills the field with its stem selected, so you can type over it. Guesses come from the server's `Content-Disposition`, redirects, filename query parameters (including S3-style `response-content-disposition`), the link address, and the link's text. A content type fills in a missing extension, so "Annual report" plus `application/pdf` becomes `Annual report.pdf`. The other candidates appear as one-click chips.

**Save to.** By default AriaTUI's folder rules pick the folder. The field shows which folder, and which rule matched, and updates as you rename the file. Type a folder or pick one from the list (the default folder, rule folders, and folders used recently) to override it for this download. **Use folder rules** undoes the override. The full destination path is always shown above the Download button.

**Batch.** Lower numbers download first, equal numbers download together, and a download with no batch number waits for every numbered batch. A remote's default batch prefills the field.

**Torrents.** When the remote uses qBittorrent, magnets and `.torrent` links go there. The dialog then offers its categories and tags instead of a folder and batch, and lists the torrent's files so you can leave some out. If a site only gives torrents to people who are signed in, **Use my login** fetches the file with this browser's cookies, after Firefox asks you to allow that site.

## Access

There is no sign-in. AriaTUI decides who gets in by where a request comes from:

- **This machine.** A remote on `127.0.0.1`, `localhost`, or `[::1]` always works.
- **Your tailnet.** Devices on your Tailscale network get in when **Devices on your tailnet** is on in the web UI's **Access** page. Use the tailnet address shown there as the remote's address.
- **Trusted networks.** Add a network range such as `192.168.1.0/24` under **Access → Trusted networks** to let its devices in.

If a remote shows **Not allowed**, the server's reason appears in the dialog and in settings. Connect over Tailscale, or add this device's network as a trusted network, then press **Retry**.

The extension only needs Firefox's permission to talk to a remote's host. Hosts other than this machine ask for it once, when you add the remote or from the dialog.

## Settings

Open them from the gear in the dialog, the toolbar button's context menu, or `about:addons`.

- **Remotes:** name, address, and default batch, with a live connection status for each.
- **Schedule** on a remote copies its speed schedule from or to another of your machines, or keeps the two in sync.
- **Skip the dialog:** queue straight from the menu with the detected name and the folder rules' choice. The dialog still opens if a remote needs attention or rejects the link.
- **Notify when queued:** a system notification naming the file and folder. Click it to open the web UI.

## Temporary Load

For iterating on the extension. Firefox removes temporary add-ons when it exits.

1. Open `about:debugging#/runtime/this-firefox`.
2. Click **Load Temporary Add-on** and select `extensions/firefox/manifest.json`.

## Persistent Local Install

On Firefox Nightly or Developer Edition:

1. In `about:config`, set `xpinstall.signatures.required` to `false`.
2. Package the extension with `./scripts/package_firefox_extension.sh`. It prints the output path, usually `dist/download-via-ariatui-0.6.0.xpi`.
3. In `about:addons`, open the gear menu, choose **Install Add-on From File…**, and pick the `.xpi`.

The install survives restarts. Unsigned installs don't update themselves: rebuild and reinstall after changes.

LibreWolf takes the same `.xpi` if its build allows unsigned add-ons; otherwise it needs a policy or signing workaround outside this repo.

## Notes

- Remotes and preferences live only in extension storage.
- The UI reuses the web UI's vendored Preact/htm (`vendor/`) and design tokens (`ui/ui.css`).
- The manifest sets its own content security policy because Firefox's Manifest V3 default upgrades `http://` requests to `https://`, which breaks every plain `http://` remote except this machine.
- VPN or proxy extensions can block remotes. If a tailnet remote is **Unreachable** only inside Firefox, exclude its address in that extension.
- Plain `http://` remotes work but aren't encrypted. Tailscale encrypts the traffic for you; elsewhere prefer TLS.
