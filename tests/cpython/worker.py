"""One isolated interpreter per suite. Only the test module sees redirected imports."""

import ast
import importlib.util
import json
import re
import sys
import unicodedata
import unittest
from importlib import metadata
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from subprocess_checks import check_children, supervise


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

    def stopTest(self, test):
        self.guard.__exit__(None, None, None)
        check_children(self.row["children"])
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


def main(root, mode, output):
    sys.path.insert(0, str(root))
    spec = importlib.util.find_spec("test.test_re")
    if Path(spec.origin).resolve() != root / "test/test_re.py":
        raise RuntimeError(spec.origin)
    suite = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = suite
    target = re
    if mode == "wheel":
        import rust_re as target

        dist = metadata.distribution("rust-re")
        if (
            Path(target.__file__).resolve()
            != dist.locate_file("rust_re/__init__.py").resolve()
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
                        alias.name, alias.asname = "rust_re", alias.asname or "re"
            elif (
                isinstance(node, ast.ImportFrom)
                and node.module == "re"
                and all(not alias.name.startswith("_") for alias in node.names)
            ):
                node.module = "rust_re"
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
        raise RuntimeError("Expected 0.1 preview calls did not reach rust_re")
    if mode == "wheel":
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
    main(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]))
