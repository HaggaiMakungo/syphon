//! Syphon's download coordinator, ported from `Syphon.Engine`.

mod browser;
mod categories;
mod coordinator;
pub mod media;
mod model;
mod music;
mod names;
#[cfg(windows)]
mod pipe;
mod policy;
mod preview;
mod recovery;
#[cfg(windows)]
mod security;
mod store;
mod verify;

pub use browser::{BoxFuture, Choice, Fresh, Desktop, DuplicateOffer, Offer, Receiver, Resolution};
pub use categories::{category, sorts_by_type, ensure_category_folders, CATEGORIES};
pub use preview::{read_preview, Preview};
pub use coordinator::{LINK_CANNOT_RESUME, LINK_DIFFERENT, LINK_NOT_SAME, unique_subfolder, AcceptError, Acceptance, BrowserDownload, Clock, Coordinator, Duplicate, Review, ReviewItem};
pub use model::{Clip, QueueSchedule, State, Task, TransferOptions};
pub use music::*;
pub use store::{Store, StoreError};
pub use verify::{verify_file, Verification};
pub use names::{clip_filename, disposition_filename, free_destination, media_filename, safe_filename, suggested_filename, url_filename};
#[cfg(windows)]
pub use pipe::{default_pipe_name, serve, serve_within, PipeServer};
pub use policy::{classify, ensure_space, mark_of_the_web, required_space, retry_delay};
pub use recovery::{assemble, delete_partials, publish, recover, recover_until};
pub use syphon_engine::{Block, Cookie, RequestContext, Segment, MAXIMUM_RATE, RATE_LIMIT_MESSAGE};
pub use syphon_host::BrowserRequest;
