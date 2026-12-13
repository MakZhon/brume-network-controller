fn main() {
    #[cfg(feature = "dashboard")]
    println!("cargo:rerun-if-changed=../web/dist");
}
