//! Puts the icon into the program for Windows.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icon.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows")
        && let Err(error) = winresource::WindowsResource::new().set_icon("../../assets/icon.ico").compile()
    {
        // The program works without.
        println!("cargo:warning=no icon in the program: {error}");
    }
}
