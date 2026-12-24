//! Turns what the media server reports into R3V/1 announcements.
use thiserror::Error;

use crate::{VideoAnnouncement, VideoEnd, VideoStart};

/// How long a stream must be gone before its end is announced.
pub const VIDEO_END_DEBOUNCE_SECONDS: u64 = 10;
/// After this time a client shows the stream as unconfirmed. Nothing is sent on
/// a timer, to spare radio links; a client asks for the list instead.
pub const VIDEO_VALID_FOR_MINUTES: u16 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the stream has used every revision; register it again")]
pub struct RevisionExhausted;

/// One look at a stream on the media server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaState {
    Readable,
    Absent,
    /// The media server did not answer. That says nothing about the stream, so
    /// nothing is announced, and clients show it as unconfirmed once it expires.
    Unknown,
}

/// What a start says about the stream besides its times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDetails {
    pub stream_id: [u8; 8],
    pub name: Option<String>,
    pub object_id: Option<[u8; 16]>,
}

/// The state to store per stream. Store it before sending the announcement, so
/// that a restart never reuses a revision.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamTracker {
    pub revision: u32,
    pub live: Option<LiveStream>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveStream {
    pub started_at: u64,
    pub absent_since: Option<u64>,
}

impl StreamTracker {
    /// Takes one observation at `now`, in Unix seconds, and returns the
    /// announcement that it calls for.
    ///
    /// # Errors
    /// Fails, with the state unchanged, once the revision can't rise.
    pub fn observe(
        &mut self,
        details: &StreamDetails,
        state: MediaState,
        now: u64,
    ) -> Result<Option<VideoAnnouncement>, RevisionExhausted> {
        match (state, self.live) {
            (MediaState::Unknown, _) | (MediaState::Absent, None) => Ok(None),
            (MediaState::Readable, None) => self.start(details, now).map(Some),
            (MediaState::Readable, Some(live)) => {
                self.live = Some(LiveStream {
                    absent_since: None,
                    ..live
                });
                Ok(None)
            }
            (MediaState::Absent, Some(live)) => {
                let since = live.absent_since.unwrap_or(now);
                if now.saturating_sub(since) < VIDEO_END_DEBOUNCE_SECONDS {
                    self.live = Some(LiveStream {
                        absent_since: Some(since),
                        ..live
                    });
                    return Ok(None);
                }
                self.end(details.stream_id).map(Some)
            }
        }
    }

    /// Ends the stream now, for example because the operator removed it.
    ///
    /// # Errors
    /// Fails, with the state unchanged, once the revision can't rise.
    pub fn end(&mut self, stream_id: [u8; 8]) -> Result<VideoAnnouncement, RevisionExhausted> {
        let revision = self.next_revision()?;
        *self = Self {
            revision,
            live: None,
        };
        Ok(VideoAnnouncement::End(VideoEnd {
            stream_id,
            revision,
        }))
    }

    fn start(
        &mut self,
        details: &StreamDetails,
        started_at: u64,
    ) -> Result<VideoAnnouncement, RevisionExhausted> {
        let revision = self.next_revision()?;
        *self = Self {
            revision,
            live: Some(LiveStream {
                started_at,
                absent_since: None,
            }),
        };
        Ok(VideoAnnouncement::Start(VideoStart {
            stream_id: details.stream_id,
            revision,
            started_at,
            valid_for_minutes: VIDEO_VALID_FOR_MINUTES,
            name: details.name.clone(),
            object_id: details.object_id,
        }))
    }

    fn next_revision(self) -> Result<u32, RevisionExhausted> {
        self.revision.checked_add(1).ok_or(RevisionExhausted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_798_000_000;

    fn details() -> StreamDetails {
        StreamDetails {
            stream_id: [7; 8],
            name: Some("Drone 1".into()),
            object_id: None,
        }
    }

    fn see(tracker: &mut StreamTracker, state: MediaState, at: u64) -> Option<(&'static str, u32)> {
        match tracker.observe(&details(), state, at).expect("revision") {
            Some(VideoAnnouncement::Start(start)) => {
                assert_eq!(start.started_at, T);
                Some(("start", start.revision))
            }
            Some(VideoAnnouncement::End(end)) => Some(("end", end.revision)),
            None => None,
        }
    }

    #[test]
    fn announces_one_start_and_one_end() {
        let mut t = StreamTracker::default();
        assert_eq!(see(&mut t, MediaState::Absent, T - 5), None);
        assert_eq!(see(&mut t, MediaState::Readable, T), Some(("start", 1)));
        assert_eq!(see(&mut t, MediaState::Readable, T + 2), None);
        assert_eq!(see(&mut t, MediaState::Absent, T + 4), None);
        assert_eq!(see(&mut t, MediaState::Absent, T + 13), None);
        assert_eq!(see(&mut t, MediaState::Absent, T + 14), Some(("end", 2)));
        assert_eq!(see(&mut t, MediaState::Absent, T + 30), None);
    }

    #[test]
    fn a_short_dropout_is_not_an_end() {
        let mut t = StreamTracker::default();
        see(&mut t, MediaState::Readable, T);
        assert_eq!(see(&mut t, MediaState::Absent, T + 1), None);
        assert_eq!(see(&mut t, MediaState::Readable, T + 9), None);
        assert_eq!(see(&mut t, MediaState::Absent, T + 12), None);
        assert_eq!(see(&mut t, MediaState::Absent, T + 21), None);
        assert_eq!(see(&mut t, MediaState::Absent, T + 22), Some(("end", 2)));
    }

    #[test]
    fn a_long_stream_is_not_announced_again() {
        let mut t = StreamTracker::default();
        see(&mut t, MediaState::Readable, T);
        assert_eq!(see(&mut t, MediaState::Readable, T + 7_200), None);
        assert_eq!(t.revision, 1);
    }

    #[test]
    fn a_silent_media_server_announces_nothing() {
        let mut t = StreamTracker::default();
        see(&mut t, MediaState::Readable, T);
        let before = t;
        assert_eq!(see(&mut t, MediaState::Unknown, T + 5_000), None);
        assert_eq!(t, before);
    }

    #[test]
    fn a_restart_keeps_the_revision_and_finds_a_missed_end() {
        let mut t = StreamTracker::default();
        see(&mut t, MediaState::Readable, T);
        let mut restored = t;
        assert_eq!(see(&mut restored, MediaState::Absent, T + 600), None);
        assert_eq!(
            see(&mut restored, MediaState::Absent, T + 610),
            Some(("end", 2))
        );
    }

    #[test]
    fn the_last_revision_is_an_error_not_a_wrap() {
        let mut t = StreamTracker {
            revision: u32::MAX,
            live: None,
        };
        let before = t;
        assert_eq!(
            t.observe(&details(), MediaState::Readable, T),
            Err(RevisionExhausted)
        );
        assert_eq!(t, before);
    }

    #[test]
    fn every_announcement_fits_the_message_format() {
        let mut t = StreamTracker::default();
        for (state, at) in [
            (MediaState::Readable, T),
            (MediaState::Absent, T + 1),
            (MediaState::Absent, T + 11),
        ] {
            if let Some(a) = t.observe(&details(), state, at).expect("revision") {
                crate::encode_video_announcement(&a).expect("encodes");
            }
        }
        assert_eq!(t.revision, 2);
    }
}
