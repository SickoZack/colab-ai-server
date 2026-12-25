//! fence_try <folder> <command>: runs a command as the agent does in Auto mode, inside the fence.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (ws, cmd) = (std::path::PathBuf::from(&a[1]), &a[2]);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let t = std::time::Instant::now();
        let j = colab_ai_server_lib::shell::start(&ws, cmd, "prova", &colab_ai_server_lib::fence::Reach::inside()).await.unwrap();
        j.wait(std::time::Duration::from_secs(100)).await;
        println!("[{} ms] {}", t.elapsed().as_millis(), j.report());
        j.stop().await;
    });
}
