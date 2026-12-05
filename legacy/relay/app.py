import argparse
import asyncio
import contextlib
import json
import logging
import os
from pathlib import Path
import secrets
import signal
import ssl
import subprocess
import sys

from websockets.asyncio.client import connect, unix_connect

from .gamestream import Sunshine, GameStreamError
from .media import demo_packets, native_packets, source_info, MAX_PACKET

LOG = logging.getLogger("gamestream.relay")
ROOT = Path(__file__).resolve().parents[1]


async def publish(uri, token, ca_file, info, packets, unix_socket=None, request_keyframe=None):
    if not uri.startswith("wss://"):
        raise ValueError("The relay requires a wss:// server URL")
    tls = ssl.create_default_context(cafile=str(ca_file))
    options = dict(ssl=tls, additional_headers={"Authorization": f"Bearer {token}"},
                   compression=None, max_size=MAX_PACKET, proxy=None)
    client = unix_connect(str(unix_socket), uri=uri, **options) if unix_socket else connect(uri, **options)
    async with client as socket:
        await socket.send(info)
        async def send_media():
            async for record in packets:
                await socket.send(record)

        async def receive_control():
            async for message in socket:
                if not isinstance(message, str):
                    raise ValueError("Invalid server control message")
                command = json.loads(message)
                if command.get("type") != "request_idr":
                    raise ValueError("Unknown server control message")
                if request_keyframe:
                    request_keyframe()

        tasks = [asyncio.create_task(send_media()), asyncio.create_task(receive_control())]
        try:
            done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
            for task in done:
                task.result()
        finally:
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)


async def stream(args, sunshine):
    executable = Path(args.client).resolve()
    parameters = subprocess.check_output([str(executable), "--launch-params"], text=True).strip()
    apps = await asyncio.to_thread(sunshine.apps)
    if args.app_id is not None:
        app_id = args.app_id
    else:
        desktop = next((app for app in apps if app["title"].lower() == "desktop"), None)
        if desktop is None:
            raise GameStreamError("Sunshine has no Desktop application; set SUNSHINE_APP_ID")
        app_id = desktop["id"]
    launch = await asyncio.to_thread(sunshine.launch, app_id, args.width, args.height, args.fps, parameters, args.codec)
    environment = {**os.environ, "GS_RIKEY": launch["key"], "GS_RIIV": launch["iv"]}
    process = await asyncio.create_subprocess_exec(
        str(executable), args.host, launch["version"], launch["rtsp"], str(args.width), str(args.height),
        str(args.fps), str(args.bitrate), str(launch["codec_mask"]), args.codec,
        stdout=asyncio.subprocess.PIPE, env=environment,
    )
    try:
        await publish(args.server, args.token, args.ca, source_info(f"Sunshine · {args.host}", args.width, args.height, args.fps, args.codec, args.bitrate),
                      native_packets(process), request_keyframe=lambda: process.send_signal(signal.SIGUSR1) if process.returncode is None else None)
    finally:
        if process.returncode is None:
            process.terminate()
            try:
                await asyncio.wait_for(process.wait(), 10)
            except asyncio.TimeoutError:
                process.kill()
                await process.wait()


async def pair(args, sunshine):
    pin = args.pin or f"{secrets.randbelow(10000):04d}"
    username, password = os.environ.get("SUNSHINE_USERNAME"), os.environ.get("SUNSHINE_PASSWORD")
    if username and password:
        task = asyncio.create_task(asyncio.to_thread(sunshine.pair, pin))
        try:
            # Sunshine's getservercert request waits for the PIN submission.
            for attempt in range(10):
                await asyncio.sleep(0.5)
                if task.done():
                    break
                try:
                    await asyncio.to_thread(sunshine.submit_pin, pin, username, password)
                    break
                except (GameStreamError, OSError):
                    if attempt == 9:
                        raise
            await task
        except BaseException:
            task.cancel()
            raise
    else:
        LOG.info("Pairing PIN: %s — enter it in Sunshine's PIN page", pin)
        await asyncio.to_thread(sunshine.pair, pin)
    LOG.info("Paired with Sunshine; identity saved in %s", args.pairing)


def parser():
    p = argparse.ArgumentParser(description="Read-only Sunshine → WSS relay")
    p.add_argument("command", choices=["stream", "pair", "apps", "demo"], nargs="?", default="stream")
    p.add_argument("--host", default=os.environ.get("SUNSHINE_HOST", "host.docker.internal"))
    p.add_argument("--http-port", type=int, default=int(os.environ.get("SUNSHINE_HTTP_PORT", "47989")))
    p.add_argument("--server", default=os.environ.get("STREAM_SERVER", "wss://localhost:18443/ingest"))
    p.add_argument("--token", default=os.environ.get("RELAY_TOKEN", "local-example-relay"))
    p.add_argument("--ca", default=os.environ.get("STREAM_CA", "data/tls/localhost.crt"))
    p.add_argument("--pairing", default=os.environ.get("PAIRING_DIRECTORY", "data/pairing"))
    p.add_argument("--pin")
    p.add_argument("--width", type=int, default=int(os.environ.get("STREAM_WIDTH", "1280")))
    p.add_argument("--height", type=int, default=int(os.environ.get("STREAM_HEIGHT", "720")))
    p.add_argument("--fps", type=int, default=int(os.environ.get("STREAM_FPS", "30")))
    p.add_argument("--bitrate", type=int, default=int(os.environ.get("STREAM_BITRATE", "60000")))
    p.add_argument("--codec", choices=["h264", "hevc", "av1"], default=os.environ.get("STREAM_CODEC", "hevc"),
                   help="Sunshine video codec (default: hevc); the generated demo uses H.264")
    p.add_argument("--app-id", type=int, default=os.environ.get("SUNSHINE_APP_ID") or None)
    p.add_argument("--client", default=os.environ.get("GAMESTREAM_CLIENT", str(ROOT / "build/native/gamestream-client")))
    p.add_argument("--auto-pair", action="store_true", default=os.environ.get("AUTO_PAIR", "0") == "1")
    return p


async def main():
    # Let Compose stop the native GameStream session cleanly before reconnecting.
    task = asyncio.current_task()
    asyncio.get_running_loop().add_signal_handler(signal.SIGTERM, task.cancel)
    args = parser().parse_args()
    if not (1 <= args.width <= 8192 and 1 <= args.height <= 8192 and 1 <= args.fps <= 240 and args.bitrate > 0):
        raise GameStreamError("Invalid stream resolution, frame rate or bitrate")
    if args.command == "demo":
        LOG.info("Publishing GENERATED TEST PATTERN (not Sunshine)")
        await publish(args.server, args.token, args.ca, source_info("Generated test pattern", args.width, args.height, args.fps), demo_packets(args.width, args.height, args.fps))
        return
    sunshine = Sunshine(args.host, args.pairing, args.http_port)
    if args.command == "pair":
        await pair(args, sunshine)
    elif args.command == "apps":
        print(json.dumps(await asyncio.to_thread(sunshine.apps), indent=2))
    else:
        if args.auto_pair and not sunshine.pin_path.exists():
            await pair(args, sunshine)
        await stream(args, sunshine)


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(message)s")
    try:
        asyncio.run(main())
    except (KeyboardInterrupt, asyncio.CancelledError):
        pass
    except Exception as error:
        LOG.error("%s", error)
        sys.exit(1)
