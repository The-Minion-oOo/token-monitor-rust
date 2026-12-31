//! The yearly recap in the windows: the invitation to it, and what tells the story.

mod bar;
mod caption;
mod card;
mod data;
pub(super) mod engine;
mod flat;
mod invite;
mod marks;
mod page;
mod particles;
mod shaders;
mod stage;
mod story;
mod video;

pub(super) use data::{Desk, Frame, HERE};
pub(super) use invite::{Invite, season};
pub(super) use page::Page;
