//! Reusable UI widgets & theming.

// Unused utilities may trigger this lints undesirably.
#![allow(dead_code)]

pub mod interaction;
pub mod palette;
pub mod widget;

#[allow(unused_imports)]
pub mod prelude {
    pub use super::{interaction::InteractionPalette, palette as ui_palette, widget};
}

use bevy::prelude::*;

pub(super) fn plugin(app: &mut App) {
    app.add_plugins(interaction::plugin);
    app.init_resource::<UiFont>();
    app.add_systems(Update, apply_ui_font);
}

/// The bundled font for all text. Bevy's built-in font has no Hangul.
#[derive(Resource)]
pub struct UiFont(pub Handle<Font>);

impl FromWorld for UiFont {
    fn from_world(world: &mut World) -> Self {
        Self(
            world
                .resource::<AssetServer>()
                .load("fonts/Pretendard-Regular.otf"),
        )
    }
}

/// Gives the bundled font to every text still on the default font, wherever it was spawned.
fn apply_ui_font(ui_font: Res<UiFont>, mut fonts: Query<&mut TextFont>) {
    for mut font in &mut fonts {
        if font.font == FontSource::default() {
            font.font = ui_font.0.clone().into();
        }
    }
}
