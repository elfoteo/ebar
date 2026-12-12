//! Custom event socket. Port of `src/extra_events.c` using std sockets and a
//! thread per connected client (at most 10 clients, like the C implementation).

use crate::ipc::handle_ipc_line;
use crate::model::EXTRA_EVENTS_SOCK_PATH;
use crate::state::Shared;
use std::fs;
use std::io::Read;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MAX_EXTRA_CLIENTS: usize = 10;

pub fn extra_events_thread_func(shared: Arc<Shared>) {
    let listener = loop {
        if shared.shutdown.load(Ordering::SeqCst) {
            return;
        }
        let _ = fs::remove_file(EXTRA_EVENTS_SOCK_PATH);
        match UnixListener::bind(EXTRA_EVENTS_SOCK_PATH) {
            Ok(l) => break l,
            Err(e) => {
                eprintln!("extra-events: cannot bind {EXTRA_EVENTS_SOCK_PATH}: {e}");
                thread::sleep(Duration::from_millis(500));
            }
        }
    };

    let clients = Arc::new(AtomicUsize::new(0));
    for incoming in listener.incoming() {
        if shared.shutdown.load(Ordering::SeqCst) {
            return;
        }
        match incoming {
            Ok(mut stream) => {
                if clients.load(Ordering::SeqCst) >= MAX_EXTRA_CLIENTS {
                    continue;
                }
                clients.fetch_add(1, Ordering::SeqCst);
                let shared = Arc::clone(&shared);
                let clients = Arc::clone(&clients);
                thread::spawn(move || {
                    let mut buffer = [0u8; 8192];
                    loop {
                        match stream.read(&mut buffer) {
                            Ok(0) => break,
                            Ok(n) => {
                                let chunk = String::from_utf8_lossy(&buffer[..n]);
                                for line in chunk.split('\n') {
                                    if !line.is_empty() {
                                        handle_ipc_line(&shared, line);
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    clients.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Err(e) => {
                eprintln!("extra-events: accept failed: {e}");
                thread::sleep(Duration::from_micros(crate::model::IPC_RECONNECT_DELAY_US));
            }
        }
    }
}
