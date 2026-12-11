// Author: ahura
use uuid::Uuid;

/// Generates time-ordered UUIDv7 identifiers to prevent B-tree index fragmentation.
#[must_use]
pub fn new_id() -> Uuid {
    Uuid::now_v7()
}
