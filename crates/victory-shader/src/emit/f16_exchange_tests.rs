//! A split wave's second masked f16 sum must not see its first sum's absent half.
use super::*;
use crate::native::{ComputeIo, ResourceType, RootParam, RootType, StageIo, UsedResource};

fn program(sites: &[(u32, u32)]) -> NativeProgram {
    let mut words = vec![0xBE85_0380u32, 0xF408_0202, 0xFA00_0000]; // raw UAV into s[8:11]
    for (n, &(threshold, term)) in sites.iter().enumerate() {
        words.extend([
            0x7E0E_02FF,
            term,                    // v7 = this site's distinct half
            0x7D88_0000 | threshold, // vcc = v0 < s[threshold]
            0xBE8C_246A,
            0xBF88_0017, // save EXEC, skip to its restore
        ]);
        words.extend(super::wave::WAVE_OR_V7_TO_S7.iter().map(|&w| {
            if w >> 25 == 28 {
                (w & 0x01FF_FFFF) | 50 << 25
            } else {
                w
            }
        })); // v_add_f16
        words.extend([
            0x7E12_0207,
            0xE070_0000 | (4 * n as u32),
            0x8002_0900,
            0xBEFE_040C,
        ]);
    }
    words.push(0xBF81_0000);
    NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1,
            threads: [64, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

/// Use the public emission path, not just the first lowering attempt.
pub(super) fn translated(native: &NativeProgram, host_wave: u32) -> HostShader {
    let bytes = crate::dxbc::build(&[]);
    let c = Container::parse(&bytes).unwrap();
    let p = ir::build(&native.code, native.wave64, native.vgprs).unwrap();
    let st = structure::structure(&p).unwrap();
    let io = io::raise(&p, native).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let prior = lower::TEST_HOST_WAVE.replace(Some(host_wave));
    let result = emit(&c, native, &p, &st, &io, &res);
    lower::TEST_HOST_WAVE.set(prior);
    result.unwrap()
}

fn direct(
    native: &NativeProgram,
    p: &ir::Program,
    host_wave: u32,
    markers: &HashSet<usize>,
) -> Result<HostShader, ShaderError> {
    let bytes = crate::dxbc::build(&[]);
    let c = Container::parse(&bytes).unwrap();
    let st = structure::structure(p).unwrap();
    let io = io::raise(p, native).unwrap();
    let res = resource::track(p, &native.layout, native.stage, Some(&st)).unwrap();
    let prior = lower::TEST_HOST_WAVE.replace(Some(host_wave));
    let result = emit_program(&c, native, p, &st, &io, &res, markers);
    lower::TEST_HOST_WAVE.set(prior);
    result.map(|(shader, wave)| {
        assert_eq!(wave, Some(host_wave));
        shader
    })
}

#[test]
fn adjacent_masked_f16_sums_publish_both_halves_each_time() {
    // For s0=64, s1=32, the observable dwords are half(64*1) and half(32*3).
    // The second must be 96, not 128 from including site 1's old upper half.
    for threads in [64, 128] {
        let mut native = program(&[(0, 0x3c00), (1, 0x4200)]);
        let StageIo::Cs(cs) = &mut native.io else {
            unreachable!()
        };
        cs.threads = [threads, 1, 1];
        let p = ir::build(&native.code, true, native.vgprs).unwrap();
        let expected = ir::without_skips(&p, true).expect("both skips are removable");
        // Identify *both* original synthetic sums independently of the retry marker analysis.
        let sites: HashSet<_> = expected
            .blocks
            .iter()
            .flat_map(|b| &b.insts)
            .filter(|i| i.name() == "s_or_saveexec_b64")
            .map(|i| i.machine.offset)
            .collect();
        assert_eq!(sites.len(), 2);
        let got = translated(&native, 32).dxil;
        let masked_wide = direct(&native, &expected, 32, &sites).unwrap().dxil;
        let exact_tree = direct(&native, &expected, 32, &HashSet::new())
            .unwrap()
            .dxil;
        assert!(
            got == masked_wide,
            "{threads} threads: must match two converged masked f32 sums"
        );
        assert!(
            got != exact_tree,
            "a retry must preserve the one-rounding widened arithmetic"
        );
    }
}

#[test]
fn divergent_split_f16_requests_a_retry_but_unsplit_wave_stays_native() {
    let native = program(&[(0, 0x4200)]);
    let p = ir::build(&native.code, true, native.vgprs).unwrap();
    assert!(matches!(
        direct(&native, &p, 32, &HashSet::new()),
        Err(ShaderError::Unsupported {
            what: lower::SPLIT_F16,
            ..
        })
    ));
    let got = translated(&native, 64).dxil;
    let control = direct(&native, &p, 64, &HashSet::new()).unwrap().dxil;
    assert!(
        got == control,
        "native wave64 needs neither LDS nor an emission retry"
    );
}
