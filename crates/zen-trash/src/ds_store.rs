//! Minimal `.DS_Store` reader for Finder's "Put Back" records (`ptbL` = original folder,
//! `ptbN` = original name), following the format documented by Mark Mentovai and Wim Lewis:
//! a buddy-allocated file whose `DSDB` B-tree holds (filename, code, type, value) records.

use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PutBack {
    /// Original folder, relative to the volume root (e.g. `Users/me/Desktop/`).
    pub folder: String,
    /// Original file name (may differ from the trashed name after collisions).
    pub name: Option<String>,
}

struct Reader<'a> {
    b: &'a [u8],
}

impl<'a> Reader<'a> {
    fn u32(&self, off: usize) -> Option<u32> {
        self.b.get(off..off + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn slice(&self, off: usize, len: usize) -> Option<&'a [u8]> {
        self.b.get(off..off.checked_add(len)?)
    }
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
    String::from_utf16_lossy(&units)
}

/// Reads Put Back info keyed by the trashed item's file name. Malformed input → empty map.
pub fn read_put_back(path: &Path) -> HashMap<String, PutBack> {
    std::fs::read(path).ok().and_then(|b| parse(&b)).unwrap_or_default()
}

pub fn parse(bytes: &[u8]) -> Option<HashMap<String, PutBack>> {
    let r = Reader { b: bytes };
    // Header: 00 00 00 01 'Bud1' rootOffset rootSize rootOffset2 …  (offsets are relative to +4)
    if r.u32(0)? != 1 || r.slice(4, 4)? != b"Bud1" {
        return None;
    }
    let root_off = r.u32(8)? as usize + 4;
    // Root block: block count, unknown, address table (padded to 256 entries), then directory.
    let nblocks = r.u32(root_off)? as usize;
    if nblocks > 1_000_000 {
        return None;
    }
    let addrs: Vec<u32> = (0..nblocks).map(|i| r.u32(root_off + 8 + 4 * i)).collect::<Option<_>>()?;
    let padded = nblocks.div_ceil(256).max(1) * 256;
    let mut p = root_off + 8 + 4 * padded;
    let ndirs = r.u32(p)? as usize;
    p += 4;
    let mut dsdb = None;
    for _ in 0..ndirs.min(64) {
        let len = *bytes.get(p)? as usize;
        let name = r.slice(p + 1, len)?;
        let block = r.u32(p + 1 + len)?;
        p += 1 + len + 4;
        if name == b"DSDB" {
            dsdb = Some(block as usize);
        }
    }
    let block_off = |id: usize| -> Option<usize> { Some((*addrs.get(id)? & !0x1f) as usize + 4) };
    let master = block_off(dsdb?)?;
    let root_node = r.u32(master)? as usize;
    let mut out: HashMap<String, PutBack> = HashMap::new();
    let mut stack = vec![root_node];
    let mut visited = 0;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > 100_000 {
            return None;
        }
        let off = block_off(node)?;
        let rightmost = r.u32(off)? as usize;
        let count = r.u32(off + 4)? as usize;
        let mut q = off + 8;
        for _ in 0..count.min(1_000_000) {
            if rightmost != 0 {
                stack.push(r.u32(q)? as usize);
                q += 4;
            }
            q = record(&r, q, &mut out)?;
        }
        if rightmost != 0 {
            stack.push(rightmost);
        }
    }
    Some(out)
}

/// Parses one record at `q`, storing ptbL/ptbN; returns the offset after it.
fn record(r: &Reader, mut q: usize, out: &mut HashMap<String, PutBack>) -> Option<usize> {
    let nlen = r.u32(q)? as usize;
    let name = utf16(r.slice(q + 4, nlen * 2)?);
    q += 4 + nlen * 2;
    let code = r.slice(q, 4)?;
    let ty = r.slice(q + 4, 4)?;
    q += 8;
    let mut text = None;
    q = match ty {
        b"bool" => q + 1,
        b"long" | b"shor" | b"type" => q + 4,
        b"comp" | b"dutc" => q + 8,
        b"blob" => q + 4 + r.u32(q)? as usize,
        b"ustr" => {
            let n = r.u32(q)? as usize;
            text = Some(utf16(r.slice(q + 4, n * 2)?));
            q + 4 + n * 2
        }
        _ => return None,
    };
    if let Some(t) = text {
        match code {
            b"ptbL" => out.entry(name).or_default().folder = t,
            b"ptbN" => out.entry(name).or_default().name = Some(t),
            _ => {}
        }
    }
    Some(q)
}

/// Encoder producing a minimal valid `.DS_Store` with one leaf node of `(file, code, ustr)`
/// records. Used to build test fixtures (Zen never writes into the real Trash).
pub fn encode(records: &[(&str, &str, &str)]) -> Vec<u8> {
    fn u32b(v: u32) -> [u8; 4] {
        v.to_be_bytes()
    }
    fn ustr(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut v = u32b(units.len() as u32).to_vec();
        for u in units {
            v.extend_from_slice(&u.to_be_bytes());
        }
        v
    }
    // Leaf node: rightmost = 0, count, records (sorted by name then code, as Finder writes them).
    let mut recs = records.to_vec();
    recs.sort();
    let mut node = Vec::new();
    node.extend_from_slice(&u32b(0));
    node.extend_from_slice(&u32b(recs.len() as u32));
    for (file, code, value) in &recs {
        node.extend(ustr(file));
        node.extend_from_slice(code.as_bytes());
        node.extend_from_slice(b"ustr");
        node.extend(ustr(value));
    }
    // Blocks laid out at 32-byte aligned offsets (relative to +4), power-of-two sizes.
    let exp_for = |len: usize| -> u32 { (len.max(32).next_power_of_two().trailing_zeros()).max(5) };
    let mut file = vec![0u8; 4];
    file[3] = 1;
    let mut body: Vec<u8> = vec![0u8; 32]; // header lives in the first 32 bytes (offset 0..32 rel +4)
    let place = |body: &mut Vec<u8>, data: &[u8]| -> u32 {
        let e = exp_for(data.len());
        let size = 1usize << e;
        let off = body.len().div_ceil(size) * size;
        body.resize(off + size, 0);
        body[off..off + data.len()].copy_from_slice(data);
        (off as u32) | e
    };
    let node_addr = place(&mut body, &node);
    // DSDB master: root node = block 2, levels 0, records, nodes 1, page size.
    let mut master = Vec::new();
    for v in [2u32, 0, recs.len() as u32, 1, 0x1000] {
        master.extend_from_slice(&u32b(v));
    }
    let master_addr = place(&mut body, &master);
    // Root block: [0]=root itself (placeholder), [1]=master, [2]=node.
    let mut root = Vec::new();
    root.extend_from_slice(&u32b(3));
    root.extend_from_slice(&u32b(0));
    let root_exp = 11u32; // 2 KiB is plenty for the table + directory
    let root_off_guess = (body.len().div_ceil(1 << root_exp)) * (1 << root_exp);
    let root_addr = (root_off_guess as u32) | root_exp;
    let mut table = vec![root_addr, master_addr, node_addr];
    table.resize(256, 0);
    for a in table {
        root.extend_from_slice(&u32b(a));
    }
    root.extend_from_slice(&u32b(1));
    root.push(4);
    root.extend_from_slice(b"DSDB");
    root.extend_from_slice(&u32b(1));
    for _ in 0..32 {
        root.extend_from_slice(&u32b(0)); // empty free lists
    }
    body.resize(root_off_guess + (1 << root_exp), 0);
    body[root_off_guess..root_off_guess + root.len()].copy_from_slice(&root);
    // Header inside body[0..32]: 'Bud1', rootOffset, rootSize, rootOffset.
    body[0..4].copy_from_slice(b"Bud1");
    body[4..8].copy_from_slice(&u32b(root_off_guess as u32));
    body[8..12].copy_from_slice(&u32b(root.len() as u32));
    body[12..16].copy_from_slice(&u32b(root_off_guess as u32));
    file.extend(body);
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_put_back_records() {
        let bytes = encode(&[
            ("report.pdf", "ptbL", "Users/me/Documents/"),
            ("report.pdf", "ptbN", "report.pdf"),
            ("photo 12.43.01.jpg", "ptbL", "Users/me/Desktop/"),
            ("photo 12.43.01.jpg", "ptbN", "photo.jpg"),
            ("weird", "ptbL", "Volumes/USB/stuff/"),
        ]);
        let m = parse(&bytes).unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m["report.pdf"], PutBack { folder: "Users/me/Documents/".into(), name: Some("report.pdf".into()) });
        assert_eq!(m["photo 12.43.01.jpg"].name.as_deref(), Some("photo.jpg"));
        assert_eq!(m["weird"].name, None);
    }

    #[test]
    fn malformed_is_empty_not_panic() {
        assert!(parse(b"").is_none());
        assert!(parse(b"\x00\x00\x00\x01Bud1\xff\xff\xff\xff").is_none());
        let mut ok = encode(&[("a", "ptbL", "x/")]);
        let n = ok.len();
        ok.truncate(n / 3);
        assert!(parse(&ok).is_none() || parse(&ok).is_some_and(|m| m.len() <= 1));
        for cut in (0..encode(&[("a", "ptbL", "x/")]).len()).step_by(97) {
            let mut b = encode(&[("a", "ptbL", "x/")]);
            b[cut] ^= 0xff;
            let _ = parse(&b); // must not panic
        }
    }
}
