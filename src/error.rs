use std::error::Error;
use std::fmt;

#[derive(Debug)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "turn cancelled")
    }
}

impl Error for Cancelled {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_is_reported_as_a_cancelled_turn() {
        assert_eq!(Cancelled.to_string(), "turn cancelled");
    }
}
