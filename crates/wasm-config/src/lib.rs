#[must_use]
pub fn wasm_config() -> wasmtime::Config {
    let mut c = wasmtime::Config::new();

    c.wasm_component_model(true);

    #[cfg(target_arch = "aarch64")]
    c.target("aarch64-unknown-linux-gnu").unwrap();

    #[cfg(target_arch = "x86_64")]
    c.target("x86_64-unknown-linux-gnu").unwrap();

    c
}
