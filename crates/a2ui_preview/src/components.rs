//! Component registrations. Each component module adds its `register` call here.

pub mod layout;

use crate::catalog::Catalog;

pub fn register_all(catalog: &mut Catalog) {
    layout::register(catalog);
}
