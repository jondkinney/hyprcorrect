//! Capture sequence numbers let the daemon detect input still in its queue,
//! including input arriving while a synchronous provider call is running.

use hyprcorrect_core::Key;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
    mpsc::{SendError, Sender},
};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static SEND_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy)]
pub struct CapturedKey {
    pub key: Key,
    pub sequence: u64,
}

pub fn sequence() -> u64 {
    SEQUENCE.load(Ordering::SeqCst)
}

pub(crate) fn send(tx: &Sender<CapturedKey>, key: Key) -> Result<(), SendError<CapturedKey>> {
    // Serialize allocation AND enqueue across keyboard, repeat and mouse
    // threads, so a later event cannot overtake an earlier sequence number.
    let _lock = SEND_LOCK.lock().expect("capture sequence lock");
    let sequence = SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
    tx.send(CapturedKey { key, sequence })
}
