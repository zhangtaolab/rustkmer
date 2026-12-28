//! Randomized nested-AST differential tests for the Phase 21b streaming engine.
//!
//! Compares the production streaming k-way merge executor (over real `.rkdb` v2/v3
//! files on disk) and the text AST parser against an independent eager `BTreeMap`
//! oracle implementing `docs/algebra-semantics-spec.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use rustkmer::algebra::{
    evaluate_to_sorted_vec, execute_to_path, parse_expr, Expr, NaryOp, OutputConfig, UnaryOp,
};
use rustkmer::database::format::{DatabaseHeader, KmerEntry};
use rustkmer::database::format_v3::{write_v3_sorted_to_file, V3Metadata};
use rustkmer::database::pairs_io::read_db_pairs_u64;
use rustkmer::io::atomic::{AtomicFileWriter, OverwritePolicy};
use tempfile::TempDir;

struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % (n as u64)) as usize
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

fn revcomp(s: &str) -> String {
    s.bytes()
        .rev()
        .map(|b| match b {
            b'A' => b'T',
            b'T' => b'A',
            b'C' => b'G',
            b'G' => b'C',
            _ => b'A',
        })
        .map(char::from)
        .collect()
}

fn canon_dna(s: &str, canonical: bool) -> String {
    if !canonical {
        return s.to_string();
    }
    let rc = revcomp(s);
    if s <= rc.as_str() {
        s.to_string()
    } else {
        rc
    }
}

fn key_u128(s: &str) -> u128 {
    s.bytes().fold(0u128, |acc, b| {
        let v = match b {
            b'A' => 0u128,
            b'C' => 1u128,
            b'G' => 2u128,
            _ => 3u128,
        };
        (acc << 2) | v
    })
}

fn write_profile_db(path: &Path, k: u16, canonical: bool, map: &BTreeMap<u128, u64>, fmt: u16) {
    if fmt == 3 {
        let pairs: Vec<(u128, u64)> = map.iter().map(|(&k, &c)| (k, c)).collect();
        let meta = V3Metadata::new(k, canonical).unwrap();
        write_v3_sorted_to_file(path, k, canonical, meta, pairs).unwrap();
    } else {
        let mut hdr = DatabaseHeader::new(k as u8, map.len() as u64, canonical);
        hdr.sorted = true;
        let mut atomic = AtomicFileWriter::new(path, OverwritePolicy::AllowOverwrite).unwrap();
        hdr.write_to(&mut atomic).unwrap();
        for (&k, &c) in map {
            KmerEntry::new(k, c as u32).write_to(&mut atomic).unwrap();
        }
        atomic.commit().unwrap();
    }
}

struct Pool {
    k: u16,
    canonical: bool,
    files: Vec<(PathBuf, BTreeMap<u128, u64>)>,
}

fn build_pool(
    dir: &Path,
    name: &str,
    k: u16,
    canonical: bool,
    rng: &mut SplitMix64,
    u64_mode: bool,
) -> Pool {
    let cand_count = 420usize;
    let mut cand = vec![String::from_utf8(vec![b'A'; usize::from(k)]).unwrap()];
    let bases = b"ACGT";
    while cand.len() < cand_count {
        let s: String = (0..k).map(|_| char::from(bases[rng.below(4)])).collect();
        let c = canon_dna(&s, canonical);
        if !cand.contains(&c) {
            cand.push(c);
        }
    }

    let normal_counts: [u64; 10] = [
        1,
        2,
        3,
        255,
        256,
        65535,
        65536,
        70000,
        2_147_483_648,
        4_294_967_295,
    ];
    let big_counts: [u64; 6] = [
        1,
        5_000_000_000,
        9_223_372_036_854_775_808,
        18_446_744_073_709_551_600,
        18_446_744_073_709_551_614,
        18_446_744_073_709_551_615,
    ];

    let sizes = [0usize, 1, 5, 17, 60, 120, 200, 80, 40, 150];
    let mut files = Vec::new();
    for (idx, &size) in sizes.iter().enumerate() {
        let mut chosen = BTreeSet::new();
        while chosen.len() < size {
            chosen.insert(rng.below(cand.len()));
        }
        let mut map = BTreeMap::new();
        let mut sum: u128 = 0;
        for idx_key in chosen {
            let mut c = if u64_mode && idx % 2 == 1 {
                rng.pick(&big_counts)
            } else {
                rng.pick(&normal_counts)
            };
            // Keep on-disk v3 total_observations sum within u64 (half budget for safe margin).
            if sum.saturating_add(u128::from(c)) > u128::from(u64::MAX) / 2 {
                c = 1;
            }
            sum += u128::from(c);
            map.insert(key_u128(&cand[idx_key]), c);
        }
        let fits_v2 = map.values().all(|&c| c <= u64::from(u32::MAX));
        let fmt = if !fits_v2 || idx % 2 == 1 { 3 } else { 2 };
        let path = dir.join(format!("{name}_p{idx}_v{fmt}.rkdb"));
        write_profile_db(&path, k, canonical, &map, fmt);
        // Verify written fixture reads back identically via public reader.
        let back = read_db_pairs_u64(&path).unwrap();
        let back_map: BTreeMap<u128, u64> = back.into_iter().collect();
        assert_eq!(back_map, map, "fixture roundtrip mismatch");
        files.push((path, map));
    }
    Pool {
        k,
        canonical,
        files,
    }
}

// ---------------------------------------------------------------------------
// Independent SPEC reference oracle written directly on BTreeMaps.
// ---------------------------------------------------------------------------

fn oracle_static(e: &Expr, depth: usize) -> Result<(), (i32, &'static str)> {
    if depth > 128 {
        return Err((2, "USAGE_ERROR"));
    }
    match e {
        Expr::Db(_) | Expr::Count(_) => Ok(()),
        Expr::Nary {
            op,
            args,
            clamp_min,
        } => {
            if args.is_empty() || args.len() > 256 {
                return Err((2, "USAGE_ERROR"));
            }
            if *clamp_min && !matches!(op, NaryOp::Subtract) {
                return Err((2, "USAGE_ERROR"));
            }
            for a in args {
                oracle_static(a, depth + 1)?;
            }
            Ok(())
        }
        Expr::Unary {
            op,
            param,
            args,
            clamp_min,
        } => {
            if args.len() != 1 {
                return Err((2, "USAGE_ERROR"));
            }
            if matches!(op, UnaryOp::Divide | UnaryOp::DivideRound | UnaryOp::Modulo) && *param == 0
            {
                return Err((2, "USAGE_ERROR"));
            }
            if *clamp_min && !matches!(op, UnaryOp::Decrease) {
                return Err((2, "USAGE_ERROR"));
            }
            oracle_static(&args[0], depth + 1)
        }
        Expr::Label { op, args, .. } => {
            let ok_arity = if op.is_nary() {
                !args.is_empty() && args.len() <= 256
            } else {
                args.len() == 1
            };
            if !ok_arity {
                return Err((2, "USAGE_ERROR"));
            }
            for a in args {
                oracle_static(a, depth + 1)?;
            }
            Ok(())
        }
        Expr::Similarity { args, .. } => {
            if args.len() != 2 {
                return Err((2, "USAGE_ERROR"));
            }
            Ok(())
        }
    }
}

fn oracle_nary(
    op: NaryOp,
    maps: &[BTreeMap<u128, u64>],
    clamp_min: bool,
) -> Result<BTreeMap<u128, u64>, (i32, &'static str)> {
    let mut all_keys = BTreeSet::new();
    for m in maps {
        all_keys.extend(m.keys().copied());
    }
    let n = maps.len();
    let mut out = BTreeMap::new();
    for k in all_keys {
        let cs: Vec<u64> = maps
            .iter()
            .map(|m| m.get(&k).copied().unwrap_or(0))
            .collect();
        let present = cs.iter().filter(|&&c| c > 0).count();
        let val: Option<u64> = match op {
            NaryOp::Sum | NaryOp::IntersectSum => {
                if matches!(op, NaryOp::IntersectSum) && present < n {
                    None
                } else {
                    let s: u128 = cs.iter().map(|&c| u128::from(c)).sum();
                    if s > u128::from(u64::MAX) {
                        return Err((5, "OVERFLOW"));
                    }
                    if s == 0 {
                        None
                    } else {
                        Some(s as u64)
                    }
                }
            }
            NaryOp::Union => {
                if present == 0 {
                    None
                } else {
                    Some(present as u64)
                }
            }
            NaryOp::UnionMin => cs.iter().filter(|&&c| c > 0).copied().min(),
            NaryOp::UnionMax => cs.iter().filter(|&&c| c > 0).copied().max(),
            NaryOp::Intersect => {
                if present == n {
                    Some(cs[0])
                } else {
                    None
                }
            }
            NaryOp::IntersectMin => {
                if present == n {
                    cs.iter().copied().min()
                } else {
                    None
                }
            }
            NaryOp::IntersectMax => {
                if present == n {
                    cs.iter().copied().max()
                } else {
                    None
                }
            }
            NaryOp::Difference => {
                if cs[0] > 0 && cs[1..].iter().all(|&c| c == 0) {
                    Some(cs[0])
                } else {
                    None
                }
            }
            NaryOp::Subtract => {
                if cs[0] == 0 {
                    None
                } else {
                    let rest: u128 = cs[1..].iter().map(|&c| u128::from(c)).sum();
                    if u128::from(cs[0]) > rest {
                        Some((u128::from(cs[0]) - rest) as u64)
                    } else if clamp_min {
                        Some(1)
                    } else {
                        None
                    }
                }
            }
            NaryOp::SymmetricDifference => {
                if present == 1 {
                    cs.iter().copied().find(|&c| c > 0)
                } else {
                    None
                }
            }
        };
        if let Some(v) = val {
            assert!(v >= 1, "oracle produced zero count");
            out.insert(k, v);
        }
    }
    Ok(out)
}

fn oracle_eval(
    e: &Expr,
    store: &HashMap<PathBuf, BTreeMap<u128, u64>>,
) -> Result<BTreeMap<u128, u64>, (i32, &'static str)> {
    match e {
        Expr::Db(p) => {
            if !p.exists() {
                return Err((4, "INPUT_INVALID"));
            }
            store.get(p).cloned().ok_or((4, "INPUT_INVALID"))
        }
        Expr::Count(_) => Err((2, "USAGE_ERROR")),
        Expr::Nary {
            op,
            args,
            clamp_min,
        } => {
            let mut maps = Vec::new();
            for a in args {
                maps.push(oracle_eval(a, store)?);
            }
            oracle_nary(*op, &maps, *clamp_min)
        }
        Expr::Unary {
            op,
            param,
            args,
            clamp_min,
        } => {
            let child = oracle_eval(&args[0], store)?;
            let mut out = BTreeMap::new();
            for (k, c) in child {
                let v: Option<u64> = match op {
                    UnaryOp::LessThan => {
                        if c < *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    UnaryOp::GreaterThan => {
                        if c > *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    UnaryOp::EqualTo => {
                        if c == *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    UnaryOp::NotEqualTo => {
                        if c != *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    UnaryOp::AtLeast => {
                        if c >= *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    UnaryOp::AtMost => {
                        if c <= *param {
                            Some(c)
                        } else {
                            None
                        }
                    }
                    UnaryOp::Increase => {
                        let s = u128::from(c) + u128::from(*param);
                        if s > u128::from(u64::MAX) {
                            return Err((5, "OVERFLOW"));
                        }
                        Some(s as u64)
                    }
                    UnaryOp::Decrease => {
                        if c > *param {
                            Some(c - *param)
                        } else if *clamp_min {
                            Some(1)
                        } else {
                            None
                        }
                    }
                    UnaryOp::Multiply => {
                        let p = u128::from(c) * u128::from(*param);
                        if p > u128::from(u64::MAX) {
                            return Err((5, "OVERFLOW"));
                        }
                        if p == 0 {
                            None
                        } else {
                            Some(p as u64)
                        }
                    }
                    UnaryOp::Divide => {
                        if *param == 0 {
                            return Err((2, "USAGE_ERROR"));
                        }
                        let q = c / *param;
                        if q == 0 {
                            None
                        } else {
                            Some(q)
                        }
                    }
                    UnaryOp::DivideRound => {
                        if *param == 0 {
                            return Err((2, "USAGE_ERROR"));
                        }
                        let q0 = c / *param;
                        let r = c % *param;
                        let q = if 2u128 * u128::from(r) >= u128::from(*param) {
                            q0 + 1
                        } else {
                            q0
                        };
                        Some(q.max(1))
                    }
                    UnaryOp::Modulo => {
                        if *param == 0 {
                            return Err((2, "USAGE_ERROR"));
                        }
                        let r = c % *param;
                        if r == 0 {
                            None
                        } else {
                            Some(r)
                        }
                    }
                };
                if let Some(x) = v {
                    assert!(x >= 1);
                    out.insert(k, x);
                }
            }
            Ok(out)
        }
        Expr::Similarity { .. } => Err((2, "USAGE_ERROR")),
        Expr::Label { .. } => unreachable!("oracle_eval only evaluates non-label ASTs"),
    }
}

fn oracle_pipeline(
    e: &Expr,
    store: &HashMap<PathBuf, BTreeMap<u128, u64>>,
) -> Result<BTreeMap<u128, u64>, (i32, &'static str)> {
    oracle_static(e, 1)?;
    // Stage 2 leaf compatibility in left-to-right order.
    let mut first: Option<(u16, bool)> = None;
    for leaf in e.leaves() {
        if let Expr::Db(p) = leaf {
            if !p.exists() {
                return Err((4, "INPUT_INVALID"));
            }
            let info = rustkmer::database::pairs_io::read_db_summary_info(p)
                .map_err(|_| (4, "INPUT_INVALID"))?;
            let cur = (u16::from(info.kmer_size), info.canonical);
            match first {
                None => first = Some(cur),
                Some(prev) => {
                    if prev != cur {
                        return Err((4, "INPUT_INVALID"));
                    }
                }
            }
        }
    }
    oracle_eval(e, store)
}

fn without_clamp(e: &Expr) -> Expr {
    match e {
        Expr::Db(p) => Expr::Db(p.clone()),
        Expr::Count(p) => Expr::Count(p.clone()),
        Expr::Nary { op, args, .. } => Expr::Nary {
            op: *op,
            args: args.iter().map(without_clamp).collect(),
            clamp_min: false,
        },
        Expr::Unary {
            op, param, args, ..
        } => Expr::Unary {
            op: *op,
            param: *param,
            args: args.iter().map(without_clamp).collect(),
            clamp_min: false,
        },
        Expr::Label { op, param, args } => Expr::Label {
            op: *op,
            param: *param,
            args: args.iter().map(without_clamp).collect(),
        },
        Expr::Similarity { metric, args } => Expr::Similarity {
            metric: *metric,
            args: args.iter().map(without_clamp).collect(),
        },
    }
}

fn quote_raw_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    assert!(
        !s.contains('\''),
        "test temp path must not contain single quote"
    );
    format!("'{s}'")
}

fn ast_to_text(e: &Expr) -> String {
    match e {
        Expr::Db(p) => quote_raw_path(p),
        Expr::Count(p) => format!("count({})", quote_raw_path(p)),
        Expr::Nary { op, args, .. } => {
            let inner: Vec<String> = args.iter().map(ast_to_text).collect();
            format!("{}({})", op.as_str(), inner.join(", "))
        }
        Expr::Unary {
            op, param, args, ..
        } => {
            format!("{}({}, {})", op.as_str(), param, ast_to_text(&args[0]))
        }
        Expr::Label { op, param, args } => {
            if matches!(op, rustkmer::algebra::LabelOp::Popcount) {
                format!("popcount({}, {})", param, ast_to_text(&args[0]))
            } else if matches!(op, rustkmer::algebra::LabelOp::Not) {
                format!("label-not({})", ast_to_text(&args[0]))
            } else {
                let inner: Vec<String> = args.iter().map(ast_to_text).collect();
                format!("{}({})", op.as_str(), inner.join(", "))
            }
        }
        Expr::Similarity { metric, args } => {
            format!(
                "similarity({}, {}, {})",
                metric.as_str(),
                ast_to_text(&args[0]),
                ast_to_text(&args[1])
            )
        }
    }
}

fn gen_ast(
    rng: &mut SplitMix64,
    pool: &Pool,
    other_pools: &[&Pool],
    max_depth: usize,
    depth: usize,
) -> Expr {
    if depth >= max_depth || rng.below(100) < 25 {
        let p = &pool.files[rng.below(pool.files.len())].0;
        return Expr::Db(p.clone());
    }
    let use_unary = rng.below(100) < 55;
    if use_unary {
        let op = rng.pick(&UnaryOp::ALL);
        let param_choices = [
            0u64,
            1,
            2,
            3,
            5,
            17,
            255,
            256,
            65535,
            65536,
            70000,
            4_294_967_295,
            4_294_967_296,
            9_223_372_036_854_775_808,
        ];
        let mut param = rng.pick(&param_choices);
        if matches!(op, UnaryOp::Divide | UnaryOp::DivideRound | UnaryOp::Modulo) && param == 0 {
            param = rng.pick(&[1, 2, 3, 4, 7, 16, 100]);
        }
        let clamp_min = matches!(op, UnaryOp::Decrease) && rng.below(4) == 0;
        let child = gen_ast(rng, pool, other_pools, max_depth, depth + 1);
        return Expr::Unary {
            op,
            param,
            args: vec![child],
            clamp_min,
        };
    }
    let op = rng.pick(&NaryOp::ALL);
    let n = rng.below(5) + 1;
    let mut args = Vec::with_capacity(n);
    for _ in 0..n {
        if !other_pools.is_empty() && rng.below(20) == 0 {
            let p = other_pools[rng.below(other_pools.len())];
            args.push(Expr::Db(p.files[rng.below(p.files.len())].0.clone()));
        } else {
            args.push(gen_ast(rng, pool, other_pools, max_depth, depth + 1));
        }
    }
    let clamp_min = matches!(op, NaryOp::Subtract) && rng.below(3) == 0;
    Expr::Nary {
        op,
        args,
        clamp_min,
    }
}

fn random_ast_differential_suite(label: &str, iterations: usize, seed: u64) {
    let tmp = TempDir::new().unwrap();
    let mut rng = SplitMix64(seed);
    let pool_c = build_pool(tmp.path(), &format!("{label}_c"), 7, true, &mut rng, false);
    let pool_u = build_pool(tmp.path(), &format!("{label}_u"), 11, true, &mut rng, true);
    let pool_nc = build_pool(
        tmp.path(),
        &format!("{label}_nc"),
        7,
        false,
        &mut rng,
        false,
    );
    let pools = [&pool_c, &pool_u, &pool_nc];

    let mut store: HashMap<PathBuf, BTreeMap<u128, u64>> = HashMap::new();
    for p in &pools {
        for (path, map) in &p.files {
            store.insert(path.clone(), map.clone());
        }
    }

    let missing_path = tmp.path().join("missing_input_does_not_exist.rkdb");
    let mut ok_cases = 0usize;
    let mut err_cases = 0usize;

    for i in 0..iterations {
        let pool = pools[i % pools.len()];
        let mut ast = gen_ast(&mut rng, pool, &pools, 6, 1);

        // Inject deliberate errors in ~18% of cases.
        if i % 6 == 5 {
            match rng.below(6) {
                0 => {
                    ast = Expr::Unary {
                        op: UnaryOp::Divide,
                        param: 0,
                        args: vec![ast],
                        clamp_min: false,
                    };
                }
                1 => {
                    ast = Expr::Nary {
                        op: NaryOp::Sum,
                        args: vec![Expr::Db(missing_path.clone()), ast],
                        clamp_min: false,
                    };
                }
                2 => {
                    // Deliberately invalid clamp_min on non-subtract op.
                    ast = Expr::Unary {
                        op: UnaryOp::Increase,
                        param: 3,
                        args: vec![ast],
                        clamp_min: true,
                    };
                }
                3 => {
                    // k mismatch or canonical mismatch with another pool.
                    let other = if pool.k == pool_nc.k && pool.canonical != pool_nc.canonical {
                        &pool_nc
                    } else if pool.k == 7 {
                        &pool_u
                    } else {
                        &pool_c
                    };
                    ast = Expr::Nary {
                        op: NaryOp::Union,
                        args: vec![ast, Expr::Db(other.files[0].0.clone())],
                        clamp_min: false,
                    };
                }
                4 => {
                    ast = Expr::Unary {
                        op: UnaryOp::Modulo,
                        param: 0,
                        args: vec![ast],
                        clamp_min: false,
                    };
                }
                _ => {
                    ast = Expr::Nary {
                        op: NaryOp::Sum,
                        args: Vec::new(),
                        clamp_min: false,
                    };
                }
            }
        }

        let expected = oracle_pipeline(&ast, &store);
        let got = evaluate_to_sorted_vec(&ast, &Default::default());

        match (&expected, &got) {
            (Ok(exp_map), Ok((pairs, meta))) => {
                let got_map: BTreeMap<u128, u64> = pairs.iter().copied().collect();
                assert_eq!(
                    got_map.len(),
                    pairs.len(),
                    "{label} iter {i}: duplicate output keys"
                );
                for w in pairs.windows(2) {
                    assert!(w[0].0 < w[1].0, "keys not strictly increasing");
                }
                assert_eq!(
                    &got_map,
                    exp_map,
                    "{label} iter {i} AST: {}",
                    ast_to_text(&ast)
                );
                let ast_leaves = ast.leaves();
                if let Some(Expr::Db(first_p)) = ast_leaves.first() {
                    let info = rustkmer::database::pairs_io::read_db_summary_info(first_p).unwrap();
                    assert_eq!(meta.k, u16::from(info.kmer_size));
                    assert_eq!(meta.canonical, info.canonical);
                }
                ok_cases += 1;

                // Text roundtrip: valid ASTs must parse back to the identical AST via parse_expr.
                // (ast may contain an intentionally invalid error injection, so only compare when
                // oracle_static succeeded — in that case both are valid text trees.)
                if oracle_static(&ast, 1).is_ok() {
                    // Text grammar carries no clamp_min flag (SPEC §7.2); strip before text roundtrip.
                    let stripped = without_clamp(&ast);
                    let txt = ast_to_text(&stripped);
                    let parsed_txt = parse_expr(&txt).unwrap_or_else(|e| {
                        panic!("{label} iter {i} parse_expr failed on '{txt}': {e}")
                    });
                    assert_eq!(
                        parsed_txt, stripped,
                        "{label} iter {i} text roundtrip mismatch"
                    );
                    let (txt_pairs, _) = evaluate_to_sorted_vec(&parsed_txt, &Default::default())
                        .expect("eval reparsed text");
                    let (stripped_pairs, _) =
                        evaluate_to_sorted_vec(&stripped, &Default::default())
                            .expect("eval stripped");
                    assert_eq!(
                        txt_pairs, stripped_pairs,
                        "{label} iter {i} text AST value mismatch"
                    );
                }
            }
            (Err((exp_rc, exp_ec)), Err(e)) => {
                assert_eq!(
                    e.exit_code(),
                    Some(*exp_rc),
                    "{label} iter {i} exit code mismatch (expected {exp_ec}, got {e}) AST={}",
                    ast_to_text(&ast)
                );
                assert_eq!(
                    e.error_code(),
                    *exp_ec,
                    "{label} iter {i} error_code mismatch"
                );
                err_cases += 1;
            }
            (Ok(exp_map), Err(e)) => {
                panic!(
                    "{label} iter {i} expected Ok({} keys) but got error {e} AST={}",
                    exp_map.len(),
                    ast_to_text(&ast)
                );
            }
            (Err((exp_rc, exp_ec)), Ok(_)) => {
                panic!(
                    "{label} iter {i} expected Err({exp_rc}, {exp_ec}) but got Ok AST={}",
                    ast_to_text(&ast)
                );
            }
        }

        // On a quarter of iterations also exercise streaming atomic disk write (both v2 and v3),
        // verifying the v2 u32 width gate and pre-existing destination byte preservation on error.
        if i % 4 == 0 {
            let fmt = if (i / 4) % 2 == 0 { 2 } else { 3 };
            let out_path = tmp.path().join(format!("{label}_rand_out_{i}.rkdb"));
            let run_write = |path: &Path| {
                execute_to_path(
                    &ast,
                    path,
                    &Default::default(),
                    &OutputConfig {
                        format_version: Some(fmt),
                        overwrite: OverwritePolicy::AllowOverwrite,
                    },
                    label,
                )
            };

            let expected_write: Result<BTreeMap<u128, u64>, (i32, &'static str)> = match &expected {
                Err(ec) => Err(*ec),
                Ok(m) => {
                    let sum_counts: u128 = m.values().map(|&c| u128::from(c)).sum();
                    let exceeds_v2 = fmt == 2 && m.values().any(|&c| c > u64::from(u32::MAX));
                    let exceeds_v3_sum = fmt == 3 && sum_counts > u128::from(u64::MAX);
                    if exceeds_v2 || exceeds_v3_sum {
                        Err((5, "OVERFLOW"))
                    } else {
                        Ok(m.clone())
                    }
                }
            };

            match expected_write {
                Ok(m) => {
                    run_write(&out_path).unwrap_or_else(|e| {
                        panic!("{label} write iter {i} unexpected write error: {e}")
                    });
                    let disk = read_db_pairs_u64(&out_path).unwrap();
                    let disk_map: BTreeMap<u128, u64> = disk.into_iter().collect();
                    assert_eq!(disk_map, m, "{label} write iter {i} disk content mismatch");
                }
                Err((rc, ec)) => {
                    // Fresh path: no partial file allowed.
                    let err = run_write(&out_path).expect_err("write must fail");
                    assert_eq!(err.exit_code(), Some(rc), "{label} write iter {i} rc");
                    assert_eq!(err.error_code(), ec, "{label} write iter {i} ec");
                    assert!(!out_path.exists(), "partial file left on failure");

                    // Pre-existing file: must remain byte-identical.
                    fs::write(&out_path, b"PRE_EXISTING_SENTINEL").unwrap();
                    let err2 = run_write(&out_path).expect_err("write must fail on existing path");
                    assert_eq!(err2.exit_code(), Some(rc));
                    assert_eq!(
                        fs::read(&out_path).unwrap(),
                        b"PRE_EXISTING_SENTINEL",
                        "{label} write iter {i} pre-existing file modified on failure"
                    );
                }
            }
        }
    }

    assert!(
        ok_cases > iterations / 4,
        "{label}: too few ok cases: {ok_cases}"
    );
    assert!(err_cases > 10, "{label}: too few error cases: {err_cases}");
    println!(
        "[{label}] verified {iterations} random ASTs: {ok_cases} ok, {err_cases} expected errors"
    );
}

#[test]
fn random_ast_500_normal_u32_domain() {
    random_ast_differential_suite("normal_u32", 500, 0xC0FF_EE21_0000_0001);
}

#[test]
fn random_ast_500_u64_and_overflow_domain() {
    random_ast_differential_suite("u64_overflow", 500, 0xC0FF_EE21_0000_0002);
}

#[test]
fn random_ast_500_mixed_compat_and_nary() {
    random_ast_differential_suite("mixed_compat", 500, 0xC0FF_EE21_0000_0003);
}
