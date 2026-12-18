//! Which zone plays each key and velocity.

use std::ops::RangeInclusive;

/// No zone.
const NONE: u16 = u16::MAX;

/// A 128 × 128 lookup from (key, velocity) to a zone index, built once so
/// playing a note is one read. Up to 65535 zones.
#[derive(Debug, Clone)]
pub struct KeyMap(Vec<u16>);

impl Default for KeyMap {
    fn default() -> Self {
        Self(vec![NONE; 128 * 128])
    }
}

impl KeyMap {
    /// Zone `i` covers `ranges[i]`'s (keys, velocities). Where zones
    /// overlap, the first wins. Gaps are filled so every key and velocity
    /// plays something: the same key's nearest velocity layer, else the
    /// nearest key's. Velocity 0 plays as 1.
    pub fn new(ranges: impl IntoIterator<Item = (RangeInclusive<u8>, RangeInclusive<u8>)>) -> Self {
        let mut map = vec![NONE; 128 * 128];
        for (z, (keys, vels)) in ranges.into_iter().enumerate().take(NONE as usize) {
            for key in *keys.start()..=(*keys.end()).min(127) {
                for vel in (*vels.start()).clamp(1, 127)..=(*vels.end()).min(127) {
                    let slot = &mut map[key as usize * 128 + vel as usize];
                    if *slot == NONE {
                        *slot = z as u16;
                    }
                }
            }
        }
        // velocity gaps within a key
        for key in 0..128 {
            let row = &mut map[key * 128..key * 128 + 128];
            let filled: Vec<usize> = (1..128).filter(|&v| row[v] != NONE).collect();
            if filled.is_empty() {
                continue;
            }
            for v in 1..128 {
                if row[v] == NONE {
                    let near = filled.iter().min_by_key(|&&f| f.abs_diff(v)).copied();
                    if let Some(near) = near {
                        row[v] = row[near];
                    }
                }
            }
            row[0] = row[1];
        }
        // keys with nothing: copy the nearest key that has zones
        let keys: Vec<usize> = (0..128).filter(|&k| map[k * 128 + 1] != NONE).collect();
        for key in 0..128 {
            if map[key * 128 + 1] == NONE
                && let Some(&near) = keys.iter().min_by_key(|&&k| k.abs_diff(key))
            {
                map.copy_within(near * 128..near * 128 + 128, key * 128);
            }
        }
        Self(map)
    }

    /// The zone for `key` at `velocity` (0..=127), if the map has any zones.
    /// Real-time safe.
    #[inline]
    pub fn get(&self, key: u8, velocity: u8) -> Option<usize> {
        let z = self.0[(key.min(127) as usize) * 128 + velocity.min(127) as usize];
        (z != NONE).then_some(z as usize)
    }

    /// Whether no zone was given.
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|&z| z == NONE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_and_fills_gaps() {
        // two layers on 60..=62, one on 70 only up to velocity 80
        let map = KeyMap::new([(60..=62, 1..=64), (60..=62, 65..=127), (70..=70, 1..=80)]);
        assert_eq!(map.get(61, 10), Some(0));
        assert_eq!(map.get(61, 100), Some(1));
        assert_eq!(map.get(61, 0), Some(0), "velocity 0 plays as 1");
        assert_eq!(map.get(70, 120), Some(2), "nearest layer of the same key");
        assert_eq!(map.get(0, 100), Some(1), "nearest key below");
        assert_eq!(map.get(127, 5), Some(2), "nearest key above");
        assert_eq!(map.get(66, 100), Some(1), "between: nearer to 62");
        assert!(KeyMap::new([]).is_empty());
        assert_eq!(KeyMap::default().get(60, 60), None);
    }

    #[test]
    fn first_zone_wins_overlaps() {
        let map = KeyMap::new([(60..=60, 1..=127), (60..=60, 50..=60)]);
        assert_eq!(map.get(60, 55), Some(0));
    }
}
