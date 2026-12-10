//! The decode pool: the UI thread never reads a file and never decodes.
//!
//! A cursor move does not cancel work one page at a time — the whole queue is
//! replaced ([`Pool::submit`]), which re-prioritises around the new position in one
//! step. Jobs already running finish, because their frames are still worth caching.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::cache::Key;
use crate::{Fit, Frame, Pipeline, Timings};

pub struct Job {
    pub key: Key,
    pub path: PathBuf,
    pub fit: Fit,
    /// Lower runs first: distance from the cursor, with "ahead" weighted over "behind".
    pub priority: u32,
}

pub struct Done {
    pub key: Key,
    pub result: Result<Arc<Frame>, String>,
    pub timings: Timings,
    pub src: (u32, u32),
    pub filter: &'static str,
}

struct Shared {
    queue: Mutex<Vec<Job>>,
    inflight: Mutex<HashSet<Key>>,
    cv: Condvar,
    stop: AtomicBool,
}

pub struct Pool {
    shared: Arc<Shared>,
    rx: Receiver<Done>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    pub fn new(workers: usize) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Vec::new()),
            inflight: Mutex::new(HashSet::new()),
            cv: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let (tx, rx) = channel();
        let threads = (0..workers.max(1))
            .map(|i| {
                let shared = Arc::clone(&shared);
                let tx: Sender<Done> = tx.clone();
                std::thread::Builder::new()
                    .name(format!("oh-decode-{i}"))
                    .spawn(move || worker(shared, tx))
                    .expect("spawn decode worker")
            })
            .collect();
        Self {
            shared,
            rx,
            threads,
        }
    }

    /// Replaces the pending queue. Jobs whose key is already being decoded are
    /// dropped, so a repeated request does not decode the same page twice.
    pub fn submit(&self, jobs: Vec<Job>) {
        let inflight = self.shared.inflight.lock().unwrap();
        let mut q = self.shared.queue.lock().unwrap();
        q.clear();
        q.extend(jobs.into_iter().filter(|j| !inflight.contains(&j.key)));
        drop(inflight);
        drop(q);
        self.shared.cv.notify_all();
    }

    /// Non-blocking: everything finished since the last call.
    pub fn drain(&self) -> Vec<Done> {
        self.rx.try_iter().collect()
    }

    pub fn pending(&self) -> usize {
        self.shared.queue.lock().unwrap().len() + self.shared.inflight.lock().unwrap().len()
    }

    pub fn workers(&self) -> usize {
        self.threads.len()
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.queue.lock().unwrap().clear();
        self.shared.cv.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn worker(shared: Arc<Shared>, tx: Sender<Done>) {
    // One pipeline per worker: `Resizer` holds scratch buffers worth reusing.
    let mut pipeline = Pipeline::new();
    loop {
        let job = {
            let mut q = shared.queue.lock().unwrap();
            loop {
                if shared.stop.load(Ordering::SeqCst) {
                    return;
                }
                if let Some(best) = q
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, j)| j.priority)
                    .map(|(i, _)| i)
                {
                    break q.swap_remove(best);
                }
                q = shared.cv.wait(q).unwrap();
            }
        };
        shared.inflight.lock().unwrap().insert(job.key);

        let done = match pipeline.load_fit(&job.path, job.fit) {
            Ok(d) => Done {
                key: job.key,
                result: Ok(Arc::new(d.frame)),
                timings: d.timings,
                src: (d.src_w, d.src_h),
                filter: d.filter.name(),
            },
            Err(e) => Done {
                key: job.key,
                result: Err(format!("{e:#}")),
                timings: Timings::default(),
                src: (0, 0),
                filter: "-",
            },
        };
        shared.inflight.lock().unwrap().remove(&job.key);
        if tx.send(done).is_err() {
            return; // the app is gone
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    fn fixture(n: u32) -> (TempDir, Vec<PathBuf>) {
        let td = TempDir::new().unwrap();
        let mut paths = vec![];
        for i in 0..n {
            let mut img = RgbaImage::new(64, 64);
            for (x, y, p) in img.enumerate_pixels_mut() {
                *p = Rgba([(x + i) as u8, y as u8, 7, 255]);
            }
            let mut buf = Cursor::new(Vec::new());
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut buf, ImageFormat::Png)
                .unwrap();
            let p = td.path().join(format!("{i:02}.png"));
            std::fs::write(&p, buf.into_inner()).unwrap();
            paths.push(p);
        }
        (td, paths)
    }

    fn collect_until(pool: &Pool, enough: impl Fn(&[Done]) -> bool) -> Vec<Done> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut got = vec![];
        while !enough(&got) && Instant::now() < deadline {
            got.extend(pool.drain());
            std::thread::yield_now();
        }
        got
    }

    fn collect(pool: &Pool, want: usize) -> Vec<Done> {
        collect_until(pool, |got| got.len() >= want)
    }

    #[test]
    fn decodes_every_submitted_page() {
        let (_td, paths) = fixture(8);
        let pool = Pool::new(3);
        pool.submit(
            paths
                .iter()
                .enumerate()
                .map(|(i, p)| Job {
                    key: Key {
                        id: i as u32,
                        bucket: 20,
                        rot: 0,
                    },
                    path: p.clone(),
                    fit: Fit::new(32, 32),
                    priority: i as u32,
                })
                .collect(),
        );
        let done = collect(&pool, 8);
        assert_eq!(done.len(), 8);
        assert!(done.iter().all(|d| d.result.is_ok()));
        let f = done[0].result.as_ref().unwrap();
        assert!(f.w <= 32 && f.h <= 32);
    }

    #[test]
    fn a_broken_file_reports_instead_of_killing_the_worker() {
        let (td, paths) = fixture(1);
        let bad = td.path().join("bad.png");
        std::fs::write(&bad, b"not a png").unwrap();
        let pool = Pool::new(1);
        pool.submit(vec![
            Job {
                key: Key {
                    id: 0,
                    bucket: 20,
                    rot: 0,
                },
                path: bad,
                fit: Fit::new(32, 32),
                priority: 0,
            },
            Job {
                key: Key {
                    id: 1,
                    bucket: 20,
                    rot: 0,
                },
                path: paths[0].clone(),
                fit: Fit::new(32, 32),
                priority: 1,
            },
        ]);
        let done = collect(&pool, 2);
        assert_eq!(done.len(), 2);
        assert!(done.iter().any(|d| d.result.is_err()));
        assert!(done.iter().any(|d| d.result.is_ok()), "worker kept going");
    }

    #[test]
    fn submitting_again_replaces_the_queue() {
        let (_td, paths) = fixture(40);
        let pool = Pool::new(1);
        let job = |i: usize, pri: u32| Job {
            key: Key {
                id: i as u32,
                bucket: 20,
                rot: 0,
            },
            path: paths[i].clone(),
            fit: Fit::new(32, 32),
            priority: pri,
        };
        pool.submit((0..30).map(|i| job(i, 100 + i as u32)).collect());
        // The cursor jumped: only these matter now.
        pool.submit(vec![job(35, 0), job(36, 1)]);
        // Waiting for "two results" would be wrong: one of them can be the stale job
        // that was already in flight when the queue was replaced. Wait for the two
        // that matter.
        let done = collect_until(&pool, |got| {
            got.iter().any(|d| d.key.id == 35) && got.iter().any(|d| d.key.id == 36)
        });
        let ids: Vec<u32> = done.iter().map(|d| d.key.id).collect();
        assert!(ids.contains(&35) && ids.contains(&36), "{ids:?}");
        // At most one stale job (already in flight) may come through.
        assert!(done.len() <= 3, "stale queue was not discarded: {ids:?}");
    }

    #[test]
    fn dropping_the_pool_joins_its_workers() {
        let (_td, paths) = fixture(4);
        let pool = Pool::new(2);
        pool.submit(
            paths
                .iter()
                .enumerate()
                .map(|(i, p)| Job {
                    key: Key {
                        id: i as u32,
                        bucket: 20,
                        rot: 0,
                    },
                    path: p.clone(),
                    fit: Fit::new(32, 32),
                    priority: 0,
                })
                .collect(),
        );
        drop(pool); // must not hang
    }
}
