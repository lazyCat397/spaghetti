//! A table of resources addressed by handles. A handle is an index plus a generation: a slot's
//! generation goes up every time the resource in it is killed, so a handle kept from before
//! can never reach the resource that later takes the same index.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Handle {
    pub index: u32,
    pub generation: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandleError {
    /// the handle was killed, or its slot now belongs to a newer resource
    Dead,
}

struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

pub struct Registry<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
}

impl<T> Default for Registry<T> {
    fn default() -> Self {
        Registry { slots: Vec::new(), free: Vec::new() }
    }
}

impl<T> Registry<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// stores a value and gives back its handle. reuses a free index when there is one
    pub fn insert(&mut self, value: T) -> Handle {
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.value = Some(value);
            return Handle { index, generation: slot.generation };
        }
        let index = self.slots.len() as u32;
        self.slots.push(Slot { generation: 0, value: Some(value) });
        Handle { index, generation: 0 }
    }

    pub fn get(&self, h: Handle) -> Result<&T, HandleError> {
        match self.slots.get(h.index as usize) {
            Some(slot) if slot.generation == h.generation => slot.value.as_ref().ok_or(HandleError::Dead),
            _ => Err(HandleError::Dead),
        }
    }

    pub fn get_mut(&mut self, h: Handle) -> Result<&mut T, HandleError> {
        match self.slots.get_mut(h.index as usize) {
            Some(slot) if slot.generation == h.generation => slot.value.as_mut().ok_or(HandleError::Dead),
            _ => Err(HandleError::Dead),
        }
    }

    pub fn is_alive(&self, h: Handle) -> bool {
        self.get(h).is_ok()
    }

    /// removes the value, invalidates every handle to it, and frees the index for reuse
    pub fn kill(&mut self, h: Handle) -> Result<T, HandleError> {
        let slot = match self.slots.get_mut(h.index as usize) {
            Some(slot) if slot.generation == h.generation && slot.value.is_some() => slot,
            _ => return Err(HandleError::Dead),
        };
        let value = slot.value.take().ok_or(HandleError::Dead)?;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(h.index);
        Ok(value)
    }

    /// the handles of every live resource for which `keep` is true
    pub fn handles_where(&self, mut keep: impl FnMut(&T) -> bool) -> Vec<Handle> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| match &slot.value {
                Some(v) if keep(v) => Some(Handle { index: i as u32, generation: slot.generation }),
                _ => None,
            })
            .collect()
    }
}

/// a resource that belongs to a window: when the window is killed, these go with it
pub struct Owned<T> {
    pub owner: Handle,
    pub value: T,
}

/// kills every resource whose owner is `owner`. returns how many were killed
pub fn kill_owned<T>(table: &mut Registry<Owned<T>>, owner: Handle) -> usize {
    let victims = table.handles_where(|r| r.owner == owner);
    let count = victims.len();
    for h in victims {
        let _ = table.kill(h);
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_then_get_gives_the_value() {
        let mut r = Registry::new();
        let h = r.insert(10);
        assert_eq!(r.get(h), Ok(&10));
    }

    #[test]
    fn killed_handle_is_dead() {
        let mut r = Registry::new();
        let h = r.insert("a");
        assert_eq!(r.kill(h), Ok("a"));
        assert_eq!(r.get(h), Err(HandleError::Dead));
        assert!(!r.is_alive(h));
    }

    #[test]
    fn killing_twice_is_an_error() {
        let mut r = Registry::new();
        let h = r.insert(1);
        r.kill(h).unwrap();
        assert_eq!(r.kill(h), Err(HandleError::Dead));
    }

    #[test]
    fn reused_index_does_not_revive_an_old_handle() {
        let mut r = Registry::new();
        let old = r.insert("first");
        r.kill(old).unwrap();
        let new = r.insert("second");
        assert_eq!(new.index, old.index, "the index is reused");
        assert_ne!(new.generation, old.generation, "the generation is not");
        assert_eq!(r.get(old), Err(HandleError::Dead));
        assert_eq!(r.get(new), Ok(&"second"));
    }

    #[test]
    fn generation_grows_with_each_reuse() {
        let mut r = Registry::new();
        let mut h = r.insert(0);
        for i in 1..=5 {
            r.kill(h).unwrap();
            h = r.insert(i);
            assert_eq!(h.generation, i as u32);
        }
    }

    #[test]
    fn foreign_index_is_dead_not_a_panic() {
        let r: Registry<i32> = Registry::new();
        assert_eq!(r.get(Handle { index: 99, generation: 0 }), Err(HandleError::Dead));
    }

    #[test]
    fn get_mut_changes_the_live_value() {
        let mut r = Registry::new();
        let h = r.insert(1);
        *r.get_mut(h).unwrap() = 7;
        assert_eq!(r.get(h), Ok(&7));
    }

    #[test]
    fn killing_a_window_kills_only_its_resources() {
        let mut windows = Registry::new();
        let mut resources = Registry::new();
        let w1 = windows.insert(());
        let w2 = windows.insert(());
        let a = resources.insert(Owned { owner: w1, value: "mesh" });
        let b = resources.insert(Owned { owner: w2, value: "shader" });
        let c = resources.insert(Owned { owner: w1, value: "texture" });

        windows.kill(w1).unwrap();
        assert_eq!(kill_owned(&mut resources, w1), 2);

        assert!(!resources.is_alive(a));
        assert!(!resources.is_alive(c));
        assert!(resources.is_alive(b), "the other window's resource stays");
    }

    #[test]
    fn a_resource_of_a_killed_window_stays_dead_after_reuse() {
        let mut windows = Registry::new();
        let mut resources = Registry::new();
        let w = windows.insert(());
        let r = resources.insert(Owned { owner: w, value: 1 });
        windows.kill(w).unwrap();
        kill_owned(&mut resources, w);
        let _new_window = windows.insert(());
        assert!(!resources.is_alive(r));
    }
}
