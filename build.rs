// Bakes the icon from src/icon.rs into the exe, so Explorer, the taskbar and pins show it.
include!("src/icon.rs");

/// .ico with 32-bit BMP images (BGRA bottom-up + empty AND mask).
fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| {
        let px = icon_rgba(s);
        let mut b = Vec::new();
        b.extend(40u32.to_le_bytes()); // BITMAPINFOHEADER
        b.extend((s as i32).to_le_bytes());
        b.extend((2 * s as i32).to_le_bytes()); // colour + mask
        b.extend(1u16.to_le_bytes());
        b.extend(32u16.to_le_bytes());
        b.extend([0u8; 24]);
        for y in (0..s).rev() {
            for x in 0..s {
                let i = ((y * s + x) * 4) as usize;
                b.extend([px[i + 2], px[i + 1], px[i], px[i + 3]]);
            }
        }
        b.extend(vec![0u8; ((s + 31) / 32 * 4 * s) as usize]);
        b
    }).collect();

    let mut out = vec![0, 0, 1, 0];
    out.extend((sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len();
    for (&s, img) in sizes.iter().zip(&images) {
        out.extend([s as u8, s as u8, 0, 0]); // 256 is stored as 0
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend((img.len() as u32).to_le_bytes());
        out.extend((offset as u32).to_le_bytes());
        offset += img.len();
    }
    images.into_iter().for_each(|img| out.extend(img));
    out
}

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    let dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico_path = dir.join("colortune.ico");
    std::fs::write(&ico_path, ico(&[16, 24, 32, 48, 64, 256])).unwrap();
    let rc = dir.join("colortune.rc");
    std::fs::write(&rc, format!("1 ICON \"{}\"\n", ico_path.display().to_string().replace('\\', "\\\\"))).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().unwrap();
}
