---
last_mapped_commit: acd9989c42efcd49e9e60cbcc2325f60bdb6247b
last_mapped_at: 2026-12-20
---
# Codebase Concerns
**Analysis Date:** 2026-12-20

## Tech Debt

### TD-1: Streaming and prefix merges materialize the complete output in RAM (High)
- **Files**: `src/database/format.rs:1111-1170`, `src/database/format.rs:1382-1393`, `src/database/streaming_merge.rs:305-378`
- **Description**: Plain streaming iterates sorted chunks but pushes every merged pair into `sorted_kmers`, sorts that vector again, and builds an in-memory `RKDatabase`. Prefix merge writes a complete intermediate `.rkdb` and immediately deserializes every output record through `from_file_path`; both routes return the full representation before the caller saves it.
- **Impact**: Peak memory scales with total unique output rather than `chunk_size`; large merges can exhaust memory despite selecting an external route. Plain streaming also adds an unnecessary full sort.
- **Fix Approach**: Introduce an output-path/sink API that streams a header placeholder plus records to a same-directory temporary output and finalizes the header before atomic rename. Route CLI/Python output workflows through it, keep any compatibility wrapper explicitly bounded, remove the output vector/redundant sort, and add RSS-bounded large-merge tests.

### TD-2: Python packaging and test configuration block validation (High)
- **Files**: `pyo3/pyproject.toml:73-100`, `pyo3/src/lib.rs`, `.github/workflows/ci.yml:110-130`
- **Description**: Maturin combines `python-source = "."` with `module-name = "pyrustkmer._rustkmer"`, but the expected Python package directory is absent; the implementation is a Rust extension rooted at `pyo3/src/lib.rs`. CI runs `maturin build` in this directory, while pytest options unconditionally require `--cov-fail-under=80` for the compiled module.
- **Impact**: Package discovery can fail before wheel creation, and pytest can fail its coverage gate when tests skip because fixtures or the extension are unavailable. Python query/counting fixes therefore lack a reliable validation path.
- **Fix Approach**: Remove `python-source` for this pure-Rust extension (or add the intended package layout), install and import the built wheel in CI, generate test fixtures, and apply coverage thresholds only to a suite that exercises the extension.

### TD-3: The live tree fails the formatting gate (Medium)
- **Files**: `src/cli/commands/count.rs`, `tests/parallel_count_tests.rs`, `.github/workflows/ci.yml:28-37`
- **Description**: `cargo fmt --all --check` reports diffs in the two source/test files, while CI treats formatting as a required gate. `cargo test --locked` passes on the same working tree.
- **Impact**: A change set containing this tree fails CI before its tests can provide useful signal.
- **Fix Approach**: Apply `cargo fmt --all` in a dedicated formatting change and keep the check mandatory.

### TD-4: Public merge configuration contains a documented no-op (Medium)
- **Files**: `src/database/merge_config.rs:15-39`, `src/database/format.rs:1010-1095`
- **Description**: `MergeConfig::use_streaming` is accepted but ignored; routing uses `merge_mode`, the memory estimate, and `use_prefix_cache` instead.
- **Impact**: Library callers can request streaming through the boolean and silently receive another strategy, invalidating memory planning and performance comparisons.
- **Fix Approach**: Deprecate the boolean with a migration note, or map it into routing when `merge_mode` is unspecified. Test every public selector rather than only internal route helpers.

### TD-5: An orphan merge test module is excluded from compilation (Medium)
- **Files**: `src/database/mod.rs`, `src/database/merge_tests.rs`
- **Description**: `merge_tests.rs` is not declared by `database/mod.rs`. Its struct literals also do not match current `MergeConfig` fields, so simply declaring the module is insufficient.
- **Impact**: The file gives a false impression of merge coverage and accumulates API drift without compiler feedback.
- **Fix Approach**: Move still-valuable cases into compiled integration tests with current configuration constructors, then remove the orphan file.

### TD-6: Alternate storage/overflow implementations obscure the production contract (Medium)
- **Files**: `src/hash/overflow.rs`, `src/core/database/persistence.rs:64-99`, `src/core/mod.rs`, `src/database/format.rs`
- **Description**: `DiskOverflow` provides a separate spill representation with u32 counts, while `core::database::persistence` exposes a String-keyed directory format (JSON metadata plus custom binary records and u64 counts) alongside the canonical 20-byte `.rkdb` v2 path. Production counting and merging do not use these as a unified storage policy.
- **Impact**: Contributors can extend the wrong overflow or persistence path; key/count widths, overflow behavior, and on-disk compatibility differ by subsystem.
- **Fix Approach**: Identify one production persistence interface and either integrate the alternatives behind it or remove/explicitly mark experimental modules. Document supported key/count widths at the interface.

## Known Bugs

### BUG-1: Python counting joins sequence across `N` and other invalid bases (High)
- **Files**: `pyo3/src/counter.rs:281-283`, `pyo3/src/counter.rs:737-741`, `pyo3/src/counter.rs:797-801`, `pyo3/src/counter.rs:653-680`
- **Description**: `add_sequence`, FASTA, and FASTQ paths filter the sequence down to `A/C/G/T` before generating windows. CLI counting instead rejects windows whose original bytes cannot be encoded.
- **Trigger**: Count `AAAANAAAA` with `k=5`; Python can create a cross-`N` window from `AAAAAAAA`, whereas the CLI counts no valid window spanning the `N`.
- **Impact**: Python and CLI return different biological counts; invalid-base positions disappear instead of breaking k-mer windows.
- **Workaround**: Split input sequences on every non-ACGT character before passing them to Python.
- **Fix Approach**: Preserve original bytes and let the shared per-window encoder reject invalid windows. Add CLI/Python differential tests containing `N`, IUPAC ambiguity codes, and lowercase bases.

### BUG-2: `PyDatabase` memory-mapped queries always report zero (High)
- **Files**: `pyo3/src/database.rs:447-500`, `pyo3/src/database.rs:596-623`, `pyo3/tests/test_core.py:37-45`
- **Description**: The `MemoryMapped` match arm in `query_exact_impl` returns literal `0`. Construction also eagerly calls `RKDatabase::from_file_path`, so this mode neither performs direct queries nor avoids the full load.
- **Trigger**: Open a nonempty database with `LoadMode.MemoryMapped` and query a known present k-mer.
- **Impact**: `count == 0` and `found == false` for present data, with no error to distinguish the failure from a genuine miss.
- **Workaround**: Use `Preload` or `Lazy` and accept their memory cost.
- **Fix Approach**: Delegate to `DatabaseQuery::open(path, false)` or implement a validated on-disk binary search. Query known hits in every load mode, not just object construction.

### BUG-3: Prefix merge converts bucket selection but writes the unconverted key (High)
- **Files**: `src/database/prefix_cache_merge.rs:87-114`, `src/database/prefix_cache_merge.rs:244-267`
- **Description**: Mixed canonical inputs set the output canonical flag if any input is canonical. Splitting computes `processed_kmer` for bucket selection but serializes `entry.kmer`, so reverse-complement equivalents are not normalized or combined and a key can land outside the ordering represented by its bucket.
- **Trigger**: Prefix-cache merge of canonical and noncanonical databases containing reverse-complement forms of the same k-mer.
- **Impact**: Duplicate canonical keys, incorrect counts, and a globally unsorted output that breaks binary-search queries.
- **Workaround**: Use the non-prefix merge route for mixed canonical inputs.
- **Fix Approach**: Serialize `processed_kmer`, propagate canonicalization errors, and verify global ordering plus reverse-complement aggregation in mixed-mode tests.

### BUG-4: Prefix bucket failures are converted into overall success (High)
- **Files**: `src/database/prefix_cache_merge.rs:323-455`, `src/database/prefix_cache_merge.rs:472-496`, `src/database/prefix_cache_merge.rs:163-196`
- **Description**: Parallel bucket results are logged, but `merge_prefix_buckets` does not return an error when any result is `Err`; `external_sort_merge` proceeds to concatenation and returns `Ok(())`.
- **Trigger**: An I/O or allocation failure in one prefix bucket during prefix-cache merge.
- **Impact**: The CLI/Python caller can receive success for an incomplete database; missing prefixes are indistinguishable from true absence.
- **Workaround**: Avoid prefix-cache mode for critical merges; log inspection is not a reliable machine-readable safeguard.
- **Fix Approach**: Collect and return the first bucket error before concatenation, do not publish partial output, and add injected per-bucket failure tests.

### BUG-5: Prefix streaming batches can lose alignment and hide read failures (High)
- **Files**: `src/database/prefix_cache_merge.rs:763-794`, `src/database/prefix_cache_merge.rs:397-407`
- **Description**: `read_batch_from_file_sync` reads until at least 4,000,000 bytes without limiting the final read or carrying a partial 20-byte record. It then discards any trailing bytes and converts `Err(_)` into end-of-batch. With full 8192-byte reads, a batch reaches 4,005,888 bytes and leaves an 8-byte tail, so the next batch starts misaligned.
- **Trigger**: A streaming prefix bucket larger than one batch, or a non-EOF read error.
- **Impact**: Dropped records, garbage decoding after a batch boundary, or silent truncation while the merge continues.
- **Workaround**: Force prefix `memory` mode or use non-prefix merge for buckets exceeding the streaming threshold.
- **Fix Approach**: Read an exact whole-record batch (or retain a carry buffer), propagate all non-EOF errors, and reject trailing partial records. Test multiple batch sizes and short reads.

### BUG-6: Prefix streaming strands duplicate entries without emitting them (High)
- **Files**: `src/database/prefix_cache_merge.rs:691-735`
- **Description**: When a run's next entry equals `current_kmer`, its count is added but that entry is neither removed from the entry vector nor pushed onto the heap. No later operation advances that run.
- **Trigger**: Adjacent duplicate keys in a prefix shard, including a duplicate at a batch refill.
- **Impact**: The affected run and subsequent keys can disappear from output; normal unique-key writers narrow exposure but readers do not enforce uniqueness.
- **Workaround**: Normalize duplicate-containing inputs through the non-prefix merge route.
- **Fix Approach**: Always consume exactly one entry and push its successor; let the main equality branch aggregate duplicates. Add duplicates within a batch and across refill boundaries.

### BUG-7: Plain streaming leaks chunks when iterator setup fails (Medium)
- **Files**: `src/database/streaming_merge.rs:192-203`, `src/database/streaming_merge.rs:252-300`, `src/database/streaming_merge.rs:305-378`, `src/database/streaming_merge.rs:528-544`
- **Description**: `TempFileManager::take_files` removes paths from the manager that has `Drop` cleanup and transfers them into `ExternalMerger`, which has no `Drop` implementation. Cleanup resumes only in `StreamingMergeIterator::drop`; errors while opening or validating chunks before that iterator is constructed return early with no owner that deletes the files.
- **Trigger**: Sort at least one chunk, then encounter a truncated chunk, permission error, or first-record read error in `merge_sorted_chunks`; alternatively drop the merger after sorting without starting iteration.
- **Impact**: Failed merges leave sequence-derived chunks behind, growing temp-disk usage and extending data exposure even though normal iterator completion cleans up correctly.
- **Workaround**: Use a dedicated temporary directory and clean it after every failed or abandoned merge.
- **Fix Approach**: Give `ExternalMerger` RAII ownership as well (or a shared cleanup guard transferred to the iterator), make duplicate cleanup harmless, and inject setup failures after chunk creation.

### BUG-8: Empty on-disk queries underflow; batch queries convert errors to absence (High)
- **Files**: `src/database/query.rs:163-181`, `src/database/query.rs:219-234`
- **Description**: Disk binary search computes `total_kmers - 1` without an empty-database guard. `query_multiple` logs any individual error and returns count zero.
- **Trigger**: Query an empty sorted database with `preload=false`, or include an invalid k-mer in a batch query.
- **Impact**: Debug builds panic; release builds search an invalid range. Batch callers cannot distinguish malformed input/I/O failure from a true zero count.
- **Workaround**: Preload empty databases and validate every batch element independently.
- **Fix Approach**: Return `Ok(None)` immediately for zero entries and propagate batch errors (or return per-item `Result`). Add empty and invalid-item tests.

### BUG-9: In-memory `RKDatabase` queries ignore canonical mode (High)
- **Files**: `src/database/format.rs:596-642`, `src/database/query.rs:125-135`, `src/fuzzy/query.rs:474-489`
- **Description**: `DatabaseQuery` canonicalizes a query when the header requires it, but `RKDatabase::query_kmer` encodes and searches directly. Fuzzy querying works around this by trying a reverse complement separately.
- **Trigger**: Call `RKDatabase::query_kmer` with the reverse complement of a stored key in a canonical database.
- **Impact**: Public-library and subsystem results depend on which query API is used; present k-mers can return `None`.
- **Workaround**: Canonicalize the query before calling this API or use `DatabaseQuery`.
- **Fix Approach**: Share one header-aware query encoder between both APIs and test both orientations against the same database.

### BUG-10: `dump` uses the wrong v2 entry size and hides late read failures (Medium)
- **Files**: `src/cli/commands/dump.rs:132-190`, `src/database/format.rs:337-389`
- **Description**: Dump calculates 12-byte entries for v2 databases with k<=32, although `KmerEntry` always reads/writes 20 bytes. It then treats every `KmerEntry::read_from` error after the first record as a normal end-of-file and returns success.
- **Trigger**: Dump a standard v2 k<=32 database and observe the inflated calculated entry count; truncate it after at least one complete record and dump again.
- **Impact**: Diagnostics report impossible entry counts, and truncation or late I/O corruption can produce a partial dump reported as successful.
- **Workaround**: Export through `RKDatabase` and independently validate output record counts.
- **Fix Approach**: Use the shared v2 record-size constant, validate the remaining file length and header total before writing, and allow clean EOF only at the expected boundary. Propagate all other read errors and test k<=32 plus truncated tails.

### BUG-11: Wildcard-count overflow can bypass expansion limits (High)
- **Files**: `src/fuzzy/wildcard.rs:32-57`, `src/fuzzy/wildcard.rs:97-139`, `src/fuzzy/wildcard.rs:142-179`, `src/fuzzy/wildcard.rs:195-225`
- **Description**: Recursive, iterative, validation, and streaming paths calculate `4_usize.pow(wildcard_count)` without checked arithmetic before enforcing `max_variants`. On a 64-bit target, 32 wildcards overflow `usize`; debug builds panic and release arithmetic can wrap to a small value that passes the limit.
- **Trigger**: Expand or validate a query containing 32 or more `N` characters with a restrictive variant limit.
- **Impact**: A caller-controlled query can panic the process or bypass admission control and begin an effectively unbounded expansion instead of returning `TooManyVariants`.
- **Workaround**: Reject queries with excessive wildcard counts before calling any expansion/validation helper.
- **Fix Approach**: Use checked exponentiation or an early-exit checked multiplication against the configured limit, share that calculation across all helpers, and test 32/64-wildcard inputs in debug and release profiles.

### BUG-12: Count overflow behavior depends on the selected route (High)
- **Files**: `src/database/prefix_cache_merge.rs:560-570`, `src/database/prefix_cache_merge.rs:691-715`, `src/database/format.rs:1235-1245`, `src/database/streaming_merge.rs:503-515`, `src/hash/table.rs`
- **Description**: Prefix hash-map and streaming aggregation use plain `u32 +=`; in-memory/plain streaming routes use saturating aggregation, while counter insertion can report overflow. Release prefix merges wrap and debug builds panic.
- **Trigger**: Two or more records for one key whose counts sum above `u32::MAX`.
- **Impact**: Identical inputs produce wrapped, saturated, or failed results depending on route/build profile, compromising scientific reproducibility.
- **Workaround**: None preserves counts above the format's `u32` capacity; avoid merging saturated datasets.
- **Fix Approach**: Choose one explicit policy—prefer checked overflow with a diagnostic, or a versioned u64 format—and apply it in every route. Add boundary parity tests.

### BUG-13: `KmerCounterBuilder::max_count` does not reach the counter (Medium)
- **Files**: `src/hash/table.rs` (`KmerCounterBuilder::build`), `src/hash/table.rs` (`KmerCounter::insert`)
- **Description**: The builder stores `max_count`, but `build` constructs `KmerCounter::new(...)`, which uses the default maximum rather than the configured value.
- **Trigger**: Build a counter with a small maximum and insert beyond it.
- **Impact**: Public configuration silently fails to enforce the requested cap; tests and downstream memory/error assumptions are invalid.
- **Workaround**: Enforce the cap in caller code.
- **Fix Approach**: Pass the configured maximum into construction and test the exact boundary and overflow error.

### BUG-14: Legacy persistence cannot reliably validate the checksums it writes (Medium)
- **Files**: `src/core/database/persistence.rs:106-122`, `src/core/database/persistence.rs:326-375`, `src/core/database/persistence.rs:441-473`
- **Description**: The writer emits `checksum  filename` with two spaces, but validation uses `splitn(3, ' ')` and takes `parts[1]`, which is the empty field rather than the filename. The save path also generates checksums before writing `metadata.json`, so a new database omits metadata from its checksum set; the save/load test never calls `validate_checksums`.
- **Trigger**: Save with the default `checksum_enabled=true`, then call `validate_checksums` on the new directory.
- **Impact**: Integrity checking targets an empty path instead of recorded files and does not cover freshly written metadata, making the public checksum contract unreliable.
- **Workaround**: None within the legacy API; independently hash the data and metadata files.
- **Fix Approach**: Write metadata before calculating checksums, parse the exact two-space delimiter (or use an unambiguous serialization), and add save/validate/tamper roundtrip tests.

### BUG-15: Legacy persistence writes a hard-coded k-mer size and ignores it on load (Medium)
- **Files**: `src/core/database/persistence.rs:65-77`, `src/core/database/persistence.rs:127-175`, `src/core/database/persistence.rs:263-281`
- **Description**: Both binary writers store `21` in their k-mer-size header regardless of the `kmer_size` argument; the loader reads this value into `_kmer_size` and never compares it with metadata or record lengths.
- **Trigger**: Save with any k other than 21 and inspect the binary header, or provide records inconsistent with the JSON metadata.
- **Impact**: The alternate format is not self-consistent and cannot detect k/record mismatches from its own header, complicating interoperability and corruption diagnosis.
- **Workaround**: Trust only out-of-band metadata and validate every returned sequence length.
- **Fix Approach**: Pass the real k into both writers, validate header k against metadata and every decoded record, and test k values other than 21 plus malformed lengths.

### BUG-16: `RKDatabase::read_from` returns an empty database with a nonempty header (Medium)
- **Files**: `src/database/format.rs:546-557`, `src/database/format.rs:596-650`
- **Description**: The public reader parses only the header and returns `entries: Vec::new()` for every input, while retaining the header's original `total_kmers` and `unique_kmers`. It does not consume records or report that loading was deferred.
- **Trigger**: Call `RKDatabase::read_from` on a valid nonempty `.rkdb` byte stream, then call `query_kmer`, `all_kmers`, or inspect size versus entries.
- **Impact**: Library callers can observe present records as absent and contradictory metadata without an error; behavior differs from `from_file_path` on identical bytes.
- **Workaround**: Use `from_file_path` or the explicit header-only `read_header_of` API as appropriate.
- **Fix Approach**: Read exactly the declared records from the sequential reader after defensive length/cap validation, or replace this contract with explicit header-only and full-load methods. Add stream-versus-file parity tests.

### BUG-17: Multi-member gzip/BGZF inputs are silently truncated after the first member (High)
- **Files**: `src/io/fastq.rs:56-82`, `src/io/fasta.rs:63-90`, `pyo3/src/counter.rs:717-822`
- **Description**: Both shared compressed readers construct `flate2::read::GzDecoder`, which decodes one gzip member, rather than `MultiGzDecoder`. CLI and Python file-counting paths use these readers, and successful parsing of the first member hides all later records.
- **Trigger**: Count a FASTQ containing two concatenated gzip members with `AAAAAA` in the first and `CCCCCC` in the second at k=3. The live probe returned only `AAA 4` and exited successfully; the equivalent plain FASTQ returned `AAA 4` and `CCC 4`. BGZF uses the same multi-member gzip layout.
- **Impact**: Valid multi-member gzip and BGZF datasets silently produce incomplete k-mer counts with no warning, affecting both bindings.
- **Workaround**: Decompress multi-member/BGZF inputs to an uncompressed file with a multi-member-aware tool before counting.
- **Fix Approach**: Replace gzip construction with `MultiGzDecoder` in both shared readers and add FASTA/FASTQ tests whose second member contains a distinct required record; run parity tests through CLI and Python.

## Security Considerations

### SEC-1: Untrusted headers can request enormous allocations before file-size validation (High)
- **Files**: `src/database/format.rs:308-325`, `src/database/format.rs:469-485`, `src/database/query.rs:73-104`
- **Description**: Header validation checks selected fields but not `42 + total_kmers * 20 <= actual_file_len`. Both full loaders call `Vec::with_capacity(total_kmers)` before records are validated. Validation also accepts `kmer_size` through 127 although the encoding/storage contract is at most 64.
- **Risk**: A small malformed database can trigger huge allocation, abort, or excessive virtual-memory reservation; accepted files can be unqueryable.
- **Current mitigation**: Magic/version, nonzero k<=127, and `data_offset == 42` checks reject some malformed headers, and record reads propagate EOF; neither limits allocation from the declared total.
- **Recommendations**: Cap `kmer_size` at 64, checked-multiply/add the expected size, compare it with metadata before allocation, and cap initial capacity. Parse defensively even when the header claims more records.
- **Test Needed**: Tiny files with `total_kmers = u64::MAX`, k=65/127, truncated final records, and mismatched unique/total counts.

### SEC-2: Plain streaming temp files are created by predictable names in a shared directory (Medium)
- **Files**: `src/database/streaming_merge.rs:142-181`, `src/database/temp_lifecycle.rs:120-172`
- **Description**: Plain streaming uses PID/timestamp/counter names and `File::create`, which follows symlinks and does not request exclusive creation. The stale-directory sweeper only handles the separate prefix-merge directory scheme.
- **Risk**: In a hostile same-host temp namespace, pre-created paths/symlinks can redirect writes or expose derived genomic data; leaked files extend exposure.
- **Current mitigation**: PID/timestamp/counter naming reduces accidental collisions, and prefix merges use a separate private-directory/RAII scheme; plain streaming has no exclusive-create or private-directory guard.
- **Recommendations**: Place every merge route in a freshly created private temp directory, use `create_new(true)`, restrictive permissions, and RAII cleanup. Do not follow symlinks during cleanup.
- **Test Needed**: Pre-existing file and symlink collision tests plus permission checks on Unix.

### SEC-3: Public configuration mutates process environment without synchronization (Medium)
- **Files**: `src/config/manager.rs:497-535`
- **Description**: Public setters/removers call `std::env::set_var`/`remove_var` inside `unsafe` blocks. Environment mutation is process-global and can race other threads reading the environment.
- **Risk**: Library embedding in a multithreaded process can cause unsound behavior and surprising cross-component configuration changes.
- **Current mitigation**: Call sites use the Rust 2024 `unsafe` blocks required by the compiler, but no runtime lock or single-threaded initialization guard is enforced.
- **Recommendations**: Keep configuration in explicit process-local state and pass it to consumers. If environment compatibility is mandatory, serialize it before threads start and document/enforce that precondition.
- **Test Needed**: Concurrent configuration stress under ThreadSanitizer where supported, plus API tests showing no process-global mutation.

### SEC-4: Public mmap slice APIs rely on an external-file immutability invariant (Medium)
- **Files**: `src/io/mmap.rs:18-70`
- **Description**: Unsafe mapping exposes `&[u8]` slices into a file that other processes can modify or truncate. Safe constructor/method signatures do not express that invariant.
- **Risk**: External mutation can invalidate Rust's slice assumptions and produce process crashes or undefined behavior for library users.
- **Current mitigation**: `MemoryMappedFile` requests a read-only mapping and exposes read-only slices; it does not prevent another process from changing or truncating the underlying file.
- **Recommendations**: Prefer owned reads for mutable/untrusted files, or isolate mapping behind an API that validates file lifetime and clearly marks the unsafe contract. Avoid exposing long-lived slices.
- **Test Needed**: Concurrent truncate/write tests and documented platform-specific behavior.

### SEC-5: Legacy record lengths drive unchecked allocation (High)
- **Files**: `src/core/database/persistence.rs:197-236`, `src/core/database/persistence.rs:263-281`
- **Description**: The alternate loader trusts a record's u32 `kmer_len` and immediately allocates `vec![0u8; kmer_len as usize]`; it does not bound the value by the expected k, metadata, or remaining file length. `load_kmer_database` does not validate checksums before this parse.
- **Risk**: A tiny malformed input can request roughly 4 GiB for one record, causing allocation failure/process abort or severe memory pressure before a normal parse error.
- **Current mitigation**: Metadata `unique_kmers` is compared with the decoded map only after every record has been allocated/read; checksum validation is available as a separate function but is not called by this loader.
- **Recommendations**: Validate k and record length before allocation, reject lengths inconsistent with metadata and remaining bytes, and use bounded streaming reads.
- **Test Needed**: A short file declaring `kmer_len = u32::MAX`, inconsistent header/metadata k, and truncated payloads; assert a prompt error without large allocation.

## Performance Bottlenecks

### PERF-1: Python file counting is serial despite a `threads` option (High)
- **Files**: `pyo3/src/counter.rs:128-158`, `pyo3/src/counter.rs:488-577`, `pyo3/src/counter.rs:717-822`
- **Evidence**: File loops call `process_sequence_on_counter` serially; that helper performs a serial window loop. `threads` initializes/configures Rayon but no parallel iterator processes records. Repeated global-pool initialization also leaves the first pool configuration in force.
- **Impact**: Adding workers releases the GIL but does not parallelize the actual file-count workload; result-equivalence tests can pass without measuring speedup.
- **Fix Approach**: Use bounded parallel record/chunk processing with deterministic reductions and a per-operation pool. Benchmark worker scaling and assert parallel speedup on a sufficiently large input.

### PERF-2: Statistics build an expensive digest and an unbounded dense distribution (High)
- **Files**: `src/database/stats.rs:76-126`, `src/database/stats.rs:167-228`
- **Evidence**: Every entry replaces the digest through `merge_unsorted(vec![count as f64])`, and detailed output fills every integer bin in `min_count..=max_count` regardless of `max_bins`.
- **Impact**: Large databases incur high per-entry digest cost; one very large count can make the distribution vector enormous even with few distinct keys.
- **Fix Approach**: Build the exact count histogram once and derive quantiles from sorted occupied bins, or batch digest input. Emit sparse/bucketed ranges with a hard bin cap.

### PERF-3: Analysis commands buffer entire text inputs before parsing (Medium)
- **Files**: `src/cli/commands/profile.rs:11-17`, `src/cli/commands/smudgeplot.rs:45-54`, `src/profile/histogram.rs:68-108`, `src/smudgeplot/smu.rs:48-107`
- **Evidence**: Profile hashes the complete histogram and then reads it again with `read_to_string`; SMU input is also read into one String. Parsing then builds separate histogram/pair maps while the full text allocation remains in scope.
- **Impact**: Large dense histograms or pair tables require the complete file plus parsed representations in memory, and profile performs two full input reads before model fitting.
- **Fix Approach**: Parse from `BufRead` line streams, compute provenance hashes in the same pass (or use a streaming tee), and avoid retaining source text after parsing. Benchmark large sparse and dense inputs.

### PERF-4: Optimized prefix extraction clones the full database (High)
- **Files**: `src/database/prefix_query_optimized.rs:235-310`, `pyo3/src/database.rs:935-952`
- **Evidence**: Extraction reloads an `RKDatabase` and copies every entry into a new `all_kmers` vector before filtering a prefix.
- **Impact**: A narrow prefix query reads and allocates for the whole database, undermining the purpose of optimized extraction.
- **Fix Approach**: Stream records and filter by encoded prefix, or use sorted lower/upper bounds when the format guarantees order. Avoid cloning the source vector.

### PERF-5: Prefix streaming uses quadratic buffer removal and whole-file concatenation reads (Medium)
- **Files**: `src/database/prefix_cache_merge.rs:691-735`, `src/database/prefix_cache_merge.rs:823-849`
- **Evidence**: Every emitted item calls `Vec::remove(0)`, shifting the remaining batch; final concatenation reads each merged prefix file completely into memory before writing it.
- **Impact**: CPU grows quadratically within batches and peak memory grows with the largest merged bucket.
- **Fix Approach**: Store per-file cursors or `VecDeque`, and copy final files with a fixed-size buffer/`io::copy`.

## Fragile Areas

### FRAG-1: Three merge implementations implement different semantics (High)
- **Files**: `src/database/format.rs:1010-1175`, `src/database/streaming_merge.rs`, `src/database/prefix_cache_merge.rs`
- **Why Fragile**: Routing selects in-memory, plain streaming, or prefix cache, but canonicalization, overflow, temp ownership, error propagation, and output materialization differ among them.
- **Safe Change Pattern**: Define shared merge invariants and record reader/writer primitives, then change one route at a time behind differential tests covering all routing selectors.
- **Test Coverage**: Parity tests cover ordinary data, but fault injection, multi-batch prefix streaming, duplicate shards, mixed canonical inputs, and overflow boundaries are missing.

### FRAG-2: Concurrent counter merge can leave a partially poisoned accumulator (High)
- **Files**: `src/hash/table.rs` (`KmerCounter::merge` and `merge_from_iter`)
- **Why Fragile**: The API accepts `&self` and drains another map shard-by-shard. Concurrent readers/writers can observe partial state, and an overflow partway through leaves earlier keys merged.
- **Safe Change Pattern**: Require exclusive ownership or external synchronization, prevalidate capacity/overflow where feasible, and document non-transactional behavior if retained.
- **Test Coverage**: Ordinary merge tests exist; deterministic concurrent-access and mid-merge overflow/rollback tests are missing.

### FRAG-3: Header parsing and validation are duplicated across readers (Medium)
- **Files**: `src/database/format.rs`, `src/database/query.rs`, `src/database/streaming_merge.rs`, `src/cli/commands/dump.rs`
- **Why Fragile**: Readers separately seek, validate offsets, trust counts, and decode records; dump already diverges on v2 record-size calculation and late-error handling.
- **Safe Change Pattern**: Centralize `open -> read/validate header -> validate file length -> record stream` and make every command use it.
- **Test Coverage**: Canonical offset and endian regressions exist; a shared malformed-file corpus across every reader does not.

### FRAG-4: CLI and Python have independent sequence ingestion behavior (High)
- **Files**: `src/io/fasta.rs`, `src/io/fastq.rs`, `src/cli/commands/count.rs`, `pyo3/src/counter.rs`
- **Why Fragile**: CLI uses `rust-bio` readers and original-byte windows; Python hand-parses FASTQ by line number and filters invalid characters before counting.
- **Safe Change Pattern**: Route both surfaces through one sequence-window/counting contract, preserving parser-specific I/O only at the edge.
- **Test Coverage**: Rust parser tests and Python API tests exist separately; ambiguous-base and malformed-FASTQ differential fixtures are absent.

## Scaling Limits

### SCALE-1: Counting has no hard memory budget or spill path (High)
- **Files**: `src/hash/table.rs`, `src/hash/overflow.rs`, `src/cli/commands/count.rs`
- **Current Capacity**: One process holds distinct keys in sharded `DashMap`; dense mode covers k<=32 and general keys cover k<=64. The separate disk-overflow implementation is not the production admission policy.
- **Limit**: Distinct-kmer growth continues until allocator/system failure; a thread count or input-size estimate is not a resident-set bound.
- **Scaling Path**: Add measured per-shard admission, deterministic disk spill/final merge, and clear errors before OOM. Expose actual peak RSS.

### SCALE-2: Every merge route has an unbounded output-sized phase (High)
- **Files**: `src/database/format.rs:1111-1170`, `src/database/format.rs:1382-1393`, `src/database/prefix_cache_merge.rs:560-622`, `src/database/prefix_cache_merge.rs:841-846`
- **Current Capacity**: In-memory/plain streaming collect all unique output pairs in a vector; prefix memory mode collects a whole bucket and finalization reads one whole merged bucket before the complete intermediate output is deserialized into an `RKDatabase`.
- **Limit**: `max_memory_usage` controls route selection, not actual peak RSS or disk availability. A `(u128,u32)` in-memory pair occupies 32 bytes because of alignment, versus 20 bytes on disk, before container overhead.
- **Scaling Path**: Stream final output in bounded buffers, enforce bucket budgets, and preflight output/temp disk requirements.

### SCALE-3: Counts and total record numbers have format-width ceilings (High)
- **Files**: `src/database/format.rs:328-389`, `src/hash/table.rs`
- **Current Capacity**: Each record stores a u128 key and u32 count; header totals are u64. Individual counts above `u32::MAX` cannot be represented.
- **Limit**: Insertion/merge can error, saturate, panic, or wrap depending on path; no route preserves larger counts.
- **Scaling Path**: Standardize checked overflow now and design a versioned wider-count format for datasets that need it.

### SCALE-4: Prefix bucketing is vulnerable to skew (Medium)
- **Files**: `src/database/prefix_cache_merge.rs:213-278`, `src/database/prefix_cache_merge.rs:395-407`, `src/database/prefix_cache_merge.rs:796-799`
- **Current Capacity**: Eight low prefix bits select 256 buckets; bucket size follows sequence composition and canonical-key distribution.
- **Limit**: A dominant prefix creates one very large shard/bucket, serializes a substantial merge, and defeats average-size memory estimates.
- **Scaling Path**: Add adaptive recursive partitioning or range splitting for oversized buckets and enforce per-bucket resource budgets.

### SCALE-5: Python load modes multiply full-database memory (High)
- **Files**: `pyo3/src/database.rs:447-524`
- **Current Capacity**: Every mode first loads all entries. `Preload` also builds a `BTreeMap`; `Lazy` builds a second sorted tuple vector; `MemoryMapped` retains the loaded database.
- **Limit**: Memory-saving mode names do not provide a small-memory open path, and large databases can require multiple full representations.
- **Scaling Path**: Open headers without preloading, use on-disk queries for lazy/mmap modes, and avoid duplicate owned indexes unless explicitly requested.

### SCALE-6: Histogram output grows with maximum count, not occupied bins (High)
- **Files**: `src/cli/commands/histogram.rs:21-23`, `src/cli/commands/histogram.rs:74-99`, `src/cli/commands/histogram.rs:101-148`, `src/cli/commands/profile.rs:11-17`
- **Current Capacity**: The database scan builds a sparse `BTreeMap`, but `write_histogram` emits every integer coverage from 1 through `max_coverage`, including zero-frequency rows. Counts are u32, and profile subsequently reads the complete text histogram into memory.
- **Limit**: One extremely high-count entry can turn a tiny database into billions of output lines, consuming time and disk and making downstream profile input enormous; there is no output-row cap or admission check.
- **Scaling Path**: Support sparse histogram output with consumers treating omitted bins as zero, or require an explicit coverage cutoff plus an overflow bin. Preflight estimated rows/bytes and reject unreasonable output before creation.

### SCALE-7: Smudgeplot pair extraction retains multiple full-database representations (High)
- **Files**: `src/smudgeplot/pairs.rs:54-67`, `src/smudgeplot/pairs.rs:69-157`, `src/smudgeplot/pairs.rs:190-196`, `src/cli/commands/smudgeplot.rs:24-44`
- **Current Capacity**: Database mode preloads the complete `RKDatabase`, builds a canonical `BTreeMap`, then creates and sorts an oriented vector with up to two entries per canonical class plus a degree vector. The implementation walks Hamming-1 pairs twice without storing every edge, which bounds the default path's edge memory; however, `oriented_pair_counting=false` additionally retains a `BTreeSet` of physical pairs for deduplication.
- **Limit**: Baseline memory requires several input-sized representations, while non-oriented deduplication can grow with pair count. CPU and the optional pair set remain degree-sensitive, with no input/pair admission budget or spill path.
- **Scaling Path**: Partition canonical/oriented keys and aggregate spills externally; replace pair-set deduplication with a streaming canonical ordering scheme and expose explicit resource limits.

## Dependencies at Risk

### DEP-1: Dependency resolution is not reproducible for release artifacts (Medium)
- **Files**: `.gitignore:4-7`, `.gitignore:109-113`, `Cargo.toml`, `pyo3/Cargo.toml`, `.github/workflows/ci.yml`
- **Risk**: Both lockfiles exist locally but are untracked and ignored. CI uses stable Rust without an MSRV, so fresh resolution can change transitive versions and compiler requirements between builds.
- **Impact**: Release wheels/binaries and local verified results are not guaranteed to use the same dependency graph.
- **Migration plan**: Commit appropriate binary/extension lockfiles, use locked builds for releases, and test an explicit MSRV plus stable. Update dependencies through reviewed lockfile changes.

### DEP-2: Compression/format detection is extension-only and differs by binding (Medium)
- **Files**: `src/io/fasta.rs`, `src/io/fastq.rs`, `pyo3/src/counter.rs:717-822`, `Cargo.toml:137-138`
- **Risk**: Gzip/Bzip2/XZ selection comes from the filename; BGZF has no distinct handling and gzip uses a single-member decoder. Zstandard is not recognized. Python bypasses `rust-bio` parsing and interprets FASTQ by line number.
- **Impact**: Multi-member gzip/BGZF is silently truncated, while other mislabeled or unsupported inputs produce inconsistent errors—and in the Python line parser, potentially arbitrary sequence-like bytes—rather than one validated rejection.
- **Migration plan**: Use shared magic-byte compression detection, explicitly reject unsupported formats, and share record parsing/validation across bindings.

### DEP-3: The digest dependency is used in a pathological per-entry pattern (Medium)
- **Files**: `Cargo.toml` (`tdigest`), `src/database/stats.rs:76-126`
- **Risk**: Rebuilding the digest through a one-element `merge_unsorted` vector for every value puts digest merging in the full-database hot loop.
- **Impact**: Statistics runtime scales poorly and detailed mode adds a separate memory blow-up.
- **Migration plan**: Replace this usage with an exact sparse count histogram or a supported bulk/batched digest workflow; benchmark before selecting a replacement.

## Missing Critical Features

### FEAT-1: Atomic database publication
- **Files**: `src/database/format.rs:559-583`, `src/database/format.rs:689-693`, `src/cli/commands/count.rs`
- **Problem**: `File::create(path)` truncates the destination before the header and entries finish writing. Write/flush failure leaves a partial file at the requested output path and can destroy an existing database.
- **Blocks**: Safe retries, reliable automation, and trustworthy merge/count outputs.
- **Implementation Sketch**: Write to a same-directory temporary file, flush and sync, validate the record count, then atomically rename. Preserve the old destination on failure and test injected writer failures.

### FEAT-2: Resource admission for counting and merge output
- **Files**: `src/cli/commands/count.rs`, `src/database/format.rs:1010-1175`, `src/database/prefix_cache_merge.rs`
- **Problem**: No hard RSS budget, output-size admission, temp/output free-space preflight, or spill-based counter protects large jobs.
- **Blocks**: Reliable operation on datasets larger than RAM or available scratch space.
- **Implementation Sketch**: Add a resource plan before execution, bounded data flow throughout finalization, and actionable errors identifying required versus available resources.

### FEAT-3: Real memory observability
- **Files**: `src/database/stats.rs`, `src/database/merge_config.rs:73-129`, `src/cli/commands/benchmark.rs`, `src/fuzzy/performance.rs`
- **Problem**: Several public memory/peak fields default to zero or `None`, while route selection and performance claims depend on memory behavior.
- **Blocks**: Verifying memory budgets, detecting regressions, and choosing a safe route from telemetry.
- **Implementation Sketch**: Sample process RSS and allocator estimates at defined phases, label estimated versus measured values, and expose them consistently in CLI/Python/benchmark output.

## Test Coverage Gaps

### GAP-1: Python behavior is not exercised after the wheel build (High)
- **Files**: `.github/workflows/ci.yml:110-130`, `pyo3/tests/conftest.py:11-89`, `pyo3/tests/test_core.py:37-45`
- **Risk**: Broken or divergent Python behavior can ship without a known-hit assertion.
- **Priority**: High
- **What's not tested**: CI runs `maturin build` but never installs/imports the wheel or runs pytest. Database fixtures point to absent `python/tests/test_data` files and skip when unavailable; memory-mapped tests construct objects without querying hits.
- **Add Test**: Install and import the wheel in CI, generate tiny fixtures during tests, forbid unexpected skips for core tests, and assert known-hit results for every load mode.

### GAP-2: Prefix-cache failure and boundary matrix (High)
- **Files**: `src/database/prefix_cache_merge.rs`, `tests/merge_route_parity_tests.rs`
- **Risk**: Prefix-specific data loss and partial-success bugs can pass ordinary parity fixtures.
- **Priority**: High
- **What's not tested**: Multi-batch streams, short reads, non-EOF errors, per-bucket write failures, duplicate runs, mixed canonical inputs, and count overflow.
- **Add Test**: Parameterize record/batch boundaries and inject readers/writers that fail deterministically; compare exact output with a simple reference merge and require errors instead of partial success.

### GAP-3: CLI/Python ambiguous-sequence, compression, and threading parity (High)
- **Files**: `pyo3/src/counter.rs`, `src/io/fasta.rs`, `src/io/fastq.rs`, `tests/parallel_count_tests.rs`, `pyo3/tests/test_counter.py`
- **Risk**: Ambiguous/compressed inputs can silently miscount, and a serial implementation can satisfy thread-count result tests without scaling.
- **Priority**: High
- **What's not tested**: Cross-`N` windows, IUPAC codes, lowercase handling, malformed FASTQ, multi-member gzip/BGZF records, and measured worker scaling. Existing parallel tests emphasize identical results, which serial execution also satisfies.
- **Add Test**: Generate ambiguous and multi-member-gzip corpora and compare CLI and Python exact maps against plain input; add a large benchmark/test hook proving work is distributed across the requested pool.

### GAP-4: Defensive database-reader and legacy-integrity corpus (High)
- **Files**: `src/database/format.rs`, `src/database/query.rs`, `src/database/streaming_merge.rs`, `src/cli/commands/dump.rs`, `src/core/database/persistence.rs:263-375`
- **Risk**: Malformed files can trigger excessive allocation, false absence, partial output, or ineffective integrity checks.
- **Priority**: High
- **What's not tested**: Empty on-disk query, forged huge totals, invalid k>64, short/trailing records, dump's k<=32 entry-size calculation and late EOF errors, direct canonical `RKDatabase` reverse-complement lookup, `RKDatabase::read_from` stream/file parity, legacy u32 record lengths, non-21 k headers, and checksum validate/tamper roundtrips.
- **Add Test**: Run shared malformed/small valid fixtures through every reader and query API; assert identical acceptance/rejection and exact counts. Separately assert legacy checksum validation covers both files and rejects tampering without large allocations.

### GAP-5: Limit and overflow boundaries (High)
- **Files**: `src/fuzzy/wildcard.rs`, `src/hash/table.rs`, `src/database/prefix_cache_merge.rs`
- **Risk**: Limit bypasses and route-dependent overflow can panic, wrap, or return unbounded results at exact boundaries.
- **Priority**: High
- **What's not tested**: Wildcard exponent overflow at 32/64 positions in debug and release builds, builder max-count enforcement, and sums at `u32::MAX` and `u32::MAX + 1` across all merge routes/build profiles.
- **Add Test**: Table-driven boundary assertions for early limit errors, result length, overflow error type, memory cap, and identical merge semantics.

### GAP-6: Output and temporary-file failure injection (High)
- **Files**: `src/database/format.rs`, `src/database/streaming_merge.rs`, `src/database/temp_lifecycle.rs`
- **Risk**: I/O failures can destroy an existing destination or leave sensitive temporary records and unsafe symlink behavior undetected.
- **Priority**: High
- **What's not tested**: Disk-full/short-write behavior, preservation of an existing destination, temp cleanup after success/error/drop, and symlink collisions.
- **Add Test**: Use failing writers and private temp directories to assert no partial publication and no leftover files; add Unix-specific symlink/permission cases.

### GAP-7: Resource ceilings are not enforced by tests (Medium)
- **Files**: `src/database/stats.rs`, `src/cli/commands/count.rs`, `src/database/format.rs`, `pyo3/src/database.rs`, `src/cli/commands/histogram.rs`, `src/smudgeplot/pairs.rs`
- **Risk**: Genome-scale jobs can exhaust RAM/disk or produce pathological output without an enforced failure boundary.
- **Priority**: Medium
- **What's not tested**: Peak RSS for large distinct counts/merges/load modes, sparse distribution with an extreme maximum count, histogram output-byte admission, smudgeplot memory under dense pair relationships and non-oriented deduplication, and prefix-skew behavior.
- **Add Test**: Add opt-in large-job integration tests with external RSS/disk measurement, strict row/bin/pair caps, skewed inputs, and explicit resource-limit failures that leave no published partial output.

---
*Concerns audit: 2026-12-20*
