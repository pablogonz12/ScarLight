//! Numeric reads of the words of a copied wave64 lane mask (#267).
use crate::native::{ComputeIo, HwStage, NativeProgram, RootParam, RootType, StageIo};
use crate::{Container, io, ir, resource, structure};

/// VCC is true for lanes 1..63. Its words count to 31 and 32; both differ
/// from the ballot of only lane 1, which takes the optional lane branch.
fn lowered_word(
    read: u32,
    lane_branch: bool,
    host_wave: u32,
) -> Result<Vec<u8>, crate::ShaderError> {
    let mut words = vec![
        0xBE82_0300, // s_mov_b32 s2, s0 (table address)
        0xBE83_0380, // s_mov_b32 s3, 0
        0xF408_0101,
        0xFA00_0000, // s_load_dwordx4 s[4:7], s[2:3], null
        0x7D8A_0080, // v_cmp_ne_u32 vcc, 0, v0
    ];
    if lane_branch {
        words.extend([
            0xD4C2_0012,
            0x0002_0081, // v_cmp_eq_u32 s[18:19], 1, v0
            0xBE94_2412, // s_and_saveexec_b64 s[20:21], s[18:19]
            0xBF88_0009, // s_cbranch_execz -> restore EXEC
        ]);
    }
    words.extend([
        0xBE8A_036A,        // s_mov_b32 s10, vcc_lo
        0xBE8B_036B,        // s_mov_b32 s11, vcc_hi
        0xBE8C_030A,        // s_mov_b32 s12, s10
        0xBE8D_030B,        // s_mov_b32 s13, s11
        0xBEFE_040C,        // s_mov_b64 exec, s[12:13]
        0xBE8E_0F00 | read, // s_bcnt1_i32_b32 s14, read
        0x7E02_020E,        // v_mov_b32 v1, s14
        0xE070_0000,
        0x8001_0100, // buffer_store_dword v1, off, s[4:7], 0
    ]);
    if lane_branch {
        words.push(0xBEFE_0414); // s_mov_b64 exec, s[20:21]
    }
    words.push(0xBF81_0000); // s_endpgm
    let n = NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 8,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 1 << 1,
            threads: [64, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = ir::build(&n.code, n.wave64, n.vgprs)?;
    let st = structure::structure(&p)?;
    let resources = resource::track(&p, &n.layout, n.stage, Some(&st))?;
    let io = io::raise(&p, &n)?;
    let bytes = crate::dxbc::build(&[]);
    let c = Container::parse(&bytes)?;
    let was = super::lower::TEST_HOST_WAVE.replace(Some(host_wave));
    let out = super::emit(&c, &n, &p, &st, &io, &resources);
    super::lower::TEST_HOST_WAVE.set(was);
    out.map(|v| v.dxil)
}

fn check_counts(lane_branch: bool, host_wave: u32) {
    let word = |read| lowered_word(read, lane_branch, host_wave);
    let low = word(106).expect("direct VCC low");
    let high = word(107).expect("direct VCC high");
    assert_ne!(low, high, "controls must distinguish the two ballot dwords");
    assert!(
        word(12).expect("copied low") == low,
        "low count differed from VCC low"
    );
    assert!(
        word(13).expect("copied high") == high,
        "high count differed from VCC high"
    );
}

#[test]
fn a_wave64_mask_copied_into_exec_still_lowers_both_stored_counts() {
    check_counts(false, 64);
    check_counts(false, 32);
}

#[test]
fn a_wave64_mask_copied_in_a_lane_branch_counts_the_original_ballot() {
    check_counts(true, 64);
}
