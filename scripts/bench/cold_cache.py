#!/usr/bin/env python3
"""No-root page-cache eviction for cold-cache benchmarking (D-03).

RESEARCH A2 / cold-cache protocol: passwordless sudo is unavailable on this
host, so the kernel's global cache-drop interface is not an option.
``evict(paths)`` uses
``os.fsync`` + ``os.posix_fadvise(fd, 0, 0, POSIX_FADV_DONTNEED)`` per file,
which drops clean page-cache pages without root.

``--self-test`` VERIFIES assumption A2 in the tracer rather than assuming it:
create a temp file under target/, read it fully (warm), assert via libc
``mincore`` that its pages are resident, evict, assert residency drops to 0,
print COLD-CACHE OK. Linux-only (mincore); exits non-zero with a clear message
if mincore is unavailable.
"""

import argparse
import ctypes
import os
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]


def evict(paths):
    """Evict each file's pages from the page cache (no root required)."""
    for p in paths:
        try:
            fd = os.open(str(p), os.O_RDONLY)
        except FileNotFoundError:
            # Output databases may not exist yet on the first repeat; skipping
            # a missing file is a no-op (human-scale cold-cache fix).
            continue
        try:
            # Flush first so DONTNEED can drop clean pages.
            os.fsync(fd)
            os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
        finally:
            os.close(fd)


def _mincore_residency(path):
    """Return (resident_pages, total_pages) of the file's page-cache residency.

    Uses libc mincore over a read-only private mapping (created via libc mmap
    so an O_RDONLY fd suffices); the mapping itself does not fault pages in,
    so this observes cache state without warming it.
    """
    libc = ctypes.CDLL("libc.so.6", use_errno=True)
    if not hasattr(libc, "mincore"):
        raise OSError("libc mincore unavailable (Linux-only self-test)")
    page_size = os.sysconf("SC_PAGE_SIZE")
    size = os.path.getsize(path)
    if size == 0:
        return 0, 0
    n_pages = (size + page_size - 1) // page_size
    length = n_pages * page_size
    libc.mmap.restype = ctypes.c_void_p
    libc.mmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int,
                          ctypes.c_int, ctypes.c_int, ctypes.c_long]
    libc.munmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    prot_read = 0x1
    map_private = 0x02
    fd = os.open(str(path), os.O_RDONLY)
    try:
        addr = libc.mmap(None, length, prot_read, map_private, fd, 0)
        if addr == ctypes.c_void_p(-1).value:  # MAP_FAILED
            err = ctypes.get_errno()
            raise OSError(err, os.strerror(err))
        try:
            vec = (ctypes.c_ubyte * n_pages)()
            rc = libc.mincore(ctypes.c_void_p(addr), ctypes.c_size_t(length), vec)
            if rc != 0:
                err = ctypes.get_errno()
                raise OSError(err, os.strerror(err))
            return sum(v & 1 for v in vec), n_pages
        finally:
            libc.munmap(ctypes.c_void_p(addr), length)
    finally:
        os.close(fd)


def self_test():
    bench_dir = REPO_ROOT / "target" / "benchmarks"
    bench_dir.mkdir(parents=True, exist_ok=True)
    path = bench_dir / "cold_cache_selftest.bin"
    payload = bytes(range(256)) * 16384  # 4 MiB, deterministic
    try:
        with open(path, "wb") as fh:
            fh.write(payload)
            fh.flush()
            os.fsync(fh.fileno())
        # Warm: read the whole file so every page is resident.
        with open(path, "rb") as fh:
            while fh.read(1 << 20):
                pass
        resident, total = _mincore_residency(path)
        if resident != total:
            print(f"COLD-CACHE FAIL: warm file not fully resident "
                  f"({resident}/{total} pages)", file=sys.stderr)
            return 1
        evict([path])
        resident_after, _ = _mincore_residency(path)
        if resident_after != 0:
            print(f"COLD-CACHE FAIL: residency after eviction = "
                  f"{resident_after}/{total} pages (expected 0)", file=sys.stderr)
            return 1
        print(f"mincore residency: warm={resident}/{total} pages -> "
              f"after posix_fadvise(DONTNEED)={resident_after}/{total} pages")
        print("COLD-CACHE OK")
        return 0
    except OSError as exc:
        print(f"COLD-CACHE FAIL: mincore/eviction unavailable: {exc} "
              "(Linux-only host + CI required)", file=sys.stderr)
        return 2
    finally:
        path.unlink(missing_ok=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--self-test", action="store_true",
                    help="prove eviction drops mincore residency to zero")
    ap.add_argument("paths", nargs="*", help="files to evict from page cache")
    args = ap.parse_args()
    if args.self_test:
        sys.exit(self_test())
    if not args.paths:
        ap.error("provide file paths to evict, or --self-test")
    evict(args.paths)
    print(f"evicted {len(args.paths)} file(s) from page cache")


if __name__ == "__main__":
    main()