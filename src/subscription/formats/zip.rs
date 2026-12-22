//! A zip of a few small text files, stored as they are: WireGuard and AmneziaWG import one whole.

/// Reads and version "2.0", names in UTF-8, stored, no date
const COMMON: [u8; 10] = [20, 0, 0, 8, 0, 0, 0, 0, 0x21, 0x28];

pub fn pack(files: &[(String, String)]) -> Vec<u8> {
    let (mut out, mut index): (Vec<u8>, Vec<u8>) = (vec![], vec![]);
    let mut count = 0u16;
    for (name, text) in files {
        let mut crc = flate2::Crc::new();
        crc.update(text.as_bytes());
        // (configs of a few hundred bytes: far below what 32 and 16 bits hold)
        let (Ok(at), Ok(size), Ok(named)) = (
            u32::try_from(out.len()),
            u32::try_from(text.len()),
            u16::try_from(name.len()),
        ) else {
            break;
        };
        let mut head = COMMON.to_vec();
        head.extend(crc.sum().to_le_bytes());
        head.extend(size.to_le_bytes());
        head.extend(size.to_le_bytes());
        head.extend(named.to_le_bytes());
        head.extend([0, 0]);
        out.extend(*b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(text.as_bytes());
        index.extend(*b"PK\x01\x02");
        index.extend([20, 0]);
        index.extend(&head);
        // no comment, first disk, no attributes
        index.extend([0; 10]);
        index.extend(at.to_le_bytes());
        index.extend(name.as_bytes());
        count += 1;
    }
    let start = out.len() as u32;
    out.extend(&index);
    out.extend(*b"PK\x05\x06\0\0\0\0");
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend((index.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0, 0]);
    out
}

#[cfg(test)]
mod tests {
    /// Python's own reader checks every sum and size
    #[test]
    fn another_program_reads_it() {
        let dir = std::env::temp_dir().join(format!("kanki-zip-{}", crate::util::rand_token(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.zip");
        let files = [("DE.conf", "[Interface]\n"), ("TR-IR.conf", "x")]
            .map(|(a, b)| (a.to_string(), b.to_string()));
        std::fs::write(&f, super::pack(&files)).unwrap();
        let code = "import sys,zipfile\nz=zipfile.ZipFile(sys.argv[1])\nassert z.testzip() is None\nprint([(i.filename,z.read(i).decode()) for i in z.infolist()])";
        let out = std::process::Command::new("python3")
            .args(["-c", code])
            .arg(&f)
            .output()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "[('DE.conf', '[Interface]\\n'), ('TR-IR.conf', 'x')]",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
