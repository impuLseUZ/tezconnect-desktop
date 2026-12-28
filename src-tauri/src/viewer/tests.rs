use std::sync::mpsc::channel;

use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, UsageType};
use openh264::formats::YUVBuffer;

use super::*;
use crate::encoder::EncodedFrame;

const W: usize = 320;
const H: usize = 240;

fn encoder() -> Encoder {
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(2_000_000))
        .max_frame_rate(FrameRate::from_hz(30.0))
        .usage_type(UsageType::ScreenContentRealTime);
    Encoder::with_api_config(openh264::OpenH264API::from_source(), config).unwrap()
}

/// A picture of one brightness: the decoded one must have it too.
fn flat(luma: u8) -> YUVBuffer {
    let mut yuv = vec![luma; W * H];
    yuv.resize(W * H * 3 / 2, 128);
    YUVBuffer::from_vec(yuv, W, H)
}

#[test]
fn decodes_into_tight_planes() {
    let data = encoder().encode(&flat(200)).unwrap().to_vec();
    let picture = Decoder::new().unwrap().decode(&data).unwrap().expect("a picture");
    assert_eq!((picture.width, picture.height), (W as u32, H as u32));
    assert_eq!(picture.packed.len(), decoder::HEADER_LEN + W * H * 3 / 2);
    assert_eq!(picture.packed[..4], (W as u32).to_le_bytes());
    let middle = picture.packed[decoder::HEADER_LEN + W * H / 2 + W / 2];
    assert!(middle.abs_diff(200) < 6, "{middle}");
}

/// The whole way: host peer → network → this module → a picture for the interface, and
/// messages and file bytes back to the host.
#[tokio::test]
async fn shows_what_the_host_sends() {
    let ip: IpAddr = "127.0.0.1".parse().unwrap();
    let (mut host, offer, mut inputs) =
        HostPeer::new(&[ip], 4_000_000, PeerOptions::default()).await.unwrap();
    let (tx, events) = channel();
    let viewer = NativeViewer::default();
    let options = ViewerOptions { ice: Vec::new(), trickle: false, relay_only: false };
    let id = viewer.open(&[ip], options, move |e| tx.send(e).is_ok(), || true).await.unwrap();
    let answer = viewer.answer(id, offer).await.unwrap();
    host.accept_answer(&answer).unwrap();

    let host_side = tokio::spawn(async move {
        let mut encoder = encoder();
        let (mut got, mut count) = (Vec::new(), 0i64);
        let until = Instant::now() + Duration::from_secs(20);
        let mut tick = tokio::time::interval(Duration::from_millis(33));
        while got.len() < 2 && Instant::now() < until {
            let events = tokio::select! {
                Some(i) = inputs.recv() => host.handle_input(i).unwrap(),
                () = tokio::time::sleep_until(host.deadline().into()) => host.handle_timeout().unwrap(),
                _ = tick.tick() => {
                    count += 1;
                    let data = encoder.encode(&flat(90)).unwrap().to_vec();
                    host.write_frame(EncodedFrame { data, keyframe: count == 1, pts_us: count * 33_000, latency_us: 0 }).unwrap()
                }
            };
            for event in events {
                match event {
                    PeerEvent::KeyframeRequest => encoder.force_intra_frame(),
                    PeerEvent::Input(d) | PeerEvent::FilesData(d) => got.push(d),
                    _ => {}
                }
            }
        }
        got
    });

    let until = Instant::now() + Duration::from_secs(15);
    let picture = loop {
        assert!(Instant::now() < until, "no picture");
        if let Some(p) = viewer.picture(id).await.unwrap() {
            break p;
        }
    };
    assert!(picture[decoder::HEADER_LEN + W * H / 2].abs_diff(90) < 6);
    viewer.send_input(id, vec!["{\"t\":\"release\"}".into()]).unwrap();
    assert!(viewer.send_file(id, true, vec![7; 1000]).await.unwrap());
    let mut got = host_side.await.unwrap();
    got.sort_by_key(Vec::len);
    assert_eq!(got, [b"{\"t\":\"release\"}".to_vec(), vec![7; 1000]]);

    viewer.close(id);
    assert!(viewer.picture(id).await.is_err());
    let closed = ViewerEvent::State { state: "closed", relayed: false };
    let mut seen: Vec<_> = Vec::new();
    while !seen.contains(&closed) {
        assert!(Instant::now() < until, "it did not close");
        tokio::time::sleep(Duration::from_millis(10)).await;
        seen.extend(events.try_iter());
    }
    assert!(seen.contains(&ViewerEvent::State { state: "connected", relayed: false }));
    assert!(seen.contains(&ViewerEvent::Channel { label: "input", open: true }));
    assert_eq!(seen.last(), Some(&closed));
}
