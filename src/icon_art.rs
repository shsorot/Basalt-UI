#![allow(dead_code)]

/// Pure-Rust 4x4 supersampled icon renderer for Basalt-UI:
/// Dark volcanic squircle tile + Basalt's 7-hexagon column mark with glowing ember-orange core.
pub fn render_rgba(size: u32) -> Vec<u8> {
    let s = size as usize;
    let mut out = vec![0u8; s * s * 4];
    let inv = 1.0 / (size as f32);

    // 7 pointy-top hexagons in normalized 0..64 design coordinates (matches Basalt's favicon.svg)
    // Scaled slightly inside a 0..64 squircle frame with comfortable padding
    const PAD_SCALE: f32 = 0.78;
    const OFFSET: f32 = 32.0 * (1.0 - PAD_SCALE);

    // Outer 6 hex centers + distinct basalt slate shades (sculpted 3D feel)
    let outer_hexes: [(f32, f32, [f32; 3]); 6] = [
        (53.67, 32.00, [0x7C as f32, 0x88 as f32, 0x93 as f32]), // right
        (42.83, 50.77, [0x68 as f32, 0x74 as f32, 0x80 as f32]), // bottom-right
        (21.17, 50.77, [0x78 as f32, 0x84 as f32, 0x90 as f32]), // bottom-left
        (10.33, 32.00, [0x6B as f32, 0x77 as f32, 0x82 as f32]), // left
        (21.17, 13.24, [0x94 as f32, 0xA0 as f32, 0xAB as f32]), // top-left (lit)
        (42.83, 13.24, [0x82 as f32, 0x8E as f32, 0x99 as f32]), // top-right
    ];
    let hex_r = 11.45_f32; // slight gap between hexes so all 7 stay sharp even at 16px

    for py in 0..s {
        for px in 0..s {
            let mut acc_r = 0.0_f32;
            let mut acc_g = 0.0_f32;
            let mut acc_b = 0.0_f32;
            let mut acc_a = 0.0_f32;

            // 4x4 supersampling for crisp anti-aliased edges at 16..256px
            for sy in 0..4 {
                for sx in 0..4 {
                    let u = ((px as f32) + (sx as f32 + 0.5) * 0.25) * inv;
                    let v = ((py as f32) + (sy as f32 + 0.5) * 0.25) * inv;

                    // Tile SDF (rounded square / squircle) in [-0.5, 0.5]
                    let dx = u - 0.5;
                    let dy = v - 0.5;
                    let tile_d = sd_rounded_box(dx, dy, 0.47, 0.47, 0.115);
                    if tile_d > 0.0 {
                        continue;
                    }

                    // Base obsidian background with subtle top-to-bottom lighting + warm ember center glow
                    let dist_c = (dx * dx + dy * dy).sqrt();
                    let glow = (1.0 - (dist_c / 0.42).min(1.0)).powi(2) * 0.28;
                    let mut r = 14.0 + (1.0 - v) * 8.0 + glow * 255.0;
                    let mut g = 17.0 + (1.0 - v) * 9.0 + glow * 105.0;
                    let mut b = 21.0 + (1.0 - v) * 11.0 + glow * 38.0;

                    // Crisp rim highlight inside tile border
                    if tile_d > -0.022 {
                        r = r * 0.45 + 62.0 * 0.55;
                        g = g * 0.45 + 70.0 * 0.55;
                        b = b * 0.45 + 80.0 * 0.55;
                    }

                    // Map to 0..64 icon art space
                    let gx = (u * 64.0 - OFFSET) / PAD_SCALE;
                    let gy = (v * 64.0 - OFFSET) / PAD_SCALE;

                    // Check center molten-ember hexagon first
                    if sd_pointy_hex(gx - 32.0, gy - 32.0, hex_r) <= 0.0 {
                        let t = (((gx - 21.5) + (gy - 21.5)) / 42.0).clamp(0.0, 1.0);
                        // #FFC566 -> #F2662B -> #C9461C
                        let (er, eg, eb) = if t < 0.55 {
                            let f = t / 0.55;
                            (
                                lerp(255.0, 242.0, f),
                                lerp(197.0, 102.0, f),
                                lerp(102.0, 43.0, f),
                            )
                        } else {
                            let f = (t - 0.55) / 0.45;
                            (
                                lerp(242.0, 201.0, f),
                                lerp(102.0, 70.0, f),
                                lerp(43.0, 28.0, f),
                            )
                        };
                        r = er;
                        g = eg;
                        b = eb;
                    } else {
                        for &(hx, hy, col) in &outer_hexes {
                            if sd_pointy_hex(gx - hx, gy - hy, hex_r) <= 0.0 {
                                // Subtle bevel gradient inside each basalt hex
                                let shade = 1.06 - ((gy - (hy - hex_r)) / (2.0 * hex_r)).clamp(0.0, 1.0) * 0.14;
                                r = (col[0] * shade).min(255.0);
                                g = (col[1] * shade).min(255.0);
                                b = (col[2] * shade).min(255.0);
                                break;
                            }
                        }
                    }

                    acc_r += r;
                    acc_g += g;
                    acc_b += b;
                    acc_a += 255.0;
                }
            }

            let idx = (py * s + px) * 4;
            if acc_a > 0.0 {
                let n = acc_a / 255.0;
                out[idx] = (acc_r / n).round().clamp(0.0, 255.0) as u8;
                out[idx + 1] = (acc_g / n).round().clamp(0.0, 255.0) as u8;
                out[idx + 2] = (acc_b / n).round().clamp(0.0, 255.0) as u8;
                out[idx + 3] = (acc_a / 16.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// Encodes a multi-resolution Windows `.ico` file containing 32-bit BGRA DIB entries.
pub fn encode_ico(sizes: &[u32]) -> Vec<u8> {
    let mut frames: Vec<(u32, Vec<u8>)> = Vec::with_capacity(sizes.len());
    for &sz in sizes {
        let rgba = render_rgba(sz);
        frames.push((sz, build_dib_frame(sz, &rgba)));
    }

    let count = frames.len() as u16;
    let mut buf = Vec::new();
    // ICONDIR (6 bytes)
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6u32 + (frames.len() as u32) * 16u32;
    for (sz, data) in &frames {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        buf.push(dim); // width
        buf.push(dim); // height
        buf.push(0);   // color count
        buf.push(0);   // reserved
        buf.extend_from_slice(&1u16.to_le_bytes());  // planes
        buf.extend_from_slice(&32u16.to_le_bytes()); // bpp
        buf.extend_from_slice(&(data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, data) in frames {
        buf.extend_from_slice(&data);
    }
    buf
}

fn build_dib_frame(size: u32, rgba: &[u8]) -> Vec<u8> {
    let s = size as usize;
    let and_row_bytes = (s + 31) / 32 * 4;
    let xor_len = s * s * 4;
    let and_len = and_row_bytes * s;
    let mut out = Vec::with_capacity(40 + xor_len + and_len);

    // BITMAPINFOHEADER (40 bytes)
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // XOR + AND masks
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&((xor_len + and_len) as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    // Bottom-up BGRA XOR bitmap
    for y in (0..s).rev() {
        for x in 0..s {
            let idx = (y * s + x) * 4;
            out.push(rgba[idx + 2]); // B
            out.push(rgba[idx + 1]); // G
            out.push(rgba[idx]);     // R
            out.push(rgba[idx + 3]); // A
        }
    }

    // Bottom-up 1-bit AND mask (1 = transparent)
    let mut row = vec![0u8; and_row_bytes];
    for y in (0..s).rev() {
        row.fill(0);
        for x in 0..s {
            let a = rgba[(y * s + x) * 4 + 3];
            if a == 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend_from_slice(&row);
    }
    out
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - (bx - r);
    let qy = py.abs() - (by - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Signed distance to a pointy-top regular hexagon centered at (0, 0) with circumradius `r`.
#[inline]
fn sd_pointy_hex(px: f32, py: f32, r: f32) -> f32 {
    // Pointy-top hex is flat-top rotated 90 deg -> swap (px, py)
    let mut x = py.abs();
    let mut y = px.abs();
    const KX: f32 = -0.866_025_4; // -sqrt(3)/2
    const KY: f32 = 0.5;
    const KZ: f32 = 0.577_350_26; // 1/sqrt(3)
    let apothem = r * 0.866_025_4;
    let dot = (KX * x + KY * y).min(0.0);
    x -= 2.0 * dot * KX;
    y -= 2.0 * dot * KY;
    let cx = x - x.clamp(-KZ * apothem, KZ * apothem);
    let cy = y - apothem;
    (cx * cx + cy * cy).sqrt() * cy.signum()
}
