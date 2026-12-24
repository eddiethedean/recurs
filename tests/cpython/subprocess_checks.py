"""Supervise multiprocessing workers even if the parent checks only liveness."""

import multiprocessing as mp
import time
from contextlib import contextmanager
from unittest.mock import patch


@contextmanager
def supervise(records, timeout=60):
    original = mp.process.BaseProcess.start
    children = []

    def start(child):
        original(child)
        children.append((child, time.monotonic()))

    try:
        with patch.object(mp.process.BaseProcess, "start", start):
            yield
    finally:
        for child, started in children:
            child.join(max(0, timeout - (time.monotonic() - started)))
            timed_out = child.is_alive()
            if timed_out:
                child.kill()
                child.join()
            records.append(
                {
                    "exitcode": child.exitcode,
                    "timeout": timed_out,
                    "seconds": time.monotonic() - started,
                }
            )


def check_children(records):
    if any(r["timeout"] or r["exitcode"] != 0 for r in records):
        raise RuntimeError(f"Child failed: {records}")
