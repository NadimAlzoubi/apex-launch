//! How fast is one folder? `cargo run --release --example folder_speed -- D:\ report`

use std::time::{Duration, Instant};

use core_engine::folder::{FolderSearch, Order, Query, What, root};

fn main() {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().and_then(|f| root(&f)).expect("a folder");
    let (sender, replies) = crossbeam_channel::unbounded();
    let mut search = FolderSearch::new(move |reply| {
        let _ = sender.send(reply);
    });
    for (generation, text) in (1..).zip(arguments) {
        let (contents, text) = text.strip_prefix("in:").map_or((false, &*text), |t| (true, t));
        let query = Query {
            root: folder.clone(),
            text: text.into(),
            what: What::All,
            subfolders: true,
            contents,
            order: Order::Match,
            limit: 200,
        };
        let started = Instant::now();
        search.ask(generation, query, false);
        let mut first = None;
        while let Ok(reply) = replies.recv_timeout(Duration::from_secs(120)) {
            if !reply.hits.is_empty() {
                first.get_or_insert(started.elapsed());
            }
            if !reply.status.running {
                println!(
                    "{text:?} (inside: {contents}): first after {first:?}, all after {:?}",
                    started.elapsed()
                );
                println!("   {:?}", reply.status);
                reply.hits.iter().take(3).for_each(|h| println!("   {} | {}", h.path, h.detail));
                break;
            }
        }
    }
}
