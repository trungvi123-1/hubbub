//! Spaces: the strip at the left edge, the list of channels, and everything to look after them.

mod channels;
mod forms;
mod page;
mod strip;

pub use self::{
    channels::{ChannelList, ChannelMenu, put_under},
    forms::{ChannelDialog, CreateSpace, HeadingDialog},
    page::SpacePage,
    strip::Strip,
};
