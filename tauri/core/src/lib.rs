//! Syphon's download coordinator, ported from `Syphon.Engine`.

mod model;

pub use model::{QueueSchedule, State, Task, TransferOptions};
pub use syphon_engine::{Block, Segment};
