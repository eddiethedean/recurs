import json
import multiprocessing
import re
import sys
import time
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from fetch import HERE, PINS
from reference import migrate, old_pin, publication_check, release_base
from report import OWNERS, TARGETS, compare, milestone_errors, outcomes
from subprocess_checks import check_children, supervise
from worker import Results, Routing, probe_operations


def crash():
    raise RuntimeError("deliberate child failure")


class Checks(unittest.TestCase):
    def test_milestone_targets_require_pass(self):
        history = json.loads((HERE / "baseline.json").read_text())
        for version in PINS:
            inventory = outcomes(history[version])
            required = {
                key: {"status": "pass"}
                for key in inventory
                if TARGETS.get(key.removeprefix("test.test_re."))
                in ("0.2", "0.3", "0.4", "0.5")
            }
            minor = int(version.split(".")[1])
            self.assertEqual(len(required), 59 if minor == 11 else 62 + (minor >= 15))
            self.assertFalse(milestone_errors(required, inventory))
            for key in required:
                for status in ("unsupported", "fail", "skip", "missing"):
                    with self.subTest(version=version, key=key, status=status):
                        candidate = required.copy()
                        if status == "missing":
                            del candidate[key]
                        else:
                            candidate[key] = {"status": status}
                        errors = milestone_errors(candidate, inventory)
                        self.assertEqual(len(errors), 1)
                        self.assertIn(key, errors[0])

    def test_package_regression(self):
        key = "test.test_re.ReTests.test_constants"
        counts, errors = compare(
            {key: {"status": "pass"}}, {key: {"status": "fail"}}, {key: "pass"}
        )
        self.assertEqual(len(errors), 1)
        self.assertEqual(counts["fail"], 1)

    def test_host_only(self):
        key = "test.test_re.ImplementationTest.test_case_helpers"
        cases = {key: {"status": "pass"}}
        counts, errors = compare(cases, cases, {key: "pass"})
        self.assertFalse(errors)
        self.assertEqual(counts["pass"], 0)
        self.assertEqual(counts["host_only"], 1)

    def test_missing_ids(self):
        with self.assertRaises(RuntimeError):
            compare({"a": {"status": "pass"}}, {}, {"a": "pass"})

    def test_new_skip(self):
        key = "test.test_re.ReTests.test_constants"
        _, errors = compare(
            {key: {"status": "pass"}}, {key: {"status": "skip"}}, {key: "pass"}
        )
        self.assertTrue(errors)

    def test_stdlib_fallback(self):
        # Run the same result collector used by the redirected CPython suite.
        target = SimpleNamespace(
            fullmatch=re.fullmatch, UnsupportedFeature=NotImplementedError
        )
        namespace = {"__name__": "test.test_re", "re": target, "unittest": unittest}
        exec(  # noqa: S102 - fixed synthetic suite
            "class ReTests(unittest.TestCase):\n"
            "    def test_bug_20998(self):\n"
            "        self.assertTrue(re.fullmatch('a', 'a'))",
            namespace,
        )
        profiler = sys.getprofile()
        with self.assertRaisesRegex(RuntimeError, "stdlib regex fallback"):
            namespace["ReTests"]("test_bug_20998").run(Results(target))
        self.assertIs(sys.getprofile(), profiler)

    def test_indirect_fallback(self):
        target = SimpleNamespace(
            I=re.IGNORECASE,
            compile=lambda pattern: re.compile(pattern),
            UnsupportedFeature=NotImplementedError,
        )
        with self.assertRaisesRegex(RuntimeError, "stdlib regex fallback"):
            probe_operations(target)

    def test_conditional_helper_fallback(self):
        compiled = re.compile(b"a")

        def helper(pattern, subject, flags):
            if isinstance(pattern, bytes):
                return compiled.fullmatch(subject)
            return re.fullmatch(pattern, subject, flags)

        package = {"__name__": "recurs", "helper": helper}
        exec(  # noqa: S102 - fixed package fixture with a separate helper module
            "def fullmatch(pattern, subject, flags=0):\n"
            "    if flags or isinstance(pattern, bytes):\n"
            "        return helper(pattern, subject, flags)",
            package,
        )
        target = SimpleNamespace(**package, UnsupportedFeature=NotImplementedError)
        for args in [("[a-c]+", "ABC", re.IGNORECASE), (b"a", b"a")]:
            with self.subTest(args=args):

                class Conditional(unittest.TestCase):
                    def runTest(self, inputs=args):
                        self.assertTrue(target.fullmatch(*inputs))

                with self.assertRaisesRegex(RuntimeError, "stdlib regex fallback"):
                    Conditional().run(Results(target))

    def test_operation_probe_variants(self):
        def pending(*args, **kwargs):
            raise NotImplementedError

        operations = dict.fromkeys(
            [
                "compile",
                "escape",
                "sub",
                "subn",
                "search",
                "match",
                "fullmatch",
                "findall",
                "finditer",
                "split",
                "prefixmatch",
            ],
            pending,
        )
        target = SimpleNamespace(
            **operations, I=re.IGNORECASE, UnsupportedFeature=NotImplementedError
        )
        compiled = re.compile("a")
        for name, fn in [
            (
                "fullmatch",
                lambda p, s, flags=0: re.fullmatch(p, s, flags) if flags else pending(),
            ),
            (
                "fullmatch",
                lambda p, s, flags=0: (
                    re.fullmatch(p, s) if isinstance(p, bytes) else pending()
                ),
            ),
            ("compile", lambda p: compiled),
        ]:
            with (
                self.subTest(fn=fn),
                patch.object(target, name, fn),
                self.assertRaisesRegex(RuntimeError, "stdlib regex fallback"),
            ):
                probe_operations(target)

    def test_mixed_requires_package_call(self):
        route = Routing()
        key = "test.test_re.ReTests.test_pickling"
        with self.assertRaisesRegex(RuntimeError, "missing package calls"):
            route.check(key, True)
        route.calls.add("compile")
        route.check(key, True)

    def test_matched_skip_regression(self):
        key = "test.test_re.ReTests.test_constants"
        rows = {key: {"status": "skip", "reason": "locale"}}
        for prior, reason in [("pass", "locale"), ("skip", "debug")]:
            _, errors = compare(rows, rows, {key: prior}, reasons={key: reason})
            self.assertTrue(errors)
        self.assertFalse(compare(rows, rows, {key: "skip"}, reasons={key: "locale"})[1])

    def test_ownership_regression(self):
        key = "test.test_re.ImplementationTest.test_case_helpers"
        rows = {key: {"status": "pass"}}
        history = {"package": ["ImplementationTest.test_case_helpers"]}
        _, errors = compare(rows, rows, {key: "pass"}, ownership=history)
        self.assertIn("ownership changed", errors[0])

    def test_pin_migration(self):
        key = "test.test_re.ReTests.test_constants"
        added = "test.test_re.ReTests.test_enum"
        old = {"commit": "original", "cases": {"pass": [key, "removed"]}}
        self.assertEqual(old_pin("3.11.15", {"3.11.14": old, "3.12.13": {}}), "3.11.14")
        rows = {key: {"status": "pass"}, added: {"status": "pass"}}
        with self.assertRaisesRegex(RuntimeError, "Review test ID"):
            migrate(old, OWNERS, rows, rows, {}, candidate=rows)
        review = {"original": {"added": [added], "removed": ["removed"]}}
        previous = migrate(old, OWNERS, rows, rows, review, candidate=rows)
        candidate = dict(rows, **{added: {"status": "fail"}})
        self.assertTrue(compare(rows, candidate, previous)[1])
        with self.assertRaisesRegex(RuntimeError, "pass -> fail"):
            migrate(
                old,
                OWNERS,
                rows,
                rows,
                review,
                candidate={**rows, key: {"status": "fail"}},
            )

    def test_stronger_upstream_assertion(self):
        key = "test.test_re.ReTests.test_constants"
        old = {"commit": "old", "cases": {"pass": [key]}}
        passing = {key: {"status": "pass"}}
        broken = {key: {"status": "fail"}}
        reference = migrate(old, OWNERS, passing, broken, {}, candidate=passing)
        self.assertEqual(reference[key], "fail")
        self.assertFalse(compare(passing, passing, reference)[1])
        with self.assertRaisesRegex(RuntimeError, "pass -> fail"):
            migrate(old, OWNERS, passing, broken, {}, candidate=broken)

    def test_release_reference(self):
        def select(tag, tags):
            return release_base(tag, tags, published=tags.__contains__)

        tags = ["v0.1.10", "v0.1.2", "v0.2.0", "v0.1.12-rc1", "v0.3.0"]
        self.assertEqual(select("v0.1.11", tags), "v0.1.10")
        self.assertEqual(select("v0.2.0", tags), "v0.1.10")
        self.assertEqual(select("v1.0.0", tags), "v0.3.0")
        self.assertIsNone(select("v0.1.0", []))
        with self.assertRaisesRegex(RuntimeError, "No previous release"):
            select("v0.2.1", ["v0.1.9"])

    def test_require_publication_for_exact_tag_commit(self):
        tags = [f"v0.1.{n}" for n in range(5)]

        def run(n, conclusion="success", sha="current"):
            return {
                "id": n,
                "head_branch": tags[n],
                "head_sha": sha,
                "event": "push",
                "conclusion": conclusion,
            }

        pages = [
            {"workflow_runs": [run(4, "failure"), run(3, sha="moved"), run(2)]},
            {"workflow_runs": [run(0)]},
        ]

        def api(endpoint):
            if endpoint.startswith("workflows/"):
                return pages
            return [
                {
                    "jobs": [
                        {"name": "crates", "conclusion": "success"},
                        {
                            "name": "pypi",
                            "conclusion": "success"
                            if endpoint.startswith("runs/0/")
                            else "skipped",
                        },
                    ]
                }
            ]

        with (
            patch("reference.actions_pages", side_effect=api),
            patch("reference.subprocess.check_output", return_value="current\n"),
        ):
            published = publication_check()
            self.assertEqual(release_base("v0.1.5", tags, published=published), tags[0])
            with self.assertRaisesRegex(RuntimeError, "No previous release"):
                release_base("v0.1.5", tags[1:], published=published)

    def test_parent_wait_cannot_hide_timeout(self):
        records = []
        with supervise(records, 0.1):
            child = multiprocessing.Process(target=time.sleep, args=(1,))
            child.start()
            child.join(3)
        self.assertTrue(records[0]["timeout"])
        self.assertFalse(child.is_alive())
        with self.assertRaises(RuntimeError):
            check_children(records)

    def test_child_exit(self):
        for target, args, timeout in [
            (time.sleep, (0,), 10),
            (crash, (), 10),
            (time.sleep, (10,), 0.1),
        ]:
            with self.subTest(target=target, args=args):
                records = []
                with supervise(records, timeout):
                    child = multiprocessing.Process(target=target, args=args)
                    child.start()
                self.assertFalse(child.is_alive())
                if args == (0,):
                    check_children(records)
                else:
                    with self.assertRaises(RuntimeError):
                        check_children(records)
                    self.assertEqual(records[0]["timeout"], timeout == 0.1)


if __name__ == "__main__":
    unittest.main()
