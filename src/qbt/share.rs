//! Dividing one download limit between AriaTUI's downloads and qBittorrent.

/// How much one side is downloading, and how much it could.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Load {
    /// It has something to download.
    pub active: bool,
    pub speed: u64,
    /// The limit it runs under now.
    pub limit: Option<u64>,
    /// A limit of its own that it never exceeds.
    pub ceiling: Option<u64>,
}

impl Load {
    /// How fast it would go if it could, as far as anyone can tell.
    fn wants(&self) -> u64 {
        // Close to its limit means the limit is what's slowing it down. aria2
        // settles well below the limit it is given, so this isn't strict.
        let held_back = self
            .limit
            .is_some_and(|limit| self.speed.saturating_mul(20) >= limit.saturating_mul(13));
        let wants = if held_back || self.limit.is_none() {
            u64::MAX
        } else {
            self.speed.saturating_add(self.speed / 2)
        };
        wants.min(self.ceiling.unwrap_or(u64::MAX))
    }
}

/// Split `limit` so that the shares never add up to more than it while both
/// sides download. A side that can't use its half leaves the rest to the other,
/// and an idle side costs nothing.
pub fn split(limit: u64, a: Load, b: Load) -> (u64, u64) {
    match (a.active, b.active) {
        (true, true) => {
            let half = limit / 2;
            // Enough to notice when a slow side speeds up.
            let floor = limit / 10;
            let (want_a, want_b) = (a.wants().max(floor), b.wants().max(floor));
            if want_a < half {
                (want_a, limit - want_a)
            } else if want_b < half {
                (limit - want_b, want_b)
            } else {
                (limit - half, half)
            }
        }
        _ => (limit, limit),
    }
}

/// Whether moving from one share to another is worth telling anyone.
pub fn differs(from: u64, to: u64) -> bool {
    from.abs_diff(to) > from.max(to) / 10
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: u64 = 1 << 20;

    fn load(speed: u64, limit: u64) -> Load {
        Load {
            active: true,
            speed,
            limit: Some(limit),
            ceiling: None,
        }
    }

    #[test]
    fn an_idle_side_leaves_everything_to_the_other() {
        let idle = Load::default();
        assert_eq!(split(10 * M, load(9 * M, 10 * M), idle).0, 10 * M);
        assert_eq!(split(10 * M, idle, load(M, 5 * M)).1, 10 * M);
    }

    #[test]
    fn busy_sides_share_equally_and_never_exceed_the_limit() {
        let (a, b) = split(10 * M, load(10 * M, 10 * M), load(10 * M, 10 * M));
        assert_eq!((a, b), (5 * M, 5 * M));
        let odd = split(7, load(7, 7), load(7, 7));
        assert_eq!(odd.0 + odd.1, 7);
    }

    #[test]
    fn a_slow_side_gives_up_what_it_cannot_use() {
        let (a, b) = split(10 * M, load(M, 5 * M), load(5 * M, 5 * M));
        assert!((M..2 * M).contains(&a), "{a}");
        assert_eq!(a + b, 10 * M);
        // It gets its half back once its smaller share holds it back.
        let (again, _) = split(10 * M, load(a, a), load(b, b));
        assert_eq!(again, 5 * M);
    }

    #[test]
    fn a_stalled_side_keeps_a_little() {
        let (a, b) = split(10 * M, load(0, 5 * M), load(5 * M, 5 * M));
        assert_eq!((a, b), (M, 9 * M));
    }

    #[test]
    fn a_ceiling_frees_the_rest() {
        let capped = Load {
            ceiling: Some(2 * M),
            ..load(2 * M, 2 * M)
        };
        assert_eq!(split(10 * M, load(8 * M, 8 * M), capped), (8 * M, 2 * M));
    }

    #[test]
    fn small_drifts_are_ignored() {
        assert!(!differs(100, 95));
        assert!(differs(100, 80));
        assert!(!differs(0, 0));
    }
}
