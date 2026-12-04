//! Execute just the straight-line entry instructions used to assign thread IDs.
//! Both waves reach the barrier before either wave takes the shared counter.
//! Unsupported IR fails the test rather than silently supplying a value.

use super::*;

pub(in crate::emit) fn run(m: &Module, entry: usize, id: V, widths: [usize; 2]) -> Vec<Vec<u32>> {
    let V::Inst(id) = id else {
        panic!("expected an instruction result")
    };
    let body = &m.blocks[entry].body;
    let name = |f: u32| m.funcs[f as usize].name.as_str();
    let barrier = body
        .iter()
        .position(
            |&i| matches!(m.insts[i as usize].op, Op::Call(f, _) if name(f) == "dx.op.barrier"),
        )
        .expect("group counter initialization must meet at a barrier");
    let end = body.iter().position(|&i| i == id).expect("entry thread ID");
    let mut values = widths.map(|_| vec![Vec::new(); m.insts.len()]);
    let mut lds = HashMap::new();
    for phase in [&body[..barrier], &body[barrier + 1..=end]] {
        for (n, values) in widths.into_iter().zip(&mut values) {
            for &i in phase {
                let read = |v: V, lane: usize| match v {
                    V::Inst(v) => values[v as usize][lane],
                    _ => m.int_value(v).expect("integer operand") as u32,
                };
                let op = &m.insts[i as usize].op;
                let mut result = Vec::with_capacity(n);
                for lane in 0..n {
                    let get = |v| read(v, lane);
                    let x = match *op {
                        Op::Bin(Bin::Add, a, b) => get(a).wrapping_add(get(b)),
                        Op::Bin(Bin::And, a, b) => get(a) & get(b),
                        Op::Bin(Bin::URem, a, b) => get(a) % get(b),
                        Op::Cmp(pred::EQ, a, b) => u32::from(get(a) == get(b)),
                        Op::Select(c, a, b) => get(if get(c) != 0 { a } else { b }),
                        Op::Gep(_, V::Global(g), ref indices) => {
                            assert_eq!(m.globals[g as usize].space, 3);
                            assert_eq!(indices.len(), 2);
                            assert_eq!(get(indices[0]), 0);
                            get(indices[1])
                        }
                        Op::Store(p, v) => {
                            lds.insert(get(p), get(v));
                            0
                        }
                        Op::AtomicRmw(Rmw::Add, p, v) => {
                            let slot = lds.get_mut(&get(p)).expect("initialized LDS slot");
                            let old = *slot;
                            *slot = old.wrapping_add(get(v));
                            old
                        }
                        Op::Call(f, ref args) => match name(f) {
                            "dx.op.waveGetLaneIndex" => lane as u32,
                            // Only the low ballot word is used on the 32-lane route.
                            "dx.op.waveActiveBallot" => {
                                (0..n).fold(0, |mask, k| mask | ((read(args[1], k) & 1) << k))
                            }
                            "dx.op.waveReadLaneFirst.i32" => read(args[1], 0),
                            f => panic!("unexpected entry intrinsic {f}"),
                        },
                        Op::Extract(V::Inst(a), 0)
                            if matches!(m.insts[a as usize].op, Op::Call(f, _)
                                if name(f) == "dx.op.waveActiveBallot") =>
                        {
                            values[a as usize][lane]
                        }
                        _ => panic!("unexpected entry instruction {op:?}"),
                    };
                    result.push(x);
                }
                values[i as usize] = result;
            }
        }
    }
    values.into_iter().map(|v| v[id as usize].clone()).collect()
}
