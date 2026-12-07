//! Host-side bindings generated from `wit/family-assistant.wit`.

wasmtime::component::bindgen!({
    path: "../../wit",
    world: "plugin",
    imports: { default: async },
    exports: { default: async },
});

pub(crate) use family::assistant::types::{
    Ctx as WitCtx, DataClass as WitDataClass, Error as WitError, Event as WitEvent,
};
