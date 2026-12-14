//! Helpers shared by the workspace's test binaries.
//!
//! Two things were copied into every test crate that needed them: "where is the
//! repository root", and the deterministic PRNG the fuzzers seed with. A copy per
//! test file is not wrong (it is eight lines), but the copies drift: one of the
//! `repo_root`s joined `"../.."` and another joined `".."` twice, and the two
//! PRNGs differed in whether an empty range was rejected. This crate holds one
//! of each.
//!
//! Nothing here is production code; it has no dependency and is only a
//! `dev-dependency`.

/// The repository root, from a test crate's `CARGO_MANIFEST_DIR`.
///
/// A function rather than a constant because the two components above a test
/// crate are its crate directory and `crates/`; the caller passes its own
/// `env!("CARGO_MANIFEST_DIR")`, which `cargo` expands in the calling crate.
pub fn repo_root(manifest_dir: &str) -> std::path::PathBuf {
    std::path::Path::new(manifest_dir).join("../..")
}

/// A deterministic xorshift64* PRNG, so a generated failure reproduces from
/// its seed.
///
/// Not cryptographic and not a general-purpose rand replacement: the fuzzers
/// need the same sequence on every machine and nothing else.
#[derive(Debug)]
pub struct Rng(u64);

impl Rng {
    /// A generator with `seed`. `seed` is whatever the test printed.
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    /// The next 64 random bits.
    ///
    /// Named `bits` rather than `next` so it cannot be mistaken for
    /// `Iterator::next`, whose contract (a finite sequence ending in `None`)
    /// is the opposite of this one.
    pub fn bits(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A value in `0..n`. `n` must be positive: an empty range has no answer,
    /// and silently returning 0 would make a generator that never advances.
    pub fn below(&mut self, n: usize) -> usize {
        assert!(
            n > 0,
            "the generator asked for an index into an empty range"
        );
        (self.bits() % n as u64) as usize
    }

    /// True with probability `pct` percent.
    pub fn chance(&mut self, pct: usize) -> bool {
        self.below(100) < pct
    }

    /// One element of `xs`. Panics on an empty slice, like [`Rng::below`].
    pub fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        let index = self.below(xs.len());
        xs.get(index)
            .copied()
            .expect("the index is below the length")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_is_the_same_sequence() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        for _ in 0..64 {
            assert_eq!(a.bits(), b.bits());
        }
        let mut a = Rng::new(7);
        let mut b = Rng::new(8);
        assert_ne!(a.bits(), b.bits());
    }

    #[test]
    fn a_range_is_never_out_of_bounds() {
        let mut rng = Rng::new(11);
        for n in 1..32 {
            assert!(rng.below(n) < n);
        }
        assert_eq!(rng.pick(&["only"]), "only");
    }
}
