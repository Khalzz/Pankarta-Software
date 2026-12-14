//! Hashing floats by their exact bits.

use std::hash::{Hash, Hasher};

/// Feeds `values`' exact bits to `hasher` - for telling whether a pose or a
/// direction changed at all. -0 as 0 (the same number, other bits).
pub(crate) fn hash_floats(values: &[f32], hasher: &mut impl Hasher) {
    for value in values {
        (value + 0.0).to_bits().hash(hasher);
    }
}
