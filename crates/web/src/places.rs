//! How many can be served at once.

use akasha_gate_core::Asker;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Clone)]
pub struct Places {
    each: usize,
    all: usize,
    taken: Arc<Mutex<HashMap<Asker, usize>>>,
}

pub struct Place {
    of: Asker,
    places: Places,
}

impl Places {
    /// So many for each, and for all of them together.
    pub fn new(each: usize, all: usize) -> Self {
        Self {
            each,
            all,
            taken: Arc::default(),
        }
    }

    /// Nothing where this one or all of them together have too many.
    pub fn take(&self, of: &Asker) -> Option<Place> {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let own = taken.get(of).copied().unwrap_or_default();
        if own >= self.each || taken.values().sum::<usize>() >= self.all {
            return None;
        }
        taken.insert(of.clone(), own + 1);
        Some(Place {
            of: of.clone(),
            places: self.clone(),
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let taken = &self.places.taken;
        let mut taken = taken.lock().unwrap_or_else(PoisonError::into_inner);
        let left = taken.get(&self.of).map_or(0, |count| count - 1);
        match left {
            0 => taken.remove(&self.of),
            _ => taken.insert(self.of.clone(), left),
        };
    }
}
