//! Conservative proofs for the console wave's first-lane reads on split-wave hosts.
//! Adapted from justrealyme's wave-uniform proof; see CREDITS.md.

use super::{Parts, lane_regions};
use crate::gfx10::{Fields, NULL, Operand};
use crate::io::Input;
use crate::ir::{Program, Reg, Value};
use crate::native::StageIo;
use crate::structure::{Atom, Bool, LaneExit, Structured};
use std::collections::HashSet;

/// A guest wave must be a run of x IDs that lies within one group row,
/// or the whole group must have just one row.
pub(super) fn x_aligned(wave64: bool, [x, y, z]: [u32; 3]) -> bool {
    wave64 && x != 0 && y != 0 && z != 0 && (x & 63 == 0 || (y == 1 && z == 1))
}

pub(super) fn wave_tid(x: &Parts<'_>) -> Option<Value> {
    let StageIo::Cs(cs) = &x.native.io else {
        return None;
    };
    if !x_aligned(x.native.wave64, cs.threads) {
        return None;
    }
    x.io.inputs.iter().find_map(|&(v, input)| match input {
        Input::ThreadIdInGroup(0) => Some(v),
        _ => None,
    })
}

/// The least fixed point: never presume that a loop-carried value proves itself.
pub(super) fn lane_uniform(
    p: &Program,
    st: &Structured,
    all: &[bool],
    tid_x: Option<Value>,
) -> HashSet<Value> {
    let regions = lane_regions(st);
    let order = crate::ir::reverse_postorder(&p.blocks);
    let is_mask = |v: Value| st.masks.contains_key(&v) || st.highs.contains_key(&v);
    let mut same = HashSet::new();
    // Atom::Lane is the compare's per-lane predicate *before* EXEC masking.
    // Proving it uniform does not prove that the resulting EXEC dword is uniform.
    let mut alike_predicates = HashSet::new();
    loop {
        let alike_guard = |g: Bool| {
            st.bools.support(g).iter().all(|a| match *a {
                Atom::Uniform(_) => true,
                Atom::Lane(v) => alike_predicates.contains(&v) || same.contains(&v),
                _ => false,
            })
        };

        // Start from the caller's full-block facts. Upgrade a partial block only
        // with affirmative evidence: every region covering it selects a whole
        // console wave. A false caller fact plus no region is not such evidence.
        let mut whole: Vec<_> = (0..p.blocks.len())
            .map(|b| all.get(b).copied().unwrap_or(false))
            .collect();
        if let Some(regions) = &regions {
            let mut inside = vec![false; whole.len()];
            let mut split = vec![false; whole.len()];
            for (d, region) in regions {
                let LaneExit::Branch { when, .. } = st.exits[*d] else {
                    continue;
                };
                let aligned = alike_guard(when);
                for (b, &covers) in region.iter().enumerate() {
                    if covers {
                        inside[b] = true;
                        split[b] |= !aligned;
                    }
                }
            }
            for b in 0..whole.len() {
                if inside[b] {
                    whole[b] = !split[b];
                }
            }
        }

        let mut next = HashSet::new();
        let mut next_predicates = HashSet::new();
        for &b in &order {
            let block = &p.blocks[b];
            let every_pred = block.preds.iter().all(|&q| whole[q]);
            for phi in &block.phis {
                if matches!(phi.reg, Reg::V(_))
                    && every_pred
                    && phi
                        .args
                        .iter()
                        .all(|a| next.contains(a) || same.contains(a))
                {
                    next.insert(phi.value);
                }
            }
            for (i, inst) in block.insts.iter().enumerate() {
                let known = |v: &Value| next.contains(v) || same.contains(v);
                let guard = st.guards[b][i];
                if guard.is_some_and(|g| !alike_guard(g)) {
                    continue;
                }
                // A skipped or partial write can leave the old value in place.
                // This gate precedes *every* fast path, including shift and LDS.
                if (guard.is_some() || !whole[b])
                    && !inst
                        .writes
                        .iter()
                        .filter(|(r, _)| matches!(r, Reg::V(_)))
                        .all(|(r, _)| inst.read(*r).is_some_and(|v| known(&v)))
                {
                    continue;
                }
                let name = inst.name();
                let semantic_read = |r: &Reg| matches!(r, Reg::V(_)) && !inst.preserved.contains(r);
                let implicit_alike = inst
                    .reads
                    .iter()
                    .all(|(r, v)| !semantic_read(r) || known(v));

                if let Fields::Ds {
                    addr: Some(Operand::Vector { reg, dwords: 1 }),
                    dst: Some(Operand::Vector { dwords: 1, .. }),
                    data,
                    gds: false,
                    ..
                } = &inst.fields
                {
                    if name == "ds_read_b32"
                        && data.is_empty()
                        && implicit_alike
                        && inst.read(Reg::V(*reg)).is_some_and(|v| known(&v))
                    {
                        next.extend(
                            inst.writes
                                .iter()
                                .filter(|(r, _)| matches!(r, Reg::V(_)))
                                .map(|w| w.1),
                        );
                    }
                    continue;
                }

                let Fields::Valu(v) = &inst.fields else {
                    continue;
                };
                if matches!(name, "v_cmpx_eq_u32" | "v_cmpx_ne_u32") {
                    // Name only the raw predicate, never EXEC as data. Do not
                    // accept arbitrary special inline sources such as LDS_DIRECT.
                    let ordinary = |op: &Operand| match *op {
                        Operand::Vector { reg, dwords: 1 } => {
                            inst.read(Reg::V(reg)).is_some_and(|a| known(&a))
                        }
                        Operand::Scalar { code: NULL, .. } => true,
                        Operand::Scalar { code, dwords: 1 } => {
                            inst.read(Reg::S(code)).is_some_and(|a| !is_mask(a))
                        }
                        Operand::Const(128..=208) | Operand::Literal(_) => true,
                        _ => false,
                    };
                    if v.dpp.is_none()
                        && v.sdwa.is_none()
                        && v.src.len() == 2
                        && implicit_alike
                        && v.src.iter().all(ordinary)
                        && let Some(low) = inst.write(Reg::S(crate::ir::EXEC))
                    {
                        next_predicates.insert(low);
                    }
                    continue;
                }
                if v.dpp.is_some()
                    || v.sdwa.is_some()
                    || name.starts_with("v_mbcnt")
                    || name.starts_with("v_cmpx")
                    || name.starts_with("v_movrel")
                    || name.starts_with("v_swaprel")
                    || name.starts_with("v_div_fmas")
                    || name == "v_cndmask_b32"
                    || name.contains("lane")
                {
                    continue;
                }
                // Precisely the unmodified x >> 6. Shift counts such as 32 and
                // 64 wrap in a 32-bit shift; they must never establish this fact.
                if let (
                    Some(tid),
                    "v_lshrrev_b32",
                    [Operand::Const(134), Operand::Vector { reg, dwords: 1 }],
                ) = (tid_x, name, v.src.as_slice())
                    && v.neg == 0
                    && v.abs == 0
                    && v.neg_hi == 0
                    && v.opsel == 0
                    && v.opsel_hi == 0
                    && v.omod == 0
                    && !v.clamp
                    && inst.read(Reg::V(*reg)) == Some(tid)
                    && inst
                        .reads
                        .iter()
                        .all(|(r, val)| !semantic_read(r) || *val == tid)
                {
                    next.extend(
                        inst.writes
                            .iter()
                            .filter(|(r, _)| matches!(r, Reg::V(_)))
                            .map(|w| w.1),
                    );
                    continue;
                }

                // Preserve main's explicit-vs-preservation distinction: MAC's
                // accumulator and the other side of a swap are real inputs.
                let alike = v.src.iter().all(|op| match *op {
                    Operand::Vector { reg, dwords } => {
                        dwords != 0
                            && (0..dwords).all(|off| {
                                reg.checked_add(off)
                                    .and_then(|r| inst.read(Reg::V(r)))
                                    .is_some_and(|a| known(&a))
                            })
                    }
                    Operand::Scalar { code, .. } if code != NULL => inst
                        .read(Reg::S(code))
                        .is_none_or(|a| !is_mask(a) || known(&a)),
                    _ => true,
                });
                if alike && implicit_alike {
                    next.extend(inst.writes.iter().filter(|w| w.0 != Reg::Scc).map(|w| w.1));
                }
            }
        }
        if next.is_subset(&same) && next_predicates.is_subset(&alike_predicates) {
            return same;
        }
        same.extend(next);
        alike_predicates.extend(next_predicates);
    }
}
