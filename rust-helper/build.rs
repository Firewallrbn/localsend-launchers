fn main() {
    println!("cargo:rerun-if-changed=src/pasteboard.m");
    let mut cc = cc::Build::new();
    if cfg!(feature = "test-pasteboard") {
        cc.define("TEST_PASTEBOARD", None);
    }
    cc.file("src/pasteboard.m")
        .flag("-fobjc-arc")
        .compile("pasteboard");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=Foundation");
}
