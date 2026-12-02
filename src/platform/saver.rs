//! Background writer for the collection. The UI thread only serialises; creating, flushing and
//! replacing the file (which can stall behind a virus scanner or a slow disk) happens here.
//! Snapshots are written in order and a newer one supersedes any still waiting.

use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

use crate::model::store::Store;

enum Request {
    Save(Vec<u8>),
    Barrier(Sender<Result<(), String>>),
}

pub struct Saver {
    dir: PathBuf,
    tx: Option<Sender<Request>>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    /// `on_error` is called on the writer thread with the reason a write failed.
    pub fn spawn(dir: PathBuf, on_error: impl Fn(String) + Send + 'static) -> Saver {
        let (tx, rx) = mpsc::channel::<Request>();
        let target = dir.clone();
        let spawned = thread::Builder::new()
            .name("orbit-save".into())
            .spawn(move || {
                let write = |bytes: Vec<u8>| {
                    Store::write_snapshot(&target, &bytes).map_err(|e| {
                        log::error!("save failed: {e:#}");
                        let message = format!("{e:#}");
                        on_error(message.clone());
                        message
                    })
                };
                let mut result = Ok(());
                for first in &rx {
                    let mut pending = None;
                    for request in std::iter::once(first).chain(rx.try_iter()) {
                        match request {
                            Request::Save(bytes) => pending = Some(bytes),
                            Request::Barrier(done) => {
                                if let Some(bytes) = pending.take() {
                                    result = write(bytes);
                                }
                                let _ = done.send(result.clone());
                            }
                        }
                    }
                    if let Some(bytes) = pending {
                        result = write(bytes);
                    }
                }
            });
        match spawned {
            Ok(thread) => Saver {
                dir,
                tx: Some(tx),
                thread: Some(thread),
            },
            Err(e) => {
                log::error!("save worker failed to start ({e}); saving on the UI thread");
                Saver {
                    dir,
                    tx: None,
                    thread: None,
                }
            }
        }
    }

    /// Queues a snapshot (see `Store::snapshot`). Without a worker it is written right away.
    pub fn save(&self, bytes: Vec<u8>) -> anyhow::Result<()> {
        let Some(tx) = &self.tx else {
            return Store::write_snapshot(&self.dir, &bytes);
        };
        if let Err(mpsc::SendError(Request::Save(bytes))) = tx.send(Request::Save(bytes)) {
            return Store::write_snapshot(&self.dir, &bytes);
        }
        Ok(())
    }

    /// Imports on the UI thread after prior snapshots finish. No later UI save can be
    /// enqueued until import returns, and the worker remains available afterwards.
    pub fn import(&self, store: &mut Store, path: &std::path::Path) -> anyhow::Result<()> {
        store.ensure_writable()?;
        if let Some(tx) = &self.tx {
            let (done, ack) = mpsc::channel();
            if tx.send(Request::Barrier(done)).is_ok() {
                ack.recv()?.map_err(anyhow::Error::msg)?;
            }
        }
        store.import(path)
    }

    /// Writes everything still queued and stops the worker. Later saves are written directly.
    pub fn flush(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn queued_snapshots_are_on_disk_after_flush_and_the_newest_wins() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path());
        let mut saver = Saver::spawn(dir.path().to_path_buf(), |_| {});
        for limit in [5u8, 7, 9] {
            store.collection.settings.frequent_limit = limit;
            saver.save(store.snapshot().unwrap()).unwrap();
        }
        saver.flush();
        assert_eq!(
            Store::open(dir.path()).collection.settings.frequent_limit,
            9
        );
        // After the worker stopped a save still reaches the disk.
        store.collection.settings.frequent_limit = 11;
        saver.save(store.snapshot().unwrap()).unwrap();
        assert_eq!(
            Store::open(dir.path()).collection.settings.frequent_limit,
            11
        );
    }

    #[test]
    fn a_failed_write_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the config directory should be: nothing can be created inside it.
        let blocked = dir.path().join("not-a-dir");
        std::fs::write(&blocked, b"x").unwrap();
        let errors = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&errors);
        let mut saver = Saver::spawn(blocked, move |e| sink.lock().unwrap().push(e));
        saver.save(b"{}".to_vec()).unwrap();
        saver.flush();
        assert_eq!(errors.lock().unwrap().len(), 1);
    }

    #[test]
    fn import_waits_for_prior_snapshots_and_the_writer_can_save_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path());
        let mut saver = Saver::spawn(dir.path().to_path_buf(), |_| {});
        let backup = dir.path().join("backup.json");
        store.collection.settings.frequent_limit = 11;
        store.export(&backup).unwrap();
        for n in 3..=20 {
            store.collection.settings.frequent_limit = n;
            saver.save(store.snapshot().unwrap()).unwrap();
        }
        let before_import = store.snapshot().unwrap();
        saver.import(&mut store, &backup).unwrap();
        assert_eq!(
            Store::open(dir.path()).collection.settings.frequent_limit,
            11
        );
        assert_eq!(
            std::fs::read(dir.path().join("orbit.json.pre-import")).unwrap(),
            before_import
        );
        store.collection.settings.frequent_limit = 9;
        saver.save(store.snapshot().unwrap()).unwrap();
        saver.flush();
        assert_eq!(
            Store::open(dir.path()).collection.settings.frequent_limit,
            9
        );
    }
}
