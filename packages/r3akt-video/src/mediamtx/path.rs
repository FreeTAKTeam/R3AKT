//! The `MediaMTX` path of a registered stream. The hub owns every path that
//! has this form and never touches another one.
use super::USER;

const PREFIX: &str = "r3v-";

#[must_use]
pub fn stream_path(stream_id: [u8; 8]) -> String {
    format!("{PREFIX}{:016x}", u64::from_be_bytes(stream_id))
}

/// The stream of a path in exactly the form that [`stream_path`] writes.
#[must_use]
pub fn stream_id_from_path(path: &str) -> Option<[u8; 8]> {
    let digits = path.strip_prefix(PREFIX)?;
    let plain = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    if digits.len() != 16 || !digits.bytes().all(plain) {
        return None;
    }
    Some(u64::from_str_radix(digits, 16).ok()?.to_be_bytes())
}

/// The whole RTMP address for a publisher, key included. `base` comes from
/// [`super::publish_address`].
#[must_use]
pub fn publish_url(base: &str, stream_id: [u8; 8], key: &str) -> String {
    format!("{base}/{}?user={USER}&pass={key}", stream_path(stream_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_and_its_stream_id_convert_both_ways() {
        let id = [0, 1, 0x2a, 0xff, 0, 0, 0, 9];
        assert_eq!(stream_path(id), "r3v-00012aff00000009");
        assert_eq!(stream_id_from_path("r3v-00012aff00000009"), Some(id));
        assert_eq!(
            publish_url("rtmp://host", id, "key"),
            "rtmp://host/r3v-00012aff00000009?user=rch&pass=key"
        );
    }

    #[test]
    fn other_paths_belong_to_someone_else() {
        for path in [
            "",
            "r3v-",
            "uas/a1",
            "r3v-00012aff0000000",
            "r3v-00012aff000000090",
            "r3v-00012AFF00000009",
            "r3v-+0012aff00000009",
            "x-r3v-00012aff00000009",
        ] {
            assert_eq!(stream_id_from_path(path), None, "{path}");
        }
    }
}
