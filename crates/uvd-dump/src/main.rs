// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

mod checks;
mod lint;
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

/// Where `p` falls in the tome, and the cell's target list.
fn at(path: &str, p: [f32; 3]) -> std::io::Result<()> {
    let data = std::fs::read(path)?;
    let t = Tome::parse(&data)?;
    let loc = uvd::Locator::new(&t)?.locate(p)?;
    let mut line = format!("{path}\t{loc:?}");
    if let Some((_, node, ord, v)) = uvd::Locator::new(&t)?.leaf(p) {
        line += &format!("\tleaf node {node} ordinal {ord} {v:?}");
    }
    if let uvd::Location::Cell { tile, cell } = loc {
        let blocks = t.blocks()?;
        let runs = t
            .runs()?
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "no 0x58 runs"))?;
        let node = blocks
            .iter()
            .find(|b| b.index == tile)
            .and_then(|b| b.nodes.get(cell as usize))
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "cell past its block's nodes",
                )
            })?;
        let targets = runs.cell_targets(node)?;
        line += &format!("\t{}\t{targets:?}", targets.len());
        let block = blocks
            .iter()
            .find(|b| b.index == tile)
            .expect("found above");
        let mut faces: Vec<String> = block
            .faces(node)
            .iter()
            .map(|f| match f {
                Some(f) if f.boundary => format!(
                    "{}{}:boundary",
                    b"xyz"[f.axis as usize] as char,
                    ["-", "+"][f.side as usize]
                ),
                Some(f) => format!(
                    "{}{}:{}",
                    b"xyz"[f.axis as usize] as char,
                    ["-", "+"][f.side as usize],
                    f.neighbour
                ),
                None => "other".into(),
            })
            .collect();
        faces.sort();
        faces.dedup();
        line += &format!("\tfaces {}", faces.join(" "));
    }
    println!("{line}");
    Ok(())
}

/// Every block node's box, target count and targets, and every face record with its plane and rectangle in world
/// units.
fn graph(path: &str) -> std::io::Result<()> {
    let data = std::fs::read(path)?;
    let t = Tome::parse(&data)?;
    let runs = t.runs()?;
    for b in t.blocks()? {
        let (lo, hi) = (b.aabb.min, b.aabb.max);
        let w = |axis: usize, q: u16| lo[axis] + (hi[axis] - lo[axis]) * f32::from(q) / 65535.0;
        for (i, node) in b.nodes.iter().enumerate() {
            let bx = b.node_box(i);
            let targets = match &runs {
                Some(r) if node.target_count > 0 => r.cell_targets(node)?,
                _ => Vec::new(),
            };
            let targets: Vec<String> = targets.iter().map(u32::to_string).collect();
            println!(
                "N\t{}\t{i}\t{:?}\t{:?}\t{}\t{}",
                b.index,
                bx.min,
                bx.max,
                node.target_count,
                targets.join(",")
            );
            for f in b.faces(node).into_iter().flatten() {
                let a = f.axis as usize;
                let (a1, a2) = ((a + 1) % 3, (a + 2) % 3);
                println!(
                    "F\t{}\t{i}\t{a}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    b.index,
                    f.side,
                    if f.boundary {
                        -1
                    } else {
                        i64::from(f.neighbour)
                    },
                    w(a, f.plane),
                    w(a1, f.rect[0].0),
                    w(a1, f.rect[0].1),
                    w(a2, f.rect[1].0),
                    w(a2, f.rect[1].1),
                );
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, files @ ..] = args.as_slice()
        && flag == "--lint"
    {
        let mut l = lint::Lint::default();
        let mut ok = true;
        for f in files {
            if let Err(e) = l.tome(f, files.len() <= 3) {
                eprintln!("{f}: {e}");
                ok = false;
            }
        }
        l.report();
        return if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if let [flag, files @ ..] = args.as_slice()
        && flag == "--graph"
    {
        let mut ok = true;
        for f in files {
            if let Err(e) = graph(f) {
                eprintln!("{f}: {e}");
                ok = false;
            }
        }
        return if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if let [flag, xyz, files @ ..] = args.as_slice()
        && flag == "--at"
    {
        let p: Vec<f32> = xyz
            .split(',')
            .filter_map(|v| v.trim().parse().ok())
            .collect();
        let Ok(p) = <[f32; 3]>::try_from(p) else {
            eprintln!("--at takes x,y,z");
            return ExitCode::FAILURE;
        };
        let mut ok = true;
        for f in files {
            if let Err(e) = at(f, p) {
                eprintln!("{f}: {e}");
                ok = false;
            }
        }
        return if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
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
