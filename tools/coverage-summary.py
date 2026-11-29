#!/usr/bin/env python3
"""Render an LCOV report as a GitHub Actions job-summary Markdown table.

The Docker build steps already write to $GITHUB_STEP_SUMMARY; this adds the
coverage totals next to them so a reviewer does not have to download the HTML
artifact to see how much of the workspace was exercised.
"""

from __future__ import annotations

import argparse
import sys
from collections import defaultdict
from pathlib import Path


def crate_of(source: str) -> str:
    """Group LCOV `SF:` paths by workspace crate name."""
    marker = "/crates/"
    if marker in source:
        return source.split(marker, 1)[1].split("/", 1)[0]
    return "other"


def percent(hit: int, found: int) -> float:
    return 100.0 * hit / found if found else 0.0


def function_execution_count(contents: str, name: str) -> int:
    """Sum LCOV function records whose mangled name contains `name`.

    lcov 1.x writes ``FNDA:<count>,<name>``; lcov 2.x writes
    ``FNA:<line>,<count>,<name>``. Supporting both keeps the canary useful
    for raw cargo-llvm-cov profiles and merged reports.
    """
    count = 0
    for line in contents.splitlines():
        if line.startswith("FNDA:"):
            fields = line[5:].split(",", 1)
            if len(fields) == 2 and name in fields[1]:
                count += int(fields[0])
        elif line.startswith("FNA:"):
            fields = line[4:].split(",", 2)
            if len(fields) == 3 and name in fields[2]:
                count += int(fields[1])
    return count


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", nargs="?", default="coverage/lcov.info")
    parser.add_argument(
        "--require-function-hit",
        action="append",
        default=[],
        metavar="NAME",
        help="fail unless an LCOV function containing NAME has a nonzero count",
    )
    arguments = parser.parse_args()
    report = Path(arguments.report)
    if not report.is_file():
        print(
            f":warning: No coverage report at `{report}`; run a coverage suite first.",
            file=sys.stderr,
        )
        return 1

    contents = report.read_text(errors="replace")
    for name in arguments.require_function_hit:
        count = function_execution_count(contents, name)
        if count <= 0:
            print(
                f"error: coverage canary {name!r} was not executed; "
                "unit-test coverage profiles were not retained",
                file=sys.stderr,
            )
            return 1

    per_crate: dict[str, list[int]] = defaultdict(lambda: [0, 0])  # [hit, found]
    total_hit = total_found = 0
    source = ""
    for line in contents.splitlines():
        if line.startswith("SF:"):
            source = line[3:].strip()
        elif line.startswith("LH:"):
            hit = int(line[3:])
            per_crate[crate_of(source)][0] += hit
            total_hit += hit
        elif line.startswith("LF:"):
            found = int(line[3:])
            per_crate[crate_of(source)][1] += found
            total_found += found

    print("### Coverage")
    print()
    if total_found == 0:
        print(":warning: The coverage report contains no line data.")
        return 0

    print(f"**Lines covered:** {total_hit}/{total_found} ({percent(total_hit, total_found):.1f}%)")
    print()
    print("| Crate | Lines covered | Coverage |")
    print("| --- | ---: | ---: |")
    ranked = sorted(
        per_crate.items(),
        key=lambda entry: (-percent(entry[1][0], entry[1][1]), entry[0]),
    )
    for crate, (hit, found) in ranked:
        print(f"| `{crate}` | {hit}/{found} | {percent(hit, found):.1f}% |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
