//! The light in Livae's evening panels: the sun or the moon of this hour, through a window and a tree, on the panel's
//! head. `sky` works out where the light stands, `gpu` draws it, `motion` moves it, and `lamp` keeps all of that on a
//! thread of its own, so an app only ever picks up a finished picture (`Window`).

mod gpu;
mod lamp;
mod motion;
mod sky;
mod tree;

pub use gpu::{Broken, Gpu};
pub use lamp::{Frame, Window};
pub use sky::{Grade, Moment, Pane, Sizes};

/// Leaves and pieces of wood of the approved tree.
#[cfg(test)]
const APPROVED_TREE: (usize, usize) = (22_149, 12_208);
