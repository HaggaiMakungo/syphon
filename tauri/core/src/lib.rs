//! Syphon's download coordinator, ported from `Syphon.Engine`.

mod model;
mod store;

pub use model::{QueueSchedule, State, Task, TransferOptions};
pub use store::{Store, StoreError};
pub use syphon_engine::{Block, Segment};
