//! The table of contents, and which of its entries each text record touches.
use super::index::{self, number, Entry, Strings};
use super::layout::Place;
use rayon::prelude::*;
use std::ops::Range;

pub(super) struct Item {
    pub title: String,
    /// From 0.
    pub depth: usize,
    pub place: Place,
}

/// An entry in index order: level by level, children of one parent together.
struct Node {
    title: String,
    place: Place,
    length: u32,
    depth: usize,
    parent: Option<usize>,
    children: Option<(usize, usize)>,
}

pub(super) struct Contents {
    nodes: Vec<Node>,
}

impl Contents {
    /// `items` in reading order, each at most one level below the one before.
    pub fn new(items: Vec<Item>, text_length: u32) -> Self {
        let mut parents: Vec<Option<usize>> = Vec::with_capacity(items.len());
        let mut open: Vec<usize> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            open.truncate(item.depth);
            parents.push(open.last().copied());
            open.push(i);
        }
        let mut order: Vec<usize> = (0..items.len()).collect();
        // Sorting by the parent's number, level by level, keeps siblings together.
        order.sort_by_key(|&i| (items[i].depth, parents[i], i));
        let mut position = vec![0; items.len()];
        order.iter().enumerate().for_each(|(at, &i)| position[i] = at);

        let mut items: Vec<Option<Item>> = items.into_iter().map(Some).collect();
        let mut nodes: Vec<Node> = Vec::with_capacity(order.len());
        for i in order {
            let Some(Item { title, depth, place }) = items[i].take() else { continue };
            let parent = parents[i].map(|p| position[p]);
            let at = nodes.len();
            if let Some(parent) = parent {
                let children = nodes[parent].children.get_or_insert((at, at));
                children.1 = at;
            }
            nodes.push(Node { title, place, length: 0, depth, parent, children: None });
        }
        set_lengths(&mut nodes, text_length);
        Contents { nodes }
    }

    /// As [`index`](Self::index), for the format before, which has no
    /// fragments: a position is enough.
    pub fn old_index(&self) -> Vec<Vec<u8>> {
        self.write_index(false)
    }

    pub fn index(&self) -> Vec<Vec<u8>> {
        self.write_index(true)
    }

    fn write_index(&self, fragments: bool) -> Vec<Vec<u8>> {
        let width = format!("{:x}", self.nodes.len().saturating_sub(1)).len().max(2);
        let mut titles = Strings::default();
        let entry = |(i, node): (usize, &Node)| {
            let mut values =
                vec![node.place.position, node.length, titles.add(&node.title), node.depth as u32];
            let mut control = if fragments { 0b1000_1111 } else { 0b1111 };
            if let Some(parent) = node.parent {
                control |= 0b1_0000;
                values.push(parent as u32);
            }
            if let Some((first, last)) = node.children {
                control |= 0b110_0000;
                values.extend([first as u32, last as u32]);
            }
            if fragments {
                values.extend([node.place.fragment, node.place.offset]);
            }
            Entry { label: format!("{i:0width$X}"), control, values }
        };
        let entries: Vec<Entry> = self.nodes.iter().enumerate().map(entry).collect();
        let titles = titles.into_records();
        let tags =
            [[1, 1, 1], [2, 1, 2], [3, 1, 4], [4, 1, 8], [21, 1, 16], [22, 1, 32], [23, 1, 64], [6, 2, 128]];
        let mut records = index::write(&tags[..if fragments { 8 } else { 7 }], &entries, titles.len());
        records.extend(titles);
        records
    }

    /// For each text record, the bytes that say which entries it touches.
    pub fn trails(&self, records: &[Range<usize>]) -> Vec<Vec<u8>> {
        let mut by_start: Vec<usize> = (0..self.nodes.len()).collect();
        by_start.sort_by_key(|&i| (self.nodes[i].place.position, i));
        let touching = |record: &Range<usize>| -> Vec<Touch> {
            let (start, end) = (record.start as u32, record.end as u32);
            let here =
                by_start.iter().map(|&i| (i, &self.nodes[i])).take_while(|(_, n)| n.place.position < end);
            let here = here.filter(|(_, n)| n.place.position + n.length > start);
            let touch = |(index, n): (usize, &Node)| Touch {
                index,
                depth: n.depth,
                parent: n.parent,
                spans: n.place.position < start && n.place.position + n.length > end,
            };
            here.map(touch).take(MOST_TOUCHES).collect()
        };
        let encode = |kind| records.par_iter().map(|r| trail(touching(r), kind)).collect::<Option<Vec<_>>>();
        // The first kind cannot say that entries go backwards; the other can.
        encode(8).or_else(|| encode(5)).unwrap_or_else(|| vec![Vec::new(); records.len()])
    }
}

/// An entry ends where the next one, at its level or above, begins.
fn set_lengths(nodes: &mut [Node], text_length: u32) {
    let mut starts: Vec<u32> = Vec::with_capacity(nodes.len());
    for level in nodes.chunk_by_mut(|a, b| a.depth == b.depth) {
        starts.extend(level.iter().map(|n| n.place.position));
        starts.sort_unstable();
        for node in level {
            let next = starts.partition_point(|&s| s <= node.place.position);
            node.length = starts.get(next).map_or(text_length, |&s| s).saturating_sub(node.place.position);
        }
    }
}

/// The count of entries in a run is one byte.
const MOST_TOUCHES: usize = 255;

#[derive(Clone, Copy)]
struct Touch {
    index: usize,
    depth: usize,
    parent: Option<usize>,
    /// The entry begins before the record and ends after it.
    spans: bool,
}

/// Takes from `rest` one run of siblings per level, going down from `first`.
fn strand(first: Touch, rest: &mut Vec<Touch>) -> Vec<Vec<Touch>> {
    let mut levels = vec![vec![first]];
    let mut at = first;
    loop {
        let child = rest.iter().position(|t| t.parent == Some(at.index));
        let sibling = || {
            rest.iter().position(|t| t.depth == at.depth && t.parent == at.parent && t.index == at.index + 1)
        };
        if let Some(child) = child {
            at = rest.remove(child);
            levels.push(vec![at]);
        } else if let Some(sibling) = sibling() {
            at = rest.remove(sibling);
            if let Some(level) = levels.last_mut() {
                level.push(at);
            }
        } else {
            return levels;
        }
    }
}

/// `None` when this kind of trail cannot describe the entries.
fn trail(mut touches: Vec<Touch>, kind: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut last: Option<usize> = None;
    while !touches.is_empty() {
        let first = touches.remove(0);
        let levels = strand(first, &mut touches);
        let spans: Vec<bool> = levels.iter().map(|l| l.last().is_some_and(|t| t.spans)).collect();
        for (i, level) in levels.iter().enumerate() {
            let head = level[0];
            let opening = last.is_none();
            let mut flags = 0;
            let value = match last {
                // A new strand counts from where the one before stopped.
                Some(last) if i == 0 && last >= head.index => {
                    flags |= 8;
                    last - head.index
                }
                Some(last) if i == 0 && kind == 5 => head.index - last,
                Some(_) if i == 0 => return None,
                _ => head.index - head.parent.unwrap_or(0),
            };
            let span = spans[i] && !spans.get(i + 1).copied().unwrap_or(false);
            flags |= span as u32 | (opening as u32) << 1 | ((level.len() > 1) as u32) << 2;
            number((value as u32) << if opening { 3 } else { 4 } | flags, &mut out);
            if opening {
                number(kind, &mut out);
            }
            if level.len() > 1 {
                out.push(level.len() as u8);
            }
            if span {
                number(0, &mut out);
            }
            last = level.last().map(|t| t.index);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents(items: &[(usize, u32)]) -> Contents {
        let item = |&(depth, position): &(usize, u32)| Item {
            title: position.to_string(),
            depth,
            place: Place { position, ..Place::default() },
        };
        Contents::new(items.iter().map(item).collect(), 1000)
    }

    #[test]
    fn keeps_siblings_together() {
        let c = contents(&[(0, 0), (1, 10), (2, 20), (1, 30), (0, 40), (1, 50)]);
        let starts: Vec<u32> = c.nodes.iter().map(|n| n.place.position).collect();
        assert_eq!(starts, [0, 40, 10, 30, 50, 20]);
        assert_eq!(c.nodes[0].children, Some((2, 3)));
        assert_eq!(c.nodes[5].parent, Some(2));
        let lengths: Vec<u32> = c.nodes.iter().map(|n| n.length).collect();
        assert_eq!(lengths, [40, 960, 20, 10, 950, 10]);
    }

    #[test]
    fn describes_any_contents() {
        let many: Vec<(usize, u32)> = (0..2000).map(|_| (0, 5)).collect();
        for items in [&[(0, 500), (0, 10), (1, 400), (2, 3)][..], &many, &[]] {
            let trails = contents(items).trails(&[0..400, 400..1000]);
            assert_eq!(trails.len(), 2);
        }
    }
}
