use crate::{Param, stable_hash};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicI32, Ordering};

/// A whole-number parameter such as a voice count or octave shift.
pub struct IntParam {
    id: &'static str,
    hash: u32,
    name: &'static str,
    unit: &'static str,
    min: i32,
    max: i32,
    default: i32,
    old_ids: &'static [&'static str],
    value: AtomicI32,
}

impl std::fmt::Debug for IntParam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IntParam")
            .field("id", &self.id)
            .field("value", &self.value())
            .finish()
    }
}

impl IntParam {
    /// A whole number in `range`, such as `IntParam::new("voices", "Voices", 8, 1..=16)`.
    ///
    /// # Panics
    /// If the range holds fewer than two values.
    pub fn new(
        id: &'static str,
        name: &'static str,
        default: i32,
        range: std::ops::RangeInclusive<i32>,
    ) -> Self {
        let (min, max) = (*range.start(), *range.end());
        assert!(
            min < max,
            "IntParam {id:?}: the range needs at least two values"
        );
        let default = default.clamp(min, max);
        Self {
            id,
            hash: stable_hash(id),
            name,
            unit: "",
            min,
            max,
            default,
            old_ids: &[],
            value: AtomicI32::new(default),
        }
    }

    /// The IDs it had in earlier versions of the plugin, oldest first. Saved
    /// projects, presets, automation and MIDI links made with them still find
    /// it.
    pub fn renamed_from(mut self, old_ids: &'static [&'static str]) -> Self {
        if let Some(first) = old_ids.first() {
            self.hash = stable_hash(first);
        }
        self.old_ids = old_ids;
        self
    }

    pub fn with_unit(mut self, unit: &'static str) -> Self {
        self.unit = unit;
        self
    }

    #[inline]
    pub fn value(&self) -> i32 {
        self.value.load(Ordering::Relaxed)
    }

    fn normalize(&self, v: i32) -> f32 {
        (v - self.min) as f32 / (self.max - self.min) as f32
    }

    fn unnormalize(&self, n: f32) -> i32 {
        let span = (self.max - self.min) as f32;
        self.min + (n.clamp(0.0, 1.0) * span).round() as i32
    }
}

impl Param for IntParam {
    fn id(&self) -> &str {
        self.id
    }
    fn old_ids(&self) -> &[&'static str] {
        self.old_ids
    }
    fn hash(&self) -> u32 {
        self.hash
    }
    fn name(&self) -> &str {
        self.name
    }
    fn unit(&self) -> &str {
        self.unit
    }
    fn normalized(&self) -> f32 {
        self.normalize(self.value())
    }
    fn set_normalized(&self, normalized: f32) {
        if normalized.is_finite() {
            self.value
                .store(self.unnormalize(normalized), Ordering::Relaxed);
        }
    }
    fn default_normalized(&self) -> f32 {
        self.normalize(self.default)
    }
    fn step_count(&self) -> Option<u32> {
        Some((self.max - self.min) as u32)
    }
    fn plain(&self) -> f32 {
        self.value() as f32
    }
    fn set_plain(&self, plain: f32) {
        if plain.is_finite() {
            self.value.store(
                (plain.round() as i32).clamp(self.min, self.max),
                Ordering::Relaxed,
            );
        }
    }
    fn format_normalized(&self, normalized: f32) -> String {
        self.unnormalize(normalized).to_string()
    }
    fn parse(&self, text: &str) -> Option<f32> {
        let text = text.trim();
        let text = text.strip_suffix(self.unit.trim()).unwrap_or(text).trim();
        let v: i32 = text.parse().ok()?;
        Some(self.normalize(v.clamp(self.min, self.max)))
    }
    fn plain_of(&self, normalized: f32) -> f32 {
        self.unnormalize(normalized) as f32
    }
    fn normalized_of(&self, plain: f32) -> f32 {
        self.normalize((plain.round() as i32).clamp(self.min, self.max))
    }
}

/// An on/off parameter.
pub struct BoolParam {
    inner: IntParam,
}

impl std::fmt::Debug for BoolParam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BoolParam")
            .field("id", &self.inner.id)
            .field("value", &self.value())
            .finish()
    }
}

impl BoolParam {
    pub fn new(id: &'static str, name: &'static str, default: bool) -> Self {
        Self {
            inner: IntParam::new(id, name, default as i32, 0..=1),
        }
    }

    /// The IDs it had in earlier versions of the plugin, oldest first. Saved
    /// projects, presets, automation and MIDI links made with them still find
    /// it.
    pub fn renamed_from(mut self, old_ids: &'static [&'static str]) -> Self {
        self.inner = self.inner.renamed_from(old_ids);
        self
    }

    #[inline]
    pub fn value(&self) -> bool {
        self.inner.value() != 0
    }

    pub fn set(&self, on: bool) {
        self.inner.set_plain(on as i32 as f32);
    }
}

impl Param for BoolParam {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn old_ids(&self) -> &[&'static str] {
        self.inner.old_ids
    }
    fn hash(&self) -> u32 {
        self.inner.hash()
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn unit(&self) -> &str {
        ""
    }
    fn normalized(&self) -> f32 {
        self.inner.normalized()
    }
    fn set_normalized(&self, normalized: f32) {
        self.inner.set_normalized(normalized);
    }
    fn default_normalized(&self) -> f32 {
        self.inner.default_normalized()
    }
    fn step_count(&self) -> Option<u32> {
        Some(1)
    }
    fn plain(&self) -> f32 {
        self.inner.plain()
    }
    fn set_plain(&self, plain: f32) {
        self.inner.set_plain(plain);
    }
    fn format_normalized(&self, normalized: f32) -> String {
        if normalized >= 0.5 { "On" } else { "Off" }.to_string()
    }
    fn parse(&self, text: &str) -> Option<f32> {
        match text.trim().to_ascii_lowercase().as_str() {
            "on" | "true" | "1" | "yes" => Some(1.0),
            "off" | "false" | "0" | "no" => Some(0.0),
            _ => None,
        }
    }
    fn plain_of(&self, normalized: f32) -> f32 {
        self.inner.plain_of(normalized)
    }
    fn normalized_of(&self, plain: f32) -> f32 {
        self.inner.normalized_of(plain)
    }
}

/// Implement this for a fieldless enum to use it with [`EnumParam`].
///
/// ```
/// use ichos_params::ParamEnum;
///
/// #[derive(Clone, Copy, PartialEq, Debug)]
/// enum Wave { Sine, Saw }
///
/// impl ParamEnum for Wave {
///     const NAMES: &'static [&'static str] = &["Sine", "Saw"];
///     fn from_index(i: usize) -> Self { [Wave::Sine, Wave::Saw][i] }
///     fn index(self) -> usize { self as usize }
/// }
/// ```
pub trait ParamEnum: Copy + Send + Sync + 'static {
    /// Display names, one per variant, in index order. Must have at least two.
    const NAMES: &'static [&'static str];
    /// Variant for an index in `0..NAMES.len()`.
    fn from_index(index: usize) -> Self;
    fn index(self) -> usize;
}

/// A choice between the variants of an enum.
pub struct EnumParam<E: ParamEnum> {
    inner: IntParam,
    _marker: PhantomData<E>,
}

impl<E: ParamEnum> std::fmt::Debug for EnumParam<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnumParam")
            .field("id", &self.inner.id)
            .field("index", &self.inner.value())
            .finish()
    }
}

impl<E: ParamEnum> EnumParam<E> {
    pub fn new(id: &'static str, name: &'static str, default: E) -> Self {
        let last = E::NAMES.len() as i32 - 1;
        Self {
            inner: IntParam::new(id, name, default.index() as i32, 0..=last),
            _marker: PhantomData,
        }
    }

    /// The IDs it had in earlier versions of the plugin, oldest first. Saved
    /// projects, presets, automation and MIDI links made with them still find
    /// it.
    pub fn renamed_from(mut self, old_ids: &'static [&'static str]) -> Self {
        self.inner = self.inner.renamed_from(old_ids);
        self
    }

    #[inline]
    pub fn value(&self) -> E {
        E::from_index(self.inner.value() as usize)
    }

    pub fn set(&self, value: E) {
        self.inner.set_plain(value.index() as f32);
    }
}

impl<E: ParamEnum> Param for EnumParam<E> {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn old_ids(&self) -> &[&'static str] {
        self.inner.old_ids
    }
    fn hash(&self) -> u32 {
        self.inner.hash()
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn unit(&self) -> &str {
        ""
    }
    fn normalized(&self) -> f32 {
        self.inner.normalized()
    }
    fn set_normalized(&self, normalized: f32) {
        self.inner.set_normalized(normalized);
    }
    fn default_normalized(&self) -> f32 {
        self.inner.default_normalized()
    }
    fn step_count(&self) -> Option<u32> {
        self.inner.step_count()
    }
    fn plain(&self) -> f32 {
        self.inner.plain()
    }
    fn set_plain(&self, plain: f32) {
        self.inner.set_plain(plain);
    }
    fn format_normalized(&self, normalized: f32) -> String {
        let index = self.inner.unnormalize(normalized) as usize;
        E::NAMES[index].to_string()
    }
    fn parse(&self, text: &str) -> Option<f32> {
        let text = text.trim();
        let index = E::NAMES.iter().position(|n| n.eq_ignore_ascii_case(text))?;
        Some(self.inner.normalize(index as i32))
    }
    fn plain_of(&self, normalized: f32) -> f32 {
        self.inner.plain_of(normalized)
    }
    fn normalized_of(&self, plain: f32) -> f32 {
        self.inner.normalized_of(plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Mode {
        A,
        B,
        C,
    }

    impl ParamEnum for Mode {
        const NAMES: &'static [&'static str] = &["Alpha", "Beta", "Gamma"];
        fn from_index(i: usize) -> Self {
            [Mode::A, Mode::B, Mode::C][i]
        }
        fn index(self) -> usize {
            self as usize
        }
    }

    #[test]
    fn int_steps_and_clamps() {
        let p = IntParam::new("v", "Voices", 8, 1..=16);
        assert_eq!(p.step_count(), Some(15));
        p.set_normalized(1.0);
        assert_eq!(p.value(), 16);
        p.set_plain(99.0);
        assert_eq!(p.value(), 16);
        assert_eq!(p.format_normalized(0.0), "1");
        assert_eq!((p.plain_of(0.0), p.plain_of(1.0)), (1.0, 16.0));
        assert_eq!(p.normalized_of(16.0), 1.0);
    }

    #[test]
    fn bool_and_enum() {
        let b = BoolParam::new("on", "On", true);
        assert!(b.value());
        b.set_normalized(0.2);
        assert!(!b.value());
        assert_eq!(b.parse("ON"), Some(1.0));

        let e = EnumParam::new("mode", "Mode", Mode::B);
        assert_eq!(e.value(), Mode::B);
        e.set_normalized(1.0);
        assert_eq!(e.value(), Mode::C);
        assert_eq!(e.format_normalized(0.0), "Alpha");
        assert_eq!(e.parse("gamma"), Some(1.0));
    }
}
