#[test]
fn the_core_has_the_version_of_the_app() {
    assert_eq!(burrow_core::VERSION, env!("CARGO_PKG_VERSION"));
}
