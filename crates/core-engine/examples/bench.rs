//! Scan folders and time queries:
//! `cargo run --release -p core-engine --example bench -- D:\`

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::Instant;

use core_engine::config::IndexConfig;
use core_engine::filters;
use core_engine::index::scan::Scope;

fn main() {
    let roots = std::env::args_os().skip(1).map(Into::into).collect();
    let scope = Scope::new(&IndexConfig { roots, ..IndexConfig::default() });
    let start = Instant::now();
    let index = scope.scan_all(&AtomicUsize::new(0), &AtomicBool::new(false));
    println!("scanned {} items in {:.1?} ({:?})", index.len(), start.elapsed(), scope.roots);
    for query in ["r", "report", "main rs", "pdf:invoice", "تقرير", "no such file here"] {
        let (filter, text) = filters::parse(query);
        let mut times: Vec<_> = (0..20)
            .map(|_| {
                let start = Instant::now();
                std::hint::black_box(index.search(&text, &filter, 40, &HashMap::new()));
                start.elapsed()
            })
            .collect();
        times.sort();
        println!("{query:>20}: median {:.2?}, slowest {:.2?}", times[10], times[19]);
    }
}
