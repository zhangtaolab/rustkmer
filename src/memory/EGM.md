# Memory Efficiency (`src/memory`)

## Overview
Memory-management utilities for large genomic datasets: size-thresholded memory
mapping with bookkeeping stats, a configurable memory budget, efficiency reporting
(target <10% overhead), and a page-based iterator for streaming large result sets.
Standalone helpers — the counting engines do not route through this manager.

## Interface
- `mod.rs` re-exports: `MemoryConfig`, `MemoryEfficiencyReport`, `MemoryManager`, `MemoryStats`, `PageIterator`, `DEFAULT_MEMORY_LIMIT`, `DEFAULT_PAGE_SIZE`, `MMAP_THRESHOLD` [src/memory/mod.rs:pub use].
- Constants: `MMAP_THRESHOLD = 100 MiB`, `DEFAULT_MEMORY_LIMIT = 1 GiB`, `DEFAULT_PAGE_SIZE = 10000` [src/memory/efficiency.rs:MMAP_THRESHOLD] [src/memory/efficiency.rs:DEFAULT_MEMORY_LIMIT] [src/memory/efficiency.rs:DEFAULT_PAGE_SIZE].
- `MemoryConfig { memory_limit, mmap_threshold, page_size, adaptive, force_mmap }` with `new()` and builder setters `with_memory_limit`, `with_mmap_threshold`, `with_page_size`, `with_adaptive`, `with_force_mmap`; `Default` uses the constants above, adaptive=true, force_mmap=false [src/memory/efficiency.rs:MemoryConfig] [src/memory/efficiency.rs:MemoryConfig::default].
- `MemoryStats { total_used, mapped_size, mapped_files, active_pages, peak_usage }` with `new()`, `update_peak(current_usage)`, `efficiency() -> f64` (mapped/total percent) [src/memory/efficiency.rs:MemoryStats] [src/memory/efficiency.rs:MemoryStats::update_peak] [src/memory/efficiency.rs:MemoryStats::efficiency].
- `MemoryManager`: `new(config)`, `stats() -> MemoryStats`, `should_mmap(file_size) -> bool`, `mmap_file(&Path) -> ProcessingResult<Mmap>`, `mmap_file_mut(&Path, size) -> ProcessingResult<MmapMut>`, `unmap_file(&Path)`, `cleanup_old_mappings(max_age) -> ProcessingResult<usize>`, `efficiency_report() -> MemoryEfficiencyReport` [src/memory/efficiency.rs:MemoryManager] [src/memory/efficiency.rs:MemoryManager::mmap_file] [src/memory/efficiency.rs:MemoryManager::mmap_file_mut] [src/memory/efficiency.rs:MemoryManager::unmap_file] [src/memory/efficiency.rs:MemoryManager::cleanup_old_mappings] [src/memory/efficiency.rs:MemoryManager::efficiency_report].
- `MemoryEfficiencyReport { config, current_stats, mapped_files_count, efficiency_percentage, overhead_percentage }` with `is_efficient()` and `print()` [src/memory/efficiency.rs:MemoryEfficiencyReport] [src/memory/efficiency.rs:MemoryEfficiencyReport::is_efficient] [src/memory/efficiency.rs:MemoryEfficiencyReport::print].
- `PageIterator<T: Clone>`: `new(items: Vec<T>, page_size)`, `next_page() -> Option<Vec<T>>`, `current_page()`, `total_pages()`, `has_next()`, `remaining_items()`; implements `Iterator<Item = Vec<T>>` via `next_page` [src/memory/efficiency.rs:PageIterator] [src/memory/efficiency.rs:PageIterator::next_page] [src/memory/efficiency.rs:PageIterator::next].

## Invariants
- `should_mmap` is true iff `force_mmap` or `file_size >= mmap_threshold`; `mmap_file` refuses files below the threshold with "File too small for memory mapping" [src/memory/efficiency.rs:MemoryManager::should_mmap] [src/memory/efficiency.rs:MemoryManager::mmap_file].
- `mmap_file_mut` enforces the budget before creating anything: `total_used + size > memory_limit` → "Memory limit exceeded" error [src/memory/efficiency.rs:MemoryManager::mmap_file_mut].
- Stats accounting: each successful map adds the file size to `total_used`/`mapped_size` and increments `mapped_files`, then updates `peak_usage`; `unmap_file`/`cleanup_old_mappings` subtract with `saturating_sub` (counters never underflow); unmapping an untracked path is a no-op `Ok(())` [src/memory/efficiency.rs:MemoryManager::mmap_file] [src/memory/efficiency.rs:MemoryManager::unmap_file] [src/memory/efficiency.rs:MemoryManager::cleanup_old_mappings].
- `efficiency()` returns 0.0 when `total_used == 0`; `is_efficient()` is true for zero usage, otherwise requires overhead < 10% and efficiency > 90% [src/memory/efficiency.rs:MemoryStats::efficiency] [src/memory/efficiency.rs:MemoryEfficiencyReport::is_efficient].
- Overhead estimate is bookkeeping-based: ~1 KB per mapping + ~64 bytes per active page, as a percentage of `mapped_size` (0.0 when nothing mapped) [src/memory/efficiency.rs:MemoryManager::calculate_overhead].
- `PageIterator` pages are clones of contiguous slices; `total_pages = len.div_ceil(page_size)`; the final page may be short; iteration ends with `None` after the last page [src/memory/efficiency.rs:PageIterator::new] [src/memory/efficiency.rs:PageIterator::next_page].
- Note: this module's `MemoryConfig` is distinct from `src/config`'s serde `MemoryConfig` (plain fields here vs `Option` fields there); both default to 1 GiB limit / 100 MiB threshold / 10000 page size [src/memory/efficiency.rs:MemoryConfig] [src/config/manager.rs:MemoryConfig].

## Side Effects
- File I/O: `mmap_file` opens the file read-only and creates an unsafe `memmap2::Mmap`; `mmap_file_mut` creates/truncates the file (`File::create` + `set_len(size)`) and creates an unsafe writable `MmapMut` — creating a writable mapping therefore creates or resizes the target file on disk [src/memory/efficiency.rs:MemoryManager::mmap_file] [src/memory/efficiency.rs:MemoryManager::mmap_file_mut].
- Shared mutable state: stats and the mapped-file registry live in `Arc<parking_lot::RwLock<…>>`; map/unmap/cleanup take write locks, reports take read locks [src/memory/efficiency.rs:MemoryManager].
- `unmap_file`/`cleanup_old_mappings` only drop registry entries and adjust counters; the actual OS mapping is released when the returned `Mmap`/`MmapMut` handle is dropped by the caller [src/memory/efficiency.rs:MemoryManager::unmap_file].
- Logging: `MemoryEfficiencyReport::print` emits through `log::info!` [src/memory/efficiency.rs:MemoryEfficiencyReport::print].

## Verification
- Run: `cargo test --offline --locked`
