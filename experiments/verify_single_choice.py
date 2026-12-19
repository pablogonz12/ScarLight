#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the pinned and patched Rust claim_pending, without Steam, a GPU or a full runtime build.

Usage: python3 experiments/verify_single_choice.py PATH/TO/pristine/thin.rs
Needs rustc (edition 2024) and git. Does not write into the supplied checkout.
"""
import argparse
from hashlib import sha256
from pathlib import Path
import subprocess
import tempfile

UPSTREAM = "1dddbfb305a08c1338cdc22fd321a2f04ea676ac8be725f7e87febdf01a753af"
PATCH = Path(__file__).resolve().parents[1] / "patches/vodka-0.8.1-single-choice-submit.patch"
FILE = Path("crates/larp-gpu/src/list/thin.rs")


def item(source, prefix):
    start = source.index(prefix)
    indent = prefix[: len(prefix) - len(prefix.lstrip())]
    end = source.index("\n" + indent + "}\n", start) + len(indent) + 2
    return source[start:end]


# Only the recording storage is synthetic. The selection functions and the size
# heuristic below are extracted from real pinned sources. Every relaxed load of
# a size counter (not general memory traffic) is counted in this thread.
FIXTURE = r"""
use std::{cell::Cell, collections::VecDeque, sync::{Arc, Mutex, Barrier, atomic::{AtomicU64, Ordering}}};
use Ordering::Relaxed;
thread_local! { static READS: Cell<u64> = const { Cell::new(0) }; }
struct Counter(AtomicU64);
impl Counter {
    fn new(n: u64) -> Self { Self(AtomicU64::new(n)) }
    fn load(&self, order: Ordering) -> u64 { READS.with(|c| c.set(c.get()+1)); self.0.load(order) }
}
struct Recording { id: usize, handed_words: Counter, translated_words: Counter, handed: Counter, translated: Counter }
fn record(id: usize, size: u64) -> Arc<Recording> {
    Arc::new(Recording { id, handed_words: Counter::new(if id % 2 == 0 {size} else {0}),
        translated_words: Counter::new(0), handed: Counter::new(size), translated: Counter::new(0) })
}
fn job(_: bool) -> Arc<Recording> { record(0, 0) }
impl Recording { __WEIGHT__ }
__OLD__
__NEW__
__GATE_TEST__
type Claim = fn(&mut VecDeque<Arc<Recording>>, &[Arc<Recording>], bool, usize, usize) -> Option<Arc<Recording>>;
fn run(f: Claim, pool: &[Arc<Recording>], ready: &[usize], pending: &[usize], small: bool,
       active: usize, workers: usize) -> ((Option<usize>, Vec<usize>), u64) {
    let mut q = ready.iter().map(|&i| pool[i].clone()).collect();
    let p: Vec<_> = pending.iter().map(|&i| pool[i].clone()).collect();
    READS.with(|c| c.set(0));
    let chosen = f(&mut q, &p, small, active, workers);
    ((chosen.map(|r| r.id), q.into_iter().map(|r| r.id).collect()), READS.with(Cell::get))
}
fn main() {
    single_choice_claims_require_membership_and_respect_worker_priority();
    let mut cases = 0u64;
    let mut equal = vec![vec![]];
    let mut layer = vec![vec![]];
    for _ in 0..3 {
        layer = layer.iter().flat_map(|v| (0..4).map(move |i| { let mut v = v.clone(); v.push(i); v })).collect();
        equal.extend(layer.clone());
    }
    for sizes in [[2,1,1,0],[0,0,0,0],[5,8,2,11]] {
        let pool: Vec<_> = sizes.iter().enumerate().map(|(i,&s)|record(i,s)).collect();
        for r in &equal { for p in &equal { for small in [false,true] {
            for (active, workers) in [(0,0),(0,1),(1,1),(2,2)] {
                let (old, nold) = run(baseline, &pool,r,p,small,active,workers);
                let (new, nnew) = run(claim_pending,&pool,r,p,small,active,workers);
                assert_eq!(old,new,"ready={r:?} pending={p:?} smallest={small} active={active} workers={workers}");
                if small && (r.len()==1 || p.len()==1) { assert_eq!(nnew,0); }
                else { assert_eq!(nold,nnew); }
                cases+=1;
            }
        }}}
    }
    let pool: Vec<_> = (0..65).map(|i| record(i, (i+1) as u64)).collect();
    let p: Vec<_> = (0..64).collect();
    for (name, ready, pending) in [
        ("one ready, 64 pending, last matches",vec![63],p.clone()),
        ("one ready, 64 pending, no match", vec![64], p.clone()),
        ("64 ready, one pending, no match",p.clone(),vec![64])] {
        let (old,nold) = run(baseline,&pool,&ready,&pending,true,1,1);
        let (new,nnew) = run(claim_pending,&pool,&ready,&pending,true,1,1);
        assert_eq!(old,new); assert!(nold>nnew);
        println!("{name}: remaining_work counter loads {nold} -> {nnew}");
    }
    // A competing worker and a submitting thread contend for the one ready job.
    for _ in 0..64 {
        let q = Mutex::new(VecDeque::from([pool[0].clone()]));
        let barrier = Barrier::new(2);
        let claims = std::thread::scope(|s| {
            let worker = s.spawn(|| {barrier.wait(); q.lock().unwrap().pop_front()});
            barrier.wait();
            let submit = claim_pending(&mut q.lock().unwrap(), &pool, true, 0, 0);
            [worker.join().unwrap(),submit]
        });
        let winners: Vec<_> = claims.into_iter().flatten().collect();
        assert_eq!(winners.len(),1); assert!(Arc::ptr_eq(&winners[0],&pool[0]));
        assert!(q.into_inner().unwrap().is_empty());
    }
    println!("{cases} equivalent decisions and residual queues; 64 one-owner contention checks passed");
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    source = parser.parse_args().source.read_bytes()
    if sha256(source).hexdigest() != UPSTREAM:
        parser.error("expected pristine thin.rs from VODKA v0.8.1 (da4549a76632)")
    old = source.decode("utf-8")
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        path = root / FILE
        path.parent.mkdir(parents=True)
        path.write_bytes(source)
        subprocess.run(["git", "apply", "--no-index", str(PATCH)], cwd=root, check=True)
        new = path.read_text(encoding="utf-8")
        parts = {
            "__WEIGHT__": item(old, "    fn remaining_work("),
            "__OLD__": item(old, "fn claim_pending(").replace("fn claim_pending(", "fn baseline(", 1),
            "__NEW__": item(new, "fn claim_pending("),
            "__GATE_TEST__": item(new, "    fn single_choice_claims_require_membership_and_respect_worker_priority("),
        }
        fixture = FIXTURE
        for anchor, code in parts.items():
            fixture = fixture.replace(anchor, code)
        (root / "check.rs").write_text(fixture, encoding="utf-8")
        subprocess.run(["rustc", "--edition=2024", "-O", "check.rs", "-o", "check"], cwd=root, check=True)
        subprocess.run([str(root / "check")], cwd=root, check=True)


if __name__ == "__main__":
    main()
