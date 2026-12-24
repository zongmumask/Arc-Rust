use arc_pdf_model::ContentGeneration;
use arc_pdf_render::{Priority, PriorityRenderQueue, RenderKey, RequestToken, SchedulerDecision};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

const QUEUE_CAPACITY: usize = 64;

struct GateState {
    queue: PriorityRenderQueue,
    running: bool,
}

pub struct PdfiumGate {
    state: Mutex<GateState>,
    wake: Condvar,
}

static GATE: OnceLock<Arc<PdfiumGate>> = OnceLock::new();

impl PdfiumGate {
    fn global() -> Arc<Self> {
        GATE.get_or_init(|| {
            Arc::new(Self {
                state: Mutex::new(GateState {
                    queue: PriorityRenderQueue::new(QUEUE_CAPACITY),
                    running: false,
                }),
                wake: Condvar::new(),
            })
        })
        .clone()
    }

    pub fn submit(key: RenderKey, priority: Priority) -> Result<GateTicket, SchedulerDecision> {
        let gate = Self::global();
        {
            let mut state = gate.state.lock().unwrap_or_else(|e| e.into_inner());
            let result = state.queue.submit(key, priority);
            if result.decision != SchedulerDecision::Submit {
                return Err(result.decision);
            }
            for token in result.evicted {
                state.queue.cancel_token(token);
            }
            let token = result.token.expect("submit token");
            debug_assert!(state.queue.contains_token(token));
            let ticket = GateTicket {
                gate: gate.clone(),
                key,
                token,
            };
            gate.wake.notify_all();
            Ok(ticket)
        }
    }

    pub fn cancel(key: &RenderKey) {
        let gate = Self::global();
        let mut state = gate.state.lock().unwrap_or_else(|e| e.into_inner());
        state.queue.cancel(key);
        gate.wake.notify_all();
    }

    pub fn cancel_generation(generation: ContentGeneration) {
        let gate = Self::global();
        let mut state = gate.state.lock().unwrap_or_else(|e| e.into_inner());
        state.queue.cancel_generation(generation);
        gate.wake.notify_all();
    }

    fn wait_for_turn(&self, token: RequestToken) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if !state.queue.contains_token(token) {
                return false;
            }
            if !state.running && state.queue.peek_token() == Some(token) {
                let (_, popped) = state.queue.pop().expect("peeked token must be poppable");
                debug_assert_eq!(popped, token);
                state.running = true;
                return true;
            }
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn release(&self, key: RenderKey, token: RequestToken) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.queue.finish(&key, token);
        state.running = false;
        self.wake.notify_all();
    }
}

pub struct GateTicket {
    gate: Arc<PdfiumGate>,
    key: RenderKey,
    token: RequestToken,
}

impl GateTicket {
    pub fn enter(self) -> Option<GatePermit> {
        if self.gate.wait_for_turn(self.token) {
            Some(GatePermit {
                gate: self.gate.clone(),
                key: self.key,
                token: self.token,
            })
        } else {
            None
        }
    }
}

pub struct GatePermit {
    gate: Arc<PdfiumGate>,
    key: RenderKey,
    token: RequestToken,
}

impl Drop for GatePermit {
    fn drop(&mut self) {
        self.gate.release(self.key, self.token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_pdf_model::{ContentGeneration, DocumentId, PageId};
    use arc_pdf_render::{RenderFlags, ScaleBucket};

    fn key(generation: u64) -> RenderKey {
        RenderKey::preview(
            DocumentId(1),
            PageId(0),
            ScaleBucket(2),
            ContentGeneration(generation),
            RenderFlags::default(),
        )
    }

    #[test]
    fn duplicate_keys_are_rejected() {
        let k = key(1);
        assert!(PdfiumGate::submit(k, Priority::Preview).is_ok());
        assert!(matches!(
            PdfiumGate::submit(k, Priority::VisibleTile),
            Err(SchedulerDecision::Duplicate)
        ));
        PdfiumGate::cancel(&k);
    }

    #[test]
    fn cancelled_ticket_never_enters() {
        let k = key(2);
        let ticket = PdfiumGate::submit(k, Priority::Preview).expect("ticket");
        PdfiumGate::cancel(&k);
        assert!(ticket.enter().is_none());
    }
}
