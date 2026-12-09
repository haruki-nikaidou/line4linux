//! Tiny synthetic media files for the demo: uncompressed PNG images, sticker characters
//! (still PNG or animated PNG) and a WAV tone.
//!
//! The images and the tone are written from the PNG (ISO/IEC 15948), zlib (RFC 1950), DEFLATE
//! stored blocks (RFC 1951 §3.2.4) and RIFF/WAVE specifications; the stickers go through the
//! `png` crate, which writes APNG and compresses.

/// FNV-1a, used to derive stable file names and colours from a request.
pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn crc32(chunks: &[&[u8]]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in chunks.iter().flat_map(|c| c.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for byte in bytes {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    let len = u32::try_from(data.len()).expect("PNG chunk fits in u32");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[kind, data]).to_be_bytes());
}

/// An RGB PNG of `width × height` with a diagonal pattern in colours derived from `seed`.
pub(crate) fn png(width: u32, height: u32, seed: u64) -> Vec<u8> {
    let base = [
        96 + (seed & 0x7f) as u8,
        96 + ((seed >> 8) & 0x7f) as u8,
        96 + ((seed >> 16) & 0x7f) as u8,
    ];
    let stripe = 8 + (seed >> 24) % 24;
    let mut raw = Vec::with_capacity(((width * 3 + 1) * height) as usize);
    for y in 0..height {
        raw.push(0); // filter: none
        for x in 0..width {
            let light = (u64::from(x + y) / stripe).is_multiple_of(2);
            let shade = 160 + 95 * y / height.max(1);
            for c in base {
                let v = u32::from(c) * shade / 255;
                raw.push(if light {
                    v.min(255) as u8
                } else {
                    (v * 3 / 4) as u8
                });
            }
        }
    }

    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(0xffff).collect();
    for (i, block) in blocks.iter().enumerate() {
        let len = block.len() as u16;
        zlib.push(u8::from(i + 1 == blocks.len()));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit, RGB, deflate, no filter, no interlace

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Palette indices of a sticker character.
const CLEAR: u8 = 0;
const BODY: u8 = 1;
const INK: u8 = 2;
const CHEEK: u8 = 3;
const SHINE: u8 = 4;
const SHADOW: u8 = 5;

/// Body colours of the sticker characters.
const BODIES: [[u8; 3]; 6] = [
    [0xf6, 0xc3, 0x4a],
    [0x8e, 0xc9, 0xf0],
    [0xf2, 0x9b, 0x8b],
    [0xb5, 0xe0, 0x8f],
    [0xc9, 0xa7, 0xeb],
    [0xff, 0xd6, 0xa5],
];

/// Frames of an animated sticker; at 12 frames a second one hop takes a second.
pub(crate) const STICKER_FRAMES: u32 = 12;

/// A round character on a transparent background, `side` pixels square, coloured by `seed`:
/// with `frames > 1` an APNG of it hopping, looping forever; with one frame a still PNG.
pub(crate) fn character(side: u32, frames: u32, seed: u64) -> Vec<u8> {
    let body = BODIES[(seed % BODIES.len() as u64) as usize];
    let mut palette = vec![0, 0, 0];
    palette.extend_from_slice(&body);
    palette.extend_from_slice(&[0x2b, 0x2b, 0x33, 0xf4, 0x9a, 0xb0, 0xff, 0xff, 0xff]);
    palette.extend_from_slice(&[0x20, 0x20, 0x28]);
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, side, side);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_palette(palette);
    // Only the background is clear; the shadow is translucent.
    encoder.set_trns(vec![0, 255, 255, 255, 255, 72]);
    if frames > 1 {
        encoder
            .set_animated(frames, 0)
            .expect("an animation has frames");
        encoder
            .set_frame_delay(1, 12)
            .expect("the encoder is animated");
    }
    let mut writer = encoder
        .write_header()
        .expect("writing to a Vec cannot fail");
    for k in 0..frames {
        // A still character stands mid-hop; an animated one lands at frame 0.
        let phase = if frames > 1 {
            k as f32 / frames as f32
        } else {
            0.25
        };
        let hop = (std::f32::consts::PI * phase).sin();
        writer
            .write_image_data(&character_frame(side, hop))
            .expect("writing to a Vec cannot fail");
    }
    writer.finish().expect("writing to a Vec cannot fail");
    out
}

/// Palette indices of one frame: `hop` is 0 on the ground (squashed) and 1 at the top.
fn character_frame(side: u32, hop: f32) -> Vec<u8> {
    let s = side as f32;
    let r = s * 0.3;
    let (rx, ry) = (r * (1.12 - 0.14 * hop), r * (0.88 + 0.14 * hop));
    let ground = s * 0.88;
    let (cx, cy) = (s / 2., ground - ry - hop * s * 0.16);
    let mut pixels = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let ellipse = |ex: f32, ey: f32, ax: f32, ay: f32| {
                ((px - ex) / ax).powi(2) + ((py - ey) / ay).powi(2)
            };
            let circle = |ex: f32, ey: f32, radius: f32| ellipse(ex, ey, radius, radius) <= 1.;
            let body = ellipse(cx, cy, rx, ry);
            let index = if body <= 1. {
                let (eye_x, eye_y) = (r * 0.35, cy - ry * 0.15);
                let (cheek_x, cheek_y) = (r * 0.58, cy + ry * 0.15);
                if body > 0.86
                    || circle(cx - eye_x, eye_y, r * 0.1)
                    || circle(cx + eye_x, eye_y, r * 0.1)
                {
                    INK
                } else if circle(cx - r * 0.42, cy - ry * 0.52, r * 0.1) {
                    SHINE
                } else if circle(cx - cheek_x, cheek_y, r * 0.13)
                    || circle(cx + cheek_x, cheek_y, r * 0.13)
                {
                    CHEEK
                } else {
                    BODY
                }
            } else if ellipse(cx, ground, r * (1. - 0.35 * hop), s * 0.04) <= 1. {
                SHADOW
            } else {
                CLEAR
            };
            pixels.push(index);
        }
    }
    pixels
}

/// One second of a quiet sine tone (8 kHz, mono, 16-bit PCM WAV) whose pitch depends on
/// `seed`.
pub(crate) fn wav(seed: u64) -> Vec<u8> {
    const RATE: u32 = 8_000;
    let pitch = 330.0 + (seed % 330) as f64;
    let samples: Vec<i16> = (0..RATE)
        .map(|n| {
            let t = f64::from(n) / f64::from(RATE);
            (f64::sin(2.0 * std::f64::consts::PI * pitch * t) * 4_000.0) as i16
        })
        .collect();
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_match_known_vectors() {
        assert_eq!(crc32(&[b"123456789"]), 0xcbf4_3926);
        assert_eq!(crc32(&[b"1234", b"56789"]), 0xcbf4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn png_has_valid_structure() {
        let image = png(300, 260, 42); // > 65535 raw bytes: several stored blocks
        assert_eq!(&image[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&image[12..16], b"IHDR");
        assert_eq!(&image[16..20], &300u32.to_be_bytes());
        assert_eq!(&image[image.len() - 8..image.len() - 4], b"IEND");
        assert_eq!(png(300, 260, 42), image);
        assert_ne!(png(300, 260, 43), image);
    }

    #[test]
    fn animated_characters_are_apng() {
        let info = |bytes: Vec<u8>| {
            let reader = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .unwrap();
            let info = reader.info();
            (info.width, info.animation_control.map(|a| a.num_frames))
        };
        assert_eq!(
            info(character(96, STICKER_FRAMES, 7)),
            (96, Some(STICKER_FRAMES))
        );
        assert_eq!(info(character(48, 1, 7)), (48, None));
        assert_eq!(character(48, 1, 7), character(48, 1, 7));
    }

    #[test]
    fn wav_header_is_consistent() {
        let audio = wav(1);
        assert_eq!(&audio[..4], b"RIFF");
        assert_eq!(&audio[8..16], b"WAVEfmt ");
        let riff_len = u32::from_le_bytes(audio[4..8].try_into().unwrap()) as usize;
        assert_eq!(riff_len + 8, audio.len());
    }
}
