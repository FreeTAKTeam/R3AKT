//! Live video shared by the R3AKT apps.
//!
//! LXMF carries only the news that a video exists; the video itself goes
//! through a `MediaMTX` server over IP.
//!
//! - [`encode_video_announcement`] and [`decode_video_announcement`] own the
//!   R3V/1 message, for every app that sends or receives it.
//! - [`StreamTracker`] turns what the video server reports into announcements.
//! - `mediamtx`, behind the feature of the same name, controls the server.
//!   Only the hub needs it.
//!
//! The crate knows no app, database or Reticulum library. The caller stores
//! the state, picks the recipients and sends the bytes.
mod announcement;
#[cfg(feature = "mediamtx")]
pub mod mediamtx;
mod stream_tracker;

pub use announcement::{
    AnnouncementError, FIELD_EVENT, VIDEO_END_MAX_BYTES, VIDEO_NAME_MAX_BYTES,
    VIDEO_START_MAX_BYTES, VideoAnnouncement, VideoEnd, VideoStart, decode_video_announcement,
    encode_video_announcement,
};
pub use stream_tracker::{
    LiveStream, MediaState, RevisionExhausted, StreamDetails, StreamTracker,
    VIDEO_END_DEBOUNCE_SECONDS, VIDEO_VALID_FOR_MINUTES,
};
