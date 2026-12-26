use std::fmt;

#[derive(Clone, Copy, Debug, Default)]
pub struct Budget {
    pub elapsed_secs: u64,
    pub spend: f64,
    pub used_tokens: usize,
    pub limit_tokens: usize,
}

impl Budget {
    pub fn percent(&self) -> f64 {
        self.used_tokens as f64 * 100.0 / self.limit_tokens.max(1) as f64
    }
}

impl fmt::Display for Budget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "elapsed {}s · spend ${:.4} · context {}/{} tokens ({:.1}%)",
            self.elapsed_secs,
            self.spend,
            self.used_tokens,
            self.limit_tokens,
            self.percent()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_all_fields() {
        let budget = Budget {
            elapsed_secs: 3,
            spend: 0.0123,
            used_tokens: 250,
            limit_tokens: 1000,
        };
        assert_eq!(
            budget.to_string(),
            "elapsed 3s · spend $0.0123 · context 250/1000 tokens (25.0%)"
        );
    }
}
