//! Shared model and pure logic. No OS or GPU code lives here.
pub mod events;
pub mod project;
pub mod scene;
pub mod autozoom;
pub mod captions;
pub use events::*;
pub use project::*;
pub use scene::*;
