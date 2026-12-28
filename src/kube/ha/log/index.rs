//! In-memory locations for the retained Raft log. Most entries in a segment
//! are consecutive and have the same leader. Keep those fields once per run
//! and release entire runs as snapshots advance the purge point.

use std::collections::BTreeMap;
use std::ops::{Bound, RangeBounds};

use super::{Loc, LogId, NodeId};

// Bound allocations and the cost of splitting a run during repair or purge.
const RUN_LEN: usize = 256;

#[derive(Clone, Copy)]
struct Frame {
    offset: u64,
    len: u32,
    generation: u32,
}

#[derive(Clone)]
struct Run {
    first: LogId<NodeId>,
    segment: u64,
    frames: Vec<Frame>,
}

impl Run {
    fn at(&self, pos: usize) -> Loc {
        let frame = self.frames[pos];
        Loc {
            segment: self.segment,
            offset: frame.offset,
            len: frame.len,
            generation: frame.generation,
            log_id: LogId { index: self.first.index + pos as u64, ..self.first },
        }
    }

    fn split_off(&mut self, pos: usize) -> Self {
        Self { first: self.at(pos).log_id, segment: self.segment, frames: self.frames.split_off(pos) }
    }
}

/// Nonempty, nonoverlapping runs keyed by the first index. Gaps must stay
/// visible so recovery can reject missing committed entries.
#[derive(Clone, Default)]
pub(super) struct LogIndex(BTreeMap<u64, Run>);

impl LogIndex {
    pub(super) fn insert(&mut self, loc: Loc) {
        let index = loc.log_id.index;
        let frame = Frame { offset: loc.offset, len: loc.len, generation: loc.generation };
        if let Some((&first, run)) = self.0.range_mut(..=index).next_back() {
            let distance = index - first;
            if distance == run.frames.len() as u64
                && run.frames.len() < RUN_LEN
                && run.segment == loc.segment
                && run.first.leader_id == loc.log_id.leader_id
            {
                run.frames.push(frame);
                return;
            }
            if distance < run.frames.len() as u64 {
                // As with the original per-entry map, a repeated index only
                // replaces that location. Preserve both of its neighbours.
                let pos = distance as usize;
                let tail = (pos + 1 < run.frames.len()).then(|| run.split_off(pos + 1));
                run.frames.truncate(pos);
                if let Some(tail) = tail {
                    self.0.insert(tail.first.index, tail);
                }
            }
        }
        self.0.insert(index, Run { first: loc.log_id, segment: loc.segment, frames: vec![frame] });
    }

    pub(super) fn last(&self) -> Option<Loc> {
        let run = self.0.last_key_value()?.1;
        Some(run.at(run.frames.len() - 1))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn last_incompatible(&self, generation: u32) -> Option<u64> {
        self.0.values().rev().find_map(|run| {
            let pos = run.frames.iter().rposition(|frame| frame.generation > generation)?;
            Some(run.first.index + pos as u64)
        })
    }

    pub(super) fn range(&self, range: impl RangeBounds<u64>) -> impl Iterator<Item = Loc> + '_ {
        let from = match range.start_bound() {
            Bound::Included(&i) | Bound::Excluded(&i) => i,
            Bound::Unbounded => 0,
        };
        let first = self.0.range(..=from).next_back().map_or(from, |(&i, _)| i);
        let end = range.end_bound().cloned();
        let skip_equal = matches!(range.start_bound(), Bound::Excluded(_));
        self.0
            .range(first..)
            .flat_map(move |(&i, run)| {
                let skip = from.saturating_sub(i).min(run.frames.len() as u64) as usize;
                let skip = skip + usize::from(skip_equal && i <= from);
                (skip..run.frames.len()).map(|pos| run.at(pos))
            })
            .take_while(move |loc| match end {
                Bound::Included(i) => loc.log_id.index <= i,
                Bound::Excluded(i) => loc.log_id.index < i,
                Bound::Unbounded => true,
            })
    }

    /// Drop the suffix and return the physical boundary for file truncation.
    pub(super) fn truncate(&mut self, from: u64) -> Option<Loc> {
        let loc = self.range(from..).next()?;
        drop(self.0.split_off(&from));
        if let Some(mut last) = self.0.last_entry() {
            let keep = from - last.key();
            if keep < last.get().frames.len() as u64 {
                last.get_mut().frames.truncate(keep as usize);
            }
        }
        Some(loc)
    }

    pub(super) fn purge(&mut self, through: u64) {
        while let Some((&first, _)) = self.0.first_key_value() {
            if first > through {
                break;
            }
            let (_, mut run) = self.0.pop_first().unwrap();
            let distance = through - first;
            if distance < (run.frames.len() - 1) as u64 {
                let tail = run.split_off(distance as usize + 1);
                self.0.insert(tail.first.index, tail);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openraft::CommittedLeaderId;
    use std::ops::Bound::{Excluded, Included, Unbounded};

    fn location(index: u64, term: u64, segment: u64) -> Loc {
        Loc {
            segment,
            offset: index.wrapping_mul(10),
            len: 42,
            generation: (index % 3) as u32,
            log_id: LogId::new(CommittedLeaderId::new(term, 1), index),
        }
    }

    #[test]
    fn compact_runs_preserve_sparse_ranges_and_replacements() {
        let mut index = LogIndex::default();
        let mut expected = BTreeMap::new();
        for i in 0..1024 {
            let loc = location(i, 1, 0);
            expected.insert(i, loc);
            index.insert(loc);
        }
        assert_eq!(index.0.len(), 1024 / RUN_LEN);
        assert!(std::mem::size_of::<Frame>() <= std::mem::size_of::<Loc>() / 2);
        for i in [0, 1, 72, 255, 256, 1023, 1024, 1026, 1027, u64::MAX, u64::MAX - 1] {
            let loc = location(i, 3, 1024);
            expected.insert(i, loc);
            index.insert(loc);
        }
        for range in [
            (Unbounded, Unbounded),
            (Excluded(0), Included(256)),
            (Included(70), Excluded(300)),
            (Excluded(1023), Excluded(1026)),
            (Included(1025), Included(1025)),
            (Included(1025), Unbounded),
            (Excluded(u64::MAX), Unbounded),
        ] {
            assert!(index.range(range).eq(expected.range(range).map(|(_, loc)| *loc)));
        }
        assert_eq!(index.last(), expected.last_key_value().map(|(_, &loc)| loc));
        assert_eq!(index.last_incompatible(1), Some(u64::MAX - 1));
        assert_eq!(index.last_incompatible(2), None);
    }

    #[test]
    fn prefix_and_suffix_removal_preserve_exact_log_positions() {
        let mut index = LogIndex::default();
        let mut expected = BTreeMap::new();
        for i in (0..800).chain(900..1200) {
            let loc = location(i, i / 317 + 1, i / 291);
            index.insert(loc);
            expected.insert(i, loc);
        }
        for (through, from) in [(0, 1200), (7, 1101), (123, 850), (255, 790), (256, 640), (583, 600), (600, 601)] {
            expected.retain(|&i, _| i > through);
            index.purge(through);
            let boundary = expected.range(from..).next().map(|(_, &loc)| loc);
            assert_eq!(index.truncate(from), boundary);
            expected.retain(|&i, _| i < from);
            assert!(index.range(..).eq(expected.values().copied()));
            assert_eq!(index.last(), expected.last_key_value().map(|(_, &loc)| loc));
        }
        assert!(index.last().is_none());
        index.insert(location(1000, 7, 990));
        index.purge(u64::MAX);
        assert!(index.last().is_none());
    }
}
