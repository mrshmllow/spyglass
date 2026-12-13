use mlua_extras::{extras::LuaExtras, mlua::Lua};

use crate::bindings::{
    exports::spyglass::config::plugin::{Guest, GuestEngine},
    spyglass::config::{
        host::BindingId,
        types::{DiagnosticTree, Disposition, Initial, Keystate, Window},
    },
};

#[allow(clippy::collection_is_never_read, clippy::same_length_and_capacity)]
mod bindings {
    use crate::Component;

    wit_bindgen::generate!({
        world: "backend",
        path: "../../wit",
    });

    export!(Component);
}

struct EngineImpl {}

impl GuestEngine for EngineImpl {
    fn new() -> Result<Self, DiagnosticTree> {
        todo!()
    }

    fn init(&self) -> Result<Initial, DiagnosticTree> {
        let lua = Lua::new();
        lua.prepend_path("?.lua").unwrap();

        // lua.register_module("@waywall", Waywall).unwrap();

        todo!()
    }

    fn tick(&self) -> Result<Vec<Window>, DiagnosticTree> {
        todo!()
    }

    fn action_callback(&self, _id: BindingId, _s: Keystate) -> Result<Disposition, DiagnosticTree> {
        todo!()
    }
}

struct Component;

impl Guest for Component {
    type Engine = EngineImpl;
}
