//! Syphon's download coordinator, ported from `Syphon.Engine`.

mod coordinator;
mod model;
mod policy;
mod recovery;
mod store;

pub use coordinator::{Clock, Coordinator};
pub use model::{QueueSchedule, State, Task, TransferOptions};
pub use store::{Store, StoreError};
pub use policy::{classify, ensure_space, mark_of_the_web, required_space, retry_delay};
pub use recovery::{assemble, delete_partials, publish, recover, recover_until};
pub use syphon_engine::{Block, Segment};
