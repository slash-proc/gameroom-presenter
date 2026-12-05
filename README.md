# Gameroom presenter

Native Windows/Linux application that receives video and audio from Sunshine
and relays it to [Gameroom server](https://github.com/slash-proc/gameroom-server).
The application is named Gameroom.

## Run

Release packages: [GitHub Releases](https://github.com/slash-proc/gameroom-presenter/releases).

| Platform | Archive | Start |
| --- | --- | --- |
| Windows x64 | `Gameroom-vX.Y.Z-Windows-x64.zip` | `Gameroom.exe` |
| Linux x64 | `Gameroom-vX.Y.Z-Linux-x64.tar.gz` | `./gameroom` |

Extract the entire archive and keep its files together. Python, Rust, and Docker
are not required to run the application.

Linux requires glibc 2.36 or newer, X11/XWayland, OpenGL, and
`libxkbcommon-x11-0`. The launcher loads the bundled OpenSSL libraries.

## Connect and stream

1. In **Relay connection → Set up this device**, enter the server's HTTPS URL,
   device name, and relay enrollment password (or setup token) from the server
   owner. Enroll the device, then connect. A self-signed
   server also requires its trusted CA certificate in PEM format.
2. Enter the Sunshine host address and click **Pair with Sunshine**. Enter the
   displayed PIN in Sunshine's web interface. Pairing is saved locally. Leave
   Application ID empty to select Desktop.
3. Choose resolution, frame rate, bitrate, and codec. Defaults are AV1,
   3840 × 2160, 120 fps, and 60 Mbps.
4. Set **Stream password**, then click **Start stream** and **Copy link**.
   Viewers enter this password on the player page. **Stop** revokes the viewing link.

**Apply changes** restarts capture with the selected settings and keeps the
viewing link. Presets store the source and quality settings. **Save settings for
the next stream** allows Discord to start the stream with those settings.
Changing **Stream password** takes effect when the field loses focus or when
you apply changes. Existing viewers reconnect and enter the new password.

## Discord

The server must have `DISCORD_ENABLED=true`.

While connected, click **Link Discord account** and run the displayed
`/linkrelay` command in Discord. The code expires after five minutes. Enable
**Allow my linked Discord account to start streams** to allow `/stream`.
Saved settings or a preset allow immediate startup; otherwise Discord presents
the settings form. Only the linked account can control the device.
Links posted by Discord bypass the stream password. Anyone holding one can
watch until the stream ends. Discord linking does not enroll a new relay.

## Saved data

Configuration, device credentials, the stream password, presets, and Sunshine pairing are stored in:

- Linux: `~/.config/gameroom`, or `$XDG_CONFIG_HOME/gameroom`.
- Windows: `%LOCALAPPDATA%\Gameroom`.

`GAMEROOM_DATA` overrides the location. Existing Screenroom data migrates
automatically. The relay enrollment password/setup token is not saved by the
application. The viewing password is saved with the private client configuration,
so saved settings and Discord starts use the same password after restarting.

Connection and capture logs are under **Activity & diagnostics**.

## Development

[Build, test, and release instructions](docs/DEVELOPMENT.md).
