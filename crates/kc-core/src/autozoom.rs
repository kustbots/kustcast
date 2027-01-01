//! Chooses zooms from clicks, typing and markers.
use crate::{events::*, project::*};
/// Returned zooms are sorted, non-overlapping, inside [0, duration], `auto: true`, `id: 0`.
pub fn suggest(_ev: &InputEvents, _s: &ZoomSettings, _duration: f64) -> Vec<Zoom> { vec![] }
