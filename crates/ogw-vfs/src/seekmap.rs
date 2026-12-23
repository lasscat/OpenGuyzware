use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};
use crate::gzip::maybe_gunzip;

/// A single entry in a Guyzware seekmap tree (`seekmap.dat` or `res.map.gz`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeekmapEntry {
    /// Full slash-delimited virtual path (e.g. `res.dat/image_bg/BG00A.gim`).
    pub path: String,
    /// Leaf entry name (trailing spaces normalized).
    pub name: String,
    /// Tab nesting depth (`0` = root archive, `1` = top-level container, `2+` = nested).
    pub depth: usize,
    /// Absolute byte offset from byte 0 of `resource.dat` / `INSDIR/RES.DAT`.
    pub offset: u64,
    /// Byte size of the entry payload.
    pub size: u64,
    /// CRC32 checksum recorded by the asset packer.
    pub crc32: u32,
    /// Immediate child count (`Some(n)` for container nodes, `None` for leaf files).
    pub child_count: Option<u32>,
}

/// Parsed Guyzware seekmap index.
#[derive(Debug, Clone)]
pub struct Seekmap {
    pub root_name: String,
    pub root_size: u64,
    pub entries: Vec<SeekmapEntry>,
}

impl Seekmap {
    /// Parses a seekmap from raw or gzipped bytes.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(data)?;
        let text = String::from_utf8_lossy(&raw);

        let mut entries = Vec::new();
        let mut stack: Vec<String> = Vec::new();

        for (line_no, raw_line) in text.lines().enumerate() {
            if raw_line.trim().is_empty() {
                continue;
            }
            let depth = raw_line.bytes().take_while(|&b| b == b'\t').count();
            let content = &raw_line[depth..];

            // Split by ASCII whitespace to tolerate Gen 2.0 trailing spaces before offsets
            // (e.g. `image_bg.dat  2048 5117952 ...`).
            let tokens: Vec<&str> = content.split_whitespace().collect();
            if tokens.len() < 4 {
                return Err(VfsError::InvalidSeekmap(format!(
                    "line {}: expected at least 4 fields, got {}: {:?}",
                    line_no + 1,
                    tokens.len(),
                    raw_line
                )));
            }

            // Handle rare filenames containing embedded spaces by parsing numeric fields from the right.
            let (name, offset, size, crc32, child_count) = if tokens.len() >= 6
                && tokens[tokens.len() - 5].parse::<u64>().is_ok()
                && tokens[tokens.len() - 4].parse::<u64>().is_ok()
                && tokens[tokens.len() - 3].parse::<u32>().is_ok()
                && tokens[tokens.len() - 2].parse::<u32>().is_ok()
                && tokens[tokens.len() - 1].parse::<u32>().is_ok()
            {
                let n = tokens.len();
                let name = tokens[..n - 5].join(" ");
                let off: u64 = tokens[n - 5].parse().unwrap();
                let sz: u64 = tokens[n - 4].parse().unwrap();
                let crc: u32 = tokens[n - 3].parse().unwrap();
                let children: u32 = tokens[n - 1].parse().unwrap();
                (name, off, sz, crc, Some(children))
            } else {
                let n = tokens.len();
                let name = tokens[..n - 3].join(" ");
                let off: u64 = tokens[n - 3].parse().map_err(|_| {
                    VfsError::InvalidSeekmap(format!("line {}: invalid offset", line_no + 1))
                })?;
                let sz: u64 = tokens[n - 2].parse().map_err(|_| {
                    VfsError::InvalidSeekmap(format!("line {}: invalid size", line_no + 1))
                })?;
                let crc: u32 = tokens[n - 1].parse().map_err(|_| {
                    VfsError::InvalidSeekmap(format!("line {}: invalid crc32", line_no + 1))
                })?;
                (name, off, sz, crc, None)
            };

            stack.truncate(depth);
            stack.push(name.clone());
            let path = stack.join("/");

            entries.push(SeekmapEntry {
                path,
                name,
                depth,
                offset,
                size,
                crc32,
                child_count,
            });
        }

        let (root_name, root_size) = entries
            .first()
            .map(|e| (e.name.clone(), e.size))
            .ok_or_else(|| VfsError::InvalidSeekmap("seekmap is empty".into()))?;

        Ok(Self {
            root_name,
            root_size,
            entries,
        })
    }

    /// Lists depth-1 container names (e.g. `image_bg`, `live2d`, `script`).
    pub fn top_level_containers(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.depth == 1)
            .map(|e| e.name.clone())
            .collect()
    }

    /// Computes a histogram of effective extensions (preserving `.obj.gz`, `.gim.gz`, `.dat.gz`, `.txt.gz`).
    pub fn extension_histogram(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for entry in &self.entries {
            if entry.depth == 0 {
                continue;
            }
            let ext = effective_extension(&entry.name);
            *counts.entry(ext).or_insert(0) += 1;
        }
        counts
    }

    /// Counts leaf entries (non-container files).
    pub fn leaf_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.child_count.is_none())
            .count()
    }

    /// Iterates over all leaf file entries (non-container nodes).
    pub fn leaf_entries(&self) -> impl Iterator<Item = &SeekmapEntry> {
        self.entries.iter().filter(|e| e.child_count.is_none())
    }

    /// Returns the path of an entry stripped of the root archive prefix (e.g. `image_bg/BG00A.gim`).
    pub fn relative_path<'a>(&self, entry: &'a SeekmapEntry) -> &'a str {
        entry
            .path
            .strip_prefix(&self.root_name)
            .and_then(|s| s.strip_prefix('/'))
            .unwrap_or(&entry.path)
    }

    /// Looks up an entry by suffix path (case-insensitive, e.g. `image_bg/BG00A.gim`).
    pub fn find_by_suffix(&self, suffix: &str) -> Option<&SeekmapEntry> {
        let q = suffix
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        self.entries.iter().find(|e| {
            let p = e.path.to_ascii_lowercase();
            p == q || p.ends_with(&format!("/{q}"))
        })
    }

    /// Looks up a leaf or container entry across engine versions, tolerating:
    /// - optional root archive prefix (`res.dat/`, `resource.dat/`)
    /// - case differences
    /// - container `.dat` suffix differences (`image_bg/BG00A.gim` ↔ `image_bg.dat/BG00A.gim`)
    /// - optional `.gz` suffix (`BG00A.gim` ↔ `BG00A.gim.gz`)
    pub fn find_flexible(&self, query: &str) -> Option<&SeekmapEntry> {
        if let Some(exact) = self.find_by_suffix(query) {
            return Some(exact);
        }
        let q_norm = normalize_cross_gen_path(query);
        let q_no_gz = q_norm.strip_suffix(".gz").unwrap_or(&q_norm);
        self.entries.iter().find(|e| {
            let rel = self.relative_path(e);
            let e_norm = normalize_cross_gen_path(rel);
            let e_no_gz = e_norm.strip_suffix(".gz").unwrap_or(&e_norm);
            e_norm == q_norm || e_no_gz == q_no_gz
        })
    }
}

fn normalize_cross_gen_path(path: &str) -> String {
    let cleaned = path.replace('\\', "/");
    let parts: Vec<String> = cleaned
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .enumerate()
        .map(|(idx, seg)| {
            let low = seg.trim_end_matches(' ').to_ascii_lowercase();
            // Strip `.dat` on parent container segments (Gen 1.1/2.0 vs Gen 2.1)
            if idx == 0 && (low == "res.dat" || low == "resource.dat") {
                String::new()
            } else {
                low
            }
        })
        .filter(|s| !s.is_empty())
        .collect();

    if parts.is_empty() {
        return String::new();
    }
    let last = parts.len() - 1;
    parts
        .into_iter()
        .enumerate()
        .map(|(i, seg)| {
            if i < last {
                seg.strip_suffix(".dat").unwrap_or(&seg).to_string()
            } else {
                seg
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Extracts the effective lowercase extension, keeping `.gz` double-extensions intact.
pub fn effective_extension(filename: &str) -> String {
    let lower = filename.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('.').collect();
    if parts.len() >= 3 && *parts.last().unwrap() == "gz" {
        format!("{}.gz", parts[parts.len() - 2])
    } else if parts.len() >= 2 {
        (*parts.last().unwrap()).to_string()
    } else {
        "(noext)".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gen2_seekmap_with_double_spaces() {
        let sample = "\
resource.dat 0 100000 12345 0 2 \r\n\
\timage_bg.dat  2048 50000 22222 0 1 \r\n\
\t\tBG00A.gim 4096 1024 33333 \r\n\
\tscript.dat  60000 40000 44444 0 2 \r\n\
\t\tAASTARTPOINT.obj.gz 62048 1500 55555 \r\n\
\t\tAASTARTPOINT.dat.gz 64000 800 66666 \r\n";

        let map = Seekmap::parse(sample.as_bytes()).unwrap();
        assert_eq!(map.root_name, "resource.dat");
        assert_eq!(map.root_size, 100000);
        assert_eq!(
            map.top_level_containers(),
            vec!["image_bg.dat", "script.dat"]
        );
        assert_eq!(map.leaf_count(), 3);

        let bg = map.find_by_suffix("image_bg.dat/BG00A.gim").unwrap();
        assert_eq!(bg.offset, 4096);
        assert_eq!(bg.size, 1024);

        let hist = map.extension_histogram();
        assert_eq!(hist.get("obj.gz"), Some(&1));
        assert_eq!(hist.get("gim"), Some(&1));
    }
}
