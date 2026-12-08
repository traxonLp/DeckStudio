//! Is a picture animated? Frame count of a GIF or WebP without decoding it (the UI and deckd both ask).

/// Number of frames: more than 1 for an animated GIF or WebP, 1 for any other picture that looks valid,
/// 0 if it is neither GIF nor WebP.
pub fn anim_frames(data: &[u8]) -> usize {
    if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        gif_frames(data)
    } else if data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        webp_frames(data)
    } else {
        0
    }
}

/// Image descriptors of a GIF (a broken tail ends the count).
fn gif_frames(d: &[u8]) -> usize {
    fn table(flags: u8) -> usize {
        if flags & 0x80 != 0 { 3 * (2 << (flags & 7)) } else { 0 }
    }
    fn sub_blocks(d: &[u8], mut i: usize) -> Option<usize> {
        loop {
            let n = *d.get(i)? as usize;
            i += 1;
            if n == 0 {
                return Some(i);
            }
            i += n;
        }
    }
    let Some(&flags) = d.get(10) else { return 0 };
    let mut i = 13 + table(flags);
    let mut n = 0;
    loop {
        match d.get(i) {
            Some(0x2C) => {
                let Some(&f) = d.get(i + 9) else { break };
                n += 1;
                // descriptor, local color table, LZW code size, data
                match sub_blocks(d, i + 10 + table(f) + 1) {
                    Some(next) => i = next,
                    None => break,
                }
            }
            Some(0x21) => match sub_blocks(d, i + 2) {
                Some(next) => i = next,
                None => break,
            },
            _ => break,
        }
    }
    n
}

/// ANMF chunks of an animated WebP, 1 for a still one.
fn webp_frames(d: &[u8]) -> usize {
    let animated = d.len() >= 21 && &d[12..16] == b"VP8X" && d[20] & 0x02 != 0;
    if !animated {
        return 1;
    }
    let (mut i, mut n) = (12, 0);
    while i + 8 <= d.len() {
        let len = u32::from_le_bytes([d[i + 4], d[i + 5], d[i + 6], d[i + 7]]) as usize;
        if &d[i..i + 4] == b"ANMF" {
            n += 1;
        }
        i += 8 + len + (len & 1);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts() {
        // 1x1 GIF89a with two frames: header, global table (2 colors), then 2x (GCE + descriptor + data)
        let mut g = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff".to_vec();
        for _ in 0..2 {
            g.extend_from_slice(b"\x21\xf9\x04\x00\x0a\x00\x00\x00");
            g.extend_from_slice(b"\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00");
        }
        g.push(0x3B);
        assert_eq!(anim_frames(&g), 2);
        assert_eq!(anim_frames(&g[..g.len() - 16]), 1); // cut inside the second frame
        assert_eq!(anim_frames(b"\x89PNG\r\n\x1a\n"), 0);
        // still WebP (simple VP8L file): 1
        let still = b"RIFF\x0c\x00\x00\x00WEBPVP8L\x00\x00\x00\x00";
        assert_eq!(anim_frames(still), 1);
    }
}
