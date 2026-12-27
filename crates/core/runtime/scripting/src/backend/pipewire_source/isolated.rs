use std::{env, process::Stdio, time::Duration};

use tokio::{process::Command, time::sleep};

use super::*;

struct Watch(Arc<StreamState>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.request_shutdown();
    }
}

impl Watch {
    fn new(state_changes: bool) -> Self {
        let watch = Self(StreamState::new());
        spawn(&watch.0, state_changes).unwrap();
        watch
    }

    fn read(&self, mic_id: u32) -> (usize, usize, usize) {
        let mut lines = 0;
        let mut transitions = 0;
        let mut mic = 0;
        for event in self.0.drain_events() {
            match event.kind {
                StreamEventKind::Started => continue,
                StreamEventKind::Line(line) => {
                    let record: serde_json::Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(record.as_object().unwrap().len(), 2);
                    lines += 1;
                    if record["event"] == "node-state" {
                        transitions += 1;
                        if record["id"] == mic_id {
                            mic += 1;
                        }
                    }
                }
                other => panic!("unexpected PipeWire record: {other:?}"),
            }
        }
        (lines, transitions, mic)
    }
}

async fn wpctl(args: &[&str]) -> String {
    let reply = Command::new("wpctl").args(args).output().await.unwrap();
    assert!(reply.status.success());
    String::from_utf8(reply.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an isolated PipeWire server with the mesh_privacy_mic null source"]
async fn pipewire_state_transitions_in_isolated_session() {
    assert_eq!(env::var("MESH_TEST_ISOLATED_PIPEWIRE").unwrap(), "1");
    assert_eq!(
        env::var("PIPEWIRE_RUNTIME_DIR").unwrap(),
        env::var("XDG_RUNTIME_DIR").unwrap()
    );
    assert!(env::var_os("PIPEWIRE_REMOTE").is_none());
    let status = wpctl(&["status"]).await;
    let line = status
        .lines()
        .find(|line| line.contains(". Mock Microphone "))
        .unwrap();
    let id = line
        .split_once(". Mock Microphone ")
        .unwrap()
        .0
        .split_whitespace()
        .last()
        .unwrap();
    let mic_id: u32 = id.parse().unwrap();
    let node = wpctl(&["inspect", id]).await;
    assert!(node.contains(r#"node.name = "mesh_privacy_mic""#));
    assert!(node.contains(r#"media.class = "Audio/Source/Virtual""#));
    assert!(node.contains(r#"factory.name = "support.null-audio-sink""#));

    let normal = Watch::new(false);
    let activity = Watch::new(true);
    sleep(Duration::from_millis(300)).await;
    for watch in [&normal, &activity] {
        let (lines, transitions, _) = watch.read(mic_id);
        assert!(lines > 0);
        assert_eq!(transitions, 0);
    }
    let mut capture = Command::new("pw-cat")
        .args(["-r", "--raw", "--target", "mesh_privacy_mic", "-"])
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    sleep(Duration::from_millis(300)).await;
    assert!(
        wpctl(&["status"])
            .await
            .contains("< Mock Microphone:capture_")
    );
    let started = activity.read(mic_id);
    assert_eq!(started.2, 1);
    assert_eq!(normal.read(mic_id).1, 0);
    for percent in 40..80 {
        wpctl(&["set-volume", id, &format!("{percent}%")]).await;
    }
    sleep(Duration::from_millis(150)).await;
    let volume = activity.read(mic_id);
    let baseline = normal.read(mic_id);
    assert!(volume.0 > 0 && baseline.0 > 0);
    assert_eq!((baseline.1, volume.1), (0, 0));
    capture.kill().await.unwrap();
    sleep(Duration::from_millis(300)).await;
    let stopped = activity.read(mic_id);
    assert_eq!(stopped.2, 1);
    assert_eq!(normal.read(mic_id).1, 0);
    assert!(
        !wpctl(&["status"])
            .await
            .contains("< Mock Microphone:capture_")
    );
    eprintln!(
        "PipeWire lines, transitions, source transitions: start={started:?} normal volume={baseline:?} opt-in volume={volume:?} stop={stopped:?}"
    );
    activity.0.shutdown().await;
    normal.0.shutdown().await;
}
