# Gameroom presenter

Native Windows/Linux application that streams this computer's desktop or an application window and system
audio to [Gameroom server](https://github.com/slash-proc/gameroom-server).
It can also receive and relay a remote Sunshine stream.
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

The executable includes its native capture helpers, encoders, and OpenSSL. Python, Rust, and Docker
are not required to run the application.

Linux requires glibc 2.36 or newer, X11/XWayland, OpenGL, and
`libxkbcommon-x11-0`.

## Connect and stream

1. In **Stream → Relay**, enter your **Server URL**, **Token**, and **Name**,
   then click **Connect**. Get a one-use token from `/stream` in Discord or
   from the server owner. To enroll again, disconnect and connect with a fresh
   token. For a self-signed server, set the path to its trusted CA certificate
   in **Settings → Relay → Advanced** before connecting.
2. In **Capture**, **This computer** and **Desktop** are selected by default.
   Click **This computer** to choose a display or an already-running window.
   Wayland and supported Windows versions open their system picker directly.
   Other capture backends show a scrolling source menu. Gameroom keeps the
   selected source ready for **Start stream**. Desktop sharing
   may ask you to select a display when capture starts. Sunshine installation
   and pairing are unnecessary.
   To capture another machine, select **Remote Sunshine**, enter its address,
   and click **Pair with Sunshine**. Enter the PIN in Sunshine's web interface.
   Pairing is saved locally. Click the **Application** dropdown to choose
   one of the host's configured Sunshine applications. These are launch
   entries supplied by Sunshine, which captures its configured display.
3. In **Capture**, choose resolution, frame rate, bitrate, and codec. New profiles
   use the display mode on the computer running Gameroom when available, with
   1920 × 1080 at 60 fps as the fallback. Use **Match display** to apply the
   current display mode to an existing profile. Defaults for codec and bitrate
   are H.264 and 60 Mbps. Local capture selects an available hardware encoder,
   with software encoding available for H.264. The selected codec is honored;
   if it cannot be encoded, capture reports an error in **Diagnostics** instead
   of switching codecs. **Stream** shows the codec actually used.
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

Local capture shares one display or window in SDR with stereo system audio,
including when sharing an application. Local playback stays enabled. Keep the
selected window restored; if it closes, choose it again after reopening it.
Window capture requires Windows 10 version 1903 or later, X11 with XComposite,
or a Wayland portal that supports window sharing. Sources selected through
the system picker must be selected before each new stream; click **This computer**
to change the selection. Windows may ask you to select again when restarting
capture after quality changes. Selection
opens a local sharing session, indicated by the desktop, but sends no media
to the server until **Start stream**. Choosing Desktop or Remote Sunshine
releases an unused window selection.
Existing profiles keep their Sunshine source settings;
choose **This computer** to switch them to local capture.

## Attendees

The viewer count appears at the right edge of the window while streaming.
Click the arrow (**View attendee list**) to slide open the attendee list on the
right; click it again to close it. The list updates as viewers join and leave.
It shows Discord display names for Discord viewers and the nicknames entered
by direct-link viewers. Each open player connection counts as a viewer.

The list stays available when switching tabs and changing capture settings.
Stopping the stream or disconnecting clears it. If the server does not provide
viewer information, the count is shown as **—**, rather than zero.

## Discord

When **Connect** verifies a Discord enrollment token, **Name** fills in with
your Discord username and becomes read-only, labeled **From Discord**. The
server manages this name. Direct/admin enrollments keep their local Name field.

The server must have `DISCORD_ENABLED=true`.

If the server enables enrollment for your Discord server, run `/stream`
there. The private response includes the server URL and a one-use enrollment
token. Enter them in **Stream → Relay** and select **Connect** to link your
Discord account. Select **Start stream** in Gameroom. Once video is live, the
bot clears the private setup instructions and posts a **Watch stream** link in
the originating channel. The invitation expires after ten minutes.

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
The bundled local helper and its libraries are unpacked into a versioned
`runtime/` subdirectory here. The desktop's saved screen-sharing permission,
when supported, stays in this directory too.

## Development

[Build, test, and release instructions](docs/DEVELOPMENT.md).
