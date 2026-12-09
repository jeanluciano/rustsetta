"""OpenQASM 3.0 spec-conformance corpus runner.

Cross-checks rustsetta against the official reference parser (``openqasm3``,
ANTLR-generated from the same grammar as https://openqasm.com/grammar/index.html).

Each case in ``tests/spec/cases/*.qasm`` carries a first-line metadata comment:

    // expect: parse          reference parser must accept; rustsetta must compile
                              or stop with an explicit diagnostic (E001/E006 deferral,
                              or a semantic error for cases that are spec-valid but
                              rustsetta-deferred), never crash
    // expect: reject         reference parser must reject (syntax error) AND
                              rustsetta must report errors
    // expect: rustsetta-only rustsetta must report errors (semantic validation the
                              reference grammar does not perform); reference result is
                              recorded, not asserted

The reference ANTLR grammar is syntax-only: it accepts programs that violate
semantic rules (aliasing, bounds, arity, unknown gates), so those cases are
tagged ``rustsetta-only`` rather than ``reject``.
"""

from __future__ import annotations

import json
import re
from pathlib import Path

import pytest

from conftest import openqasm3  # noqa: F401  (ensures the reference parser is importable)

import rustsetta

CASES_DIR = Path(__file__).parent / "cases"
EXAMPLES_DIR = Path(__file__).parent / "examples"
REPORT_PATH = Path(__file__).parent / "examples_report.json"

EXPECT_RE = re.compile(r"^//\s*expect:\s*(\S+)")

# Diagnostic codes rustsetta uses to signal a deliberately deferred construct
# (as opposed to a hard syntax/semantic error). A `parse` case is allowed to
# stop here: the reference parser accepts the program, rustsetta defers it.
DEFERRAL_CODES = {"E006", "E001"}


def _parse_expect(src: str) -> str:
    first = src.splitlines()[0] if src.splitlines() else ""
    m = EXPECT_RE.match(first)
    assert m, f"case is missing '// expect: <tag>' metadata: {first!r}"
    return m.group(1)


def _reference_accepts(src: str) -> bool:
    """True if the official reference parser accepts the program."""
    try:
        openqasm3.parse(src, ignore_version=True)
        return True
    except Exception:
        return False


def _rustsetta_error_codes(src: str) -> set[str] | None:
    """Diagnostic codes rustsetta reports, or None if it compiles cleanly."""
    try:
        rustsetta.compile(src)
        return None
    except rustsetta.QasmError as e:
        return set(re.findall(r"\b([EWH]\d{3})\b", str(e)))
    except Exception as e:  # pragma: no cover - defensive
        pytest.fail(f"rustsetta.compile raised unexpected {type(e).__name__}: {e}")


def _case_files():
    return sorted(CASES_DIR.glob("*.qasm"))


@pytest.mark.spec
@pytest.mark.parametrize("path", _case_files(), ids=lambda p: p.name)
def test_spec_case(path: Path):
    src = path.read_text()
    expect = _parse_expect(src)
    ref_ok = _reference_accepts(src)
    codes = _rustsetta_error_codes(src)

    if expect == "parse":
        assert ref_ok, f"reference parser rejected a 'parse' case: {path.name}"
        # rustsetta must either compile or stop with an explicit diagnostic
        # (deferral or semantic error). A crash or silent miscompile is a failure.
        assert codes is None or codes, (
            f"rustsetta failed a 'parse' case with no diagnostics: {path.name}"
        )
    elif expect == "reject":
        assert not ref_ok, f"reference parser accepted a 'reject' case: {path.name}"
        assert codes is not None, f"rustsetta accepted a 'reject' case: {path.name}"
    elif expect == "rustsetta-only":
        assert codes is not None, f"rustsetta compiled a 'rustsetta-only' case: {path.name}"
    else:
        pytest.fail(f"unknown expect tag '{expect}' in {path.name}")


@pytest.mark.spec
def test_examples_snapshot():
    """Run every vendored official example through rustsetta and snapshot the result.

    This does not assert success — it records (compiles | deferred | error) per
    example into ``examples_report.json`` so CI can diff coverage over time.
    """
    report: dict[str, dict] = {}
    for path in sorted(EXAMPLES_DIR.glob("*.qasm")):
        src = path.read_text()
        ref_ok = _reference_accepts(src)
        codes = _rustsetta_error_codes(src)
        if codes is None:
            status = "compiles"
        elif codes & DEFERRAL_CODES:
            status = "deferred"
        else:
            status = "error"
        report[path.name] = {"reference_parses": ref_ok, "rustsetta": status}

    REPORT_PATH.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
    # Sanity: the snapshot must be non-trivial and every example must be classified.
    assert len(report) >= 20, f"expected >=20 examples, got {len(report)}"
    assert all(v["rustsetta"] for v in report.values())
