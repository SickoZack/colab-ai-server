//! An order to the bot, as the phone gives it with the app closed: `bot_order <data folder> '{"do":"reply","text":"…"}'`.
//! For the tests with more devices (tests/app/bot_home.sh): with a data folder of its own, never the one of the app.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (Some(dir), Some(order)) = (a.get(1), a.get(2).and_then(|o| serde_json::from_str::<serde_json::Value>(o).ok())) else { return eprintln!("bot_order <data folder> <order>") };
    let dir = std::path::PathBuf::from(dir);
    assert!(dir.starts_with(std::env::temp_dir()), "only with the data of a test");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    println!("{}", rt.block_on(colab_ai_server_lib::bot::phone::order(&dir, &order)));
    std::process::exit(0);
}
