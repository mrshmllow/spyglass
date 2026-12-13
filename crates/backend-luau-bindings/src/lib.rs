use std::path::Path;

use miette::IntoDiagnostic;
use mlua_extras::{
    TypedUserData,
    typed::generator::{Definition, Definitions, LuauDefinitionFileGenerator},
    typeduserdata_impl,
};

#[derive(Clone, TypedUserData)]
pub struct Waywall;

#[typeduserdata_impl]
impl Waywall {
    /// Returns the current size of the Minecraft window (in pixels).
    ///
    /// If no resolution has been set with waywall.set_resolution(), the returned width and height values will equal zero.
    #[lua(infallible)]
    pub fn active_res() -> (u32, u32) {
        todo!()
    }

    /// This function returns the number of milliseconds which have elapsed since an arbitrary epoch.
    ///
    /// The time is gathered using CLOCK_MONOTONIC.
    #[lua(infallible)]
    pub fn current_time() -> u32 {
        todo!()
    }

    /// This function asynchronously executes the given command as a subprocess.
    ///
    /// Arguments are split by spaces and no further processing is performed;
    /// quoting arguments or performing shell substitutions will require you to run a shell script.
    ///
    /// If the spawned subprocess does not exit before spyglass, it will be killed with SIGTERM when spyglass closes.
    #[lua(infallible)]
    pub fn exec() {
        todo!()
    }
}

pub fn emit_luau_definitions(out_dir: &Path) -> miette::Result<()> {
    let definitions = Definitions::start()
        .define(
            "waywall",
            Definition::start().register::<Waywall>("Waywall"),
        )
        .finish();

    std::fs::create_dir_all(out_dir).into_diagnostic()?;
    std::fs::create_dir_all(out_dir.join("types")).into_diagnostic()?;

    let generator = LuauDefinitionFileGenerator::new(definitions);

    for (name, writer) in generator.iter() {
        writer
            .write_file(out_dir.join("types").join(name))
            .map_err(|err| miette::miette!("failed to write: {err:?}"))?;
    }

    Ok(())
}
