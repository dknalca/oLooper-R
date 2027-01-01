use crate::{AppWindow, Update};
use std::io;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

/// Coalesce notifications, keeping the channel as the source of update order.
#[derive(Clone)]
pub(crate) struct Wake {
    app: slint::Weak<AppWindow>,
    queued: Arc<AtomicBool>,
}

impl Wake {
    pub(crate) fn new(app: slint::Weak<AppWindow>) -> Self {
        Self {
            app,
            queued: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn request(&self) {
        if self.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let queued = self.queued.clone();
        if self
            .app
            .upgrade_in_event_loop(move |app| {
                // Clear before draining: producers arriving during the drain can
                // post the next wake, even if the current batch is already full.
                queued.store(false, Ordering::Release);
                app.invoke_updates_ready();
            })
            .is_err()
        {
            self.queued.store(false, Ordering::Release);
        }
    }
}

#[derive(Clone)]
pub(crate) struct UpdateSender {
    tx: mpsc::Sender<Update>,
    wake: Option<Wake>,
}

impl UpdateSender {
    pub(crate) fn channel(wake: Option<Wake>) -> (Self, mpsc::Receiver<Update>) {
        let (tx, rx) = mpsc::channel();
        (Self { tx, wake }, rx)
    }

    pub(crate) fn send(&self, update: Update) -> io::Result<()> {
        self.tx
            .send(update)
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        if let Some(wake) = &self.wake {
            wake.request();
        }
        Ok(())
    }
}
