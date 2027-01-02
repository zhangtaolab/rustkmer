# Haplotype-specific k-mers (hap-mers) via set algebra

This recipe extracts **haplotype-specific k-mers** from a parent–child trio using
rustkmer's existing `algebra` command — no new code is required. It is the
k-mer-pure analogue of meryl's hap-mer workflow.

## The recipe

Given three k-mer databases `child.rkdb`, `parent1.rkdb`, `parent2.rkdb` (all the
same k, k≤64):

```text
difference(intersect(child, parent1), parent2)
```

- `intersect(child, parent1)` keeps k-mers present in **both** the child and
  parent1 (the child's inherited haplotype from parent1).
- `difference(..., parent2)` then keeps only those k-mers **absent from parent2**
  (membership exclusion), isolating the parent1-specific haplotype in the child.

Runnable invocation:

```bash
rustkmer algebra "difference(intersect(child.rkdb, parent1.rkdb), parent2.rkdb)" -o hapmers.rkdb
# inspect the resulting hap-mer set:
rustkmer dump hapmers.rkdb | head
```

The symmetric recipe `difference(intersect(child, parent2), parent1)` yields the
parent2-specific haplotype.

## Why `difference`, not `subtract`

`difference` and `subtract` are **different operators** (see
`docs/algebra-semantics-spec.md` §4):

- `difference(A, B, ...)` is **membership exclusion**: a key is kept iff it is in
  the first input and in **none** of the others, preserving the first input's
  count. It does not compare counts.
- `subtract(A, B, ...)` is **count arithmetic**: it subtracts the other inputs'
  counts from the first input's count and drops the key when the result is ≤0.

For hap-mers we want presence/absence semantics (a k-mer is haplotype-specific if
it is *present* in one parent and *absent* from the other), so `difference` is
correct. `subtract` would wrongly retain keys whose counts merely differ.

The algebra grammar is functional calls plus the `|` pipe operator
(`src/algebra/expr.rs`); write `difference(intersect(child, parent1), parent2)`
(or the pipe form `intersect(child, parent1) | difference(parent2)`). The Unicode
minus `−` is **not** an operator and will not parse — use the named `difference`
operator, not `(child ∩ parent1) − parent2`.

## Verification on a trio fixture

On a small trio where the hap-mer set is known by construction, the expression
above must return exactly the k-mers present in `child` and `parent1` but absent
from `parent2`. Parseability alone is insufficient (the wrong operator also
parses); assert the resulting key set against the ground-truth
`(child ∩ parent1) \ parent2`. This is covered by the trio-fixture truth test in
`tests/haplotype_recipe_tests.rs`.

## Constraints and deferred work

- **k≤64 (cost-deferral, not positioning).** The algebra/pan-matrix path uses a
  u128 key representation (u64 for k≤32, u128 for k≤64). k>64 is rejected with
  exit code 4 (`INPUT_INVALID`). This is an implementation ceiling, not a
  positioning limit; revisit when a concrete k>64 pangenome need appears and the
  variable-length-key cost is acceptable.
- **256-sample cap.** Label-bitset expressions (`LabelBits`) support at most 256
  root samples (`MAX_LABEL_SAMPLES`, `src/algebra/expr.rs`). The trio recipe uses
  3 samples, well within the cap.
- **Persistent presence/absence index — gated.** A reusable pangenome
  presence/absence index is a separate gated workstream (trigger TBD, owner:
  author); it is not built by this recipe. The `collect` and `overlap` commands
  provide index-free openness curves and bounded multi-set overlap in the
  meantime.
