//! Reordering a space's queue by placing a block of entries next to another.

use apitorrent_text::text;
use apitorrent_types::QueueSide;

use crate::CoreError;

/// Place `moving` as one block, in its present order in `queue`, right before or after
/// `anchor`. When `anchor` is itself one of `moving`, it stays where it is and the rest of
/// the block gathers around it.
pub(crate) fn place_in_queue<T: PartialEq + Clone>(
    queue: &mut Vec<T>,
    moving: &[T],
    anchor: &T,
    side: QueueSide,
) -> Result<(), CoreError> {
    if moving.is_empty() {
        return Err(CoreError::InvalidRequest(text!("no torrents to move")));
    }
    if !queue.contains(anchor) || moving.iter().any(|m| !queue.contains(m)) {
        return Err(CoreError::NotFound);
    }
    let block: Vec<T> = queue
        .iter()
        .filter(|k| moving.contains(k))
        .cloned()
        .collect();
    if block.contains(anchor) {
        queue.retain(|k| k == anchor || !moving.contains(k));
        let at = queue.iter().position(|k| k == anchor).expect("kept");
        queue.splice(at..=at, block);
    } else {
        queue.retain(|k| !moving.contains(k));
        let at = queue.iter().position(|k| k == anchor).expect("not moving");
        let at = match side {
            QueueSide::Before => at,
            QueueSide::After => at + 1,
        };
        queue.splice(at..at, block);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(moving: &[char], anchor: char, side: QueueSide) -> Result<String, CoreError> {
        let mut q: Vec<char> = "abcdef".chars().collect();
        place_in_queue(&mut q, moving, &anchor, side)?;
        Ok(q.into_iter().collect())
    }

    #[test]
    fn one_torrent_before_and_after() {
        assert_eq!(place(&['e'], 'b', QueueSide::Before).unwrap(), "aebcdf");
        assert_eq!(place(&['e'], 'b', QueueSide::After).unwrap(), "abecdf");
        assert_eq!(place(&['a'], 'f', QueueSide::After).unwrap(), "bcdefa");
        assert_eq!(place(&['f'], 'a', QueueSide::Before).unwrap(), "fabcde");
    }

    #[test]
    fn a_block_keeps_its_queue_order_not_the_request_order() {
        assert_eq!(place(&['e', 'b'], 'f', QueueSide::After).unwrap(), "acdfbe");
        assert_eq!(
            place(&['f', 'c', 'a'], 'd', QueueSide::Before).unwrap(),
            "bacfde"
        );
    }

    #[test]
    fn next_to_itself_changes_nothing() {
        assert_eq!(place(&['c'], 'd', QueueSide::Before).unwrap(), "abcdef");
        assert_eq!(place(&['c'], 'b', QueueSide::After).unwrap(), "abcdef");
    }

    #[test]
    fn an_anchor_in_the_block_gathers_the_block_around_it() {
        assert_eq!(
            place(&['a', 'c', 'f'], 'c', QueueSide::Before).unwrap(),
            "bacfde"
        );
        assert_eq!(
            place(&['a', 'c', 'f'], 'c', QueueSide::After).unwrap(),
            "bacfde"
        );
    }

    #[test]
    fn unknown_torrents_and_empty_blocks_are_refused() {
        assert!(matches!(
            place(&['z'], 'a', QueueSide::Before),
            Err(CoreError::NotFound)
        ));
        assert!(matches!(
            place(&['a'], 'z', QueueSide::Before),
            Err(CoreError::NotFound)
        ));
        assert!(matches!(
            place(&[], 'a', QueueSide::Before),
            Err(CoreError::InvalidRequest(_))
        ));
    }
}
