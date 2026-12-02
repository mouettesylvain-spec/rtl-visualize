use crate::{LayoutInput, Placed, layout};
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

/// Memoization of layouts by a caller-supplied key (e.g. a module key).
/// The caller guarantees that equal keys imply equal inputs.
pub struct LayoutCache<K> {
    map: Mutex<HashMap<K, Arc<Placed>>>,
}

impl<K> Default for LayoutCache<K> {
    fn default() -> Self {
        Self {
            map: Mutex::new(HashMap::new()),
        }
    }
}

impl<K: Hash + Eq> LayoutCache<K> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.map.lock().unwrap().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, key: &K) -> Option<Arc<Placed>> {
        self.map.lock().unwrap().get(key).cloned()
    }
    pub fn clear(&self) {
        self.map.lock().unwrap().clear();
    }
}

/// Return the cached layout for `key`, computing (outside the lock) and storing it on a miss.
pub fn layout_cached<K: Hash + Eq>(
    cache: &LayoutCache<K>,
    key: K,
    input: &LayoutInput,
) -> Arc<Placed> {
    if let Some(p) = cache.get(&key) {
        return p;
    }
    let placed = Arc::new(layout(input));
    cache
        .map
        .lock()
        .unwrap()
        .entry(key)
        .or_insert(placed)
        .clone()
}
