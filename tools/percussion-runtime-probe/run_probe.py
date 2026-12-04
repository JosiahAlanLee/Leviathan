#!/usr/bin/env python3
"""Build/run the actual Rust DSP probe, record provenance, aggregate the CSV."""
import argparse
import csv
import hashlib
import json
import os
import platform
from pathlib import Path
import statistics
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
parser = argparse.ArgumentParser()
parser.add_argument("--repo", type=Path, default=HERE.parent.parent)
parser.add_argument("--out", type=Path, default=HERE / "results")
parser.add_argument("--blocks", type=int, default=2048)
parser.add_argument("--rounds", type=int, default=3)
parser.add_argument("--warmup", type=int, default=128)
parser.add_argument("--build-only", action="store_true")
parser.add_argument("--no-pin", action="store_true")
args = parser.parse_args()
repo, out = args.repo.resolve(), args.out.resolve()
out.mkdir(parents=True, exist_ok=True)
manifest = out / "build-manifest"
manifest.mkdir(exist_ok=True)
manifest.joinpath("Cargo.toml").write_text(f'''[package]
name = "leviathan-percussion-release-probe"
version = "0.1.0"
edition = "2021"

[workspace]

[[bin]]
name = "percussion-release-probe"
path = {json.dumps(str(HERE / "main.rs"))}

[dependencies]
leviathan-dsp = {{ path = {json.dumps(str(repo / "crates/leviathan-dsp"))}, default-features = false }}
leviathan-core = {{ path = {json.dumps(str(repo / "crates/leviathan-core"))}, default-features = false }}

[profile.release]
opt-level = 3
codegen-units = 16
lto = false
''')
env = os.environ.copy()
env["PATH"] = str(Path.home() / ".cargo/bin") + os.pathsep + env.get("PATH", "")
env.pop("RUSTFLAGS", None)
env.pop("CARGO_ENCODED_RUSTFLAGS", None)
target = out / "target"
binary = target / "release" / ("percussion-release-probe.exe" if os.name == "nt" else "percussion-release-probe")
def capture(command):
    return subprocess.check_output(command, env=env, text=True).strip()
def hashes():
    paths = sorted((repo / "crates/leviathan-core/src").rglob("*.rs"))
    paths += sorted((repo / "crates/leviathan-dsp/src").rglob("*.rs"))
    paths += [repo / "Cargo.toml", repo / "crates/leviathan-core/Cargo.toml", repo / "crates/leviathan-dsp/Cargo.toml"]
    return {str(path.relative_to(repo)): hashlib.sha256(path.read_bytes()).hexdigest() for path in paths}
cpu_text = Path("/proc/cpuinfo").read_text() if Path("/proc/cpuinfo").exists() else "unavailable"
cpu = next((line.split(":", 1)[1].strip() for line in cpu_text.splitlines() if line.startswith("model name")), platform.processor() or "unavailable")
try:
    available = sorted(os.sched_getaffinity(0))
except (AttributeError, OSError):
    available = []
provenance = {
    "repo": str(repo), "git_head": capture(["git", "-C", str(repo), "rev-parse", "HEAD"]),
    "git_status": capture(["git", "-C", str(repo), "status", "--short"]),
    "rustc": capture(["rustc", "-Vv"]), "cpu_model": cpu,
    "kernel": [platform.system(), platform.release(), platform.machine()],
    "available_logical_cpus": available,
    "pinned_cpu": available[-1] if available and not args.no_pin else None,
    "profile": "release opt-level=3 codegen-units=16 lto=false; generic target ISA; no RUSTFLAGS",
    "device_frames_per_block": 256, "blocks_per_case_round": args.blocks,
    "rounds": args.rounds, "warmup_blocks": args.warmup,
    "source_sha256": hashes(), "probe_sha256": hashlib.sha256((HERE / "main.rs").read_bytes()).hexdigest(),
    "limitations": ["Results describe this host and run; no Android guarantees or real-device deadline certification.",
        "2x runs double DSP rate and processed frames per device block; they exclude a resampler and are not a native global 2x audio-host mode.",
        "PatchState cases measure the graph alone; SynthRack cases include lane mixing/master/stems but no device I/O, GUI, transport evaluator, or external effects.",
        "Timing includes common CV construction, black_box, checksum/finite monitoring, and block timers; harness_only is reported without subtraction.",
        "Allocation guard covers first attacks, settling, warmup and measured rendering; host construction/reset/graph installation are outside the guard."]
}
out.joinpath("provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
build = ["cargo", "build", "--release", "--offline", "--manifest-path", str(manifest / "Cargo.toml"), "--target-dir", str(target)]
with out.joinpath("build.log").open("w") as log:
    subprocess.run(build, env=env, stdout=log, stderr=subprocess.STDOUT, check=True)
print(f"Built release probe: {binary}", flush=True)
if args.build_only:
    sys.exit(0)
if provenance["pinned_cpu"] is not None:
    os.sched_setaffinity(0, {provenance["pinned_cpu"]})
start = time.monotonic()
with out.joinpath("raw.csv").open("w") as output, out.joinpath("run.log").open("w") as log:
    subprocess.run([str(binary), str(args.blocks), str(args.rounds), str(args.warmup)],
        env=env, stdout=output, stderr=log, check=True)
provenance["measurement_wall_seconds"] = time.monotonic() - start
provenance["sources_unchanged_through_run"] = hashes() == provenance["source_sha256"]
out.joinpath("provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
if not provenance["sources_unchanged_through_run"]:
    raise SystemExit("Sources changed during compilation/measurement; rerun against a stable tree.")
rows = list(csv.DictReader(out.joinpath("raw.csv").open()))
groups = {}
for row in rows:
    groups.setdefault((row["case"], int(row["device_rate"]), int(row["factor"])), []).append(row)
fields = ["case", "device_rate", "factor", "dsp_rate", "rounds", "p50_us_median", "p95_us_median", "max_us_worst",
    "mean_budget_percent_median", "p95_budget_percent_median", "deadline_us", "dsp_frames_per_second_median",
    "over_deadline_blocks_total", "allocs_total", "reallocs_total", "deallocs_total", "allocated_bytes_total", "nonfinite_total", "peak_max"]
with out.joinpath("summary.csv").open("w") as summary:
    writer = csv.DictWriter(summary, fieldnames=fields)
    writer.writeheader()
    for (name, device_rate, factor), group in groups.items():
        item = {"case": name, "device_rate": device_rate, "factor": factor, "dsp_rate": device_rate * factor, "rounds": len(group),
            "deadline_us": float(group[0]["deadline_us"]), "max_us_worst": max(float(r["max_us"]) for r in group),
            "peak_max": max(float(r["peak"]) for r in group)}
        for original, label in [("p50_us", "p50_us_median"), ("p95_us", "p95_us_median"),
            ("mean_budget_percent", "mean_budget_percent_median"), ("p95_budget_percent", "p95_budget_percent_median"),
            ("dsp_frames_per_second", "dsp_frames_per_second_median")]:
            item[label] = statistics.median(float(r[original]) for r in group)
        for original in ["over_deadline_blocks", "allocs", "reallocs", "deallocs", "allocated_bytes", "nonfinite"]:
            item[original + "_total"] = sum(int(r[original]) for r in group)
        writer.writerow(item)
print(f"Finished {len(rows)} rows in {provenance['measurement_wall_seconds']:.2f}s; {out / 'summary.csv'}", flush=True)
