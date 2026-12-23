//! Where `Window.snapshot_pages` cuts a tall node into pages.
//!
//! A page ends where a block ends or begins, so a paragraph or a card is not sliced through, and
//! at the page's last row (a hard break) when nothing better fits. Pure arithmetic on boxes in
//! physical pixels, so it is unit-tested without a GPU.

use engine_core::{NodeId, Tree};

/// How deep into the node's descendants a break may be looked for: a page is cut between the
/// blocks of a document, not between the words of a line.
const MAX_DEPTH: usize = 6;

/// A page is cut early only where it keeps at least this share of the page: a heading ahead of
/// a block that doesn't fit would otherwise leave a nearly empty page.
const MIN_FILL: f64 = 0.25;

/// A box in the node's own space (physical pixels from the node's top).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Block {
    pub top: f64,
    pub bottom: f64,
    pub children: Vec<Block>,
}

/// The boxes under `node` that a page may break between: its visible descendants with some
/// height, `scale` times their layout, nested so a block taller than a page can be cut between
/// its own children.
pub(crate) fn blocks_of(tree: &Tree, node: NodeId, scale: f64) -> Vec<Block> {
    fn under(tree: &Tree, id: NodeId, top: f64, scale: f64, depth: usize) -> Vec<Block> {
        if depth == MAX_DEPTH {
            return Vec::new();
        }
        let mut blocks = Vec::new();
        for &child in tree.children_in_paint_order(id).iter() {
            let Some(node) = tree.get(child) else {
                continue;
            };
            let layout = tree.layout(child);
            let height = f64::from(layout.size.height) * scale;
            if !node.visible || height <= 0.0 {
                continue;
            }
            let child_top = top + f64::from(layout.location.y) * scale;
            blocks.push(Block {
                top: child_top,
                bottom: child_top + height,
                children: under(tree, child, child_top, scale, depth + 1),
            });
        }
        blocks
    }
    under(tree, node, 0.0, scale, 0)
}

/// The best row, after `start` and no later than `limit`, to end a page of at most `page` rows
/// at: the latest edge of a block that doesn't cut one that would fit whole on the next page.
fn best_edge(blocks: &[Block], start: f64, limit: f64, page: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    let mut take = |edge: f64| {
        if edge > start && edge <= limit {
            best = Some(best.map_or(edge, |b| b.max(edge)));
        }
    };
    for block in blocks {
        if block.top < limit && block.bottom > limit {
            // The block straddles the limit. One that fits on a page moves whole to the next;
            // a taller one is cut between its own children.
            if block.bottom - block.top <= page && block.top > start {
                take(block.top);
            } else if let Some(inner) = best_edge(&block.children, start, limit, page) {
                take(inner);
            }
        } else {
            take(block.top);
            take(block.bottom);
        }
    }
    best
}

/// The row ranges `(start, end)` of the pages of a node `total` rows tall, each at most `page`
/// rows, in order and with no gap or overlap: pages end at block edges (rounded to whole rows)
/// where one leaves the page at least a quarter full, and at `page` rows otherwise.
pub(crate) fn pages(total: u32, page: u32, blocks: &[Block]) -> Vec<(u32, u32)> {
    let page = page.max(1);
    let mut pages = Vec::new();
    let mut start = 0u32;
    while start < total {
        let limit = start.saturating_add(page);
        let end = if limit >= total {
            total
        } else {
            let edge = best_edge(blocks, f64::from(start), f64::from(limit), f64::from(page))
                .map(|e| e.round() as u32)
                .filter(|&e| e > start && e <= limit)
                .filter(|&e| f64::from(e - start) >= MIN_FILL * f64::from(page));
            edge.unwrap_or(limit)
        };
        pages.push((start, end));
        start = end;
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(top: f64, bottom: f64) -> Block {
        Block {
            top,
            bottom,
            children: Vec::new(),
        }
    }

    #[test]
    fn a_node_that_fits_is_one_page() {
        assert_eq!(pages(80, 100, &[block(0.0, 80.0)]), vec![(0, 80)]);
        assert_eq!(pages(100, 100, &[]), vec![(0, 100)]);
    }

    #[test]
    fn pages_end_between_blocks() {
        let blocks = [
            block(0.0, 40.0),
            block(45.0, 90.0),
            block(95.0, 140.0),
            block(145.0, 190.0),
        ];
        let p = pages(190, 100, &blocks);
        assert_eq!(
            p[0],
            (0, 95),
            "the third block starts at 95 and moves whole to page two"
        );
        assert_eq!(p.last().unwrap().1, 190);
        for pair in p.windows(2) {
            assert_eq!(pair[0].1, pair[1].0, "no gap or overlap");
        }
    }

    #[test]
    fn a_block_that_straddles_the_limit_moves_whole_if_it_fits_a_page() {
        let blocks = [block(0.0, 60.0), block(60.0, 150.0)];
        assert_eq!(pages(150, 100, &blocks), vec![(0, 60), (60, 150)]);
    }

    #[test]
    fn a_block_taller_than_a_page_is_cut_between_its_children() {
        let tall = Block {
            top: 0.0,
            bottom: 250.0,
            children: vec![block(0.0, 70.0), block(70.0, 140.0), block(140.0, 250.0)],
        };
        let p = pages(250, 100, &[tall]);
        // 70 (a quarter full or more), then 140, then the last child is itself 110 tall: hard.
        assert_eq!(p, vec![(0, 70), (70, 140), (140, 240), (240, 250)]);
    }

    #[test]
    fn a_page_is_cut_hard_when_no_edge_leaves_it_a_quarter_full() {
        let blocks = [block(0.0, 10.0), block(10.0, 400.0)];
        assert_eq!(pages(400, 100, &blocks)[0], (0, 100));
    }

    #[test]
    fn a_hard_break_when_there_are_no_blocks() {
        assert_eq!(pages(250, 100, &[]), vec![(0, 100), (100, 200), (200, 250)]);
    }

    #[test]
    fn every_page_has_rows_and_they_cover_the_node() {
        let blocks: Vec<Block> = (0..30)
            .map(|i| block(f64::from(i) * 33.0, f64::from(i) * 33.0 + 30.0))
            .collect();
        let total = 30 * 33;
        let p = pages(total, 128, &blocks);
        assert_eq!(p.first().unwrap().0, 0);
        assert_eq!(p.last().unwrap().1, total);
        for (start, end) in &p {
            assert!(end > start && end - start <= 128);
        }
    }
}
