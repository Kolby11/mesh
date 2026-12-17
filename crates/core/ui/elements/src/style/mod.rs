mod parse;
mod resolve;
mod scaling;
mod types;

pub use mesh_core_component::style::{StepPosition, TransitionEasing};
pub use parse::{
    parse_animation_shorthand, parse_backdrop_filter, parse_background_image, parse_box_shadows,
    parse_box_shadows_with_current_color, parse_mask_image, parse_transform,
};
pub use resolve::*;
pub use types::*;

#[cfg(test)]
mod tests;
