//! Keeps Taleglass to one copy at a time. The running copy listens on a local port and writes
//! the port number to a file; a second copy finds it there, asks it to show its window, and exits.

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const HELLO: &str = "taleglass show";
const OK: &str = "taleglass ok";

/// The listening side, held by the copy that's running.
pub struct Instance {
    file: PathBuf,
    closing: Arc<AtomicBool>,
}

/// Ask a copy that's already running to show itself. True if one answered, and this one should exit.
pub fn signal_running(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("instance.port")) else { return false };
    let Ok(port) = text.trim().parse::<u16>() else { return false };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    if writeln!(s, "{HELLO}").is_err() {
        return false;
    }
    let mut reply = String::new();
    let _ = BufReader::new(s).read_line(&mut reply);
    reply.trim() == OK
}

/// Start listening. `show` is called (on the listener's thread) whenever another copy starts.
pub fn listen(dir: &Path, show: impl Fn() + Send + 'static) -> Option<Instance> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let file = dir.join("instance.port");
    std::fs::write(&file, port.to_string()).ok()?;
    let closing = Arc::new(AtomicBool::new(false));
    let closing2 = closing.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut s) = conn else { continue };
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new(&s).read_line(&mut line).is_err() || line.trim() != HELLO {
                continue;
            }
            // While quitting (for example to restart into an update), let the new copy start.
            if closing2.load(Ordering::SeqCst) {
                continue;
            }
            let _ = writeln!(s, "{OK}");
            show();
        }
    });
    Some(Instance { file, closing })
}

impl Instance {
    /// Stop answering, so a copy started from now on runs normally.
    pub fn close(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_file(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_second_copy_finds_the_first() {
        let dir = std::env::temp_dir().join(format!("taleglass-instance-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!signal_running(&dir));
        let shown = Arc::new(AtomicUsize::new(0));
        let s2 = shown.clone();
        let inst = listen(&dir, move || {
            s2.fetch_add(1, Ordering::SeqCst);
        })
        .unwrap();
        assert!(signal_running(&dir));
        assert_eq!(shown.load(Ordering::SeqCst), 1);
        inst.close();
        assert!(!signal_running(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
