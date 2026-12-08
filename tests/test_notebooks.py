"""Execute the rustsetta-interleaved notebook chapters with nbval.

Each listed notebook is run top-to-bottom in a real kernel; nbval fails the test on any
cell error. Notebooks are located relative to the repo root so the harness works from a
clean checkout (provided notebook/ is present).
"""
import subprocess
import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parent.parent
NOTEBOOKS = [
    REPO_ROOT / "notebook/chapters/01_classical_computing/01_01_bits_and_circuits.ipynb",
    REPO_ROOT / "notebook/chapters/02_quantum_computing/02_02_entanglement.ipynb",
    REPO_ROOT / "notebook/chapters/03_quantum_protocols/03_02_teleportation.ipynb",
    REPO_ROOT / "openqasm3_reference_walkthrough.ipynb",
]

pytestmark = pytest.mark.notebooks  # custom marker, registered in pyproject


@pytest.mark.notebooks
@pytest.mark.parametrize("nb", NOTEBOOKS, ids=lambda p: p.name)
def test_notebook_executes(nb: Path):
    if not nb.exists():
        pytest.skip(f"notebook not present: {nb}")
    # Run nbval on the notebook. No --nbval-sanitize-with file is configured, so
    # nbval only fails on cell errors (output comparison stays off). An empty
    # sanitize path is not accepted by nbval 0.11 (it tries to open ""), hence no flag.
    result = subprocess.run(
        [sys.executable, "-m", "pytest", str(nb), "--nbval", "-q"],
        capture_output=True,
        text=True,
        cwd=REPO_ROOT,
    )
    assert result.returncode == 0, f"nbval failed for {nb.name}:\n{result.stdout}\n{result.stderr}"
