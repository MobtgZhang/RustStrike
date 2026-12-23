import argparse
import asyncio
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import time
from collections import Counter, deque


INPUTS_PER_PLAYER = 600
TICK_HZ = 60
PROTOCOL_VERSION = 2
DEFAULT_MAP = Path(__file__).resolve().parent.parent / "assets/maps/relay-9.toml"


async def receive(reader, expected_type):
    size, = struct.unpack(">I", await reader.readexactly(4))
    message = json.loads(await reader.readexactly(size))
    if message["version"] != PROTOCOL_VERSION or message["type"] != expected_type:
        raise RuntimeError(f"expected a v{PROTOCOL_VERSION} {expected_type} frame, received {message['type']}")
    return message


async def send(writer, message_type, **fields):
    payload = json.dumps({"version": PROTOCOL_VERSION, "type": message_type, **fields}).encode()
    writer.write(struct.pack(">I", len(payload)) + payload)
    await writer.drain()


async def send_inputs(writer, motion, inputs, sent):
    sample = {
        "forward": 0.2, "strafe": 0.0, "yaw": motion["yaw"], "pitch": motion["pitch"],
        "jump": False, "crouch": False, "walk": False, "fire": False,
        "reload": False, "select": None,
    }
    loop = asyncio.get_running_loop()
    deadline = loop.time()
    for sequence in range(1, inputs + 1):
        sent[sequence] = loop.time()
        await send(writer, "input", sequence=sequence, input=sample)
        if sequence < inputs:
            deadline += 1 / TICK_HZ
            await asyncio.sleep(max(0, deadline - loop.time()))


async def wait_for_ack(reader, inputs, sent):
    previous = 0
    histogram = Counter()
    while previous < inputs:
        sequence = (await receive(reader, "snapshot"))["ack_sequence"]
        if sequence > previous:
            elapsed = asyncio.get_running_loop().time() - sent[sequence]
            histogram[round(elapsed * 1000)] += 1
            for completed in range(previous + 1, sequence + 1):
                sent.pop(completed, None)
            previous = sequence
    return histogram


async def run_player(host, port, fingerprint, inputs, ready, start):
    reader, writer = await asyncio.open_connection(host, port)
    try:
        await send(writer, "hello", role="player", map_fingerprint=fingerprint)
        session = await receive(reader, "welcome")
        first_snapshot = await receive(reader, "snapshot")
        motion = first_snapshot["observation"]["local"]["motion"]
        await ready.put(session["player_id"])
        await start.wait()
        sent = {}
        async with asyncio.TaskGroup() as tasks:
            tasks.create_task(send_inputs(writer, motion, inputs, sent))
            ack = tasks.create_task(wait_for_ack(reader, inputs, sent))
        return ack.result()
    finally:
        writer.close()
        await writer.wait_closed()


async def probe(host, port, request, response, **fields):
    reader, writer = await asyncio.open_connection(host, port)
    try:
        await send(writer, request, **fields)
        return await receive(reader, response)
    finally:
        writer.close()
        await writer.wait_closed()


async def collect_log(stream):
    tail = deque(maxlen=12)
    while line := await stream.readline():
        tail.append(line.decode(errors="replace").strip())
    return "\n".join(tail)


async def sample_rss(pid, samples):
    status = Path(f"/proc/{pid}/status")
    while status.is_file():
        try:
            for line in status.read_text(encoding="utf-8").splitlines():
                if line.startswith("VmRSS:"):
                    samples.append(int(line.split()[1]))
                    break
        except (FileNotFoundError, ProcessLookupError):
            return
        await asyncio.sleep(5)


def percentile(histogram, fraction):
    threshold = sum(histogram.values()) * fraction
    total = 0
    for milliseconds, count in sorted(histogram.items()):
        total += count
        if total >= threshold:
            return milliseconds
    raise RuntimeError("no acknowledgements measured")


async def verify(server_path, arena, host, inputs, relay_control):
    fingerprint = hashlib.sha256(arena.read_bytes()).hexdigest()
    ticks = inputs + 300
    with tempfile.TemporaryDirectory(prefix="ruststrike-load-") as directory:
        metrics_path = Path(directory) / "metrics.jsonl"
        rule_args = ["--relay-control"] if relay_control else []
        server = await asyncio.create_subprocess_exec(
            server_path, "--listen", f"{host}:0", "--map", arena,
            "--ticks", str(ticks), "--metrics", metrics_path, *rule_args,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.STDOUT,
        )
        log_reader = None
        rss = []
        rss_sampler = asyncio.create_task(sample_rss(server.pid, rss))
        try:
            async with asyncio.timeout(ticks / TICK_HZ + 15):
                startup = (await server.stdout.readline()).decode().strip()
                prefix = f"Listening on {host}:"
                if not startup.startswith(prefix):
                    raise RuntimeError(f"server did not start on {host}: {startup!r}")
                log_reader = asyncio.create_task(collect_log(server.stdout))
                port = int(startup.removeprefix(prefix).split()[0])
                capabilities = await probe(host, port, "discover", "capabilities")
                if capabilities["map_fingerprint"] != fingerprint:
                    raise RuntimeError("discovery returned the wrong map fingerprint")
                if capabilities["rules"].get("relay_control", False) != relay_control:
                    raise RuntimeError("discovery returned the wrong match rules")
                capacity = capabilities["max_players"]
                ready = asyncio.Queue(maxsize=capacity)
                start = asyncio.Event()
                async with asyncio.TaskGroup() as tasks:
                    players = [tasks.create_task(run_player(host, port, fingerprint, inputs, ready, start)) for _ in range(capacity)]
                    if len({await ready.get() for _ in range(capacity)}) != capacity:
                        raise RuntimeError("server assigned duplicate player IDs")
                    rejected = await probe(host, port, "hello", "rejected", role="player", map_fingerprint=fingerprint)
                    if rejected["reason"] != "server_full":
                        raise RuntimeError(f"wrong capacity rejection: {rejected['reason']}")
                    started = time.monotonic()
                    start.set()
                duration = time.monotonic() - started
                output = await log_reader
                await server.wait()
                if server.returncode != 0:
                    raise RuntimeError(f"server exited with status {server.returncode}: {output}")
        finally:
            if server.returncode is None:
                server.kill()
                await server.wait()
            if log_reader is not None and not log_reader.done():
                log_reader.cancel()
                await asyncio.gather(log_reader, return_exceptions=True)
            rss_sampler.cancel()
            await asyncio.gather(rss_sampler, return_exceptions=True)

        final = json.loads(metrics_path.read_text(encoding="utf-8").splitlines()[-1])
        expected = {
            "final_sample": True,
            "ticks": ticks,
            "players_joined": capacity,
            "connections_rejected": 1,
            "inputs_accepted": capacity * inputs,
            "protocol_errors": 0,
            "event_backlog_disconnects": 0,
        }
        for field, value in expected.items():
            if final[field] != value:
                raise RuntimeError(f"expected {field}={value}, received {final[field]}")
        histogram = Counter()
        for player in players:
            histogram.update(player.result())
        print(json.dumps({
            "arena": arena.name,
            "relay_control": relay_control,
            "tested_player_capacity": capacity,
            "connection_limit": capabilities["max_connections"],
            "input_phase_seconds": round(duration, 2),
            "observed_input_acks": sum(histogram.values()),
            "ack_ms_p50": percentile(histogram, 0.50),
            "ack_ms_p95": percentile(histogram, 0.95),
            "ack_ms_p99": percentile(histogram, 0.99),
            "server_rss_kib": {"samples": len(rss), "first": rss[0], "last": rss[-1], "peak": max(rss)} if rss else None,
            "server": final,
        }, indent=2))


def main():
    parser = argparse.ArgumentParser(description="Verify an arena at its advertised RustStrike player capacity")
    parser.add_argument("server", type=Path, help="Path to the built dedicated server")
    parser.add_argument("--map", type=Path, default=DEFAULT_MAP)
    parser.add_argument("--host", default="127.0.0.1", help="Local IPv4 address for both server bind and clients")
    parser.add_argument("--inputs", type=int, default=INPUTS_PER_PLAYER, help="Inputs per player at 60 Hz")
    parser.add_argument("--relay-control", action="store_true", help="Exercise relay control on a compatible arena")
    args = parser.parse_args()
    if not 60 <= args.inputs <= 216000:
        parser.error("--inputs must be between 60 and 216000")
    asyncio.run(verify(args.server.resolve(), args.map.resolve(), args.host, args.inputs, args.relay_control))


if __name__ == "__main__":
    main()
