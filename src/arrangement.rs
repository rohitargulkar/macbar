//! Which things a panel shows and in what order, as Edit Controls and Edit Widgets arrange
//! them. The settings file keeps their names, comma-separated.

/// Something that can be arranged.
pub trait Item: Copy + PartialEq + 'static {
    /// Every one there is, in the order they're offered for adding.
    const ALL: &'static [Self];
    /// Its name in the settings file.
    fn key(self) -> &'static str;
}

/// The items shown, in order; there are never more than `N`, which is how many there are.
#[derive(Clone, Copy, Debug)]
pub struct Arrangement<T: Item, const N: usize> {
    /// The first `len` are the ones shown; the rest are never looked at.
    items: [T; N],
    len: usize,
}

impl<T: Item, const N: usize> PartialEq for Arrangement<T, N> {
    fn eq(&self, other: &Self) -> bool {
        self.shown() == other.shown()
    }
}

impl<T: Item, const N: usize> Arrangement<T, N> {
    pub fn of(items: &[T]) -> Self {
        let mut arrangement = Self {
            items: [T::ALL[0]; N],
            len: 0,
        };
        for &item in items {
            arrangement.add(item);
        }
        arrangement
    }

    pub fn shown(&self) -> &[T] {
        &self.items[..self.len]
    }

    /// The ones that can be added.
    pub fn hidden(&self) -> Vec<T> {
        T::ALL
            .iter()
            .copied()
            .filter(|item| !self.shown().contains(item))
            .collect()
    }

    /// Puts `item` at the end, unless it's shown already.
    pub fn add(&mut self, item: T) {
        if !self.shown().contains(&item) && self.len < N {
            self.items[self.len] = item;
            self.len += 1;
        }
    }

    /// Puts `item`, unless it's shown already, where `order` has it: right after the nearest
    /// one before it that's shown here, or first. One that isn't in `order` goes at the end.
    pub fn add_as_in(&mut self, item: T, order: &Self) {
        if self.shown().contains(&item) {
            return;
        }
        let at = |list: &Self, wanted: T| list.shown().iter().position(|&other| other == wanted);
        let Some(place) = at(order, item) else {
            return self.add(item);
        };
        let mut before = order.shown()[..place].iter().rev();
        let to = before
            .find_map(|&other| at(self, other))
            .map_or(0, |i| i + 1);
        let next = self.shown().get(to).copied();
        self.add(item);
        if let Some(next) = next {
            self.move_to(item, next);
        }
    }

    pub fn remove(&mut self, item: T) {
        if let Some(at) = self.shown().iter().position(|&i| i == item) {
            self.items.copy_within(at + 1..self.len, at);
            self.len -= 1;
        }
    }

    /// Moves `item` to where `to` is: after it when it came from before it, and before it
    /// when it came from after.
    pub fn move_to(&mut self, item: T, to: T) {
        let at = |wanted| self.shown().iter().position(|&other| other == wanted);
        let (Some(from), Some(to)) = (at(item), at(to)) else {
            return;
        };
        if from < to {
            self.items[from..=to].rotate_left(1);
        } else {
            self.items[to..=from].rotate_right(1);
        }
    }

    pub fn move_to_end(&mut self, item: T) {
        if self.shown().contains(&item) {
            self.remove(item);
            self.add(item);
        }
    }

    #[cfg(test)]
    /// Swaps one item for another in the same place.
    pub fn replace(&mut self, old: T, new: T) {
        if !self.shown().contains(&new)
            && let Some(at) = self.shown().iter().position(|&i| i == old)
        {
            self.items[at] = new;
        }
    }

    /// As the settings file has it.
    pub fn to_text(self) -> String {
        let names: Vec<&str> = self.shown().iter().map(|i| i.key()).collect();
        names.join(", ")
    }

    /// Reads `to_text`'s names, passing over unknown and repeated ones.
    pub fn parse(text: &str) -> Self {
        let items: Vec<T> = text
            .split(',')
            .filter_map(|name| T::ALL.iter().copied().find(|i| i.key() == name.trim()))
            .collect();
        Self::of(&items)
    }
}

#[cfg(test)]
mod tests {
    use crate::control_layout::{Controls, Kind};

    #[test]
    fn a_control_goes_where_the_order_has_it() {
        let order = Controls::parse("wifi, now_playing, bluetooth, display, sound");
        let added = |to: &str, kind| {
            let mut controls = Controls::parse(to);
            controls.add_as_in(kind, &order);
            controls.to_text()
        };
        // After the nearest one before it, wherever the user has that.
        assert_eq!(
            added("wifi, now_playing, display, sound", Kind::Bluetooth),
            "wifi, now_playing, bluetooth, display, sound"
        );
        assert_eq!(
            added("sound, wifi, display", Kind::Bluetooth),
            "sound, wifi, bluetooth, display"
        );
        // Nothing before it is shown, or nothing at all.
        assert_eq!(added("display, sound", Kind::Wifi), "wifi, display, sound");
        assert_eq!(added("", Kind::Sound), "sound");
        // Last in the order, not in it, and there already.
        assert_eq!(added("wifi, display", Kind::Sound), "wifi, display, sound");
        assert_eq!(
            added("wifi, sound", Kind::Focus),
            "wifi, sound, do_not_disturb"
        );
        assert_eq!(added("sound, wifi", Kind::Sound), "sound, wifi");
    }
}
