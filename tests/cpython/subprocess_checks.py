"""Supervise multiprocessing workers even if the parent checks only liveness."""

import multiprocessing as mp
import time
from contextlib import contextmanager
from multiprocessing.connection import wait
from threading import Thread
from unittest.mock import patch


@contextmanager
def supervise(records, timeout=60):
    original = mp.process.BaseProcess.start
    children = []

    def monitor(child, started, record):
        remaining = max(0, timeout - (time.monotonic() - started))
        # Observe the sentinel without racing the parent's join/waitpid.
        expired = not wait([child.sentinel], remaining)
        record.update(timeout=expired, seconds=time.monotonic() - started)
        if expired:
            child.kill()

    def start(child):
        original(child)
        record = {}
        watcher = Thread(target=monitor, args=(child, time.monotonic(), record))
        children.append((child, watcher, record))
        watcher.start()

    try:
        with patch.object(mp.process.BaseProcess, "start", start):
            yield
    finally:
        for child, watcher, record in children:
            watcher.join()
            child.join()
            record["exitcode"] = child.exitcode
            records.append(record)


def check_children(records):
    if any(r["timeout"] or r["exitcode"] != 0 for r in records):
        raise RuntimeError(f"Child failed: {records}")
