use super::super::{Attr, Lower, Val, quad};
use super::*;
use crate::native::MeshIo;

fn dpp16(control: u32, fi: bool, bound: bool) -> [u32; 2] {
    // v_mov_b32 v2, v1 with all rows and banks enabled.
    [
        0x7e04_02fa,
        0xff00_0001 | control << 8 | u32::from(fi) << 18 | u32::from(bound) << 19,
    ]
}

fn swizzle(pattern: u32) -> [u32; 2] {
    [0xd8d4_8000 | pattern, 0x0200_0001] // ds_swizzle_b32 v2, v1
}

fn pixel() -> StageIo {
    StageIo::Ps {
        inputs: vec![],
        input_addr: 0,
        db_shader_control: 0,
        patches: vec![],
    }
}

fn run(
    stage_io: StageIo,
    excluded: u32,
    instruction: [u32; 2],
    flat_base: u32,
    host_active: u64,
    expected: &[(u32, u32)],
) {
    let (stage, wave64) = match stage_io {
        StageIo::Cs(_) => (HwStage::Cs, false),
        StageIo::Ps { .. } => (HwStage::Ps, false),
        StageIo::Ms(_) => (HwStage::Ms, true),
        _ => unreachable!(),
    };
    let words = [
        0x7e02_0287,            // v_mov_b32 v1, 7
        0x7e04_0289,            // v_mov_b32 v2, 9
        0x7daa_0080 | excluded, // v_cmpx_ne_u32 v0, excluded
        instruction[0],
        instruction[1],
        S_ENDPGM,
    ];
    let native = NativeProgram {
        stage,
        wave64,
        vgprs: 4,
        layout: vec![],
        used: vec![],
        io: stage_io,
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };
    let p = ir::build(&native.code, wave64, native.vgprs).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, stage, Some(&st)).unwrap();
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
    lower(&parts).unwrap();
    let bad = Default::default();
    let mut l = Lower::new(&parts, &bad);
    // Supply a varying VGPR with known values, so the compare narrows EXEC
    // while every participating host lane still reaches the read.
    let input = p
        .inputs
        .iter()
        .find(|&&(reg, _)| reg == ir::Reg::V(0))
        .unwrap()
        .1;
    let entry = l.s.entry;
    let id = l.s.op(
        entry,
        "waveGetLaneIndex",
        Attr::ReadOnly,
        l.s.t.i32,
        111,
        &[],
    );
    l.vals.insert(input, Val::I32(id));
    let insts = &p.blocks[0].insts;
    for (i, inst) in insts[..4].iter().enumerate() {
        assert!(l.inst(0, i).is_ok(), "{} did not lower", inst.name());
    }
    let result = l.i32_of(insts[3].write(ir::Reg::V(2)).unwrap()).unwrap();
    for &(lane, value) in expected {
        assert_eq!(
            l.s.m.eval_lane(result, lane, flat_base, host_active),
            value,
            "host lane {lane}"
        );
    }
}

#[test]
fn dpp_and_swizzle_follow_source_exec_in_compute() {
    let compute = || {
        StageIo::Cs(ComputeIo {
            rsrc2: 0,
            threads: [32, 1, 1],
        })
    };
    let all = u64::from(u32::MAX);
    for (instruction, expected) in [
        (dpp16(0x00, false, true), 0),  // inactive DPP16 source reads zero
        (dpp16(0x00, false, false), 9), // inactive DPP16 source preserves destination
        (dpp16(0x00, true, true), 7),   // fetch-inactive reads source anyway
        ([0x7e04_02e9, 1], 0),          // DPP8 broadcasts lane 0, fi clear
        ([0x7e04_02ea, 1], 7),          // same broadcast with fi set
        (swizzle(0x00), 0),
    ] {
        run(compute(), 0, instruction, 0, all, &[(0, 9), (1, expected)]);
    }
    // A row shift outside the row preserves the destination with bound clear
    // and reads zero with bound set, even with fetch-inactive enabled.
    run(
        compute(),
        31,
        dpp16(0x111, true, false),
        0,
        all,
        &[(0, 9), (1, 7)],
    );
    run(
        compute(),
        31,
        dpp16(0x111, true, true),
        0,
        all,
        &[(0, 0), (1, 7)],
    );
}

#[test]
fn non_quad_reads_handle_a_host_absent_source() {
    let compute = || {
        StageIo::Cs(ComputeIo {
            rsrc2: 0,
            threads: [32, 1, 1],
        })
    };
    // Receivers 5 and 6 select sources 1 and 2. Lane 1 is absent on the
    // host; the EXEC comparison excludes only lane 31.
    let host_active = u64::from(u32::MAX) & !(1 << 1);
    for (instruction, absent) in [
        ([0xd8d4_101f, 0x0200_0001], 0), // ds_swizzle_b32 with lane XOR 4
        (dpp16(0x114, false, false), 9), // row shift right 4, preserve destination
        (dpp16(0x114, false, true), 0),  // row shift right 4, zero source
    ] {
        run(
            compute(),
            31,
            instruction,
            0,
            host_active,
            &[(5, absent), (6, 7)],
        );
    }
}

#[test]
fn wave32_pixel_reads_select_the_high_host_ballot_word() {
    quad::TEST_ON.set(Some(false));
    for instruction in [swizzle(0x00), dpp16(0x00, false, true)] {
        run(pixel(), 0, instruction, 0, u64::MAX, &[(1, 0), (33, 7)]);
    }
    quad::TEST_ON.set(None);
}

#[test]
fn pixel_quad_reads_keep_helpers_with_exec_set() {
    quad::TEST_ON.set(Some(true));
    for instruction in [swizzle(0x00), dpp16(0x00, false, true)] {
        // Host lanes 0 and 4 are helpers. The shader masks lane 4 out of EXEC.
        run(
            pixel(),
            4,
            instruction,
            0,
            !0x11,
            &[(1, 7), (5, 0)],
        );
    }
    quad::TEST_ON.set(None);
}

#[test]
fn mesh_quad_reads_use_the_host_lane_in_the_second_wave() {
    let mesh = || {
        StageIo::Ms(MeshIo {
            outputs: vec![],
            clip_cntl: 0,
            threads: 64,
            max_vertices: 64,
            max_primitives: 64,
            topology: 2,
            lds_bytes: 0,
        })
    };
    let all = u64::from(u32::MAX);
    for instruction in [swizzle(0xe4), dpp16(0xe4, false, true)] {
        run(mesh(), 1, instruction, 32, all, &[(0, 7), (2, 7)]);
    }
    for instruction in [swizzle(0xb1), dpp16(0xb1, false, true)] {
        run(mesh(), 1, instruction, 32, all, &[(0, 0), (3, 7)]);
    }
}
