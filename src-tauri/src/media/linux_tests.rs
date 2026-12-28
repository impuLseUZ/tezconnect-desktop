//! The whole pipeline on a real X server (CI runs this under Xvfb; skipped without one).

use std::sync::mpsc::{Sender, channel};

use super::*;
use crate::viewer::decoder::Decoder;

struct Sink(Sender<EncodedFrame>);

impl MediaSink for Sink {
    fn on_stream(&mut self, info: &StreamInfo) -> bool {
        info.codec.starts_with("avc1.42")
    }
    fn on_frame(&mut self, frame: &EncodedFrame) -> bool {
        self.0.send(frame.clone()).is_ok()
    }
    fn on_stats(&mut self, _: &PipelineStats) {}
    fn on_ended(&mut self, _: &EndReason) {}
}

#[test]
fn pictures_of_the_screen_can_be_decoded() {
    if !crate::linux::can_host() {
        return;
    }
    let (tx, frames) = channel();
    let config = PipelineConfig { monitor_id: None, fps: 30, quality: VideoQuality::Balanced, elevated: Elevated::default() };
    let pipeline = start(config, Sink(tx)).unwrap();
    let wait = std::time::Duration::from_secs(10);
    let first = frames.recv_timeout(wait).unwrap();
    assert!(first.keyframe);
    let picture = Decoder::new().unwrap().decode(&first.data).unwrap().unwrap();
    let monitor = &monitors().unwrap()[0];
    assert_eq!((picture.width, picture.height), (monitor.width, monitor.height));
    pipeline.request_keyframe();
    assert!((0..60).any(|_| frames.recv_timeout(wait).unwrap().keyframe));
    pipeline.stop();
}
