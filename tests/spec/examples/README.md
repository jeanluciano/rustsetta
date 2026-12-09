# Official OpenQASM 3 examples (vendored)

Copied verbatim from the [openqasm/openqasm](https://github.com/openqasm/openqasm) repository
(`examples/` directory, MIT license), including its `stdgates.inc`. These are the reference
corpus used by `tests/spec/test_spec_corpus.py` to snapshot rustsetta's parsing coverage.

Re-fetch with:

```bash
for f in adder alignment arrays cphase dd defcal gateteleport inverseqft1 inverseqft2 \
         ipe msd qec qft qpt rb rus scqec t1 teleport varteleport vqe; do
  curl -s "https://raw.githubusercontent.com/openqasm/openqasm/main/examples/$f.qasm" \
    -o "tests/spec/examples/$f.qasm"
done
curl -s "https://raw.githubusercontent.com/openqasm/openqasm/main/examples/stdgates.inc" \
  -o tests/spec/examples/stdgates.inc
```
