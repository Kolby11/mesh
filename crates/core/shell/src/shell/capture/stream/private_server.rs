use super::*;
use std::process::{Child, Command};
use std::time::Instant;

const CONFIG: &str = r#"
context.properties = { core.daemon = true core.name = pipewire-0 }
context.spa-libs = {
    support.* = support/libspa-support
    videotestsrc = videotestsrc/libspa-videotestsrc
}
context.modules = [
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-spa-node-factory }
    { name = libpipewire-module-link-factory }
    { name = libpipewire-module-access }
]
context.objects = [
    { factory = spa-node-factory args = { factory.name = videotestsrc node.name = mesh-test-video } }
    { factory = spa-node-factory args = { factory.name = support.node.driver node.name = Dummy-Driver node.group = pipewire.dummy priority.driver = 20000 } }
]
"#;

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires pipewire, pw-link and the SPA videotestsrc plugin"]
fn private_pipewire_stream_publishes_pixels_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("pipewire-0");
    let config = dir.path().join("mesh-test.conf");
    std::fs::write(&config, CONFIG).unwrap();
    let command = |name| {
        let mut command = Command::new(name);
        command
            .env("PIPEWIRE_RUNTIME_DIR", dir.path())
            .env("PIPEWIRE_REMOTE", "pipewire-0")
            .env("XDG_RUNTIME_DIR", dir.path())
            .env("XDG_CONFIG_HOME", dir.path());
        command
    };
    let _server = Server(command("pipewire").arg("-c").arg(config).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(8);
    let pause = || {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for private test source"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    while !socket.exists() {
        pause();
    }
    let inbox = Arc::new(Inbox {
        #[cfg(feature = "gpu")]
        importer: None,
        wake: crate::shell::WakeHandle::testing(),
        pending: Default::default(),
    });
    let remote = UnixStream::connect(&socket).unwrap();
    let (stop, quit) = UnixStream::pair().unwrap();
    let worker_inbox = inbox.clone();
    let worker =
        std::thread::spawn(move || run(remote.into(), Target::Serial(10), worker_inbox, quit));
    // The test server has no session manager. Link its sole source and
    // consumer explicitly without depending on the assigned global IDs.
    let port = |flag: &str| loop {
        if worker.is_finished() {
            panic!("capture worker exited before linking");
        }
        let output = command("pw-link").arg(flag).output().unwrap();
        let ports = String::from_utf8(output.stdout).unwrap();
        if let Some(id) = ports.split_whitespace().next() {
            return id.to_owned();
        }
        pause();
    };
    let source = port("-oI");
    let receiver = port("-iI");
    assert!(
        command("pw-link")
            .args([source, receiver])
            .status()
            .unwrap()
            .success()
    );
    let frame = loop {
        if let Some(frame) = inbox.take() {
            break frame.unwrap();
        }
        if worker.is_finished() {
            panic!("stream exited early: {:?}", worker.join());
        }
        pause();
    };
    drop(stop);
    assert_eq!(worker.join().unwrap(), Ok(()));
    match frame {
        super::super::Frame::Cpu(pixels) => {
            assert_eq!(
                pixels.rgba.len(),
                (pixels.width * pixels.height * 4) as usize
            );
            assert!(pixels.rgba.chunks_exact(4).all(|p| p[3] == 255));
            assert!(pixels.rgba.chunks_exact(4).any(|p| p[0] != p[1]));
        }
        #[cfg(feature = "gpu")]
        _ => panic!("a CPU-only sink received a GPU frame"),
    }
}
