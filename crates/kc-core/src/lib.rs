//! Shared model and pure logic. No OS or GPU code lives here.
pub mod events;
pub mod project;
pub mod scene;
pub mod autozoom;
pub mod captions;
mod edit;
mod motion;
pub use edit::*;
pub use events::*;
pub use project::*;
pub use scene::*;
