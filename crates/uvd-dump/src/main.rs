// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

mod checks;
mod stats;

use stats::Stats;
use std::process::ExitCode;
use uvd::Tome;

fn dump(path: &str, verbose: bool, st: &mut Stats) -> std::io::Result<bool> {
    let data = std::fs::read(path)?;
    let t = Tome::parse(&data)?;
    let crc_ok = t.stored_crc() == t.computed_crc();
    println!("{path}");
    println!(
        "  size {}  crc {:#010x} {}",
        data.len(),
        t.stored_crc(),
        if crc_ok { "ok" } else { "MISMATCH" }
    );
    println!("  settings {:?}", t.settings());
    println!("  aabb {:?}", t.aabb());
    println!("  items {}  targets {}", t.items(), t.targets());
    for s in t.sections() {
        println!(
            "  section {:#04x}  {:#08x}..{:#08x}  ({} bytes)",
            s.slot,
            s.range.start,
            s.range.end,
            s.range.len()
        );
    }
    let parts: Vec<(u32, &[u8])> = t
        .sections()
        .iter()
        .map(|s| (s.slot, &data[s.range.clone()]))
        .collect();
    let round_trip = uvd::assemble(&data, &parts) == data;
    if !round_trip {
        println!("  ROUND TRIP MISMATCH");
    }
    let mut ok = crc_ok && round_trip;
    match t.bit_array() {
        Ok(Some(b)) => println!("  0x58: {} values, width {}", b.values.len(), b.width),
        Ok(None) => {}
        Err(e) => {
            ok = false;
            println!("  0x58 ERROR {e}");
        }
    }
    let regions = t.tile_regions();
    if regions.is_none() && t.items() > 0 {
        ok = false;
        println!("  TILE TREE ERROR");
    }
    match t.blocks() {
        Ok(blocks) => {
            for b in &blocks {
                if let Some(r) = regions.as_ref().and_then(|r| r.get(b.index))
                    && *r != b.aabb
                {
                    ok = false;
                    println!("  block {} AABB differs from its tile region", b.index);
                }
                println!(
                    "  block {} @{:#x} flag {} nodes {} records {} floats {}",
                    b.index,
                    b.file_offset,
                    b.flag,
                    b.nodes.len(),
                    b.record_count(),
                    b.float_count()
                );
                if verbose {
                    for n in &b.nodes {
                        println!("    {n:?}");
                        for f in b.faces(n).into_iter().flatten() {
                            println!("      {f:?}");
                        }
                    }
                }
            }
        }
        Err(e) => {
            ok = false;
            println!("  0xA0 ERROR {e}");
        }
    }
    if let Ok(blocks) = t.blocks() {
        ok &= checks::faces(&t, &blocks, st, path);
        ok &= checks::block_trees(&blocks, st, path);
        ok &= checks::runs(&t, &blocks, st, path);
        checks::touching(&t, &blocks, st, path);
        ok &= checks::locate(&t, &blocks, st, path);
    }
    Ok(ok)
}

fn main() -> ExitCode {
    let mut verbose = false;
    let mut st = Stats::default();
    let mut failed = 0usize;
    let mut total = 0usize;
    let mut paths = Vec::new();
    for arg in std::env::args().skip(1) {
        match arg.strip_prefix('@') {
            Some(list) => match std::fs::read_to_string(list) {
                Ok(text) => paths.extend(text.lines().filter(|l| !l.is_empty()).map(str::to_owned)),
                Err(e) => {
                    eprintln!("{list}: {e}");
                    return ExitCode::FAILURE;
                }
            },
            None => paths.push(arg),
        }
    }
    for arg in paths {
        if arg == "-v" {
            verbose = true;
            continue;
        }
        total += 1;
        match dump(&arg, verbose, &mut st) {
            Ok(true) => {}
            Ok(false) => failed += 1,
            Err(e) => {
                failed += 1;
                eprintln!("{arg}: {e}");
            }
        }
    }
    if total > 1 {
        st.print();
        eprintln!("{total} files, {failed} failed");
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
