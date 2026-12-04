use super::*;
use crate::emit::bitcode::wave_schedule::run;
use crate::emit::lower::{Lower, TEST_HOST_WAVE, Val};

#[test]
fn split_48_threads_assign_unique_ids_with_the_tail_first() {
    let words = [0xD8D4_401F, 0x0100_0000, S_ENDPGM]; // ds_swizzle; needs console lane order
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 8,
        layout: vec![],
        used: vec![],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 0,
            threads: [48, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, &native).unwrap();
    let parts = Parts {
        native: &native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![],
        outputs: vec![],
        prims: vec![],
        mesh_stride: 0,
    };
    let bad = Default::default();
    let was = TEST_HOST_WAVE.replace(Some(32));
    let mut lower = Lower::new(&parts, &bad);
    TEST_HOST_WAVE.set(was);
    assert!(lower.halves.is_some());
    assert_eq!(lower.s.wave_size, Some(32));
    let Val::I32(id) = lower.thread_id(0) else {
        panic!("missing thread ID")
    };
    for widths in [[32, 16], [16, 32]] {
        let ids = run(&lower.s.m, lower.s.entry, id, widths);
        let expected: Vec<Vec<u32>> = widths
            .map(|width| {
                if width == 32 {
                    (0..32).collect()
                } else {
                    (32..48).collect()
                }
            })
            .into();
        assert_eq!(ids, expected, "48-thread group, arrival order {widths:?}");
    }
}
