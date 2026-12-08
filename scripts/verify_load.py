import argparse
import asyncio
import hashlib
import json
from pathlib import Path
import struct
import tempfile


PLAYER_COUNT = 8
INPUTS_PER_PLAYER = 600
TICK_HZ = 60
SERVER_TICKS = 900
PROTOCOL_VERSION = 1
DEFAULT_MAP = Path(__file__).resolve().parent.parent / "assets/maps/relay-9.toml"


async def receive(reader, expected_type):
    size, = struct.unpack(">I", await reader.readexactly(4))
    message = json.loads(await reader.readexactly(size))
    if message["version"] != PROTOCOL_VERSION or message["type"] != expected_type:
        raise RuntimeError(f"expected a v1 {expected_type} frame, received {message['type']}")
    return message


async def send(writer, message_type, **fields):
    payload = json.dumps({"version": PROTOCOL_VERSION, "type": message_type, **fields}).encode()
    writer.write(struct.pack(">I", len(payload)) + payload)
    await writer.drain()


async def send_inputs(writer, motion):
    sample = {
        "forward": 0.2, "strafe": 0.0, "yaw": motion["yaw"], "pitch": motion["pitch"],
        "jump": False, "crouch": False, "walk": False, "fire": False,
        "reload": False, "select": None,
    }
    for sequence in range(1, INPUTS_PER_PLAYER + 1):
        await send(writer, "input", sequence=sequence, input=sample)
        if sequence < INPUTS_PER_PLAYER:
            await asyncio.sleep(1 / TICK_HZ)


async def wait_for_ack(reader):
    while (await receive(reader, "snapshot"))["ack_sequence"] < INPUTS_PER_PLAYER:
        pass


async def run_player(port, fingerprint):
    reader, writer = await asyncio.open_connection("127.0.0.1", port)
    try:
        await send(writer, "hello", role="player", map_fingerprint=fingerprint)
        session = await receive(reader, "welcome")
        first_snapshot = await receive(reader, "snapshot")
        motion = first_snapshot["observation"]["local"]["motion"]
        async with asyncio.TaskGroup() as tasks:
            tasks.create_task(send_inputs(writer, motion))
            tasks.create_task(wait_for_ack(reader))
        return session["player_id"]
    finally:
        writer.close()
        await writer.wait_closed()


async def verify(server_path, arena):
    fingerprint = hashlib.sha256(arena.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(prefix="ruststrike-load-") as directory:
        metrics_path = Path(directory) / "metrics.jsonl"
        server = await asyncio.create_subprocess_exec(
            server_path, "--listen", "127.0.0.1:0", "--map", arena,
            "--ticks", str(SERVER_TICKS), "--metrics", metrics_path,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.STDOUT,
        )
        try:
            async with asyncio.timeout(25):
                startup = (await server.stdout.readline()).decode().strip()
                prefix = "Listening on 127.0.0.1:"
                if not startup.startswith(prefix):
                    raise RuntimeError(f"server did not start on loopback: {startup!r}")
                port = int(startup.removeprefix(prefix).split()[0])
                async with asyncio.TaskGroup() as tasks:
                    players = [tasks.create_task(run_player(port, fingerprint)) for _ in range(PLAYER_COUNT)]
                if len({player.result() for player in players}) != PLAYER_COUNT:
                    raise RuntimeError("server assigned duplicate player IDs")
                output, _ = await server.communicate()
                if server.returncode != 0:
                    message = output.decode(errors="replace").strip()
                    raise RuntimeError(f"server exited with status {server.returncode}: {message}")
        finally:
            if server.returncode is None:
                server.kill()
                await server.wait()

        final = json.loads(metrics_path.read_text(encoding="utf-8").splitlines()[-1])
        expected = {
            "final_sample": True,
            "ticks": SERVER_TICKS,
            "players_joined": PLAYER_COUNT,
            "inputs_accepted": PLAYER_COUNT * INPUTS_PER_PLAYER,
        }
        for field, value in expected.items():
            if final[field] != value:
                raise RuntimeError(f"expected {field}={value}, received {final[field]}")
        print(json.dumps(final, indent=2))


def main():
    parser = argparse.ArgumentParser(description="Verify eight RustStrike clients on loopback")
    parser.add_argument("server", type=Path, help="Path to the built dedicated server")
    parser.add_argument("--map", type=Path, default=DEFAULT_MAP)
    args = parser.parse_args()
    asyncio.run(verify(args.server.resolve(), args.map.resolve()))


if __name__ == "__main__":
    main()
