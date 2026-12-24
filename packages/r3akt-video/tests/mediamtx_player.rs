//! Plays through a stand-in for the `MediaMTX` WebRTC server.
#![cfg(feature = "mediamtx")]
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};

use r3akt_video::mediamtx::{MediaMtxPlayer, PlayError};

const STREAM: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 1];
const SESSION: &str = "0b9e8f3c-6c1a-4a57-9d0e-2f6f3f0c9a11";

/// Gives one answer, and passes on the request that it answered.
fn server(status: u16, headers: &str, body: &str) -> (MediaMtxPlayer, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    let answer = format!(
        "HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (sender, requests) = channel();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("connection");
        let mut reader = BufReader::new(stream);
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            reader.read_line(&mut request).expect("head");
        }
        let length = request
            .to_ascii_lowercase()
            .split_once("content-length: ")
            .and_then(|(_, rest)| rest.lines().next()?.parse().ok())
            .unwrap_or(0);
        let mut body = vec![0; length];
        reader.read_exact(&mut body).expect("body");
        request.push_str(&String::from_utf8(body).expect("text"));
        reader
            .get_mut()
            .write_all(answer.as_bytes())
            .expect("answer");
        sender.send(request).expect("request");
    });
    let player = MediaMtxPlayer::new(&address, "hub-key").expect("player");
    (player, requests)
}

#[test]
fn an_offer_gets_an_answer_and_a_session() {
    let headers = format!(
        "Content-Type: application/sdp\r\nLocation: /r3v-0000000000000001/whep/{SESSION}\r\n"
    );
    let (player, requests) = server(201, &headers, "v=0 answer");
    let playback = player.play(STREAM, "v=0 offer").expect("playback");
    assert_eq!(playback.answer, "v=0 answer");
    assert_eq!(playback.session, SESSION);

    let request = requests.recv().expect("request");
    assert!(request.starts_with("POST /r3v-0000000000000001/whep HTTP/1.1\r\n"));
    assert!(request.ends_with("\r\n\r\nv=0 offer"));
    let head = request.to_ascii_lowercase();
    assert!(head.contains("content-type: application/sdp\r\n"));
    // "rch:hub-key" in Base64.
    assert!(request.contains("Basic cmNoOmh1Yi1rZXk="));
}

#[test]
fn each_refusal_says_what_is_wrong() {
    let error = |status, body| {
        let (player, _requests) = server(status, "", body);
        player.play(STREAM, "v=0 offer").expect_err("refused")
    };
    assert!(matches!(
        error(404, r#"{"status":"error","error":"no stream"}"#),
        PlayError::NotLive
    ));
    let PlayError::Unplayable(reason) = error(400, r#"{"status":"error","error":"codec"}"#) else {
        panic!("not about the stream")
    };
    assert_eq!(reason, "codec");
    assert!(matches!(error(401, "{}"), PlayError::Server(_)));
    assert!(
        matches!(error(201, "v=0 answer"), PlayError::Server(_)),
        "without a session the playback can't be ended"
    );
}

#[test]
fn a_playback_ends_once() {
    for status in [200, 404] {
        let (player, requests) = server(status, "", "{}");
        player.stop(STREAM, SESSION).expect("ended");
        let request = requests.recv().expect("request");
        let expected = format!("DELETE /r3v-0000000000000001/whep/{SESSION} HTTP/1.1\r\n");
        assert!(request.starts_with(&expected));
    }
    let (player, _requests) = server(500, "", "{}");
    let error = player.stop(STREAM, SESSION).expect_err("failed");
    assert!(!error.to_string().contains(SESSION));
    assert!(player.stop(STREAM, "../../v3/config").is_err());
}

#[test]
fn any_answer_but_a_proxys_shows_a_server() {
    for (status, works) in [(200, true), (404, true), (401, true), (502, false)] {
        let (player, _requests) = server(status, "", "");
        assert_eq!(player.check().is_ok(), works, "{status}");
    }
    // Nothing listens on port 1.
    let player = MediaMtxPlayer::new("http://127.0.0.1:1", "hub-key").expect("player");
    assert!(player.check().is_err());
}
