//! The black hole core loop: hold the mouse to pull enemies into each other
//! and keep them off the core.

pub mod sim;
mod view;

use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.add_plugins((sim::plugin, view::plugin));
}
