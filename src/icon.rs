// The ColorTune icon: three additive red/green/blue circles on a dark rounded square.
// Drawn in code so the window icon and the exe icon (build.rs) come from one place.

/// RGBA pixels, `size` x `size`, 4x4 supersampled for smooth edges.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    const CIRCLES: [(f32, f32, [f32; 3]); 3] = [
        (0.50, 0.37, [255.0, 50.0, 50.0]),
        (0.36, 0.62, [40.0, 220.0, 80.0]),
        (0.64, 0.62, [60.0, 110.0, 255.0]),
    ];
    let (n, s) = (4, size as f32);
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..n {
                for sx in 0..n {
                    let u = (x as f32 + (sx as f32 + 0.5) / n as f32) / s;
                    let v = (y as f32 + (sy as f32 + 0.5) / n as f32) / s;
                    // rounded square, corner radius 0.22
                    let (r, half) = (0.22, 0.5);
                    let dx = ((u - 0.5).abs() - (half - r)).max(0.0);
                    let dy = ((v - 0.5).abs() - (half - r)).max(0.0);
                    if dx * dx + dy * dy > r * r { continue }
                    let mut c = [28.0f32, 30.0, 36.0];
                    for (cx, cy, col) in CIRCLES {
                        if (u - cx).powi(2) + (v - cy).powi(2) <= 0.23 * 0.23 {
                            for k in 0..3 { c[k] += col[k] }
                        }
                    }
                    for k in 0..3 { acc[k] += c[k].min(255.0) }
                    acc[3] += 255.0;
                }
            }
            let samples = (n * n) as f32;
            // average colour over covered samples only, alpha = coverage
            let cover = acc[3] / 255.0;
            for k in 0..3 { out.push(if cover > 0.0 { (acc[k] / cover).round() as u8 } else { 0 }) }
            out.push((acc[3] / samples).round() as u8);
        }
    }
    out
}
