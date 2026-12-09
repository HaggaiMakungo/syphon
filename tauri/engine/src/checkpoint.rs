//! Resume data shared with the C# engine: the JSON names and offsets are part of the database format.

use serde::{Deserialize, Serialize};

/// A hashed run of bytes. `offset` is relative to the file that holds it (the part or segment file).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Block {
    pub offset: u64,
    pub length: u32,
    pub sha256: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Segment {
    pub index: u32,
    pub start: u64,
    pub length: u64,
    pub committed: u64,
    pub blocks: Vec<Block>,
}
