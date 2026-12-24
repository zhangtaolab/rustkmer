#!/usr/bin/env python3
"""Independent stdlib oracle for the current Smudgeplot all-workflow contract.

Development-only: rustkmer and Cargo never execute this script. It implements
local aggregation, strict fishnet intervals, mode centrality and three-stage
lambda search directly from numeric definitions, without Smudgeplot/R.
"""
from collections import defaultdict
import json
import math
from pathlib import Path
import sys


def load_smu(path):
    cells = defaultdict(int)
    for line_number, line in enumerate(Path(path).read_text().splitlines(), 1):
        if not line.strip():
            continue
        fields = line.split()
        assert len(fields) == 3, (line_number, "expected three columns")
        minor, major, freq = map(int, fields)
        assert 0 < minor <= major and freq > 0, (line_number, fields)
        cells[minor, major] += freq
    # SmuTable's canonical input order: total, then minor.
    return [(minor, major, freq) for (minor, major), freq in sorted(
        cells.items(), key=lambda item: (item[0][0] + item[0][1], item[0][0])
    )]


def aggregate(rows, distance=2, noise_filter=1000, mask_errors=True):
    min_minor = min(row[0] for row in rows)
    frequencies = {}
    peaks = {}
    next_peak = 1
    # Python's sort is stable, preserving (total, minor) order for ties.
    for minor, major, freq in sorted(rows, key=lambda row: -row[2]):
        key = major, minor
        frequencies[key] = freq
        if freq < noise_filter:
            break
        if mask_errors and minor < min_minor + distance:
            peaks[key] = -1
            continue
        best_coordinate = None
        best_frequency = 0
        for delta_a in range(-distance, distance + 1):
            remaining = distance - abs(delta_a)
            for delta_b in range(-remaining, remaining + 1):
                candidate_a = major + delta_a
                candidate_b = minor + delta_b
                if candidate_a <= 0 or candidate_b <= 0:
                    continue
                neighbor = max(candidate_a, candidate_b), min(candidate_a, candidate_b)
                peak = peaks.get(neighbor, 0)
                if peak == 0:
                    continue
                frequency = frequencies.get(neighbor, 0)
                if frequency > best_frequency:
                    best_frequency = frequency
                    best_coordinate = neighbor
        if best_coordinate is None:
            peaks[key] = next_peak
            next_peak += 1
        else:
            peaks[key] = peaks[best_coordinate]
    annotated = [(minor, major, freq, peaks.get((major, minor), 0)) for minor, major, freq in rows]
    annotated.sort(key=lambda row: (row[1], row[0]))
    error = sum(freq for _, _, freq, peak in annotated if peak == -1)
    genomic = sum(freq for _, _, freq, peak in annotated if peak != -1)
    in_smudges = sum(freq for _, _, freq, peak in annotated if peak > 0)
    return annotated, {"error": error, "genomic": genomic, "in_smudges": in_smudges}


def inside(value, copies, lam):
    lower = 0.0 if copies == 1 else lam * (copies - 0.5)
    return lower < value < lam * (copies + 0.5)


def fishnet(annotated, genomic, lam):
    containers = []
    for b in range(1, 9):
        minor_rows = [row for row in annotated if row[3] != -1 and inside(row[0], b, lam)]
        for a in range(b, 17 - b):
            selected = [row for row in minor_rows if inside(row[1], a, lam)]
            if not selected:
                continue
            # Strict > keeps the first row under (covA,covB) ordering on ties.
            mode = selected[0]
            for row in selected[1:]:
                if row[2] > mode[2]:
                    mode = row
            containers.append({"a": a, "b": b, "size": sum(row[2] for row in selected), "mode": mode})
    return containers


def centrality(annotated, genomic, lam):
    containers = fishnet(annotated, genomic, lam)
    denominator = sum(container["size"] for container in containers)
    if denominator == 0:
        return 1.0
    return sum(
        container["size"] * (
            abs(container["mode"][1] / lam - container["a"])
            + abs(container["mode"][0] / lam - container["b"])
        )
        for container in containers
    ) / denominator


def arange(start, stop, step):
    if start == stop:
        return [start]
    length = math.ceil((stop - start) / step)
    return [start + index * step for index in range(length) if start + index * step < stop]


def infer(annotated, genomic, min_coverage=6, max_coverage=100):
    previous = None
    stages = []
    for index, (lower, upper, step) in enumerate(((0.05, 0.05, 2.0), (-1.9, 1.9, 0.2), (-0.19, 0.19, 0.01))):
        base_min = min_coverage if previous is None else math.trunc(previous)
        base_max = max_coverage if previous is None else math.trunc(previous)
        start, stop = base_min + lower, base_max + upper
        points = [(value, centrality(annotated, genomic, value)) for value in arange(start, stop, step)]
        best = min(enumerate(points), key=lambda item: (item[1][1], -item[0]))[1]
        half = None
        if index == 2:
            half = (best[0] / 2.0, centrality(annotated, genomic, best[0] / 2.0))
            points.append(half)
            best = min(enumerate(points), key=lambda item: (item[1][1], -item[0]))[1]
        stages.append({"start": start, "stop": stop, "step": step, "best_lambda": best[0], "half_lambda": half})
        previous = best[0]
    return previous, stages


def main():
    default = Path(__file__).with_name("fmlo.smu")
    path = Path(sys.argv[1]) if len(sys.argv) > 1 else default
    rows = load_smu(path)
    annotated, stats = aggregate(rows)
    lam, stages = infer(annotated, stats["genomic"], 6, 400)
    containers = fishnet(annotated, stats["genomic"], lam)
    copy_sizes = defaultdict(int)
    for container in containers:
        copy_sizes[container["a"] + container["b"]] += container["size"]
    dominant = max(copy_sizes, key=lambda copy: (copy_sizes[copy], -copy))
    aab = next(container for container in containers if (container["a"], container["b"]) == (2, 1))
    result = {
        "input": str(path),
        "rows": len(rows),
        "total_pairs": sum(row[2] for row in rows),
        **stats,
        "lambda": lam,
        "stages": stages,
        "AAB_fraction": aab["size"] / stats["genomic"],
        "dominant_copy_number": dominant,
    }
    print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
