"""The suite runner supervises this main-thread signal test in a fresh process."""

import signal

import recurs

sentinel = RuntimeError("interrupted in literal search")


def interrupt(*_):
    raise sentinel


# Long partial matches keep the VM busy without requiring a huge subject.
p = recurs.compile(b"a" * 4096 + b"b")
subject = b"a" * 250_000
signal.signal(signal.SIGALRM, interrupt)
signal.setitimer(signal.ITIMER_REAL, 0.02)
try:
    p.search(subject)
except RuntimeError as exc:
    if exc is not sentinel:
        raise
else:
    raise AssertionError("VM completed without delivering the pending exception")
finally:
    signal.setitimer(signal.ITIMER_REAL, 0)

assert p.fullmatch(p.pattern).span() == (0, len(p.pattern))
