//! What a search inside files sees: `cargo run --example file_text -- a.pdf`

use core_engine::filters::Kind;
use core_engine::folder::contents::preview;

fn main() {
    for path in std::env::args().skip(1) {
        let name = path.rsplit(['\\', '/']).next().unwrap_or_default().to_owned();
        let started = std::time::Instant::now();
        let text = preview(&path, Kind::of_file(&name), 1 << 24, &|| false);
        println!("== {name}: {} bytes in {:?}", text.as_ref().map_or(0, String::len), started.elapsed());
        println!("{}", text.unwrap_or_default());
    }
}
