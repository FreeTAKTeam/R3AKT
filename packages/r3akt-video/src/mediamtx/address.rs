//! Checks the configured addresses. `MediaMTX` can share the hub's machine or
//! run on another one; only another machine needs HTTPS.
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AddressError {
    #[error("{0} must hold only a scheme, a host, an optional port and an optional path")]
    Address(&'static str),
    #[error("{0} must use https, because the media server is on another machine")]
    NeedsHttps(&'static str),
}

/// The base address of the `MediaMTX` control API, without a trailing slash.
///
/// # Errors
/// Rejects an address with credentials, a query or a fragment, and plain http
/// to anything but this machine.
pub fn control_address(address: &str) -> Result<String, AddressError> {
    server_address("the video API address", address)
}

/// The base address of the `MediaMTX` WebRTC server, without a trailing slash.
///
/// # Errors
/// The same as [`control_address`].
pub fn playback_address(address: &str) -> Result<String, AddressError> {
    server_address("the video WebRTC address", address)
}

/// An address that the hub sends its key to.
fn server_address(what: &'static str, address: &str) -> Result<String, AddressError> {
    let parts = parse(what, address)?;
    match parts.scheme {
        "https" => {}
        "http" if parts.this_machine => {}
        "http" => return Err(AddressError::NeedsHttps(what)),
        _ => return Err(AddressError::Address(what)),
    }
    Ok(address.trim_end_matches('/').to_owned())
}

/// The base address that publishers send to, without a trailing slash.
///
/// # Errors
/// Rejects anything but a plain RTMP or RTMPS address.
pub fn publish_address(address: &str) -> Result<String, AddressError> {
    let what = "the video publish address";
    let parts = parse(what, address)?;
    if !matches!(parts.scheme, "rtmp" | "rtmps") {
        return Err(AddressError::Address(what));
    }
    Ok(address.trim_end_matches('/').to_owned())
}

struct Parts<'a> {
    scheme: &'a str,
    this_machine: bool,
}

fn parse<'a>(what: &'static str, address: &'a str) -> Result<Parts<'a>, AddressError> {
    let invalid = || AddressError::Address(what);
    let (scheme, rest) = address.split_once("://").ok_or_else(invalid)?;
    let forbidden = |c: char| c.is_whitespace() || c.is_control() || "@?#\\".contains(c);
    if rest.contains(forbidden) {
        return Err(invalid());
    }
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, tail) = v6.split_once(']').ok_or_else(invalid)?;
            host.parse::<std::net::Ipv6Addr>().map_err(|_| invalid())?;
            (host, tail)
        }
        None => authority.split_at(authority.find(':').unwrap_or(authority.len())),
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| p.parse::<u16>().is_ok_and(|p| p != 0));
    if host.is_empty() || !port_ok {
        return Err(invalid());
    }
    let this_machine = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    Ok(Parts {
        scheme,
        this_machine,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_control_api_may_use_http_on_this_machine_only() {
        for host in ["127.0.0.1", "localhost", "[::1]"] {
            let address = format!("http://{host}:9997");
            assert_eq!(control_address(&format!("{address}/")), Ok(address));
        }
        for remote in [
            "http://10.0.0.5:9997",
            "http://localhost.example.org",
            "http://[2001:db8::1]",
        ] {
            assert!(
                matches!(control_address(remote), Err(AddressError::NeedsHttps(_))),
                "{remote}"
            );
        }
        assert_eq!(
            control_address("https://video.example.org/api/"),
            Ok("https://video.example.org/api".to_owned())
        );
    }

    #[test]
    fn publishers_get_an_rtmp_address() {
        assert_eq!(
            publish_address("rtmp://video.example.org:1935/"),
            Ok("rtmp://video.example.org:1935".to_owned())
        );
        assert!(publish_address("rtmps://video.example.org").is_ok());
        assert!(publish_address("https://video.example.org").is_err());
    }

    #[test]
    fn rejects_addresses_that_hide_something() {
        for bad in [
            "127.0.0.1:9997",
            "ftp://127.0.0.1",
            "https://",
            "https://:9997",
            "https://host:0",
            "https://host:port",
            "https://user:pass@host",
            "https://host/?token=1",
            "https://host/#x",
            "https://[::1",
            "https://[nope]",
            "http://127.0.0.1\\@evil.example",
        ] {
            assert!(control_address(bad).is_err(), "{bad}");
        }
    }
}
