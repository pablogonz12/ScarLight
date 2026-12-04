// SPDX-License-Identifier: GPL-3.0-or-later
//! Decode a raw, little-endian GFX10 instruction stream and report each stage.

use std::{env, fs, process};
use victory_shader::{gfx10, ir, structure};

fn main() {
    let mut paths = env::args_os().skip(1);
    let Some(path) = paths.next().filter(|_| paths.next().is_none()) else {
        eprintln!("usage: decode_raw <isa.bin>");
        process::exit(2);
    };
    let bytes = fs::read(path).unwrap_or_else(|error| {
        eprintln!("read error: {error}");
        process::exit(2);
    });
    let instructions = gfx10::decode(&bytes).unwrap_or_else(|error| {
        eprintln!("decode error: {error}");
        process::exit(1);
    });

    let mut unknown = 0;
    for inst in &instructions {
        if inst.name().is_none() {
            eprintln!(
                "unknown offset={:#x} encoding={:?} opcode={:#x}",
                inst.offset, inst.encoding, inst.opcode
            );
            unknown += 1;
        }
    }
    println!("decoded={} unknown={unknown}", instructions.len());
    if unknown != 0 {
        process::exit(1);
    }

    let program = match ir::build(&bytes, true, 256) {
        Ok(program) => program,
        Err(error) => {
            println!("ir_error={error}");
            return;
        }
    };
    match structure::structure(&program) {
        Ok(_) => println!("ir=ok structure=ok"),
        Err(error) => println!("ir=ok structure_error={error}"),
    }
}
