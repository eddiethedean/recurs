"""One isolated interpreter per suite. Only the test module sees redirected imports."""

import ast
import importlib.util
import json
import multiprocessing
import re
import sys
import unicodedata
import unittest
from importlib import import_module, metadata
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from report import owner
from subprocess_checks import check_children, supervise


class Routing:
    """Trace package operations through helpers without counting unittest's own regexes."""

    def __init__(self, target=None, *, isolated=False):
        self.isolated = isolated
        self.package = getattr(target, "__name__", "recurs")
        # Public operations can also be re-exported from another module.
        self.entry_points = (
            {
                fn.__code__
                for name, fn in vars(target).items()
                if not name.startswith("_") and hasattr(fn, "__code__")
            }
            if target is not None
            else set()
        )
        self.calls = set()
        self.fallbacks = set()

    def trace(self, frame, event, func):
        if event == "call":
            caller = frame.f_back
            module = frame.f_globals.get("__name__", "")
            name = frame.f_code.co_name
        elif event == "c_call":
            caller = frame
            module = getattr(func, "__module__", "") or ""
            name = func.__name__
            if isinstance(getattr(func, "__self__", None), re.Pattern):
                module = "re"
        else:
            return
        if caller is None:
            return
        if module.split(".")[0] == self.package:
            self.calls.add(name)
            return
        if module.split(".")[0] == "re" and name in {
            "_compile",
            "compile",
            "search",
            "match",
            "prefixmatch",
            "fullmatch",
            "findall",
            "finditer",
            "split",
            "sub",
            "subn",
            "escape",
            "scanner",
        }:
            if self.isolated or caller.f_globals.get("__name__") == "test.test_re":
                self.fallbacks.add(name)
                return
            # An external helper may sit between the public operation and re.
            # The test frame alone is insufficient: assertRegex uses re too.
            while caller is not None:
                if (
                    caller.f_code in self.entry_points
                    or caller.f_globals.get("__name__", "").split(".")[0]
                    == self.package
                ):
                    self.fallbacks.add(name)
                    break
                caller = caller.f_back

    def check(self, key, passed):
        if self.fallbacks:
            raise RuntimeError(f"{key}: stdlib regex fallback {self.fallbacks}")
        if passed and owner(key) == "mixed":
            required = {
                "test_dealloc": {"finditer"},
                "test_pickling": {"compile"},
                "test_re_groupref_overflow": {"compile", "sub"},
                "test_repeat_minmax_overflow_maxrepeat": {"match", "compile"},
            }[key.rsplit(".", 1)[1]]
            if missing := required - self.calls:
                raise RuntimeError(f"{key}: missing package calls {missing}")


def probe_operations(target):
    """Exercise public calls without unittest helpers, including indirect delegation."""
    operations = {
        "compile": ("a",),
        "escape": ("a",),
        "sub": ("a", "b", "a"),
        "subn": ("a", "b", "a"),
    }
    for name in ("search", "match", "fullmatch", "findall", "finditer", "split"):
        operations[name] = ("a", "a")
    if sys.version_info >= (3, 15):
        operations["prefixmatch"] = ("a", "a")
    probes = [(name, args, {}) for name, args in operations.items()]
    probes.extend(
        [
            ("fullmatch", ("[a-c]+", "ABC"), {"flags": target.I}),
            ("fullmatch", (b"a", b"a"), {}),
            ("compile", (b"a",), {}),
        ]
    )
    for name, args, kwargs in probes:
        routing = Routing(isolated=True)
        previous = sys.getprofile()
        sys.setprofile(routing.trace)
        try:
            result = getattr(target, name)(*args, **kwargs)
            if name == "compile":
                result.search(args[0])
            if name == "finditer":
                list(result)
        except target.UnsupportedFeature:
            pass
        finally:
            sys.setprofile(previous)
        routing.check(name, False)


class Results(unittest.TestResult):
    def __init__(self, target):
        super().__init__()
        self.target = target
        self.cases = {}

    def startTest(self, test):
        super().startTest(test)
        key = test.id()
        if key in self.cases:
            raise RuntimeError(f"Duplicate ID {key}")
        self.row = self.cases[key] = {"status": "pass", "children": [], "details": []}
        self.guard = supervise(self.row["children"])
        self.guard.__enter__()
        if self.target is not re:
            self.routing = Routing(self.target)
            self.previous_profile = sys.getprofile()
            sys.setprofile(self.routing.trace)

    def stopTest(self, test):
        if self.target is not re:
            sys.setprofile(self.previous_profile)
        self.guard.__exit__(None, None, None)
        check_children(self.row["children"])
        if self.target is not re:
            self.routing.check(test.id(), self.row["status"] == "pass")
        super().stopTest(test)

    def addSkip(self, test, reason):
        self.row.update(status="skip", reason=reason)

    def record(self, test, err):
        kind, exc, _ = err
        unsupported = self.target is not re and isinstance(
            exc, self.target.UnsupportedFeature
        )
        if self.row["status"] != "fail":
            self.row["status"] = "unsupported" if unsupported else "fail"
        self.row["details"].append([test.id(), kind.__name__, str(exc)])

    addFailure = addError = record

    def addSubTest(self, test, subtest, err):
        if err:
            self.record(subtest, err)

    def addUnexpectedSuccess(self, test):
        raise RuntimeError(test.id())

    def addExpectedFailure(self, test, err):
        self.record(test, err)


def main(root, mode, output, package):
    sys.path.insert(0, str(root))
    spec = importlib.util.find_spec("test.test_re")
    if Path(spec.origin).resolve() != root / "test/test_re.py":
        raise RuntimeError(spec.origin)
    suite = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = suite
    target = re
    if mode == "wheel":
        # Historical wheels can still use the original distribution and import.
        module = package.replace("-", "_")
        target = import_module(module)

        dist = metadata.distribution(package)
        if (
            Path(target.__file__).resolve()
            != dist.locate_file(f"{module}/__init__.py").resolve()
            or target.__version__ != dist.version
            or target._native.unicode_version != unicodedata.unidata_version
        ):
            raise RuntimeError("Wheel/profile mismatch")

        # Preserve warning stack levels, line numbers and all unrelated imports.
        tree = ast.parse(Path(spec.origin).read_text(), filename=spec.origin)
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                for alias in node.names:
                    if alias.name == "re":
                        alias.name, alias.asname = module, alias.asname or "re"
            elif (
                isinstance(node, ast.ImportFrom)
                and node.module == "re"
                and all(not alias.name.startswith("_") for alias in node.names)
            ):
                node.module = module
        exec(compile(tree, spec.origin, "exec"), vars(suite))  # noqa: S102 - pinned CPython suite
    else:
        spec.loader.exec_module(suite)
    if (
        suite.re is not target
        or suite.Scanner is not target.Scanner
        or sys.modules["re"] is not re
    ):
        raise RuntimeError("Wrong module under test")
    tests = unittest.defaultTestLoader.loadTestsFromModule(suite)
    results = Results(target)
    count = tests.countTestCases()
    tests.run(results)
    if not count or count != len(results.cases):
        raise RuntimeError("Incomplete suite")
    if mode == "wheel" and not any(
        row["status"] == "unsupported" for row in results.cases.values()
    ):
        raise RuntimeError(f"Expected preview calls did not reach {package}")
    if mode == "wheel":
        probe_operations(target)
        # Exercise the actual redirect and result collector with a known fault.
        probe = suite.ReTests("test_constants")
        fault = Results(target)
        from unittest.mock import patch

        with patch.object(target, "I", object()):
            probe.run(fault)
        if fault.cases[probe.id()]["status"] != "fail":
            raise RuntimeError("Injected package failure went undetected")
    output.write_text(json.dumps(results.cases, indent=2))


if __name__ == "__main__":
    # Give host and wheel the same process boundary on every interpreter.
    # Fork would inherit the suite's profiler and live native pattern objects.
    multiprocessing.set_start_method("spawn")
    main(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]), sys.argv[4])
