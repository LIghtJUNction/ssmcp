//! Opt-in stderr events for a desktop host running the CLI with redirected I/O.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

fn enabled() -> bool {
    std::env::var_os("SSMCP_DESKTOP_EVENTS").as_deref() == Some(std::ffi::OsStr::new("1"))
}

pub(crate) fn event(build: impl FnOnce() -> Value) {
    if enabled() {
        emit(&build());
    }
}

fn emit(value: &Value) {
    eprintln!("ssmcp-event-v1 {value}");
}

pub(crate) struct Publisher {
    target: String,
    channels: Mutex<usize>,
}

impl Publisher {
    pub(crate) fn new(target: &str) -> Option<Arc<Self>> {
        enabled().then(|| {
            Arc::new(Self {
                target: target.to_owned(),
                channels: Mutex::new(0),
            })
        })
    }

    pub(crate) fn connected(self: &Arc<Self>) -> Connection {
        let mut channels = self
            .channels
            .lock()
            .expect("desktop channel count poisoned");
        *channels += 1;
        if *channels == 1 {
            self.report("connected");
        }
        Connection(self.clone())
    }

    fn report(&self, state: &str) {
        emit(&json!({"type": "publisher", "target": self.target, "state": state}));
    }
}

pub(crate) struct Connection(Arc<Publisher>);

impl Drop for Connection {
    fn drop(&mut self) {
        let mut channels = self
            .0
            .channels
            .lock()
            .expect("desktop channel count poisoned");
        *channels -= 1;
        if *channels == 0 {
            self.0.report("disconnected");
        }
    }
}
