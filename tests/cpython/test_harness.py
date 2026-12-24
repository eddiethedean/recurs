import multiprocessing
import time
import unittest

from report import compare
from subprocess_checks import check_children, supervise


def crash():
    raise RuntimeError("deliberate child failure")


class Checks(unittest.TestCase):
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
