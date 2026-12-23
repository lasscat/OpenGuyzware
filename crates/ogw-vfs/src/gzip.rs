use std::borrow::Cow;
use std::io::Read;

use flate2::read::GzDecoder;

use crate::error::{Result, VfsError};

/// Returns true if the buffer begins with the standard RFC 1952 GZIP magic (`1F 8B`).
pub fn is_gzip(data: &[u8]) -> bool {
    data.len() >= 2 && data[0] == 0x1F && data[1] == 0x8B
}

/// Transparently decompresses `data` if it starts with GZIP magic bytes, regardless of filename.
///
/// Gen 2.1 Guyzware builds (e.g., *Oreimo Tsuzuku*) store gzipped `.gim` and `.txt` payloads
/// inside `first.dat` without appending a `.gz` filename extension.
pub fn maybe_gunzip(data: &[u8]) -> Result<Cow<'_, [u8]>> {
    if !is_gzip(data) {
        return Ok(Cow::Borrowed(data));
    }
    let mut decoder = GzDecoder::new(data);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|e| VfsError::InvalidGzip(e.to_string()))?;
    Ok(Cow::Owned(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn passes_through_raw_data() {
        let raw = b"MIG.00.1PSP\x00hello";
        let out = maybe_gunzip(raw).unwrap();
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out.as_ref(), raw);
    }

    #[test]
    fn decompresses_gzip_payload() {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"synthetic guyzware payload").unwrap();
        let gz = enc.finish().unwrap();

        assert!(is_gzip(&gz));
        let out = maybe_gunzip(&gz).unwrap();
        assert_eq!(out.as_ref(), b"synthetic guyzware payload");
    }
}
