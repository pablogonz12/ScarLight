use super::{RootType, S_ENDPGM, lower_wave, lower_with, root};

// buffer_load_format_d16_xy v12, off, s[12:15], 0
const LOAD_D16: [u32; 2] = [0xe204_0000, 0x8003_0c00];

#[test]
fn selected_heap_descriptor_reads_integer_metadata() {
    let words = [
        0xBE84_0300,
        0xBE85_0380,
        0xF408_0202,
        0xFA00_0000,
        0xF408_0302,
        0xFA00_0020,
        0xBF06_8001,
        0x8590_0C08,
        0x8592_0E0A,
        // Same access as LOAD_D16, with descriptor s[16:19].
        LOAD_D16[0],
        0x8004_0c00,
        0xD834_0000,
        0x0000_0C00,
        S_ENDPGM,
    ];
    let l = lower_with(
        &words,
        vec![
            root(RootType::ResourceHeap, 0, 0),
            root(RootType::Constants, 1, 1),
        ],
        vec![],
    )
    .unwrap();
    assert!(
        l.root_srvs
            .contains(&super::super::super::shader::SLOT_STRIDES)
    );
}

#[test]
fn per_lane_heap_descriptor_reads_integer_metadata() {
    let mut words = crate::resource::tests::WATERFALL_FETCHED_WAVE32.to_vec();
    let at = words
        .windows(2)
        .position(|w| w == [0xF09C_0F08, 0x0043_0C02])
        .unwrap();
    words[at..at + 2].copy_from_slice(&LOAD_D16);
    for op in [0x7E20_0508, 0x7E22_0509, 0x7E24_050A, 0x7E26_050B] {
        let i = words.iter().position(|&w| w == op).unwrap();
        words[i] = 0xBF80_0000;
    }
    for operand in [0x0002_1010, 0x0002_1412] {
        let i = words.iter().position(|&w| w == operand).unwrap();
        words[i - 1..=i].fill(0xBF80_0000);
        words[i + 1] = 0xBF80_0000;
    }
    let l = lower_wave(
        &words,
        vec![
            root(RootType::ResourceHeap, 0, 0),
            root(RootType::Table, 1, 1),
        ],
        vec![],
        false,
    )
    .unwrap();
    assert!(
        l.root_srvs
            .contains(&super::super::super::shader::SLOT_STRIDES)
    );
}
