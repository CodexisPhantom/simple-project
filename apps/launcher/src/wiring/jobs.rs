//! Work that takes longer than a frame: it runs on a thread of its own, and its result comes back to
//! the window between two frames.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::thread;
use std::time::Duration;

use slint::{Timer, TimerMode};

use super::Shell;
use crate::ui::Waits;

/// How often to look for a result. A person does not notice it, and it is only while there is work.
const LOOK: Duration = Duration::from_millis(8);

/// Says whether the work is over.
type Job = Box<dyn FnMut(&Rc<Shell>) -> bool>;

#[derive(Default)]
pub(super) struct Jobs {
    running: RefCell<Vec<Job>>,
    timer: Timer,
}

impl Shell {
    /// Runs `job` on another thread, and `then` on this one with what it returns.
    pub(super) fn work<T: Send + 'static>(
        self: &Rc<Self>,
        job: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&Rc<Shell>, T) + 'static,
    ) {
        self.work_reporting(move |_: &Sender<()>| job(), |_, ()| true, then);
    }

    /// The same for a job that says how far it is. `heard` gets the newest of it, and returns whether
    /// anybody still wants to know: after a `false` the job cannot send any more.
    pub(super) fn work_reporting<T: Send + 'static, P: Send + 'static>(
        self: &Rc<Self>,
        job: impl FnOnce(&Sender<P>) -> T + Send + 'static,
        mut heard: impl FnMut(&Rc<Shell>, P) -> bool + 'static,
        then: impl FnOnce(&Rc<Shell>, T) + 'static,
    ) {
        let (send, receive) = mpsc::channel();
        let (report, reports) = mpsc::channel();
        thread::spawn(move || {
            // Nobody waits for it any more when the window is gone.
            let _ = send.send(job(&report));
        });
        let mut then = Some(then);
        let mut reports = Some(reports);
        self.jobs.running.borrow_mut().push(Box::new(move |shell| {
            let newest = reports.as_ref().and_then(|it| it.try_iter().last());
            if newest.is_some_and(|it| !heard(shell, it)) {
                reports = None;
            }
            match receive.try_recv() {
                Ok(result) => {
                    if let Some(then) = then.take() {
                        then(shell, result);
                    }
                    true
                }
                Err(TryRecvError::Empty) => false,
                // The panic hook has written down what happened. No button may wait for it for ever.
                Err(TryRecvError::Disconnected) => {
                    shell.app().set_waits(Waits::default());
                    true
                }
            }
        }));
        let shell = Rc::downgrade(self);
        self.jobs.timer.start(TimerMode::Repeated, LOOK, move || {
            if let Some(shell) = shell.upgrade() {
                shell.look_at_jobs();
            }
        });
    }

    pub(super) fn look_at_jobs(self: &Rc<Self>) {
        // What comes after a job may start the next one, so the list is not borrowed meanwhile.
        let mut jobs = self.jobs.running.take();
        jobs.retain_mut(|job| !job(self));
        let mut running = self.jobs.running.borrow_mut();
        jobs.append(&mut running);
        *running = jobs;
        if running.is_empty() {
            self.jobs.timer.stop();
        }
    }

    /// Until there is no work left.
    #[cfg(test)]
    pub(super) fn finish_jobs(self: &Rc<Self>) {
        let started = std::time::Instant::now();
        while !self.jobs.running.borrow().is_empty() {
            assert!(started.elapsed() < Duration::from_secs(20), "a job hangs");
            self.look_at_jobs();
            thread::sleep(Duration::from_millis(1));
        }
    }
}
