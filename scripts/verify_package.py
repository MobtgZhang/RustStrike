import argparse
import csv
import filecmp
import json
from pathlib import Path, PurePosixPath
import subprocess
import sys
import tarfile
import tempfile


INCOMPLETE_MACOS_NOTICES = {"block-0.1.6", "dispatch-0.2.0", "malloc_buf-0.0.6"}
EXCLUDED = {"plan.md", "push.sh", "reports", "target", "__pycache__"}


def verify(archive_path, repeated_path, vulkan=False, allow_macos_notice_gaps=False):
    if not filecmp.cmp(archive_path, repeated_path, shallow=False):
        raise RuntimeError("the two package archives differ")

    with tempfile.TemporaryDirectory(prefix="ruststrike-package-") as directory:
        root = Path(directory)
        with tarfile.open(archive_path, "r:gz") as archive:
            for entry in archive.getmembers():
                if EXCLUDED.intersection(PurePosixPath(entry.name).parts):
                    raise RuntimeError(f"unexpected package member: {entry.name}")
            archive.extractall(root, filter="data")

        with (root / "THIRD_PARTY.tsv").open(encoding="utf-8", newline="") as manifest:
            dependencies = list(csv.DictReader(manifest, delimiter="\t"))
        if not dependencies:
            raise RuntimeError("package dependency inventory is empty")
        unverified = set()
        for dependency in dependencies:
            package = f"{dependency['Package']}-{dependency['Version']}"
            files = dependency["Included notice files"]
            if not files:
                unverified.add(package)
            for notice in filter(None, files.split(", ")):
                if not (root / "third-party" / package / notice).is_file():
                    raise RuntimeError(f"missing packaged notice for {package}: {notice}")
        exceptions = INCOMPLETE_MACOS_NOTICES if sys.platform == "darwin" and allow_macos_notice_gaps else set()
        if unverified - exceptions:
            raise RuntimeError(f"dependencies missing notices: {', '.join(sorted(unverified - exceptions))}")
        if unverified:
            print(f"Outstanding notice verification: {', '.join(sorted(unverified))}")

        suffix = ".exe" if sys.platform == "win32" else ""
        client = root / f"ruststrike-client{suffix}"
        server = root / f"ruststrike-server{suffix}"
        subprocess.run([client, "--version"], cwd=root, check=True, timeout=20)
        editor = root / "scripts/arena_editor.py"
        compile(editor.read_bytes(), str(editor), "exec")
        example = "assets/examples/lock-garden-v1.toml"
        for map_path in ("relay-9", "switchyard", "furnace-quay", "breakwater-terminal"):
            subprocess.run([client, "--check-content", "--map", f"assets/maps/{map_path}.toml"],
                           cwd=root, check=True, timeout=20)
        subprocess.run([client, "--check-content", "--map", example], cwd=root, check=True, timeout=20)
        if vulkan:
            smoke = subprocess.run(
                [client, "--map", example, "--preview", "--mute", "--validation",
                 "--smoke-frames", "40", "--smoke-resize", "--smoke-recover", "surface"],
                cwd=root, timeout=60, capture_output=True, text=True,
            )
            output = smoke.stdout + smoke.stderr
            print(output, end="")
            if (smoke.returncode or "VUID-" in output
                    or "validation" in output.lower() and "unavailable" in output.lower()
                    or "presented 40 frames at 960x600" not in output
                    or "recreating Vulkan renderer" not in output):
                raise RuntimeError("the extracted Vulkan client did not pass presentation and recovery")
        subprocess.run([server, "--check-config", "--config", "configs/server.toml", "--map",
                        "assets/maps/switchyard.toml", "--record", "preflight.jsonl"],
                       cwd=root, check=True, timeout=20)
        if (root / "preflight.jsonl").exists():
            raise RuntimeError("preflight created a replay file")
        subprocess.run([server, "--config", "configs/server.toml", "--listen", "127.0.0.1:0",
                        "--ticks", "8", "--record", "match.jsonl", "--metrics", "metrics.jsonl"],
                       cwd=root, check=True, timeout=20)
        replay_end = json.loads((root / "match.jsonl").read_text(encoding="utf-8").splitlines()[-1])
        metrics = json.loads((root / "metrics.jsonl").read_text(encoding="utf-8").splitlines()[-1])
        if replay_end != {"record": "end", "tick": 8} or not metrics["final_sample"] or metrics["ticks"] != 8:
            raise RuntimeError("the extracted server did not finish its replay and metrics")


def main():
    parser = argparse.ArgumentParser(description="Verify reproducible RustStrike archives and smoke-test the extracted binaries")
    parser.add_argument("archive", type=Path)
    parser.add_argument("repeated_archive", type=Path)
    parser.add_argument("--vulkan", action="store_true", help="Exercise the extracted Vulkan client on the current display")
    parser.add_argument("--allow-macos-notice-gaps", action="store_true", help="Allow known notice gaps for local macOS candidates")
    args = parser.parse_args()
    verify(args.archive, args.repeated_archive, args.vulkan, args.allow_macos_notice_gaps)
    print("Package verification passed")


if __name__ == "__main__":
    main()
