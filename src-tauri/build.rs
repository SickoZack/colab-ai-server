fn main() {
    // the version people see ("beta 1.0.0") is `release` in package.json; the number of Cargo is for the systems (bump-version.py)
    println!("cargo:rerun-if-changed=../package.json");
    let package = std::fs::read_to_string("../package.json").expect("package.json");
    let release = package.split("\"release\":").nth(1).and_then(|t| t.split('"').nth(1)).expect("`release` in package.json");
    println!("cargo:rustc-env=DAEMON_RELEASE={release}");
    tauri_build::build()
}
