# Firefox Extension

A Firefox-only WebExtension for sending downloads to local or remote AriaTUI instances.

- **Right-click** a link, image, video, or audio element and choose **Download with AriaTUI**. With more than one remote, pick which one from the submenu.
- The **toolbar button** opens the same dialog with a field to paste a link or magnet into.
- The dialog is bundled with the extension, so it opens instantly. The server lookups start the moment you click the menu, while the window is still opening.
- Press **Enter** to download. The window closes right away. If AriaTUI rejects the download, the dialog reopens with your edits and the reason. **Esc** cancels.

## The Dialog

**File name.** The best guess fills the field with its stem selected, so you can type over it. Guesses come from the server's `Content-Disposition`, redirects, filename query parameters (including S3-style `response-content-disposition`), the link address, and the link's text. A content type fills in a missing extension, so "Annual report" plus `application/pdf` becomes `Annual report.pdf`. The other candidates appear as one-click chips.

**Save to.** By default AriaTUI's folder rules pick the folder. The field shows which folder, and which rule matched, and updates as you rename the file. Type a folder or pick one from the list (the default folder, rule folders, and folders used recently) to override it for this download. **Use folder rules** undoes the override. The full destination path is always shown above the Download button.

**Batch.** Lower numbers download first, equal numbers download together, and a download with no batch number waits for every numbered batch. A remote's default batch prefills the field.

## Signing In

The extension talks to AriaTUI's JSON API with a bearer token. It tries, in order:

1. Its own pairing token. Use **Pair with PIN** in the dialog or settings, then approve the PIN in the terminal UI's Web UI tab or with `ariatui web pairing approve <PIN>`.
2. This browser's web UI session cookie. If you're signed into the remote's web UI in Firefox, the extension uses it automatically.

**Forget pairing** in settings revokes the extension's token on the server.

Remotes on `127.0.0.1`, `localhost`, and `[::1]` work out of the box. For any other host Firefox asks for permission once, when you add the remote or from the dialog.

## Settings

Open them from the gear in the dialog, the toolbar button's context menu, or `about:addons`.

- **Remotes:** name, address, and default batch, with a live connection status for each.
- **Skip the dialog:** queue straight from the menu with the detected name and the folder rules' choice. The dialog still opens if a remote needs attention.
- **Notify when queued:** a system notification naming the file and folder. Click it to open the web UI.

## Temporary Load

Use this only while iterating on the extension. Firefox removes temporary add-ons when the browser exits.

1. Open `about:debugging#/runtime/this-firefox`.
2. Click `Load Temporary Add-on`.
3. Select [manifest.json](/home/jayphen/oss/ariatui/extensions/firefox/manifest.json).

## Persistent Local Install

For Firefox Nightly or Developer Edition, the practical local-install flow is:

1. Open `about:config`.
2. Set `xpinstall.signatures.required` to `false`.
3. Package the extension:

```bash
./scripts/package_firefox_extension.sh
```

4. Open `about:addons`.
5. Click the gear menu.
6. Choose `Install Add-on From File...`.
7. Select the generated `.xpi` from `dist/`.

The build script prints the exact output path, usually:

```text
dist/download-via-ariatui-0.2.0.xpi
```

That install survives browser and system restarts.

## LibreWolf

The same `.xpi` is what you want for LibreWolf too. I have not verified a current official unsigned-extension installation path for LibreWolf, so treat this as best-effort:

1. Build the `.xpi` with the same packaging script.
2. If your LibreWolf build allows local unsigned XPI installs, use `Install Add-on From File...`.
3. If it rejects unsigned add-ons, you will need a LibreWolf-specific policy or signing workaround outside this repo.

## Updating After Local Install

Unsigned local installs do not get automatic store updates.

When you change the extension:

1. Rebuild the `.xpi`.
2. Reinstall it from `about:addons`.

## Notes

- Remotes, tokens, and preferences are stored only in extension storage.
- The UI uses the web UI's vendored Preact/htm (`vendor/`) and its design tokens (`ui/ui.css`), so both look the same.
- Plain `http://` remotes work, but session tokens cross the network unencrypted. Use them only on trusted networks or behind TLS.
