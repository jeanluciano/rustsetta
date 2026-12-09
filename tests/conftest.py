"""Shared pytest fixtures for the rustsetta test suite.

The OpenQASM 3.0 spec-conformance corpus (``tests/spec/``) cross-checks rustsetta
against the official reference parser (``openqasm3``, ANTLR-generated). That parser
requires the ``parser`` extra (``antlr4-python3-runtime``); when it is absent the
spec tests skip cleanly rather than failing.
"""

import pytest

openqasm3 = pytest.importorskip(
    "openqasm3",
    reason="reference parser not installed (pip install 'openqasm3[parser]')",
)
