#!/usr/bin/env python3
"""Compare two modular-runtime-probe logs; standard library only."""
import argparse
from collections import defaultdict
from pathlib import Path
from statistics import median


def read(path):
    cases = defaultdict(list)
    for line in Path(path).read_text().splitlines():
        if not line.startswith("measurement "):
            continue
        fields = dict(part.split("=", 1) for part in line.split()[1:])
        key = (fields["scope"], fields["graph"], int(fields["rate"]), int(fields["block"]))
        cases[key].append(fields)
    if not cases:
        raise SystemExit(f"No measurements in {path}")
    return cases


def summary(rows):
    heap = [r.get(k, "unmeasured") for r in rows for k in ("allocs", "deallocs", "reallocs")]
    # A callback-body run has no global allocator instrumentation. Never label
    # missing counters as zero or suppress an observed nonzero counter.
    zero_heap = None if "unmeasured" in heap else True
    if any(int(value) != 0 for value in heap if value != "unmeasured"):
        zero_heap = False
    return (
        median(float(r["mean_us"]) for r in rows),
        median(float(r["p99_us"]) for r in rows),
        max(float(r["max_us"]) for r in rows),
        sum(int(r["over_budget"]) for r in rows),
        zero_heap,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline")
    parser.add_argument("changed")
    args = parser.parse_args()
    baseline, changed = read(args.baseline), read(args.changed)
    if baseline.keys() != changed.keys():
        raise SystemExit(f"Case mismatch: baseline-only={set(baseline)-set(changed)}; changed-only={set(changed)-set(baseline)}")
    for key in baseline:
        def conditions(rows):
            return sorted((int(r["run"]), int(r["frames"]), int(r["warmup"]), int(r["blocks"])) for r in rows)
        if conditions(baseline[key]) != conditions(changed[key]):
            raise SystemExit(f"Measurement conditions differ for {key}: runs/frame counts/warmup must match")
    print("| Scope / graph | Hz / block | Mean µs before → after | P99 µs before → after | Max µs before → after | Over budget before → after | No heap operations |")
    print("|---|---:|---:|---:|---:|---:|---|")
    heap_violation = False
    for key in sorted(baseline):
        a, b = summary(baseline[key]), summary(changed[key])
        if a[4] is False or b[4] is False:
            heap_label = "NO"
            heap_violation = True
        else:
            heap_label = "unmeasured" if a[4] is None or b[4] is None else "yes"
        print(f"| {key[0]} / {key[1]} | {key[2]} / {key[3]} | {a[0]:.2f} → {b[0]:.2f} | {a[1]:.2f} → {b[1]:.2f} | {a[2]:.2f} → {b[2]:.2f} | {a[3]} → {b[3]} | {heap_label} |")
    if heap_violation:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
