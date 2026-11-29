#!/usr/bin/env python3
"""Behavioural tests for the LCOV coverage-summary/canary tool."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "coverage-summary.py"


class CoverageSummaryTests(unittest.TestCase):
    def run_summary(self, lcov: str, *arguments: str) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "lcov.info"
            report.write_text(lcov)
            return subprocess.run(
                [sys.executable, str(SCRIPT), str(report), *arguments],
                capture_output=True,
                text=True,
                check=False,
            )

    @staticmethod
    def report(function_count: int) -> str:
        return (
            "TN:\n"
            "SF:/app/crates/modv-app/src/audio.rs\n"
            "FNL:0,240\n"
            f"FNA:0,{function_count},_modv_app5audio17snapshot_to_frame\n"
            "FNF:1\n"
            "FNH:1\n"
            "DA:240,1\n"
            "LF:1\n"
            "LH:1\n"
            "end_of_record\n"
        )

    def test_zero_hit_function_is_rejected(self) -> None:
        result = self.run_summary(
            self.report(0), "--require-function-hit", "snapshot_to_frame"
        )
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_executed_function_is_accepted(self) -> None:
        result = self.run_summary(
            self.report(3), "--require-function-hit", "snapshot_to_frame"
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_missing_function_is_rejected(self) -> None:
        result = self.run_summary(
            self.report(3), "--require-function-hit", "not_a_real_function"
        )
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
