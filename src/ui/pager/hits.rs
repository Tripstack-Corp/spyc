//! What a search found, in order, a few bytes a place: a query of one letter
//! can be at millions of places in a large file.
//!
//! A hit is kept as how far it is from the one before it, in blocks of
//! [`IN_A_BLOCK`], each of which says where it starts. So the hit at an index,
//! or the first one from a place on, is a search among the blocks and a walk
//! through one of them. The blocks also keep memory in small pieces: macOS
//! keeps each large buffer that a growing list leaves behind.

use super::Hit;

/// The hits of a block, but for the last one and where two lists were joined.
const IN_A_BLOCK: usize = 256;

#[derive(Debug, Clone)]
struct Block {
    /// The index of its first hit among them all.
    index: usize,
    first: Hit,
    /// The hits after that one: the lines from the hit before, the bytes from
    /// its start, or from the line's in another line, and the bytes it takes.
    after: Vec<u8>,
}

/// Seven bits to a byte, the lowest first; the top bit says that more follow.
fn write(to: &mut Vec<u8>, mut number: usize) {
    while number >= 0x80 {
        to.push(number as u8 | 0x80);
        number >>= 7;
    }
    to.push(number as u8);
}

fn read(from: &mut std::slice::Iter<'_, u8>) -> Option<usize> {
    let (mut number, mut shift) = (0, 0);
    loop {
        let byte = *from.next()?;
        number |= usize::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(number);
        }
        shift += 7;
    }
}

impl Block {
    fn hits(&self) -> impl Iterator<Item = Hit> + '_ {
        let (mut at, mut after) = (self.first, self.after.iter());
        let rest = std::iter::from_fn(move || {
            let lines = read(&mut after)?;
            let bytes = read(&mut after)?;
            let from = if lines == 0 { at.bytes.0 } else { 0 } + bytes;
            at = Hit {
                line: at.line + lines,
                bytes: (from, from + read(&mut after)?),
            };
            Some(at)
        });
        std::iter::once(self.first).chain(rest)
    }
}

/// The hits of a search, in the order of the text.
#[derive(Debug, Clone, Default)]
pub(super) struct Hits {
    blocks: Vec<Block>,
    len: usize,
    last: Option<Hit>,
}

impl Hits {
    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn last(&self) -> Option<Hit> {
        self.last
    }

    /// Add `hit`, which is not before the last one.
    pub fn push(&mut self, hit: Hit) {
        match (self.blocks.last_mut(), self.last) {
            (Some(block), Some(last)) if self.len - block.index < IN_A_BLOCK => {
                let lines = hit.line - last.line;
                let from = if lines == 0 { last.bytes.0 } else { 0 };
                write(&mut block.after, lines);
                write(&mut block.after, hit.bytes.0 - from);
                write(&mut block.after, hit.bytes.1 - hit.bytes.0);
            }
            (full, _) => {
                if let Some(full) = full {
                    full.after.shrink_to_fit();
                }
                self.blocks.push(Block {
                    index: self.len,
                    first: hit,
                    after: Vec::new(),
                });
            }
        }
        self.len += 1;
        self.last = Some(hit);
    }

    pub fn iter(&self) -> impl Iterator<Item = Hit> + '_ {
        self.blocks.iter().flat_map(Block::hits)
    }

    /// The hits from index `from` on.
    pub fn from(&self, from: usize) -> impl Iterator<Item = Hit> + '_ {
        let after = self.blocks.partition_point(|block| block.index <= from);
        let block = after.saturating_sub(1);
        let skip = from - self.blocks.get(block).map_or(from, |block| block.index);
        let blocks = self.blocks[block..].iter();
        blocks.flat_map(Block::hits).skip(skip)
    }

    pub fn get(&self, index: usize) -> Option<Hit> {
        self.from(index).next().filter(|_| index < self.len)
    }

    /// How many hits `before` holds of, which are all those before some place.
    fn count(&self, before: impl Fn(Hit) -> bool) -> usize {
        let after = self.blocks.partition_point(|block| before(block.first));
        after.checked_sub(1).map_or(0, |block| {
            let block = &self.blocks[block];
            block.index + block.hits().take_while(|hit| before(*hit)).count()
        })
    }

    /// The index of the first hit at `place` or after it: a line, and a byte in
    /// it. The number of hits if there is none.
    pub fn from_place(&self, place: (usize, usize)) -> usize {
        self.count(|hit| hit.place() < place)
    }

    /// The index of the hit nearest to `place` the way a search goes: that at
    /// the place, or after it, or `backward` before it, and past the end the
    /// one furthest from it. There is one at least.
    pub fn nearest(&self, place: (usize, usize), backward: bool) -> usize {
        if backward {
            let upto = self.count(|hit| hit.place() <= place);
            upto.checked_sub(1).unwrap_or(self.len - 1)
        } else {
            self.from_place(place) % self.len
        }
    }

    /// Keep the first `len`.
    pub fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        self.blocks
            .truncate(self.blocks.partition_point(|block| block.index < len));
        let cut = self.blocks.pop();
        self.len = cut.as_ref().map_or(0, |block| block.index);
        self.last = None;
        for hit in cut.iter().flat_map(Block::hits).take(len - self.len) {
            self.push(hit);
        }
    }

    /// Put `later` after these, its lines counted from line `lines`.
    pub fn append(&mut self, later: Self, lines: usize) {
        let before = self.len;
        self.len += later.len;
        let down = |hit: Hit| Hit {
            line: hit.line + lines,
            ..hit
        };
        self.last = later.last.map(down).or(self.last);
        self.blocks
            .extend(later.blocks.into_iter().map(|block| Block {
                index: block.index + before,
                first: down(block.first),
                after: block.after,
            }));
    }

    /// The bytes it takes.
    pub fn held(&self) -> usize {
        let after = self
            .blocks
            .iter()
            .map(|b| super::held::heap(b.after.capacity()));
        super::held::heap(self.blocks.capacity() * size_of::<Block>()) + after.sum::<usize>()
    }
}

impl FromIterator<Hit> for Hits {
    fn from_iter<T: IntoIterator<Item = Hit>>(hits: T) -> Self {
        let mut all = Self::default();
        hits.into_iter().for_each(|hit| all.push(hit));
        all
    }
}
