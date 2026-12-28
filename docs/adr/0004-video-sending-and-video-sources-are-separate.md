# ADR-0004: Sending Video and Reading a Device Are Separate

- Date: 2026-12-28
- Status: Accepted. Not implemented yet, except where marked under "Today"

## Context

REM's Phone Camera plugin sends live video to the team. Two more plugins are planned: BinoX video and night vision.
Both devices offer H.264 over RTSP on their own Wi-Fi, without internet:

- The BinoX 4K accepts RTP over UDP only.
- The NV30 accepts TCP and UDP, and also has AAC sound.

Two jobs are involved: sending a video to the team, and getting a picture from a device. Every plugin needs the
first, and it is the same each time. The second differs for each device. A device may accept only one viewer, so one
connection has to serve both the screen on the phone and the team.

Today:

- `r3akt-video` in this repository has the R3V/1 announcement, the stream tracker and MediaMTX control. It does not send video.
- The sender is Java, in REM's plugin SDK (`VideoBroadcast`, `VideoSender`, `RtmpConnection`). It takes encoded H.264 and knows no camera.
- Nothing receives RTSP.

## Decision

| Part | Home | Owns |
|---|---|---|
| Frame format | `r3akt-video`, here | One type for an encoded H.264 picture, and for AAC sound |
| Sending | `r3akt-video-publisher`, a new crate here | RTMP and RTMPS, leaving out late pictures, reconnecting |
| Receiving RTSP | `r3akt-video-rtsp`, a new crate here | RTSP over TCP and UDP, damaged pictures, reconnecting |
| Android layer | REM's plugin SDK | The bridge to Rust, the device's Wi-Fi, decoding and showing the picture, the service |
| Device | One REM plugin for each kind | Address, control commands, telemetry |
| Permission and address | REM and RCH, as today | Who may send, to which team, and where |

Rules:

- The two new crates do not depend on each other. They share only the frame format. Sending can fail while the picture on the phone goes on.
- Neither crate chooses a network. The caller supplies the sockets, so device traffic uses the device's Wi-Fi and sending uses the internet.
- Neither crate holds Android code or `unsafe` code. The bridge is in REM.
- The picture stays in the plugin. REM handles the request and the address only.
- Video is sent as the device encoded it. It is not encoded again.
- The way to the team stays the same: the hub gives each device its own address, and MediaMTX distributes the video. R3V/1 still carries no address.

Plugins:

- **Phone Camera** is released first, with the Java sender.
- **BinoX video** is a plugin of its own, separate from the ATN Rangefinder plugin. The first version has no overlay, because the BinoX does not send one in its video.
- **Night vision** is one plugin. NV30 comes first. NV10 stays experimental until a stream has been seen from the device.

Order: `r3akt-video-publisher` comes before the second video plugin, and `r3akt-video-rtsp` with it. Until then the
Java sender gets fixes but no new features. `VideoBroadcast` keeps its Java interface when the crate replaces what is behind it.

## Not chosen

- **Leave the sender in Java.** It works, but only Android plugins can use it.
- **One crate for both jobs.** Phone Camera would carry an RTSP client that it never uses.
- **A shared camera adapter and capability model.** The plugin is the adapter. This pays off only when one screen has to drive every device.

## Consequences

- A new device needs only its own part. A program other than REM can send with the same crate.
- Every video plugin will carry a native library, and the publisher needs a TLS library.
- `video.publish` between REM and a plugin does not change. It already accepts `camera`, `binox` and `nightVision`.
- Phones still cannot send to each other without a hub.

## To check before building

- An RTSP library that accepts the caller's TCP and UDP sockets and gives out the encoded frames, shown on a phone. The receiver's design depends on it; the publisher's does not.
- Receiving on the device's Wi-Fi while sending over mobile data.
- Whether the BinoX sends B-frames, which the sender does not support, and how often either device sends a keyframe.

## References

- [Live video in REM](https://github.com/FreeTAKTeam/reticulum_mobile_emergency_management/blob/main/docs/architecture/live-video.md)
- [Video architecture issue in RCH](https://github.com/FreeTAKTeam/Reticulum-Community-Hub/issues/341), which this record narrows
- [R3V/1](../architecture/r3v-video.md)
- Device notes in [atn-rangefinder](https://github.com/FreeTAKTeam/atn-rangefinder/tree/corvo/implement-adapter/docs), on the branch `corvo/implement-adapter`: `binox-wifi-interface.md` and `nv30-wifi-interface.md`
