use crate::viewport::*;
use arc_pdf_model::ContentGeneration;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchedulerDecision {
    Submit,
    Duplicate,
    Stale,
}

/// Tracks in-flight requests and rejects stale generation results.
#[derive(Default)]
pub struct RenderScheduler {
    next_token: u64,
    in_flight: HashMap<RenderKey, RequestToken>,
}

impl RenderScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request(&mut self, key: RenderKey) -> SchedulerDecision {
        if self.in_flight.contains_key(&key) {
            return SchedulerDecision::Duplicate;
        }
        self.next_token += 1;
        let token = RequestToken(self.next_token);
        self.in_flight.insert(key, token);
        SchedulerDecision::Submit
    }

    pub fn token(&self, key: &RenderKey) -> Option<RequestToken> {
        self.in_flight.get(key).copied()
    }

    pub fn finish(&mut self, key: &RenderKey, token: RequestToken) -> SchedulerDecision {
        if self.in_flight.get(key).copied() != Some(token) {
            return SchedulerDecision::Stale;
        }
        self.in_flight.remove(key);
        SchedulerDecision::Submit
    }

    pub fn cancel(&mut self, key: &RenderKey) {
        self.in_flight.remove(key);
    }

    pub fn cancel_generation(&mut self, generation: ContentGeneration) {
        self.in_flight.retain(|key, _| key.generation != generation);
    }

    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QueuedRender {
    priority: Priority,
    seq: u64,
    key: RenderKey,
    token: RequestToken,
}

impl PartialOrd for QueuedRender {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for QueuedRender {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority
            .cmp(&other.priority)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

/// Result of enqueuing into [`PriorityRenderQueue`]. `evicted` contains tokens
/// of lower-priority queued requests removed to stay within capacity; callers
/// must wake/cancel those waiters.
#[derive(Clone, Debug, PartialEq)]
pub struct SubmitResult {
    pub decision: SchedulerDecision,
    pub token: Option<RequestToken>,
    pub evicted: Vec<RequestToken>,
}

/// Bounded, de-duplicated priority queue for render work.
///
/// This type is GPUI-free and does not execute anything. A single PDFium
/// execution boundary owns one instance and pops requests one at a time, so
/// priority never creates a second PDFium worker.
pub struct PriorityRenderQueue {
    capacity: usize,
    next_seq: u64,
    next_token: u64,
    heap: BinaryHeap<QueuedRender>,
    queued: HashSet<RenderKey>,
    in_flight: HashMap<RenderKey, RequestToken>,
}

impl PriorityRenderQueue {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            next_seq: 0,
            next_token: 0,
            heap: BinaryHeap::new(),
            queued: HashSet::new(),
            in_flight: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.heap.len()
    }

    pub fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    pub fn submit(&mut self, key: RenderKey, priority: Priority) -> SubmitResult {
        if self.queued.contains(&key) || self.in_flight.contains_key(&key) {
            return SubmitResult {
                decision: SchedulerDecision::Duplicate,
                token: None,
                evicted: Vec::new(),
            };
        }

        let mut evicted = Vec::new();
        if self.heap.len() >= self.capacity {
            let victim = self
                .heap
                .iter()
                .min_by(|a, b| {
                    a.priority
                        .cmp(&b.priority)
                        .then_with(|| b.seq.cmp(&a.seq))
                })
                .copied();
            if let Some(victim) = victim {
                if victim.priority >= priority {
                    return SubmitResult {
                        decision: SchedulerDecision::Stale,
                        token: None,
                        evicted,
                    };
                }
                self.heap.retain(|item| item.token != victim.token);
                self.queued.remove(&victim.key);
                evicted.push(victim.token);
            }
        }

        self.next_seq += 1;
        self.next_token += 1;
        let token = RequestToken(self.next_token);
        self.heap.push(QueuedRender {
            priority,
            seq: self.next_seq,
            key,
            token,
        });
        self.queued.insert(key);
        SubmitResult {
            decision: SchedulerDecision::Submit,
            token: Some(token),
            evicted,
        }
    }

    /// Token at the head of the queue without removing it. Used by waiters to
    /// decide whether they are the next request to enter the serial boundary.
    pub fn peek_token(&self) -> Option<RequestToken> {
        self.heap.peek().map(|item| item.token)
    }

    pub fn pop(&mut self) -> Option<(RenderKey, RequestToken)> {
        let item = self.heap.pop()?;
        self.queued.remove(&item.key);
        self.in_flight.insert(item.key, item.token);
        Some((item.key, item.token))
    }

    pub fn finish(&mut self, key: &RenderKey, token: RequestToken) -> SchedulerDecision {
        if self.in_flight.get(key).copied() != Some(token) {
            return SchedulerDecision::Stale;
        }
        self.in_flight.remove(key);
        SchedulerDecision::Submit
    }

    pub fn cancel(&mut self, key: &RenderKey) {
        self.queued.remove(key);
        self.heap.retain(|item| &item.key != key);
        self.in_flight.remove(key);
    }

    pub fn contains_token(&self, token: RequestToken) -> bool {
        self.heap.iter().any(|item| item.token == token)
            || self.in_flight.values().any(|value| *value == token)
    }

    pub fn cancel_token(&mut self, token: RequestToken) {
        self.heap.retain(|item| item.token != token);
        self.queued.retain(|key| self.heap.iter().any(|item| &item.key == key));
        self.in_flight.retain(|_, value| *value != token);
    }

    /// Drop queued/in-flight requests for `generation`. Matches
    /// `RenderScheduler::cancel_generation`.
    pub fn cancel_generation(&mut self, generation: ContentGeneration) {
        self.heap.retain(|item| item.key.generation != generation);
        self.queued
            .retain(|key| self.heap.iter().any(|item| &item.key == key));
        self.in_flight
            .retain(|key, _| key.generation != generation);
    }
}

