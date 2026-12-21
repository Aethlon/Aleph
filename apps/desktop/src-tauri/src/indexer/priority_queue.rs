use parking_lot::Mutex;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};

#[derive(Eq, PartialEq, Clone, Debug)]
pub struct QueueItem {
    pub path: String,
    pub priority: u8, // Lower priority numbers are higher priority (e.g., 1 is processed before 4)
}

impl Ord for QueueItem {
    fn cmp(&self, other: &Self) -> Ordering {
        // Pop items with lower priority number first.
        other
            .priority
            .cmp(&self.priority)
            .then_with(|| self.path.cmp(&other.path))
    }
}

impl PartialOrd for QueueItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub struct PriorityQueue {
    items: Mutex<BinaryHeap<QueueItem>>,
    seen: Mutex<HashSet<String>>,
}

impl PriorityQueue {
    pub fn new() -> Self {
        Self {
            items: Mutex::new(BinaryHeap::new()),
            seen: Mutex::new(HashSet::new()),
        }
    }

    pub fn push(&self, path: String, priority: u8) {
        let mut seen = self.seen.lock();
        // Insert/update seen to prevent duplicate active queue runs
        if seen.insert(path.clone()) {
            let mut items = self.items.lock();
            items.push(QueueItem { path, priority });
        }
    }

    pub fn pop(&self) -> Option<QueueItem> {
        let mut items = self.items.lock();
        if let Some(item) = items.pop() {
            let mut seen = self.seen.lock();
            seen.remove(&item.path);
            Some(item)
        } else {
            None
        }
    }

    pub fn clear(&self) {
        self.items.lock().clear();
        self.seen.lock().clear();
    }

    pub fn is_empty(&self) -> bool {
        self.items.lock().is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.lock().len()
    }
}

impl Default for PriorityQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_priority_ordering() {
        let pq = PriorityQueue::new();
        pq.push("normal_file.rs".to_string(), 4);
        pq.push("Cargo.toml".to_string(), 1);
        pq.push("active_file.rs".to_string(), 2);

        assert_eq!(pq.pop().unwrap().path, "Cargo.toml");
        assert_eq!(pq.pop().unwrap().path, "active_file.rs");
        assert_eq!(pq.pop().unwrap().path, "normal_file.rs");
    }
}
