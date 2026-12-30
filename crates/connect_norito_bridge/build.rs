//! Fixed mobile shared-library policy.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        let source = "src/kagemusha_wallet_ffi/apple_debit_key.m";
        println!("cargo:rerun-if-changed={source}");
        let mut apple = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_SPARTAN_DEVICE_FIXTURE").is_some() {
            apple.define("IROHA_SPARTAN_DEVICE_FIXTURE", None);
        }
        apple
            .file(source)
            .flag("-fobjc-arc")
            .compile("kagemusha_apple_debit_key");
        for framework in ["Security", "Foundation", "LocalAuthentication"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    if matches!(
        std::env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("android")
    ) {
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
    }
}
