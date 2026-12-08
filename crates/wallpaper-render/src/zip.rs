//! A ZIP without compression (the tiles are PNGs already): enough for deckd's reader and any unzip tool, and
//! no deflate code in the web UI.

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

/// ZIP of `(name, data)`, stored. Names are UTF-8 (flag bit 11). Fixed timestamp (1980-01-01): the same
/// tiles give the same bytes.
pub fn store(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let crc = crc32fast::hash(data);
        let off = out.len() as u32;
        let (n, len) = (name.as_bytes(), data.len() as u32);
        // local header
        u32le(&mut out, 0x0403_4b50);
        u16le(&mut out, 20); // version needed
        u16le(&mut out, 1 << 11); // UTF-8 names
        u16le(&mut out, 0); // stored
        u16le(&mut out, 0); // time
        u16le(&mut out, 0x21); // date: 1980-01-01
        u32le(&mut out, crc);
        u32le(&mut out, len);
        u32le(&mut out, len);
        u16le(&mut out, n.len() as u16);
        u16le(&mut out, 0);
        out.extend_from_slice(n);
        out.extend_from_slice(data);
        // central directory entry
        u32le(&mut central, 0x0201_4b50);
        u16le(&mut central, 20); // made by
        u16le(&mut central, 20);
        u16le(&mut central, 1 << 11);
        u16le(&mut central, 0);
        u16le(&mut central, 0);
        u16le(&mut central, 0x21);
        u32le(&mut central, crc);
        u32le(&mut central, len);
        u32le(&mut central, len);
        u16le(&mut central, n.len() as u16);
        u16le(&mut central, 0); // extra
        u16le(&mut central, 0); // comment
        u16le(&mut central, 0); // disk
        u16le(&mut central, 0); // internal attributes
        u32le(&mut central, 0); // external attributes
        u32le(&mut central, off);
        central.extend_from_slice(n);
    }
    let (cd_off, cd_len) = (out.len() as u32, central.len() as u32);
    out.extend_from_slice(&central);
    u32le(&mut out, 0x0605_4b50);
    u16le(&mut out, 0);
    u16le(&mut out, 0);
    u16le(&mut out, files.len() as u16);
    u16le(&mut out, files.len() as u16);
    u32le(&mut out, cd_len);
    u32le(&mut out, cd_off);
    u16le(&mut out, 0);
    out
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    #[test]
    fn readable_by_zip_crate() {
        let files =
            vec![("key_01_r1c1.png".to_string(), vec![1u8, 2, 3]), ("project.json".to_string(), b"{}".to_vec())];
        let z = super::store(&files);
        let mut a = zip::ZipArchive::new(std::io::Cursor::new(z)).unwrap();
        assert_eq!(a.len(), 2);
        let mut s = String::new();
        a.by_name("project.json").unwrap().read_to_string(&mut s).unwrap();
        assert_eq!(s, "{}");
        let mut b = Vec::new();
        a.by_name("key_01_r1c1.png").unwrap().read_to_end(&mut b).unwrap();
        assert_eq!(b, [1, 2, 3]);
    }
}
