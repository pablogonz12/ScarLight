#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a narrow Linux host replay from pinned, public sources. No Steam or GPU."""
import argparse
import hashlib
from pathlib import Path
import statistics
import subprocess
import tempfile

UP = "da4549a766325faecbd58d7c0b830b1614d2b44b"
BASE_DRAW = "c4369bb85fc42bdbe6aafaf790192be41452e6f2f89639e075e48b90f0b83c4f"
PATCH = "5efdbe5f95c870492a553bffbb051ed1b2c7d035aaae383096a4b605e1b78ae7"
HERE = Path(__file__).resolve().parent
GPU = "crates/larp-gpu/src/"
def span(source, first, after):
    return source[source.index(first):source.index(after,source.index(first)+len(first))]

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path, help="existing public VODKA checkout with the v0.8.1 commit")
    parser.add_argument("--bench", action="store_true", help="run nine paired microbenchmarks")
    parser.add_argument("--rustc", default="rustc", help="path to a host rustc with edition 2024")
    args = parser.parse_args()
    up = args.upstream.resolve()
    def raw(path):
        return subprocess.check_output(["git","-C",str(up),"show",f"{UP}:{GPU}{path}"])
    def text(path):
        return raw(path).decode()
    def run(*cmd, **kw):
        subprocess.run(cmd, check=True, **kw)

    patch = HERE/"stable-watch.patch"
    if hashlib.sha256(patch.read_bytes()).hexdigest() != PATCH:
        raise SystemExit("unexpected candidate patch identity")
    with tempfile.TemporaryDirectory(prefix="scarlight-picks-") as tmp:
        td = Path(tmp)
        # Isolate from an invoking repository; git apply otherwise uses its index/path prefix.
        run("git","init","-q",str(td))
        for name in ("draw.rs","pipeline/host.rs","pipeline/make/prebind.rs"):
            dest = td/GPU/name
            dest.parent.mkdir(parents=True,exist_ok=True)
            dest.write_bytes(raw(name))
        def apply(p):
            run("git","apply","--check",str(p),cwd=td)
            run("git","apply",str(p),cwd=td)
        apply(HERE.parents[1]/"patches"/"vodka-0.8.1-binding-needs.patch")
        draw = td/GPU/"draw.rs"
        if hashlib.sha256(draw.read_bytes()).hexdigest() != BASE_DRAW:
            raise SystemExit("clean 11.19.2 binding-only draw.rs required")
        # Host-only placeholders for opaque platform objects; map/hasher, Picks,
        # WatchSlots, refresh/held logic, and the original tests are source-exact.
        stage = text("descriptor/stage.rs")
        hasher = span(stage,"pub(crate) struct KeyHasher","/// A kept view:")
        aliases = span(text("host.rs"),"pub(crate) type FastHash","/// Emptied for the next use")
        pre = ("#![allow(dead_code)]\nuse std::collections::hash_map::Entry as HashEntry;\n"
               "mod shadow {pub struct Shadow; pub struct Found;}\n"
               "mod descriptor {pub mod stage {use std::hash::Hasher; #[derive(Default)]\n"
               + hasher + "}}\nmod host {" + aliases + "}\n"
               + span(text("descriptor.rs"),"pub(crate) enum View {","impl View {")
               + "type BufferCopy=(shadow::Found,u64,u64);\n"
               + span(text("descriptor/host.rs"),"pub(crate) enum Mirrored {","impl Mirrored {"))
        for name in ("baseline","candidate"):
            if name == "candidate": apply(patch)
            s = draw.read_text()
            harness = (pre
                + span(s,"struct Picked<T","/// Per host view heap:")
                + span(s,"const WATCH_BUCKET_SHIFT:","static DROPPED:")
                + span(s,"#[cfg(test)]\nmod picks_tests","#[cfg(test)]\nmod lasts_tests")
                + (HERE/"replay.rs").read_text())
            src = td/(name+".rs")
            src.write_text(harness)
            opts = [args.rustc, "--edition=2024", "-O", str(src), "-o"]
            test = td/(name+"_test")
            run(*opts,str(test),"--test",cwd=td)
            run(str(test),"--test-threads=1",cwd=td)
            if args.bench:
                run(*opts,str(td/name),cwd=td)
        if args.bench:
            values = {}
            for r in range(10):  # discard first pair and alternate ordering
                for name in (("candidate","baseline") if r%2 else ("baseline","candidate")):
                    s = subprocess.check_output([str(td/name)],text=True,cwd=td)
                    for line in s.strip().splitlines():
                        case,v = line.split()
                        if r: values.setdefault((name,case),[]).append(float(v))
            for case in ("unchanged","entry","backing","shared-backing","all"):
                a,b=(values[name,case] for name in ("baseline","candidate"))
                print(f"{case}: median {statistics.median(a):.3f} -> {statistics.median(b):.3f} ms/4096 updates; "
                      f"candidate faster in {sum(y<x for x,y in zip(a,b))}/9 pairs")
if __name__ == "__main__":
    main()
