use std::path::PathBuf;

fn main() {
    let mut value = std::env::args().skip(1);

    let output = PathBuf::from(value.next().expect("expects output directory argument"));

    backend_luau_bindings::emit_luau_definitions(&output).expect("failed to emit .d.luau");
}
