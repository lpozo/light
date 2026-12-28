use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    Drop { ids: Vec<u64> },
    Summarize { ids: Vec<u64>, text: String },
}

impl Op {
    pub fn ids(&self) -> &[u64] {
        match self {
            Op::Drop { ids } | Op::Summarize { ids, .. } => ids,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum Event {
    Add { messages: Vec<Value> },
    Remove { from: u64 },
    Op { op: Op },
    Replace { text: String },
    Clear,
    Budget { spend: f64, elapsed_secs: u64 },
}
