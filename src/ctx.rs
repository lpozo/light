use crate::context::Op;
use crate::session::queued_ops;
use serde_json::Value;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage:
  ctx list                               groups in context (id, size, preview)
  ctx drop <id> [<id> ...]               remove groups from context
  ctx summarize <id> [<id> ...] -- TEXT  replace groups with a summary you write
  ctx budget                             elapsed time, spend and context usage
";

pub fn run(args: &[String]) -> i32 {
    let Some(dir) = env::var_os("LIGHT_SESSION_DIR").map(PathBuf::from) else {
        eprintln!("ctx: no active session");
        return 1;
    };
    let Some((command, rest)) = args.split_first() else {
        print!("{USAGE}");
        return 0;
    };
    match command.as_str() {
        "list" => list(&dir),
        "budget" => budget(&dir),
        "drop" => match parse_ids(rest) {
            Some(ids) => queue(&dir, &Op::Drop { ids }),
            None => usage_error(),
        },
        "summarize" => match rest.iter().position(|arg| arg == "--") {
            Some(split) => match parse_ids(&rest[..split]) {
                Some(ids) if split + 1 < rest.len() => queue(
                    &dir,
                    &Op::Summarize {
                        ids,
                        text: rest[split + 1..].join(" "),
                    },
                ),
                _ => usage_error(),
            },
            None => usage_error(),
        },
        "help" | "-h" | "--help" => {
            print!("{USAGE}");
            0
        }
        other => {
            eprintln!("ctx: unknown command {other}\n{USAGE}");
            2
        }
    }
}

fn read_state(dir: &Path) -> Option<Value> {
    fs::read_to_string(dir.join("state.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

fn budget(dir: &Path) -> i32 {
    let Some(state) = read_state(dir) else {
        eprintln!("ctx: no state available yet");
        return 1;
    };
    println!("{}", state["budget"].as_str().unwrap_or_default());
    0
}

fn list(dir: &Path) -> i32 {
    let Some(state) = read_state(dir) else {
        eprintln!("ctx: no state available yet");
        return 1;
    };
    let pending = queued_ops(dir);
    let removed: Vec<u64> = pending.iter().flat_map(|op| op.ids().to_vec()).collect();
    for group in state["groups"].as_array().into_iter().flatten() {
        if removed.contains(&group["id"].as_u64().unwrap_or_default()) {
            continue;
        }
        println!(
            "{}\t~{} tokens\t{}",
            group["id"],
            group["tokens"],
            group["preview"].as_str().unwrap_or_default()
        );
    }
    for op in &pending {
        match op {
            Op::Drop { ids } => println!("pending: drop {ids:?}"),
            Op::Summarize { ids, .. } => println!("pending: summarize {ids:?}"),
        }
    }
    0
}

fn queue(dir: &Path, op: &Op) -> i32 {
    let line = match serde_json::to_string(op) {
        Ok(line) => line,
        Err(err) => {
            eprintln!("ctx: {err}");
            return 1;
        }
    };
    let written = OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join("ops.jsonl"))
        .and_then(|mut file| writeln!(file, "{line}"));
    match written {
        Ok(()) => {
            println!("Queued. Applied before your next step.");
            0
        }
        Err(err) => {
            eprintln!("ctx: {err}");
            1
        }
    }
}

fn parse_ids(args: &[String]) -> Option<Vec<u64>> {
    let ids = args
        .iter()
        .map(|arg| arg.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    (!ids.is_empty()).then_some(ids)
}

fn usage_error() -> i32 {
    eprintln!("{USAGE}");
    2
}
