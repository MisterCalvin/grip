/*
 * gRIP
 * Copyright (c) 2018 Alik Aslanyan <cplusplus256@gmail.com>
 * Copyright (c) 2026 MrCalvin
 *
 *
 *    This program is free software; you can redistribute it and/or modify it
 *    under the terms of the GNU General Public License as published by the
 *    Free Software Foundation; either version 3 of the License, or (at
 *    your option) any later version.
 *
 *    This program is distributed in the hope that it will be useful, but
 *    WITHOUT ANY WARRANTY; without even the implied warranty of
 *    MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 *    General Public License for more details.
 *
 *    You should have received a copy of the GNU General Public License
 *    along with this program; if not, write to the Free Software Foundation,
 *    Inc., 59 Temple Place, Suite 330, Boston, MA  02111-1307  USA
 *
 *    In addition, as a special exception, the author gives permission to
 *    link the code of this program with the Half-Life Game Engine ("HL
 *    Engine") and Modified Game Libraries ("MODs") developed by Valve,
 *    L.L.C ("Valve").  You must obey the GNU General Public License in all
 *    respects for all of the code used other than the HL Engine and MODs
 *    from Valve.  If you modify this file, you may extend this exception
 *    to your version of the file, but you are not obligated to do so.  If
 *    you do not wish to do so, delete this exception statement from your
 *    version.
 *
 */

//! Tables that map Pawn handle numbers to Rust values.

use std::collections::HashMap;

use crate::Cell;

/// Maps handles (positive cells) to values.
///
/// Handles are never reused while the table lives: the counter only moves
/// forward (wrapping back to 1 after `i32::MAX` and skipping live handles), so
/// a stale handle kept by a plugin reports "invalid handle" instead of
/// silently pointing at someone else's value. `0` and negative numbers are
/// never handed out, because grip.inc uses them for `Invalid_*` and
/// `Empty_*` constants.
pub struct HandleTable<T> {
    items: HashMap<Cell, T>,
    next: Cell,
}

impl<T> Default for HandleTable<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> HandleTable<T> {
    pub fn new() -> Self {
        HandleTable {
            items: HashMap::new(),
            next: 1,
        }
    }

    /// Stores `item` and returns its new handle (always >= 1).
    pub fn insert(&mut self, item: T) -> Cell {
        loop {
            let id = self.next;
            self.next = if self.next == Cell::MAX {
                1
            } else {
                self.next + 1
            };
            if let std::collections::hash_map::Entry::Vacant(slot) = self.items.entry(id) {
                slot.insert(item);
                return id;
            }
        }
    }

    pub fn get(&self, id: Cell) -> Option<&T> {
        self.items.get(&id)
    }

    pub fn get_mut(&mut self, id: Cell) -> Option<&mut T> {
        self.items.get_mut(&id)
    }

    pub fn remove(&mut self, id: Cell) -> Option<T> {
        self.items.remove(&id)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Drops every value. The counter keeps going, so handles from before the
    /// clear stay invalid.
    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn drain(&mut self) -> impl Iterator<Item = (Cell, T)> + '_ {
        self.items.drain()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_start_at_one_and_are_not_reused() {
        let mut t = HandleTable::new();
        let a = t.insert("a");
        let b = t.insert("b");
        assert_eq!((a, b), (1, 2));
        assert_eq!(t.remove(a), Some("a"));
        assert_eq!(t.insert("c"), 3);
        assert!(t.get(a).is_none());
        t.clear();
        assert_eq!(t.insert("d"), 4);
    }

    #[test]
    fn counter_wraps_past_max_and_skips_live_handles() {
        let mut t = HandleTable::new();
        assert_eq!(t.insert(0), 1);
        t.next = Cell::MAX;
        assert_eq!(t.insert(1), Cell::MAX);
        // 1 is still live, so the next handle after the wrap is 2.
        assert_eq!(t.insert(2), 2);
    }
}
