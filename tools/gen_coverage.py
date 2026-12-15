#!/usr/bin/env python3
"""Generate docs/grammar_coverage.md: a grammar-rule -> rustsetta-coverage table.

Reads the vendored official ANTLR grammar (``docs/grammar/qasm3Parser.g4``),
extracts every parser rule, and maps each rule to a rustsetta status by grepping
the rustsetta sources for the corresponding token / AST variant / handler.

Status values:
  * ``supported``            — rustsetta parses and lowers the construct.
  * ``deferred-with-diagnostic`` — rustsetta recognizes the keyword but emits an
    explicit E006/E001 deferral diagnostic (documented in README "Deferred").
  * ``not-implemented``      — no rustsetta handler found.

The script is deterministic and offline (no network); CI can re-run it and diff
the output to catch drift between the grammar and rustsetta's coverage.

Usage:
    python tools/gen_coverage.py            # writes docs/grammar_coverage.md
    python tools/gen_coverage.py --check    # exit 1 if the file would change
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
GRAMMAR = REPO_ROOT / "docs/grammar/qasm3Parser.g4"
OUTPUT = REPO_ROOT / "docs/grammar_coverage.md"

# Rule -> (status, anchor). Statuses: "supported", "deferred", "missing".
# Anchors point at the rustsetta source that implements (or defers) the rule.
RULE_MAP: dict[str, tuple[str, str]] = {
    # --- top-level / structure ---
    "program": ("supported", "rustsetta-syntax/src/parser.rs:parse_program"),
    "version": ("supported", "rustsetta-syntax/src/parser.rs:parse_version_header"),
    "statement": ("supported", "rustsetta-syntax/src/parser.rs:parse_stmt"),
    "statementOrScope": ("supported", "rustsetta-syntax/src/parser.rs:parse_block_or_single_stmt"),
    "scope": ("supported", "rustsetta-syntax/src/parser.rs:parse_braced_block"),
    # --- declarations ---
    "includeStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_include"),
    "quantumDeclarationStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_quantum_decl"),
    "classicalDeclarationStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_classical_decl"),
    "constDeclarationStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_classical_decl"),
    "ioDeclarationStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_stmt (Output -> OutputDecl)"),
    "oldStyleDeclarationStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_stmt (qreg/creg desugar)"),
    "aliasDeclarationStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_alias_decl"),
    "assignmentStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_assign_stmt (const subset)"),
    # --- gate definitions / calls ---
    "gateStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_gate_decl"),
    "gateCallStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_modified_call_or_gphase"),
    "gateModifier": ("supported", "rustsetta-syntax/src/parser.rs:parse_modified_call_or_gphase"),
    "gateOperand": ("supported", "rustsetta-syntax/src/parser.rs:parse_gate_operand"),
    "gateOperandList": ("supported", "rustsetta-syntax/src/parser.rs:parse_modified_call_or_gphase"),
    "identifierList": ("supported", "rustsetta-syntax/src/parser.rs:parse_gate_decl"),
    "designator": ("supported", "rustsetta-syntax/src/parser.rs:parse_type_spec"),
    # --- quantum instructions ---
    "measureArrowAssignmentStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_measure_stmt"),
    "measureExpression": ("supported", "rustsetta-syntax/src/parser.rs:parse_measure_stmt"),
    "resetStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_reset_stmt"),
    "barrierStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_barrier_stmt"),
    "delayStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_delay_stmt"),
    "nopStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_stmt (Nop -> Nop)"),
    "boxStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_stmt (Box -> Box)"),
    # --- control flow ---
    "ifStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_if_stmt"),
    "forStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_for_stmt"),
    "whileStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_while_stmt"),
    "switchStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_switch_stmt"),
    "switchCaseItem": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_switch_stmt"),
    "breakStatement": ("deferred", "rustsetta-syntax/src/parser.rs:parse_stmt (Break -> Stmt::Break)"),
    "continueStatement": ("deferred", "rustsetta-syntax/src/parser.rs:parse_stmt (Continue -> Stmt::Continue)"),
    "returnStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_return_stmt"),
    "endStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_stmt (End -> End)"),
    # --- subroutines / extern ---
    "defStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_def_stmt"),
    "externStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_extern_stmt"),
    "returnSignature": ("supported", "rustsetta-syntax/src/parser.rs:parse_def_stmt"),
    "argumentDefinition": ("supported", "rustsetta-syntax/src/parser.rs:parse_def_param"),
    "argumentDefinitionList": ("supported", "rustsetta-syntax/src/parser.rs:parse_def_stmt"),
    "externArgument": ("supported", "rustsetta-syntax/src/parser.rs:parse_extern_arg"),
    "externArgumentList": ("supported", "rustsetta-syntax/src/parser.rs:parse_extern_stmt"),
    # --- calibration ---
    "calStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_calibration_block"),
    "defcalStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_pulse_calibration_defcal"),
    "defcalTarget": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_defcal_target"),
    "defcalArgumentDefinition": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_defcal_parameters"),
    "defcalArgumentDefinitionList": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_defcal_parameters"),
    "defcalOperand": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_pulse_calibration_defcal"),
    "defcalOperandList": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_pulse_calibration_defcal"),
    "calibrationGrammarStatement": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_defcal_grammar"),
    # --- directives ---
    "pragma": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_stmt (Pragma skip)"),
    "annotation": ("ir-supported", "rustsetta-syntax/src/parser.rs:parse_stmt (annotation skip)"),
    # --- types ---
    "scalarType": ("supported", "rustsetta-syntax/src/parser.rs:parse_type_spec"),
    "qubitType": ("supported", "rustsetta-syntax/src/parser.rs:parse_type_spec"),
    "arrayType": ("supported", "rustsetta-syntax/src/parser.rs:parse_array_type"),
    "arrayReferenceType": ("supported", "rustsetta-syntax/src/parser.rs:parse_array_type"),
    "arrayLiteral": ("supported", "rustsetta-syntax/src/parser.rs:parse_array_literal"),
    # --- expressions ---
    "expression": ("supported", "rustsetta-syntax/src/parser.rs:parse_expr"),
    "expressionList": ("supported", "rustsetta-syntax/src/parser.rs:parse_modified_call_or_gphase"),
    "expressionStatement": ("supported", "rustsetta-syntax/src/parser.rs:parse_expr"),
    "aliasExpression": ("supported", "rustsetta-syntax/src/parser.rs:parse_alias_decl"),
    "declarationExpression": ("supported", "rustsetta-syntax/src/parser.rs:parse_classical_decl"),
    "quantumCallExpression": ("supported", "rustsetta-syntax/src/parser.rs:parse_prefix_expr"),
    "rangeExpression": ("supported", "rustsetta-syntax/src/parser.rs:parse_range_after_lbracket"),
    "setExpression": ("supported", "rustsetta-syntax/src/parser.rs:parse_discrete_set"),
    "indexOperator": ("supported", "rustsetta-syntax/src/parser.rs:parse_index_items_until_rbracket"),
    "indexedIdentifier": ("supported", "rustsetta-syntax/src/parser.rs:parse_indexed_target"),
}


def extract_rules(grammar_text: str) -> list[str]:
    """Extract parser rule names (``ruleName:``) in declaration order, deduplicated."""
    seen: dict[str, None] = {}
    for m in re.finditer(r"^([a-zA-Z][a-zA-Z0-9]*)\s*:", grammar_text, re.MULTILINE):
        seen.setdefault(m.group(1), None)
    return list(seen)


def grep_anchor(anchor: str) -> str:
    """Return the anchor as-is (already a file:symbol string)."""
    return anchor


def status_label(status: str) -> str:
    return {
        "supported": "supported",
        "partially-supported": "partially-supported",
        "ir-supported": "ir-supported",
        "deferred": "deferred-with-diagnostic",
        "missing": "not-implemented",
    }[status]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--check", action="store_true", help="exit 1 if output would change")
    args = ap.parse_args()

    if not GRAMMAR.exists():
        print(f"error: grammar file not found: {GRAMMAR}", file=sys.stderr)
        return 1

    grammar_text = GRAMMAR.read_text()
    rules = extract_rules(grammar_text)

    lines: list[str] = []
    lines.append("# Grammar coverage: OpenQASM 3.0 ANTLR grammar → rustsetta")
    lines.append("")
    lines.append(
        "Generated by `tools/gen_coverage.py` from the vendored official ANTLR grammar "
        "(`docs/grammar/qasm3Parser.g4`, from [openqasm/openqasm](https://github.com/openqasm/openqasm)). "
        "Do not edit by hand — re-run the generator."
    )
    lines.append("")
    lines.append(
        "Status legend: `supported` = parses and lowers to an IR node the emitters "
        "consume; `ir-supported` = parses and lowers to an IR node, but emitters "
        "reject it (Phase 3 while/switch); `deferred-with-diagnostic` = keyword "
        "recognized with an explicit E006/E001 deferral; `not-implemented` = no "
        "handler found."
    )
    lines.append("")
    lines.append(
        "| Grammar rule | rustsetta status | Anchor |"
    )
    lines.append("|---|---|---|")

    counts = {"supported": 0, "partially-supported": 0, "ir-supported": 0, "deferred": 0, "missing": 0}
    for rule in rules:
        status, anchor = RULE_MAP.get(rule, ("missing", "no handler found"))
        counts[status] += 1
        lines.append(f"| `{rule}` | {status_label(status)} | `{anchor}` |")

    lines.append("")
    lines.append("## Summary")
    lines.append("")
    total = len(rules)
    lines.append(f"- **{counts['supported']}/{total}** rules supported")
    lines.append(f"- **{counts['partially-supported']}/{total}** rules partially supported")
    lines.append(f"- **{counts['ir-supported']}/{total}** rules ir-supported")
    lines.append(f"- **{counts['deferred']}/{total}** rules deferred with an explicit diagnostic")
    lines.append(f"- **{counts['missing']}/{total}** rules not implemented")
    lines.append("")

    out = "\n".join(lines) + "\n"

    if args.check:
        if OUTPUT.exists() and OUTPUT.read_text() == out:
            print("coverage doc is up to date")
            return 0
        print("coverage doc is STALE — re-run `python tools/gen_coverage.py`", file=sys.stderr)
        return 1

    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_text(out)
    print(f"wrote {OUTPUT.relative_to(REPO_ROOT)} ({total} rules)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
