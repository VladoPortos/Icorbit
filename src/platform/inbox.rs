//! Thread-safe queue for results delivered to the UI thread. The window message that accompanies
//! a push is only a wake-up: if the app cannot handle that message (e.g. it is inside a modal
//! dialog), the items stay queued and are drained on the next wake-up or frame. Nothing is owned
//! by an `LPARAM`, so nothing can leak.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub struct Inbox<T>(Arc<Mutex<VecDeque<T>>>);

impl<T> Clone for Inbox<T> {
    fn clone(&self) -> Self {
        Inbox(Arc::clone(&self.0))
    }
}

impl<T> Default for Inbox<T> {
    fn default() -> Self {
        Inbox(Arc::new(Mutex::new(VecDeque::new())))
    }
}

impl<T> Inbox<T> {
    pub fn push(&self, v: T) {
        // A poisoned lock only means another thread panicked mid-push; the queue is still valid.
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(v);
    }

    /// Queues `v` and wakes the window with `msg` (wParam/lParam are 0).
    pub fn push_and_wake(&self, v: T, hwnd_bits: isize, msg: u32) {
        self.push(v);
        // SAFETY: posting a plain message to a window handle; failure only delays the drain.
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_bits as _)), msg, WPARAM(0), LPARAM(0));
        }
    }

    pub fn drain(&self) -> Vec<T> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_survive_until_drained_in_order_across_threads() {
        let inbox: Inbox<u32> = Inbox::default();
        let producer = inbox.clone();
        std::thread::spawn(move || {
            for i in 0..100 {
                producer.push(i);
            }
        })
        .join()
        .unwrap();
        assert!(!inbox.is_empty());
        assert_eq!(inbox.drain(), (0..100).collect::<Vec<_>>());
        assert!(inbox.is_empty());
    }
}
