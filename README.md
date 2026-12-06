# Gameroom presenter

Native Windows/Linux application that receives video and audio from Sunshine
and relays it to [Gameroom server](https://github.com/slash-proc/gameroom-server).
The application is named Gameroom.

## Run

Release packages: [GitHub Releases](https://github.com/slash-proc/gameroom-presenter/releases).

| Platform | Standalone executable | Archive with notices |
| --- | --- | --- |
| Windows x64 | `Gameroom-vX.Y.Z-Windows-x64.exe` | `Gameroom-vX.Y.Z-Windows-x64.zip` |
| Linux x64 | `Gameroom-vX.Y.Z-Linux-x64` | `Gameroom-vX.Y.Z-Linux-x64.tar.gz` |

On Windows, run the downloaded executable. On Linux, grant execute permission
with `chmod +x Gameroom-vX.Y.Z-Linux-x64`, then run it. From the archives,
launch `Gameroom.exe` on Windows or `./gameroom` on Linux.

The executable includes the capture helper and OpenSSL. Python, Rust, and Docker
are not required to run the application.

Linux requires glibc 2.36 or newer, X11/XWayland, OpenGL, and
`libxkbcommon-x11-0`.

## Connect and stream

1. In **Stream → Relay**, enter your **Server URL**, **Token**, and **Name**,
   then click **Connect**. Get a one-use token from `/stream` in Discord or
   from the server owner. To enroll again, disconnect and connect with a fresh
   token. For a self-signed server, set the path to its trusted CA certificate
   in **Settings → Relay → Advanced** before connecting.
2. In **Capture**, enter the Sunshine host address and click **Pair with Sunshine**. Enter the
   displayed PIN in Sunshine's web interface. Pairing is saved locally. Leave
   Application ID empty to select Desktop.
3. In **Capture**, choose resolution, frame rate, bitrate, and codec. Defaults are AV1,
   3840 × 2160, 120 fps, and 60 Mbps.
4. On **Stream**, click **Set password**, then enter and save a password or click
   **Generate** to set a secure, random 32-character password immediately. Use
   **Show** to view it or **Copy password** to copy it. Then click **Start stream**
   and **Copy link**. Viewers enter the password on the player page.
   **Stop stream** revokes the link.

In **Capture**, **Apply changes** appears after you edit the live capture
settings. It restarts capture and keeps the viewing link. Use **Manage presets**
to save the source and quality settings, then choose a preset on **Stream**.
Saving or generating a new stream password takes effect immediately.
Existing viewers reconnect and enter the new password.

## Discord

The server must have `DISCORD_ENABLED=true`.

If the server enables enrollment for your Discord server, run `/stream`
there. The private response includes the server URL and a one-use enrollment
token. Enter them in **Stream → Relay**, enroll, and connect. Your Discord
account is linked automatically, and stream setup continues. The invitation
expires after ten minutes. If connection takes more than five minutes, run
`/stream` again after connecting.

For a manually enrolled presenter, open **Settings**, click **Link Discord account** while connected, and run the displayed
`/linkrelay` command in Discord. The code expires after five minutes. Enable
**Allow my linked Discord account to start streams** to allow `/stream`.
Enable **Use current settings for /stream** to save the settings for Discord.
Saved settings or a preset allow immediate startup. Otherwise Discord presents
the settings form. Only the linked account can control the device.
Links posted by Discord bypass the stream password. Anyone holding one can
watch until the stream ends. Discord linking does not enroll a new relay.

## Saved data

Configuration, device credentials, the stream password, presets, and Sunshine pairing are stored in:

- Linux: `~/.config/gameroom`, or `$XDG_CONFIG_HOME/gameroom`.
- Windows: `%LOCALAPPDATA%\Gameroom`.

`GAMEROOM_DATA` overrides the location. Existing Screenroom data migrates
automatically. The one-use enrollment token is not saved by the
application. The viewing password is saved with the private client configuration,
so saved settings and Discord starts use the same password after restarting.

Connection and capture logs are under **Diagnostics**.

## Development

[Build, test, and release instructions](docs/DEVELOPMENT.md).
