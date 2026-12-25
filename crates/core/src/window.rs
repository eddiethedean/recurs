use std::ops::RangeInclusive;

/// Original search bounds in code points or bytes, independent of the current candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchWindow {
    pub pos: usize,
    pub endpos: usize,
}

impl SearchWindow {
    /// Clip signed bounds independently, preserving reversed windows.
    /// The caller must check that both inputs fit in an isize before clipping.
    pub fn new(subject_len: usize, pos: isize, endpos: isize) -> Self {
        let clip = |bound: isize| (bound.max(0) as usize).min(subject_len);
        Self {
            pos: clip(pos),
            endpos: clip(endpos),
        }
    }

    /// Search includes the final boundary because a match may be empty.
    pub fn search_starts(self) -> RangeInclusive<usize> {
        self.pos..=self.endpos
    }
}

#[cfg(test)]
mod tests {
    use super::SearchWindow;

    #[test]
    fn clip_bounds_independently() {
        let window = SearchWindow::new(3, isize::MIN, isize::MAX);
        assert_eq!(window.search_starts(), 0..=3);
        let reversed = SearchWindow::new(3, 2, 1);
        assert_eq!((reversed.pos, reversed.endpos), (2, 1));
        assert!(reversed.search_starts().is_empty());
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn search_starts_cross_32_bit_boundaries() {
        // Only the logical length is needed. Visit the last three starts.
        for boundary in [1_usize << 31, 1_usize << 32] {
            let len = boundary + 1;
            let window = SearchWindow::new(len, (boundary - 1) as isize, isize::MAX);
            assert_eq!((window.pos, window.endpos), (boundary - 1, len));
            assert!(window.search_starts().eq([boundary - 1, boundary, len]));
            let at_end = SearchWindow::new(len, len as isize, len as isize);
            assert!(at_end.search_starts().eq([len]));
        }
    }
}
