use std::fs;

// The version in VERSION, for --version, and the version of the typst crate in Cargo.lock, for
// --typst-version
fn main() {
    println!("cargo:rerun-if-changed=VERSION");
    let own = fs::read_to_string("VERSION").expect("VERSION");
    println!("cargo:rustc-env=TYPST_LOCATE_VERSION={}", own.trim());

    println!("cargo:rerun-if-changed=Cargo.lock");
    let lock = fs::read_to_string("Cargo.lock").expect("Cargo.lock");
    let version = lock
        .split("[[package]]")
        .find_map(|package| {
            let mut lines = package.lines().map(str::trim);
            lines.find(|line| *line == "name = \"typst\"")?;
            lines
                .next()?
                .strip_prefix("version = \"")?
                .strip_suffix('"')
        })
        .expect("typst in Cargo.lock");
    println!("cargo:rustc-env=TYPST_VERSION={version}");
}
