# Gameroom presenter

Native Windows/Linux application that streams this computer's desktop or an application window and system
audio to [Gameroom server](https://github.com/slash-proc/gameroom-server).
It can also receive and relay a remote Sunshine stream.
The application is named Gameroom.

Presenter 0.3.x requires Gameroom server 0.3.x. Upgrade both together and pair
again: older token-based presenter credentials are replaced by certificates.

## Run

Release packages: [GitHub Releases](https://github.com/slash-proc/gameroom-presenter/releases).

| Platform | Standalone executable | Archive with notices |
| --- | --- | --- |
| Windows x64 | `Gameroom-vX.Y.Z-Windows-x64.exe` | `Gameroom-vX.Y.Z-Windows-x64.zip` |
| Linux x64 | `Gameroom-vX.Y.Z-Linux-x64` | `Gameroom-vX.Y.Z-Linux-x64.tar.gz` |

On Windows, run the downloaded executable. On Linux, grant execute permission
with `chmod +x Gameroom-vX.Y.Z-Linux-x64`, then run it. From the archives,
launch `Gameroom.exe` on Windows or `./gameroom` on Linux.

If Windows reports "An Application Control policy has blocked this file" (os
error 4551), the build is unsigned or Smart App Control does not yet trust it.
Use a signed release, or turn off Smart App Control in Windows Security under
App & browser control.

On Linux, launching Gameroom registers its icon and application-menu entry for
your user, including for Alt+Tab and the dock. Moving the executable updates
the entry on its next launch. The archive also includes
`./install-desktop-entry.sh` to register it without opening the window.

The executable includes its native capture helpers, encoders, and OpenSSL. Python, Rust, and Docker
are not required to run the application.

Linux requires glibc 2.36 or newer, X11/XWayland, OpenGL, and
`libxkbcommon-x11-0`.

## Connect and stream

1. On **Stream**, choose **Add server** in the **Server** list beneath the tabs.
   Enter the server
   URL and one-use token from `/gameroom` in Discord or your server owner,
   then select **Pair**.
   Pairing lifetime defaults to five years; use the number and time unit to
   choose a shorter lifetime. Saved server pairings appear in the list and
   reconnect automatically when selected or when Gameroom opens.
   For a self-signed server, set its trusted CA certificate path in
   **Settings → Relay → Advanced** before pairing.
   Use **Edit / re-pair** in the Server menu to update an existing entry with
   a fresh token. **Delete server** forgets its local credentials. If Connect
   discovers an expired or revoked pairing, Gameroom opens the re-pair fields
   automatically; an offline server does not require pairing again.
2. In **Capture**, **This computer** and **Desktop** are selected by default.
   Click **This computer** to choose a display or an already-running window.
   Wayland and supported Windows versions open their system picker directly.
   Other capture backends show a scrolling source menu. Gameroom keeps the
   selected source ready for **Start stream**. Desktop sharing
   may ask you to select a display when capture starts. Sunshine installation
   and pairing are unnecessary.
   To capture another machine, select **Remote Sunshine**, choose **Add host**
   in the **Host** list, enter its address, and click **Pair with Sunshine**.
   Enter the displayed random PIN in Sunshine's web interface. Pairing controls
   appear only for a new host or when fresh pairing is required. Saved pairings appear in the
   **Host** list for reuse. Click the **Application** dropdown to choose
   one of the host's configured Sunshine applications. These are launch
   entries supplied by Sunshine, which captures its configured display.
   Use **Remove pairing** in the **Host** list to forget a host and its local credentials.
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
settings. It restarts capture and keeps the viewing link. In **Capture → Video**,
use the **Preset** menu to select a saved video profile or **Add preset**.
**Save** lets you name and store the current resolution, frame rate, bitrate,
and codec. Applying a preset leaves your capture host and application unchanged.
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

The status at the top shows a red LED while the stream is live.
The attendee list opens on the right by default, with the viewer count shown
while streaming. Click the arrow to close or reopen it.
The list updates as viewers join and leave.
It shows Discord display names for Discord viewers and the nicknames entered
by direct-link viewers. Each open player connection counts as a viewer.

The list stays available when switching tabs and changing capture settings.
Stopping the stream or disconnecting clears it. If the server does not provide
viewer information, the count is shown as **—**, rather than zero.

## Discord

Pairing through Discord uses your Discord username, labeled **From Discord**.

The server must have `DISCORD_ENABLED=true`.

If the server enables enrollment for your Discord server, run `/gameroom`
there. The private response includes the server URL and a one-use enrollment
token. Enter them under **Add server** and select **Pair**. The invitation
expires after ten minutes. Pairing uses a server-issued certificate and a
private key retained on your computer. Pairings expire after at most five years.
An existing token-based pairing needs to be paired again to use certificates.

When the connected server enables Discord, choose the **Discord server** and
**Announcement Channel** beneath **Server** on **Stream**. These controls are
hidden for servers without Discord. The channel used for pairing is preselected
when eligible. Choose
**None** to disable automatic announcements. Your selection is saved for that
server. Switching Discord servers restores each one's last channel while the
app stays open. Your last server/channel choice is restored after restarting
when it is still available. Start and stop streams in Gameroom; Discord does not control capture.
When video becomes live, the bot posts a **Watch stream** button in the selected
channel. Channel access is checked again before posting.

You do not need to run `/gameroom` again during normal use. To replace a computer
or an expired pairing, use **Pair again** in its private response. This immediately
invalidates the previous pairing and disconnects that computer.
Links posted by Discord bypass the stream password. Anyone holding one can
watch until the stream ends.

## Saved data

Configuration, device credentials, the stream password, presets, and Sunshine pairing are stored in:

- Linux: `~/.config/gameroom`, or `$XDG_CONFIG_HOME/gameroom`.
- Windows: `%LOCALAPPDATA%\Gameroom`.

`GAMEROOM_DATA` overrides the location. Existing Screenroom data migrates
automatically. The one-use enrollment token is not saved by the
application. The viewing password is saved with the private client configuration,
so saved settings use the same password after restarting.

Connection and capture logs are under **Diagnostics**.
The bundled local helper and its libraries are unpacked into a versioned
`runtime/` subdirectory here. The desktop's saved screen-sharing permission,
when supported, stays in this directory too.

## Development

[Build, test, and release instructions](docs/DEVELOPMENT.md).
