#!/usr/bin/env python3
"""Independent GenomeScope coefficient oracle; stdlib only, no reference software.

Development-only: neither rustkmer nor its Cargo tests execute this script.
"""
import json
import math
import sys
from functools import lru_cache


def partitions(n, maximum=None):
    if n == 0:
        yield ()
        return
    if maximum is None:
        maximum = n
    for first in range(min(n, maximum), 0, -1):
        for rest in partitions(n - first, first):
            yield (first,) + rest


def refines(fine, coarse):
    """True iff grouping fine blocks can produce coarse blocks."""
    fine = tuple(sorted(fine, reverse=True))
    coarse = tuple(sorted(coarse, reverse=True))

    @lru_cache(None)
    def visit(coarse_index, remaining):
        if coarse_index == len(coarse):
            return not remaining
        target = coarse[coarse_index]

        def subsets(start, left, chosen):
            if left == 0:
                rest = list(remaining)
                for value in chosen:
                    rest.remove(value)
                return visit(coarse_index + 1, tuple(rest))
            if left < 0:
                return False
            previous = None
            for index in range(start, len(remaining)):
                value = remaining[index]
                if value == previous:
                    continue
                previous = value
                if subsets(index + 1, left - value, chosen + [value]):
                    return True
            return False

        return subsets(0, target, [])

    return visit(0, fine)


def merged_multiplicities(left, right):
    blocks = list(left) + list(right)
    largest_left = max(left)
    largest_right = max(right)
    blocks.remove(largest_left)
    blocks.remove(largest_right)
    blocks.append(largest_left + largest_right)
    answer = [0] * (sum(left) + sum(right))
    for block in blocks:
        answer[block - 1] += 1
    return answer


def calculate(ploidy, k=21, repetitiveness=0.173):
    shapes = list(partitions(ploidy))
    rates = [
        0.0 if shape == (ploidy,) else 1.0 / (20.0 * (index + 1))
        for index, shape in enumerate(shapes)
    ]
    rates[0] = 1.0 - math.fsum(rates[1:])
    assert rates[0] > 0
    coarser = [[other for other in shapes if refines(shape, other)] for shape in shapes]
    t = [math.fsum(rates[shapes.index(other)] for other in group) ** k for group in coarser]
    s = [0.0] * len(shapes)

    def solve(index):
        if s[index] != 0.0:
            return s[index]
        shape = shapes[index]
        strictly_coarser = [other for other in coarser[index] if other != shape]
        value = t[index] - math.fsum(solve(shapes.index(other)) for other in strictly_coarser)
        s[index] = value
        return value

    for index in range(len(shapes)):
        solve(index)
    unique_multiplicities = []
    for shape in shapes:
        multiplicity = [0] * (2 * ploidy)
        for block in shape:
            multiplicity[block - 1] += 1
        unique_multiplicities.append(multiplicity)
    repeat_multiplicities = [[merged_multiplicities(a, b) for b in shapes] for a in shapes]
    unique = []
    alpha = []
    for peak in range(2 * ploidy):
        unique_term = math.fsum(unique_multiplicities[j][peak] * s[j] for j in range(len(shapes)))
        repeat_term = math.fsum(
            repeat_multiplicities[a][b][peak] * s[a] * s[b]
            for a in range(len(shapes))
            for b in range(len(shapes))
        )
        unique.append((1.0 - repetitiveness) * unique_term)
        alpha.append((1.0 - repetitiveness) * unique_term + repetitiveness * repeat_term)
    assert abs(math.fsum(s) - 1.0) < 2e-12
    assert abs(math.fsum((i + 1) * a for i, a in enumerate(alpha)) - ploidy * (1 + repetitiveness)) < 2e-10
    assert abs(math.fsum((i + 1) * a for i, a in enumerate(unique)) - ploidy * (1 - repetitiveness)) < 2e-12
    if ploidy == 2:
        s_aa, s_ab = s
        expected = [
            (1 - repetitiveness) * 2 * s_ab + repetitiveness * (2 * s_aa * s_ab + 2 * s_ab**2),
            (1 - repetitiveness) * s_aa + repetitiveness * s_ab**2,
            repetitiveness * 2 * s_aa * s_ab,
            repetitiveness * s_aa**2,
        ]
        assert max(abs(a - b) for a, b in zip(alpha, expected)) < 2e-15
    return {
        "ploidy": ploidy,
        "k": k,
        "repetitiveness": repetitiveness,
        "partitions": [list(shape) for shape in shapes],
        "rates": rates,
        "t": t,
        "s": s,
        "alpha": alpha,
        "alpha_unique": unique,
        "weighted_alpha": math.fsum((i + 1) * a for i, a in enumerate(alpha)),
        "weighted_alpha_unique": math.fsum((i + 1) * a for i, a in enumerate(unique)),
    }


def main():
    output = sys.argv[1]
    data = {
        "method": "Independent stdlib Python implementation of integer-partition poset and ordered repeat-block merge; no GenomeScope code executed.",
        "cases": [calculate(ploidy) for ploidy in range(1, 7)],
    }
    with open(output, "w", encoding="utf-8") as handle:
        json.dump(data, handle, indent=2, allow_nan=False)
        handle.write("\n")
    for case in data["cases"]:
        print(
            f"p={case['ploidy']} partitions={len(case['partitions'])} "
            f"sum_s={math.fsum(case['s']):.15f} "
            f"weighted_alpha={case['weighted_alpha']:.12f} "
            f"weighted_unique={case['weighted_alpha_unique']:.12f}"
        )


if __name__ == "__main__":
    main()
