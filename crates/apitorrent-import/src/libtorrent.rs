//! libtorrent's resume data (`lt::write_resume_data`), which Deluge and qBittorrent both
//! keep for each torrent: where its files are, which pieces are done, totals, renamed files.

use apitorrent_bencode::{Dict, OwnedValue, Value};
use apitorrent_metainfo::{Sha256Hash, Torrent, merkle};

use crate::ClientTorrent;

/// The smallest of libtorrent's "no limit" values for connections and slots.
const NO_LIMIT: i64 = (1 << 24) - 1;

/// Fill in what every client's resume data holds.
pub fn apply(t: &mut ClientTorrent, d: &Dict<'_>) {
    let total = |key: &[u8]| d.get_int(key).map_or(0, |n| u64::try_from(n).unwrap_or(0));
    if let Some(p) = d.get_str(b"save_path") {
        t.save_path = Some(p.to_owned());
    }
    if let Some(list) = d.get_list(b"file_priority") {
        t.file_priorities = Some(
            list.iter()
                .map(|p| u8::try_from(p.as_int().unwrap_or(4).clamp(0, 7)).unwrap_or(4))
                .collect(),
        );
    }
    if let Some(p) = d.get_bytes(b"pieces") {
        // Bit 0: it has the piece. Bit 1 only says it was checked.
        t.pieces = Some(p.iter().map(|b| b & 1).collect());
    }
    if let Some(n) = d.get_int(b"added_time") {
        t.added_at = Some(n);
    }
    t.completed_at = completed_time(d);
    t.total_downloaded = total(b"total_downloaded");
    t.total_uploaded = total(b"total_uploaded");
    t.seeding_secs = total(b"seeding_time");
    if flag(d, b"paused") {
        t.paused = true;
    }
    if let Some(list) = d.get_list(b"mapped_files") {
        for (i, p) in list.iter().enumerate() {
            if let Some(p) = p.as_str().filter(|p| !p.is_empty()) {
                t.renamed.insert(i, p.replace('\\', "/"));
            }
        }
    }
}

/// When it finished downloading; libtorrent writes 0 until then.
#[must_use]
pub fn completed_time(d: &Dict<'_>) -> Option<i64> {
    d.get_int(b"completed_time").filter(|&n| n > 0)
}

/// Fill in what the resume data says about a torrent's own options, for a client that keeps
/// them nowhere else.
pub fn apply_options(t: &mut ClientTorrent, d: &Dict<'_>) {
    let rate = |key: &[u8]| {
        d.get_int(key)
            .filter(|&n| n > 0 && n < i64::from(i32::MAX))
            .and_then(|n| u64::try_from(n).ok())
    };
    t.max_download_rate = rate(b"download_rate_limit");
    t.max_upload_rate = rate(b"upload_rate_limit");
    t.sequential = flag(d, b"sequential_download");
    t.super_seed = flag(d, b"super_seeding");
    if let Some(tiers) = trackers(d) {
        t.trackers = Some(tiers);
    }
}

/// A connection or slot limit, or `None` for no limit.
#[must_use]
pub fn count_limit(n: i64) -> Option<u32> {
    (n > 0 && n < NO_LIMIT)
        .then(|| u32::try_from(n).ok())
        .flatten()
}

/// An on/off value.
#[must_use]
pub fn flag(d: &Dict<'_>, key: &[u8]) -> bool {
    d.get_int(key).is_some_and(|n| n != 0)
}

/// The trackers, as tiers; `None` when the resume data doesn't say.
fn trackers(d: &Dict<'_>) -> Option<Vec<Vec<String>>> {
    Some(
        d.get_list(b"trackers")?
            .iter()
            .filter_map(Value::as_list)
            .map(|tier| {
                tier.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .filter(|tier: &Vec<String>| !tier.is_empty())
            .collect(),
    )
}

/// A `.torrent` file from the parts a client keeps apart: `metadata` with the info
/// dictionary (byte for byte, so the info-hash doesn't change), and the trackers, web seeds
/// and v2 piece layers from the resume data. What `metadata` has itself stays, except web
/// seeds, which the resume data lists as they are now. `None` when `metadata` isn't a
/// `.torrent`.
#[must_use]
pub fn complete_torrent(metadata: &[u8], resume: &Dict<'_>) -> Option<Vec<u8>> {
    let root =
        apitorrent_bencode::decode_with(metadata, &apitorrent_bencode::DecodeOptions::lenient())
            .ok()?;
    let root = root.as_dict()?;
    let mut out = OwnedValue::dict();
    for (k, v) in root.iter() {
        let v = if k == b"info" {
            OwnedValue::Raw(v.as_dict()?.raw().to_vec())
        } else {
            v.to_owned_value()
        };
        out = out.insert(k.to_vec(), v);
    }
    root.get_dict(b"info")?;
    if !root.contains_key(b"announce")
        && !root.contains_key(b"announce-list")
        && let Some(tiers) = trackers(resume)
        && let Some(first) = tiers.iter().flatten().next()
    {
        out = out.insert("announce", first.as_str());
        out = out.insert(
            "announce-list",
            OwnedValue::List(
                tiers
                    .iter()
                    .map(|t| {
                        OwnedValue::List(t.iter().map(|u| OwnedValue::from(u.as_str())).collect())
                    })
                    .collect(),
            ),
        );
    }
    for key in [&b"url-list"[..], b"httpseeds"] {
        if let Some(seeds) = resume.get(key).filter(|v| v.as_list().is_some()) {
            out = out.insert(key.to_vec(), seeds.to_owned_value());
        }
    }
    let bytes = out.to_bytes();
    match piece_layers(&bytes, resume) {
        Some(layers) => Some(out.insert("piece layers", layers).to_bytes()),
        None => Some(bytes),
    }
}

/// The piece layers a v2 torrent lacks, from the resume data's hash trees. Each one is
/// checked against the file's root; a file whose tree isn't complete is left out (its layer
/// then comes from peers). `None` when there is nothing to add.
fn piece_layers(torrent: &[u8], resume: &Dict<'_>) -> Option<OwnedValue> {
    let trees = resume.get_list(b"trees")?;
    let t = Torrent::from_bytes(torrent).ok()?;
    if t.has_all_piece_layers() {
        return None;
    }
    let mut out = OwnedValue::dict();
    for (root, layer) in &t.piece_layers {
        out = out.insert(root.0.to_vec(), layer_bytes(layer));
    }
    for (i, f) in t.info.files.iter().enumerate() {
        let Some(root) = f.pieces_root.filter(|_| f.length > t.info.piece_length) else {
            continue;
        };
        let layer = trees
            .get(i)
            .and_then(Value::as_dict)
            .and_then(|tree| layer_from_tree(tree, f.length, t.info.piece_length))
            .filter(|l| t.info.validate_piece_layer(i, l).is_ok());
        if let Some(layer) = layer {
            out = out.insert(root.0.to_vec(), layer_bytes(&layer));
        }
    }
    Some(out)
}

fn layer_bytes(layer: &[Sha256Hash]) -> OwnedValue {
    OwnedValue::Bytes(layer.iter().flat_map(|h| h.0).collect())
}

/// One file's piece layer from libtorrent's copy of its hash tree: `hashes` are the nodes
/// `mask` marks (all of them without a mask), numbered from the root down.
fn layer_from_tree(tree: &Dict<'_>, length: u64, piece_length: u64) -> Option<Vec<Sha256Hash>> {
    let blocks = usize::try_from(merkle::block_count(length)).ok()?;
    let per_piece = usize::try_from(piece_length / merkle::BLOCK_SIZE).ok()?;
    let pieces = blocks.div_ceil(per_piece);
    let leaves = blocks.next_power_of_two();
    let hashes: Vec<Sha256Hash> = tree
        .get_bytes(b"hashes")?
        .as_chunks::<32>()
        .0
        .iter()
        .map(|h| Sha256Hash(*h))
        .collect();
    let mask = tree.get_bytes(b"mask").unwrap_or_default();
    let nodes: Vec<Option<Sha256Hash>> = if mask.is_empty() {
        hashes.into_iter().map(Some).collect()
    } else {
        let mut next = hashes.into_iter();
        mask.iter()
            .map(|&b| if b == b'1' { next.next() } else { None })
            .collect()
    };
    let row = |first: usize, count: usize| -> Option<Vec<Sha256Hash>> {
        nodes
            .get(first..first + count)?
            .iter()
            .map(|n| n.filter(|h| *h != Sha256Hash::ZERO))
            .collect()
    };
    // In a full binary tree, the row of `n` nodes starts at node `n - 1`.
    let piece_row = leaves / per_piece;
    row(piece_row.checked_sub(1)?, pieces).or_else(|| {
        Some(
            row(leaves - 1, blocks)?
                .chunks(per_piece)
                .map(|b| merkle::root_from_layer(b, per_piece, Sha256Hash::ZERO))
                .collect(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(n: u8) -> Sha256Hash {
        Sha256Hash([n; 32])
    }

    /// Five blocks, two to a piece: three pieces, in a tree of eight leaves.
    fn blocks() -> (Vec<Sha256Hash>, Vec<Sha256Hash>) {
        let blocks: Vec<_> = (1..=5).map(h).collect();
        let layer = blocks
            .chunks(2)
            .map(|b| merkle::root_from_layer(b, 2, Sha256Hash::ZERO))
            .collect();
        (blocks, layer)
    }

    fn tree(hashes: &[Sha256Hash], marked: &[usize]) -> Vec<u8> {
        let mask: Vec<u8> = (0..15)
            .map(|i| if marked.contains(&i) { b'1' } else { b'0' })
            .collect();
        OwnedValue::dict()
            .insert("hashes", layer_bytes(hashes))
            .insert("mask", OwnedValue::Bytes(mask))
            .to_bytes()
    }

    fn layer_of(tree: &[u8]) -> Option<Vec<Sha256Hash>> {
        let v = apitorrent_bencode::decode(tree).unwrap();
        layer_from_tree(
            v.as_dict().unwrap(),
            4 * merkle::BLOCK_SIZE + 1,
            2 * merkle::BLOCK_SIZE,
        )
    }

    #[test]
    fn a_piece_layer_comes_from_either_row_of_the_tree() {
        let (blocks, layer) = blocks();
        // libtorrent's "piece layer" form: only that row.
        assert_eq!(layer_of(&tree(&layer, &[3, 4, 5])), Some(layer.clone()));
        // Its "block layer" form: only the leaves, so the row above is computed.
        assert_eq!(
            layer_of(&tree(&blocks, &[7, 8, 9, 10, 11])),
            Some(layer.clone())
        );
        // A tree with a leaf missing and no piece row can't give it.
        assert_eq!(layer_of(&tree(&blocks[..4], &[7, 8, 9, 10])), None);
        assert_eq!(layer_of(&tree(&[], &[])), None);
    }

    #[test]
    fn a_torrent_is_put_back_together() {
        let info = b"d6:lengthi1e4:name1:x12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaae";
        let mut stored = b"d7:comment2:hi4:info".to_vec();
        stored.extend_from_slice(info);
        stored.push(b'e');
        let resume = OwnedValue::dict()
            .insert(
                "trackers",
                OwnedValue::List(vec![
                    OwnedValue::List(vec!["udp://a.example/".into(), "udp://b.example/".into()]),
                    OwnedValue::List(vec![]),
                    OwnedValue::List(vec!["udp://c.example/".into()]),
                ]),
            )
            .insert(
                "url-list",
                OwnedValue::List(vec!["http://s.example/".into()]),
            )
            .to_bytes();
        let resume = apitorrent_bencode::decode(&resume).unwrap();
        let whole = complete_torrent(&stored, resume.as_dict().unwrap()).unwrap();
        let t = Torrent::from_bytes(&whole).unwrap();
        let before = Torrent::from_bytes(&stored).unwrap();
        assert_eq!(t.info_hashes(), before.info_hashes());
        assert_eq!(t.comment.as_deref(), Some("hi"));
        assert_eq!(
            t.trackers,
            [
                vec!["udp://a.example/".to_owned(), "udp://b.example/".to_owned()],
                vec!["udp://c.example/".to_owned()],
            ]
        );
        assert_eq!(t.web_seeds.len(), 1);
        assert!(complete_torrent(b"junk", resume.as_dict().unwrap()).is_none());
    }
}
