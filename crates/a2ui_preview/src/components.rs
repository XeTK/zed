//! Component registrations. Each component module adds its `register` call here.

pub mod inline;
pub mod layout;
pub mod media;
pub mod text;

use crate::catalog::Catalog;

pub fn register_all(catalog: &mut Catalog) {
    layout::register(catalog);
    text::register(catalog);
    inline::register(catalog);
    media::register(catalog);
}
