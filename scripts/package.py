import argparse
import gzip
import io
import json
from pathlib import Path
import subprocess
import tarfile


TARGETS = {
    "linux-x86_64": "x86_64-unknown-linux-gnu",
    "windows-x86_64": "x86_64-pc-windows-msvc",
    "macos-arm64": "aarch64-apple-darwin",
}


def dependency_notices(root, platform):
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGETS[platform]],
        cwd=root,
    )
    packages = (package for package in json.loads(metadata)["packages"] if package["source"])
    notice_root = root / "third-party-notices"
    supplements = json.loads((notice_root / "mapping.json").read_text(encoding="utf-8"))
    notices = {}
    rows = ["Package\tVersion\tLicense\tSource\tIncluded notice files"]
    for package in sorted(packages, key=lambda item: (item["name"], item["version"])):
        name = package["name"]
        version = package["version"]
        crate = Path(package["manifest_path"]).parent
        declared = package["license_file"]
        files = {
            path
            for path in crate.iterdir()
            if path.is_file()
            and path.name.lower().startswith(("license", "licence", "copying", "notice", "unlicense", "copyright"))
        }
        if declared:
            files.add(crate / declared)
        sources = {path.relative_to(crate).as_posix(): path for path in files}
        for path in supplements.get(f"{name}@{version}", []):
            supplement = notice_root / path
            sources.setdefault(supplement.name, supplement)
        for relative, path in sorted(sources.items()):
            notices[f"third-party/{name}-{version}/{relative}"] = path.read_bytes()
        rows.append("\t".join((name, version, package["license"] or "see license file",
                              package["repository"] or package["source"], ", ".join(sorted(sources)))))
    notices["THIRD_PARTY.tsv"] = ("\n".join(rows) + "\n").encode("utf-8")
    notices["third-party/UPSTREAM_NOTICES.md"] = (notice_root / "README.md").read_bytes()
    return notices


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("platform", choices=TARGETS)
    parser.add_argument("--target-dir", type=Path, default=Path("target"))
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()

    root = Path(__file__).resolve().parent.parent
    output = args.output or Path(f"ruststrike-{args.platform}.tar.gz")
    extension = ".exe" if args.platform.startswith("windows-") else ""
    binaries = [f"ruststrike-client{extension}", f"ruststrike-server{extension}"]
    files = {
        name: args.target_dir / "release" / name
        for name in binaries
    }
    project_files = (
        "LICENSE", "README.md", "CHANGELOG.md", "SECURITY.md", "CONTRIBUTING.md",
        "CODE_OF_CONDUCT.md", "Cargo.lock", "scripts/arena_editor.py",
    )
    for name in project_files:
        files[name] = root / name
    for directory in ("assets", "configs", "docs"):
        for path in (root / directory).rglob("*"):
            if path.is_file():
                files[path.relative_to(root).as_posix()] = path

    for source in files.values():
        if not source.is_file():
            parser.error(f"missing distribution file: {source}")

    notices = dependency_notices(root, args.platform)
    with output.open("xb") as compressed:
        with gzip.GzipFile(filename="", fileobj=compressed, mode="wb", mtime=0) as gzip_stream:
            with tarfile.open(fileobj=gzip_stream, mode="w|", format=tarfile.PAX_FORMAT) as archive:
                for name in sorted(files.keys() | notices.keys()):
                    entry = tarfile.TarInfo(name)
                    entry.mode = 0o755 if name in binaries else 0o644
                    if name in notices:
                        entry.size = len(notices[name])
                        archive.addfile(entry, io.BytesIO(notices[name]))
                    else:
                        source = files[name]
                        with source.open("rb") as content:
                            entry.size = source.stat().st_size
                            archive.addfile(entry, content)


if __name__ == "__main__":
    main()
