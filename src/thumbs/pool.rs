// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/thumbs/pool.rs (e79beaa), adapted: covers the tile, fills the disk cache in the background, stops before the process exits.

//! A small pool of threads that generate thumbnails.
//!
//! A job is one photo at one size: the thumbnail (from the disk cache, or
//! generated) is scaled in the thread to cover the pixels of the tile that
//! shows it, so that the GPU draws it pixel for pixel.
//!
//! The queue is LIFO: the newest request (what the user is looking at now)
//! is served first. Equal requests are merged, and requests that are no
//! longer needed can be cancelled while still queued.
//!
//! When the queue is empty, the threads put the thumbnails of the rest of
//! the source into the disk cache, in order (the background list), so that
//! tiles scrolled to later find them there.
//!
//! The threads are stopped and joined before the process exits
//! ([`stop_all`]): at exit Mesa takes down its own threads, and a thread
//! still decoding a video through VA-API would then crash the program.

use std::collections::{HashSet, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread::{self, JoinHandle};

use super::{ThumbError, ThumbKey, Thumbnail, cache_path, covered, load_or_generate};

/// One thumbnail at one size.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbJob {
    pub key: ThumbKey,
    /// Physical pixels to cover (see [`super::cover`]).
    pub bounds: (u32, u32),
}

pub type ThumbResult = (ThumbJob, Result<Thumbnail, ThumbError>);

#[derive(Default)]
struct State {
    queue: VecDeque<ThumbJob>,
    in_flight: HashSet<ThumbJob>,
    /// Thumbnails for the disk cache only, once the queue is empty.
    background: VecDeque<ThumbKey>,
    shutdown: bool,
}

/// What a thread takes next.
enum Work {
    Job(ThumbJob),
    Background(ThumbKey),
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic in a worker never happens while holding the lock, but do not
        // turn a poisoned lock into a second panic.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The threads of a pool.
struct Workers {
    shared: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl Workers {
    /// Lets the jobs under way finish and waits for the threads.
    fn stop(&self) {
        let mut state = self.shared.lock();
        state.shutdown = true;
        state.queue.clear();
        state.background.clear();
        drop(state);
        self.shared.wake.notify_all();
        let threads = std::mem::take(&mut *self.threads.lock().unwrap_or_else(|e| e.into_inner()));
        for thread in threads {
            let _ = thread.join();
        }
    }
}

/// The pools of the program, for [`stop_all`].
static POOLS: Mutex<Vec<Weak<Workers>>> = Mutex::new(Vec::new());

/// Stops the threads of every pool: the last thing before the process
/// exits.
pub fn stop_all() {
    let pools = std::mem::take(&mut *POOLS.lock().unwrap_or_else(|e| e.into_inner()));
    for workers in pools.iter().filter_map(Weak::upgrade) {
        workers.stop();
    }
}

pub struct ThumbPool {
    shared: Arc<Shared>,
    workers: Arc<Workers>,
}

impl ThumbPool {
    pub fn new(
        threads: usize,
        cache_root: &Path,
        results: &async_channel::Sender<ThumbResult>,
    ) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
        });
        let threads = (0..threads.max(1))
            .map(|i| {
                let shared = Arc::clone(&shared);
                let cache_root = cache_root.to_path_buf();
                let results = results.clone();
                thread::Builder::new()
                    .name(format!("thumbnails-{i}"))
                    .spawn(move || worker(&shared, &cache_root, &results))
                    .expect("cannot start thumbnail thread")
            })
            .collect();
        let workers = Arc::new(Workers {
            shared: Arc::clone(&shared),
            threads: Mutex::new(threads),
        });
        let mut pools = POOLS.lock().unwrap_or_else(|e| e.into_inner());
        pools.retain(|pool| pool.strong_count() > 0);
        pools.push(Arc::downgrade(&workers));
        drop(pools);
        Self { shared, workers }
    }

    /// Queues `job` at the front; moves it there if it is already queued.
    pub fn request(&self, job: ThumbJob) {
        let mut state = self.shared.lock();
        if state.in_flight.contains(&job) {
            return;
        }
        if let Some(pos) = state.queue.iter().position(|j| *j == job) {
            state.queue.remove(pos);
        }
        state.queue.push_front(job);
        drop(state);
        self.shared.wake.notify_one();
    }

    /// The thumbnails to put into the disk cache when there is nothing
    /// else to do, first first; replaces the earlier list.
    pub fn set_background(&self, keys: Vec<ThumbKey>) {
        self.shared.lock().background = keys.into();
        self.shared.wake.notify_all();
    }

    /// Drops `job` from the queue if it has not started yet.
    pub fn cancel(&self, job: &ThumbJob) {
        let mut state = self.shared.lock();
        if let Some(pos) = state.queue.iter().position(|j| j == job) {
            state.queue.remove(pos);
        }
    }

    #[cfg(test)]
    fn queued(&self) -> Vec<ThumbJob> {
        self.shared.lock().queue.iter().cloned().collect()
    }
}

impl Drop for ThumbPool {
    fn drop(&mut self) {
        self.workers.stop();
    }
}

fn worker(shared: &Shared, cache_root: &Path, results: &async_channel::Sender<ThumbResult>) {
    loop {
        let work = {
            let mut state = shared.lock();
            loop {
                if state.shutdown {
                    return;
                }
                if let Some(job) = state.queue.pop_front() {
                    state.in_flight.insert(job.clone());
                    break Work::Job(job);
                }
                if let Some(key) = state.background.pop_front() {
                    break Work::Background(key);
                }
                state = shared.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        let job = match work {
            Work::Job(job) => job,
            Work::Background(key) => {
                if !cache_path(cache_root, &key).exists() {
                    // Failures are marked in the cache; nobody waits for them.
                    let _ = panic::catch_unwind(AssertUnwindSafe(|| {
                        load_or_generate(cache_root, &key)
                    }));
                }
                continue;
            }
        };

        // A bug in a decoder must not take the thread down with it.
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            load_or_generate(cache_root, &job.key).map(|thumb| covered(thumb, job.bounds))
        }))
        .unwrap_or_else(|_| {
            Err(ThumbError::Io(std::io::Error::other(
                "thumbnail generation panicked",
            )))
        });

        shared.lock().in_flight.remove(&job);
        if results.send_blocking((job, result)).is_err() {
            return; // nobody listens any more
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jpeg::testutil::*;
    use crate::testutil::TestDir;
    use std::path::PathBuf;
    use std::time::Duration;

    fn key(name: &str) -> ThumbKey {
        ThumbKey {
            path: PathBuf::from(name),
            size: 1,
            mtime_ns: 1,
        }
    }

    fn job(name: &str, bounds: (u32, u32)) -> ThumbJob {
        ThumbJob {
            key: key(name),
            bounds,
        }
    }

    #[test]
    fn queue_is_lifo_and_merges_duplicates() {
        // A pool without worker threads, so the queue can be inspected.
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
        });
        let pool = ThumbPool {
            shared: Arc::clone(&shared),
            workers: Arc::new(Workers {
                shared,
                threads: Mutex::new(Vec::new()),
            }),
        };
        let (a, b) = (job("a", (271, 187)), job("b", (271, 187)));
        pool.request(a.clone());
        pool.request(b.clone());
        pool.request(a.clone());
        assert_eq!(pool.queued(), [a.clone(), b.clone()]);
        pool.cancel(&a);
        assert_eq!(pool.queued(), std::slice::from_ref(&b));
        // Another size of the same photo is another job.
        let b_panel = job("b", (350, 233));
        pool.request(b_panel.clone());
        assert_eq!(pool.queued(), [b_panel.clone(), b.clone()]);
        pool.cancel(&b);
        assert_eq!(pool.queued(), [b_panel]);
    }

    #[test]
    fn stopping_waits_for_the_threads() {
        let dir = TestDir::new();
        let (sender, receiver) = async_channel::unbounded();
        let pool = ThumbPool::new(2, dir.path(), &sender);
        drop(sender);
        // Each thread holds a sender until it has ended.
        assert_eq!(receiver.sender_count(), 2);
        pool.workers.stop();
        assert_eq!(receiver.sender_count(), 0);
        // Stopping again, as dropping the pool does, finds nothing to do.
        drop(pool);
    }

    #[test]
    fn delivers_results() {
        let dir = TestDir::new();
        let main = insert_segments(
            &encode_jpeg(1200, 800),
            &[(0xE1, exif_payload(&tiff_with_orientation(Order::Big, 1)))],
        );
        let photo = dir.write(
            "p.jpg",
            &with_mpf_preview(&main, &encode_jpeg(810, 540), Order::Big),
        );
        let bad = dir.write("bad.jpg", b"nope");

        let (tx, rx) = async_channel::unbounded();
        let pool = ThumbPool::new(2, &dir.path().join("cache"), &tx);
        let k1 = ThumbKey {
            path: photo,
            size: 1,
            mtime_ns: 1,
        };
        let k2 = ThumbKey {
            path: bad,
            size: 1,
            mtime_ns: 1,
        };
        let (j1, j2) = (
            ThumbJob {
                key: k1,
                bounds: (271, 187),
            },
            ThumbJob {
                key: k2,
                bounds: (271, 187),
            },
        );
        pool.request(j1.clone());
        pool.request(j2.clone());

        let mut got = Vec::new();
        for _ in 0..2 {
            let start = std::time::Instant::now();
            loop {
                if let Ok(r) = rx.try_recv() {
                    got.push(r);
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(10), "timeout");
                thread::sleep(Duration::from_millis(5));
            }
        }
        // Scaled in the thread to cover the bounds of the job, and cut.
        let ok = got.iter().find(|(j, _)| *j == j1).unwrap();
        let thumb = ok.1.as_ref().unwrap();
        assert_eq!((thumb.width, thumb.height), (271, 187));
        let err = got.iter().find(|(j, _)| *j == j2).unwrap();
        assert!(err.1.is_err());
    }

    #[test]
    fn the_background_fills_the_disk_cache() {
        let dir = TestDir::new();
        let main = insert_segments(
            &encode_jpeg(1200, 800),
            &[(0xE1, exif_payload(&tiff_with_orientation(Order::Little, 1)))],
        );
        let photos: Vec<_> = (0..3)
            .map(|i| {
                dir.write(
                    &format!("P{i}.JPG"),
                    &with_mpf_preview(&main, &encode_jpeg(810, 540), Order::Little),
                )
            })
            .collect();
        let cache = dir.path().join("cache");
        let keys: Vec<_> = photos
            .iter()
            .map(|path| ThumbKey {
                path: path.clone(),
                size: 1,
                mtime_ns: 1,
            })
            .collect();

        let (tx, rx) = async_channel::unbounded();
        let pool = ThumbPool::new(2, &cache, &tx);
        pool.set_background(keys.clone());
        let start = std::time::Instant::now();
        while !keys.iter().all(|k| cache_path(&cache, k).exists()) {
            assert!(start.elapsed() < Duration::from_secs(10), "timeout");
            thread::sleep(Duration::from_millis(5));
        }
        // Nobody asked for them: nothing is delivered.
        drop(pool);
        assert!(rx.try_recv().is_err());
    }
}
