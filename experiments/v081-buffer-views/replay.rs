// SPDX-License-Identifier: GPL-3.0-or-later
// Host-only harness. It is compiled next to the actual baseline/candidate Picks code.
use std::sync::Arc;
#[test]
fn same_valued_distinct_backings_moved_endpoints_and_last_watch() {
    let edge = 1u64 << WATCH_BUCKET_SHIFT;
    let big = (edge - 1, edge + WATCH_LARGE + 10);
    let small = (edge + 1, edge + 4);
    let (a, b) = (Arc::new(1u8), Arc::new(1u8));
    let mut p = Picks::<u8>::default();
    let check_slots = |p: &Picks<u8>, range, expected: &[u32]| {
        let mut got = Vec::new();
        p.slots_meeting(&[range], &mut got);
        got.sort_unstable();
        assert_eq!(got, expected);
    };
    let view = |rc: &Arc<u8>, from, to, watch, entry| Some(Picked {
        copy: Some((rc.clone(), from, to)), watch, entry,
    });
    p.update(0, view(&a, 11, 40, big, Some(1)));
    p.update(1, view(&a, 15, 20, big, Some(1)));
    let reader = p.published_spans();
    assert_eq!(reader.len(), 1);
    assert!(Arc::ptr_eq(&reader[0].0, &a));
    p.update(0, view(&a, 12, 38, big, Some(1)));
    let clipped = p.published_spans();
    assert_eq!((clipped[0].1,clipped[0].2), (12,38));
    assert_eq!((reader[0].1,reader[0].2), (11,40));
    p.update(0, view(&b, 12, 38, small, None));
    let mixed = p.published_spans();
    assert_eq!(mixed.len(), 2);
    for (rc, from, to) in mixed.iter() {
        assert_eq!((*from,*to), if Arc::ptr_eq(rc,&a) {(15,20)} else {
            assert!(Arc::ptr_eq(rc,&b)); (12,38)
        });
    }
    check_slots(&p, (edge-1,edge), &[1]);
    check_slots(&p, small, &[0,1]);
    assert_eq!(p.by_entry.iter().copied().collect::<Vec<_>>(), vec![(1,1)]);
    p.update(1,None);
    assert!(p.large_watches.is_empty());
    check_slots(&p, small, &[0]);
    p.update(0,None);
    assert!(p.by_bucket.is_empty() && p.by_watch.is_empty() && p.spans.is_empty());
    assert_eq!(p.views, 0);
    assert_eq!(reader.len(), 1);
}

#[cfg(not(test))]
fn measure(kind: &str) -> f64 {
    const SLOTS: usize = 4096;
    const SWEEPS: usize = 10;
    let banks: Vec<_> = (0..2*(SLOTS/16)).map(Arc::new).collect();
    let make = |i: usize, flip: bool| {
        let shared = kind == "shared-backing";
        let shift = usize::from(flip);
        let id = (if shared { i / 16 } else { i }) as u64;
        let base = 4096 + id * 1024;
        let backing = i / 16 + if matches!(kind, "backing" | "shared-backing" | "all") { shift*SLOTS/16 } else { 0 };
        let entry = if matches!(kind, "entry" | "all") { i + shift*SLOTS } else { i };
        let delta = if kind == "all" {shift as u64 * 32} else {0};
        Some(Picked { copy: Some((banks[backing].clone(),base,base+256)),
                      watch: (base-delta,base+256+delta), entry: Some(entry as u32) })
    };
    let mut p = Picks::<usize>::default();
    for flip in [false, true, false] {
        for i in 0..SLOTS { p.update(i as u32,make(i,flip)); }
        std::hint::black_box(p.published_spans());
    }
    let at = std::time::Instant::now();
    for step in 0..SWEEPS {
        for i in 0..SLOTS { p.update(i as u32,std::hint::black_box(make(i,step % 2 == 0))); }
        std::hint::black_box(p.published_spans());
    }
    let elapsed = at.elapsed().as_secs_f64()*1000.0/SWEEPS as f64;
    assert_eq!(p.views as usize,SLOTS); assert_eq!(p.by_entry.len(),SLOTS);
    assert_eq!(p.published_spans().len(),SLOTS/16);
    elapsed
}
#[cfg(not(test))]
fn main() {
    for case in ["unchanged","entry","backing","shared-backing","all"] {
        println!("{case} {:.6}", measure(case));
    }
}
