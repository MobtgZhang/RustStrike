import argparse
import csv
import filecmp
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile


def verify(archive_path, repeated_path):
    if not filecmp.cmp(archive_path, repeated_path, shallow=False):
        raise RuntimeError("the two package archives differ")

    with tempfile.TemporaryDirectory(prefix="ruststrike-package-") as directory:
        root = Path(directory)
        with tarfile.open(archive_path, "r:gz") as archive:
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
        exceptions = {"block-0.1.6", "dispatch-0.2.0", "malloc_buf-0.0.6"} if sys.platform == "darwin" else set()
        if unverified - exceptions:
            raise RuntimeError(f"dependencies missing notices: {', '.join(sorted(unverified - exceptions))}")
        if unverified:
            print(f"Outstanding notice verification: {', '.join(sorted(unverified))}")

        suffix = ".exe" if sys.platform == "win32" else ""
        client = root / f"ruststrike-client{suffix}"
        server = root / f"ruststrike-server{suffix}"
        subprocess.run([client, "--version"], cwd=root, check=True, timeout=20)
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
    args = parser.parse_args()
    verify(args.archive, args.repeated_archive)
    print("Package verification passed")


if __name__ == "__main__":
    main()
