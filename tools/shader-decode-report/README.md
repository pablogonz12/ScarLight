# Offline GFX10 decode report

Use this tool to check how ScarLight's shader library handles local synthetic
GFX10 instruction streams. It assumes little-endian words, wave64 and 256 VGPRs,
matching the raw decoder in Pablo González's
[ScarLight #353](https://github.com/pablogonz12/ScarLight/pull/353). The example
and report use ScarLight's GPL-3.0-or-later license. Use your own generated
fixtures or inputs you have permission to use. Keep input streams and reports
outside the repository.

```sh
cargo build --locked -p victory-shader --example decode_raw
python3 -B tools/shader-decode-report/report.py \
    --decoder target/debug/examples/decode_raw /path/to/synthetic.bin
python3 -B -m unittest discover -s tools/shader-decode-report
```

The TSV contains one row per stream. `decoded` confirms a nonempty decode with
zero unknown opcode names, a successful IR build, and successful structuring.
`decode-failed`, `ir-failed`, and `structure-failed` locate the failure.
`invalid-report` means the decoder output was incomplete or contradictory.
`runner-error` covers failure to launch the decoder and a timeout. The report
exits with status 1 if any row fails.

The tool reads raw instruction streams and runs on the CPU. The generated GLSL
to SPIR-V compilation and RADV executable capture from #353 are outside this
workflow. Translation, console ABI mapping and per-lane result comparison are
separate work.
