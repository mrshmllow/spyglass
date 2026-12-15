use std::{env, process::Command};

use license_fetcher::prelude::*;

fn main() {
    let config: Config = ConfigBuilder::from_build_env()
        .build()
        .expect("failed to build configuration");

    let packages: PackageList =
        package_list_with_licenses(&config).expect("failed to fetch metadata and licenses");

    packages
        .write_package_list_to_out_dir()
        .expect("failed to write package list");

    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=Cargo.lock");
    println!("cargo::rerun-if-changed=Cargo.toml");

    let git = env::var("GIT_HASH")
        .ok()
        .or_else(|| run("git", &["describe", "--always", "--dirty"]));

    println!(
        "cargo:rustc-env=BUILD_GIT={}",
        git.as_deref().unwrap_or("unknown")
    );

    for var in ["TARGET", "PROFILE", "OPT_LEVEL"] {
        println!("cargo:rustc-env=BUILD_{var}={}", env::var(var).unwrap());
    }

    let rustc = run(&env::var("RUSTC").unwrap(), &["--version"]);
    println!(
        "cargo:rustc-env=BUILD_RUSTC={}",
        rustc.as_deref().unwrap_or("unknown")
    );
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
