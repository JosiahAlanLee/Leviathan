#!/usr/bin/env python3
"""Measure baseline public state sizes using a disposable git archive, never a worktree copy."""
import argparse
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
parser = argparse.ArgumentParser()
parser.add_argument("--repo", type=Path, default=HERE.parent.parent)
parser.add_argument("--ref", default="e7f9966")
parser.add_argument("--out", type=Path, default=HERE / "results")
args = parser.parse_args()
repo, out = args.repo.resolve(), args.out.resolve()
out.mkdir(parents=True, exist_ok=True)
env = os.environ.copy()
env["PATH"] = str(Path.home() / ".cargo/bin") + os.pathsep + env.get("PATH", "")
env.pop("RUSTFLAGS", None)
env.pop("CARGO_ENCODED_RUSTFLAGS", None)
commit = subprocess.check_output(["git", "-C", str(repo), "rev-parse", args.ref + "^{commit}"], text=True).strip()
archive = subprocess.check_output(["git", "-C", str(repo), "archive", "--format=tar", commit])
with tempfile.TemporaryDirectory(prefix="baseline-source-", dir=out) as temporary:
    snapshot = Path(temporary)
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        tar.extractall(snapshot, filter="data")
    build = snapshot / "memory-probe"
    build.mkdir()
    (build / "Cargo.toml").write_text(f'''[package]
name = "leviathan-baseline-memory"
version = "0.1.0"
edition = "2021"

[workspace]

[[bin]]
name = "baseline-memory"
path = {json.dumps(str(HERE / "baseline_memory.rs"))}

[dependencies]
leviathan-dsp = {{ path = {json.dumps(str(snapshot / "crates/leviathan-dsp"))}, default-features = false }}
''')
    target = out / "baseline-target"
    with (out / "baseline-build.log").open("w") as log:
        subprocess.run(["cargo", "build", "--offline", "--release", "--manifest-path", str(build / "Cargo.toml"),
            "--target-dir", str(target)], env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
    binary = target / "release" / ("baseline-memory.exe" if os.name == "nt" else "baseline-memory")
    result = subprocess.check_output([str(binary)], env=env, text=True)
    (out / "baseline-memory.csv").write_text(result)
(out / "baseline-provenance.json").write_text(json.dumps({"git_commit": commit,
    "method": "git archive to temporary directory; no source worktree/HEAD/index modifications",
    "rustc": subprocess.check_output(["rustc", "-Vv"], env=env, text=True)}, indent=2) + "\n")
print(result, end="")
