fn main() {
    println!(
        "purah-pad {} (cache schema v{}, default port {})",
        env!("CARGO_PKG_VERSION"),
        purah_pad::CACHE_VERSION,
        purah_pad::DEFAULT_PORT
    );
}
