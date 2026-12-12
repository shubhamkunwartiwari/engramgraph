//! Mulberry32, identical to `createRng` in server/realBenchmarkRunner.ts (lines 54-64).

/// Returns a generator yielding values in [0, 1). Uses 32-bit wrapping arithmetic to mirror the
/// TS `Math.imul`, `|0` and `>>>` operators exactly.
pub fn create_rng(seed: u32) -> impl FnMut() -> f64 {
    let mut a: u32 = seed;
    move || {
        a = a.wrapping_add(0x6d2b_79f5);
        let mut t = (a ^ (a >> 15)).wrapping_mul(1 | a);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_in_range() {
        let mut a = create_rng(42);
        let mut b = create_rng(42);
        for _ in 0..1000 {
            let x = a();
            assert_eq!(x, b());
            assert!((0.0..1.0).contains(&x));
        }
    }
}
