//! Redis reads dump.rdb at startup even with automatic saves disabled.
//! Give each server a fresh directory, including both ends of replication.
use std::net::TcpStream;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::Duration;

pub struct Server {
    child: Child,
    dir: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn start(port: u16, server: &mut Command) -> Server {
    let dir = std::env::temp_dir().join(format!("tinox-redis-data-{}-{port}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .expect("create fresh Redis data directory");
    let log = dir.join("server.log");
    let child = server
        .arg("--dir")
        .arg(&dir)
        .arg("--logfile")
        .arg(&log)
        .spawn()
        .unwrap_or_else(|error| {
            let _ = std::fs::remove_dir(&dir);
            panic!("spawn Redis on port {port}: {error}");
        });
    let mut guard = Server { child, dir };
    let diagnostic = || std::fs::read_to_string(&log).unwrap_or_default();
    for _ in 0..100 {
        if let Some(status) = guard.child.try_wait().expect("check Redis startup") {
            panic!(
                "Redis exited before accepting connections on port {port}: {status}\n{}",
                diagnostic()
            );
        }
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return guard;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("Redis did not open port {port}\n{}", diagnostic());
}
