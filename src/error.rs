use std::error::Error;
use std::fmt;

#[derive(Debug)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "turno cancelado")
    }
}

impl Error for Cancelled {}
