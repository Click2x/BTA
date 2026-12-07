//! Offline cost of `Layout::tile` / `Layout::detile` for the read-back kinds
//! and a streamed texture. Run:
//! cargo test --release -p leonida-formats --test tile_cost -- --ignored --nocapture
use leonida_formats::texture::{Desc, Dimension, Layout, Swizzle};
use std::time::Instant;

fn median_us(mut f: impl FnMut(), reps: usize) -> f64 {
    for _ in 0..3 {
        f();
    }
    let mut t: Vec<f64> = (0..reps)
        .map(|_| {
            let s = Instant::now();
            f();
            s.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    t.sort_by(|a, b| a.partial_cmp(b).unwrap());
    t[reps / 2]
}

fn case(name: &str, w: u32, h: u32, eb: u32, block: u32, mips: u32, sw: Swizzle) {
    let desc = Desc { dimension: Dimension::Tex2d, width: w, height: h, depth: 1, mips, element_bytes: eb, block, samples: 1, swizzle: sw };
    let layout = match Layout::new(&desc) {
        Ok(l) => l,
        Err(e) => return println!("{name:<22} sw{:<3} layout error {e:?}", sw.0),
    };
    let mut tiled = vec![0x5au8; layout.size as usize];
    let (mut tile_us, mut detile_us) = (0.0, 0.0);
    for mip in 0..mips {
        let bw = ((w >> mip).max(1)).div_ceil(block) as usize;
        let bh = ((h >> mip).max(1)).div_ceil(block) as usize;
        let pitch = (bw * eb as usize).next_multiple_of(256);
        let mut linear = vec![0x33u8; pitch * bh];
        let bytes = pitch * bh;
        let from = layout.bytes_from(mip) as usize;
        let r = layout.detile(&tiled, mip, 0, &mut linear, pitch, bytes);
        if let Err(e) = r {
            return println!("{name:<22} sw{:<3} mip {mip} detile error {e:?}", sw.0);
        }
        let _ = from;
        detile_us += median_us(|| layout.detile(&tiled, mip, 0, &mut linear, pitch, bytes).unwrap(), 41);
        let lin = linear.clone();
        tile_us += median_us(|| layout.tile(&mut tiled, mip, 0, &lin, pitch, bytes).unwrap(), 41);
    }
    let mb = layout.size as f64 / 1048576.0;
    println!(
        "{name:<22} sw{:<3} {mb:7.3} MiB  tile {tile_us:8.1} us ({:5.2} GB/s)  detile {detile_us:8.1} us ({:5.2} GB/s)",
        sw.0,
        layout.size as f64 / tile_us / 1e3,
        layout.size as f64 / detile_us / 1e3
    );
}

#[test]
#[ignore]
fn tile_cost() {
    let sws = [Swizzle::SW_64KB_S, Swizzle::SW_64KB_D, Swizzle::SW_4KB_S, Swizzle::SW_4KB_D, Swizzle::SW_256B_S];
    for sw in sws {
        case("256x256 R32F (f41)", 256, 256, 4, 1, 1, sw);
        case("256x256 RG32F (f16)", 256, 256, 8, 1, 1, sw);
        case("64x64 RG32F (f16)", 64, 64, 8, 1, 1, sw);
        case("128x128 RG16 (f36)", 128, 128, 4, 1, 1, sw);
        case("1024² BC7 full mips", 1024, 1024, 16, 4, 11, sw);
        case("2048² BC1 full mips", 2048, 2048, 8, 4, 12, sw);
        println!();
    }
}
