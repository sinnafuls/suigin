//! The time-lock puzzle: `A^(2^T) mod N`, which takes `T` squarings one after
//! another. Difficulty is bounded before any work is done.

use num_bigint::BigUint;
use ram_core::challenge::PowPuzzle;
use serde_json::Value;

/// The only type whose meaning is known.
const TIME_LOCK: &str = "1";
/// Squarings between two calls of the step callback.
const STEP: u32 = 1_000;
/// Five times the largest difficulty seen to be accepted.
const MOST_SQUARINGS: u32 = 2_000_000;
/// Twice the size seen.
const LARGEST_BITS: u64 = 2_048;
const LONGEST_NUMBER: usize = 620;
const LARGEST_ARTIFACTS: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowError {
    UnknownType,
    Malformed,
    TooHard,
    Cancelled,
}

/// A puzzle that passed the bounds.
pub struct TimeLock {
    modulus: BigUint,
    base: BigUint,
    squarings: u32,
}

impl TimeLock {
    pub fn parse(puzzle: &PowPuzzle) -> Result<Self, PowError> {
        if puzzle.puzzle_type != TIME_LOCK {
            return Err(PowError::UnknownType);
        }
        if puzzle.artifacts.len() > LARGEST_ARTIFACTS {
            return Err(PowError::TooHard);
        }
        let artifacts: Value =
            serde_json::from_str(&puzzle.artifacts).map_err(|_| PowError::Malformed)?;
        let modulus = number(&artifacts["N"])?;
        let base = number(&artifacts["A"])?;
        let squarings = artifacts["T"].as_u64().ok_or(PowError::Malformed)?;
        if squarings == 0 || modulus.bits() < 2 || !modulus.bit(0) {
            return Err(PowError::Malformed);
        }
        if modulus.bits() > LARGEST_BITS || squarings > u64::from(MOST_SQUARINGS) {
            return Err(PowError::TooHard);
        }
        Ok(Self {
            modulus,
            base,
            squarings: u32::try_from(squarings).map_err(|_| PowError::TooHard)?,
        })
    }

    /// The answer as decimal text. `step(done, total)` is told the progress and
    /// stops the work by returning `false`. Takes seconds: run it off the
    /// async threads.
    pub fn solve(&self, mut step: impl FnMut(u32, u32) -> bool) -> Result<String, PowError> {
        let mut value = &self.base % &self.modulus;
        let mut done = 0;
        while done < self.squarings {
            if !step(done, self.squarings) {
                return Err(PowError::Cancelled);
            }
            let now = STEP.min(self.squarings - done);
            let exponent = BigUint::from(1_u8) << now;
            value = value.modpow(&exponent, &self.modulus);
            done += now;
        }
        Ok(value.to_string())
    }
}

/// A non-negative whole number, as a JSON integer or decimal text.
fn number(value: &Value) -> Result<BigUint, PowError> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.as_u64().ok_or(PowError::Malformed)?.to_string(),
        _ => return Err(PowError::Malformed),
    };
    if text.len() > LONGEST_NUMBER {
        return Err(PowError::TooHard);
    }
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PowError::Malformed);
    }
    text.parse().map_err(|_| PowError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn puzzle(kind: &str, artifacts: &str) -> PowPuzzle {
        PowPuzzle {
            puzzle_type: kind.to_owned(),
            artifacts: artifacts.to_owned(),
        }
    }

    fn solved(artifacts: &str) -> String {
        let lock = TimeLock::parse(&puzzle("1", artifacts)).unwrap();
        lock.solve(|_, _| true).unwrap()
    }

    // Made-up vectors worked out by hand, not Roblox's.
    #[test]
    fn small_puzzles_are_solved() {
        // 2^(2^3) = 256, and 256 mod 253 = 3.
        assert_eq!(solved(r#"{"N":"253","A":2,"T":3}"#), "3");
        // 3^4 mod 77 = 4, and 4^4 mod 77 = 25.
        assert_eq!(solved(r#"{"N":77,"A":"3","T":4}"#), "25");
    }

    #[test]
    fn steps_of_a_long_puzzle_add_up() {
        // Squaring one at a time gives the same as the stepped solver.
        let mut expected = 5_u64;
        for _ in 0..2_500 {
            expected = expected * expected % 1_000_003;
        }
        let lock = TimeLock::parse(&puzzle("1", r#"{"N":1000003,"A":5,"T":2500}"#)).unwrap();
        let mut seen = Vec::new();
        let answer = lock.solve(|done, total| {
            seen.push((done, total));
            true
        });
        assert_eq!(answer, Ok(expected.to_string()));
        assert_eq!(seen, [(0, 2500), (1000, 2500), (2000, 2500)]);
    }

    #[test]
    fn it_stops_when_told() {
        let lock = TimeLock::parse(&puzzle("1", r#"{"N":253,"A":2,"T":5000}"#)).unwrap();
        let mut calls = 0;
        let answer = lock.solve(|_, _| {
            calls += 1;
            calls < 2
        });
        assert_eq!((answer, calls), (Err(PowError::Cancelled), 2));
    }

    #[test]
    fn absurd_and_unknown_puzzles_are_refused() {
        let huge = format!(r#"{{"N":"{}","A":2,"T":1}}"#, "9".repeat(621));
        let wide = format!(r#"{{"N":"{}","A":2,"T":1}}"#, "9".repeat(618));
        let long = format!(r#"{{"N":253,"A":2,"T":1,"x":"{}"}}"#, "a".repeat(9000));
        let cases = [
            ("2", r#"{"N":253,"A":2,"T":3}"#, PowError::UnknownType),
            ("1", "not json", PowError::Malformed),
            ("1", "{}", PowError::Malformed),
            ("1", r#"{"N":253,"A":-2,"T":3}"#, PowError::Malformed),
            ("1", r#"{"N":253,"A":2.5,"T":3}"#, PowError::Malformed),
            ("1", r#"{"N":"0x5","A":2,"T":3}"#, PowError::Malformed),
            ("1", r#"{"N":1,"A":2,"T":3}"#, PowError::Malformed),
            ("1", r#"{"N":254,"A":2,"T":3}"#, PowError::Malformed),
            ("1", r#"{"N":253,"A":2,"T":0}"#, PowError::Malformed),
            ("1", r#"{"N":253,"A":2,"T":2000001}"#, PowError::TooHard),
            ("1", r#"{"N":253,"A":2,"T":50000000}"#, PowError::TooHard),
            ("1", huge.as_str(), PowError::TooHard),
            ("1", wide.as_str(), PowError::TooHard),
            ("1", long.as_str(), PowError::TooHard),
        ];
        for (kind, artifacts, expected) in cases {
            let got = TimeLock::parse(&puzzle(kind, artifacts)).err();
            let shown: String = artifacts.chars().take(60).collect();
            assert_eq!(got, Some(expected), "{kind} {shown}");
        }
    }
}
