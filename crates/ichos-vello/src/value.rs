//! What a control changes: a plugin parameter, or a plain number.
//!
//! Every value control ([`Knob`](crate::Knob), [`Fader`](crate::Fader) and
//! the rest) takes a [`Binding`]. Bound to a parameter, its edits go to the
//! host as automation gestures and undo steps, and right-clicking it opens
//! the parameter menu. Bound to an `f32` (a zoom level, a value in your
//! own state), it changes that directly, in the range and on the
//! [`Scale`] you give.

use ichos_core::GuiHost;
use ichos_params::Param;
use std::ops::RangeInclusive;

/// How a range maps onto a control's travel.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Scale {
    #[default]
    Linear,
    /// Logarithmic, for frequency and time. The range must be above 0.
    Log,
    /// `travel = t^(1/exp)`: exponents above 1 give more resolution near the
    /// bottom.
    Power(f32),
}

impl Scale {
    /// `v`'s position in `range`, from 0 to 1.
    pub fn to_norm(self, v: f32, range: &RangeInclusive<f32>) -> f32 {
        let (lo, hi) = (*range.start(), *range.end());
        if hi == lo {
            return 0.0;
        }
        let t = match self {
            Scale::Linear => (v - lo) / (hi - lo),
            Scale::Log => {
                let (lo, hi, v) = (lo.max(1e-9), hi.max(1e-9), v.max(1e-9));
                (v / lo).ln() / (hi / lo).ln()
            }
            Scale::Power(e) => ((v - lo) / (hi - lo)).clamp(0.0, 1.0).powf(1.0 / e),
        };
        t.clamp(0.0, 1.0)
    }

    /// The value at position `t` (0 to 1) in `range`.
    pub fn from_norm(self, t: f32, range: &RangeInclusive<f32>) -> f32 {
        let (lo, hi) = (*range.start(), *range.end());
        let t = t.clamp(0.0, 1.0);
        match self {
            Scale::Linear => lo + (hi - lo) * t,
            Scale::Log => {
                let (lo, hi) = (lo.max(1e-9), hi.max(1e-9));
                lo * (hi / lo).powf(t)
            }
            Scale::Power(e) => lo + (hi - lo) * t.powf(e),
        }
    }
}

/// A range and how a control travels along it.
#[derive(Clone, Debug, PartialEq)]
pub struct Range {
    pub range: RangeInclusive<f32>,
    pub scale: Scale,
    /// Where double-click or Alt-click resets to.
    pub default: Option<f32>,
    /// Values are rounded to multiples of this.
    pub step: Option<f32>,
}

impl Range {
    pub fn new(range: RangeInclusive<f32>) -> Self {
        Self {
            range,
            scale: Scale::Linear,
            default: None,
            step: None,
        }
    }

    pub fn norm(&self, v: f32) -> f32 {
        self.scale.to_norm(v, &self.range)
    }

    pub fn denorm(&self, t: f32) -> f32 {
        let v = self.scale.from_norm(t, &self.range);
        match self.step.filter(|s| *s > 0.0) {
            Some(s) => (v / s).round() * s,
            None => v,
        }
    }
}

/// What a value control changes.
pub enum Binding<'a> {
    /// A plugin parameter, through the host.
    Param(&'a dyn Param),
    /// A number of your own.
    Value { value: &'a mut f32, range: Range },
}

impl std::fmt::Debug for Binding<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Binding::Param(p) => f.debug_tuple("Param").field(&p.id()).finish(),
            Binding::Value { value, range } => f
                .debug_struct("Value")
                .field("value", value)
                .field("range", range)
                .finish(),
        }
    }
}

impl<'a> From<&'a dyn Param> for Binding<'a> {
    fn from(p: &'a dyn Param) -> Self {
        Binding::Param(p)
    }
}

impl<'a, P: Param> From<&'a P> for Binding<'a> {
    fn from(p: &'a P) -> Self {
        Binding::Param(p)
    }
}

impl<'a> Binding<'a> {
    /// A number of your own in `range`, linear unless you change the scale.
    pub fn value(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Binding::Value {
            value,
            range: Range::new(range),
        }
    }

    /// The parameter, if it's bound to one.
    pub fn param(&self) -> Option<&'a dyn Param> {
        match self {
            Binding::Param(p) => Some(*p),
            Binding::Value { .. } => None,
        }
    }

    pub(crate) fn range_mut(&mut self) -> Option<&mut Range> {
        match self {
            Binding::Param(_) => None,
            Binding::Value { range, .. } => Some(range),
        }
    }

    /// The value's position, from 0 to 1.
    pub fn normalized(&self) -> f32 {
        match self {
            Binding::Param(p) => p.normalized(),
            Binding::Value { value, range } => range.norm(**value),
        }
    }

    /// The reset position, from 0 to 1.
    pub fn default_normalized(&self) -> f32 {
        match self {
            Binding::Param(p) => p.default_normalized(),
            Binding::Value { value, range } => range.norm(range.default.unwrap_or(**value)),
        }
    }

    /// How many steps the range has, for stepped values.
    pub fn step_count(&self) -> Option<u32> {
        match self {
            Binding::Param(p) => p.step_count().filter(|&n| n > 0),
            Binding::Value { .. } => None,
        }
    }

    /// `t` snapped to the steps, if there are any.
    pub fn snap(&self, t: f32) -> f32 {
        match self.step_count() {
            Some(n) => (t * n as f32).round() / n as f32,
            None => t,
        }
    }

    /// The value itself, in its own units: a parameter's plain value.
    pub fn plain(&self) -> f32 {
        match self {
            Binding::Param(p) => p.plain(),
            Binding::Value { value, .. } => **value,
        }
    }

    /// Where `plain` (in the value's own units) sits, from 0 to 1.
    pub fn normalized_of(&self, plain: f32) -> f32 {
        match self {
            Binding::Param(p) => p.normalized_of(plain),
            Binding::Value { range, .. } => range.norm(plain),
        }
    }

    /// The value as text: the parameter's own formatting with its unit, or
    /// [`format_value`].
    pub fn text(&self) -> String {
        match self {
            Binding::Param(p) => p.format_normalized(p.normalized()),
            Binding::Value { value, .. } => format_value(**value),
        }
    }

    /// The value at position `t`, in its own units.
    pub fn plain_at(&self, t: f32) -> f32 {
        match self {
            Binding::Param(p) => p.plain_of(t),
            Binding::Value { range, .. } => range.denorm(t),
        }
    }

    /// The value at position `t` as text.
    pub fn text_at(&self, t: f32) -> String {
        match self {
            Binding::Param(p) => p.format_normalized(t),
            Binding::Value { range, .. } => format_value(range.denorm(t)),
        }
    }

    pub(crate) fn begin(&self, host: &dyn GuiHost) {
        if let Binding::Param(p) = self {
            host.begin_edit(*p);
        }
    }

    /// Sets the position to `t`; returns whether the value changed.
    pub(crate) fn set(&mut self, host: &dyn GuiHost, t: f32) -> bool {
        match self {
            Binding::Param(p) => {
                if t == p.normalized() {
                    return false;
                }
                host.set_param(*p, t);
                true
            }
            Binding::Value { value, range } => {
                let v = range.denorm(t);
                if v == **value {
                    return false;
                }
                **value = v;
                true
            }
        }
    }

    pub(crate) fn end(&self, host: &dyn GuiHost) {
        if let Binding::Param(p) = self {
            host.end_edit(*p);
        }
    }

    /// Sets the position to `t` as one complete gesture, if that changes it.
    pub(crate) fn set_once(&mut self, host: &dyn GuiHost, t: f32) -> bool {
        if t == self.normalized() {
            return false;
        }
        self.begin(host);
        let changed = self.set(host, t);
        self.end(host);
        changed
    }
}

/// What an on/off control changes: a parameter (on above halfway), or a
/// `bool` of your own.
pub enum Flag<'a> {
    Param(&'a dyn Param),
    Bool(&'a mut bool),
}

impl std::fmt::Debug for Flag<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Flag::Param(p) => f.debug_tuple("Param").field(&p.id()).finish(),
            Flag::Bool(b) => f.debug_tuple("Bool").field(b).finish(),
        }
    }
}

impl<'a> From<&'a mut bool> for Flag<'a> {
    fn from(b: &'a mut bool) -> Self {
        Flag::Bool(b)
    }
}

impl<'a> From<&'a dyn Param> for Flag<'a> {
    fn from(p: &'a dyn Param) -> Self {
        Flag::Param(p)
    }
}

impl<'a, P: Param> From<&'a P> for Flag<'a> {
    fn from(p: &'a P) -> Self {
        Flag::Param(p)
    }
}

impl<'a> Flag<'a> {
    pub fn is_on(&self) -> bool {
        match self {
            Flag::Param(p) => p.normalized() >= 0.5,
            Flag::Bool(b) => **b,
        }
    }

    pub fn param(&self) -> Option<&'a dyn Param> {
        match self {
            Flag::Param(p) => Some(*p),
            Flag::Bool(_) => None,
        }
    }

    /// Turns it on or off as one complete edit; returns whether it changed.
    pub(crate) fn set(&mut self, host: &dyn GuiHost, on: bool) -> bool {
        if on == self.is_on() {
            return false;
        }
        match self {
            Flag::Param(p) => Binding::Param(*p).set_once(host, if on { 1.0 } else { 0.0 }),
            Flag::Bool(b) => {
                **b = on;
                true
            }
        }
    }

    pub(crate) fn toggle(&mut self, host: &dyn GuiHost) -> bool {
        let on = !self.is_on();
        self.set(host, on)
    }
}

/// What a choice control changes: a stepped parameter (an `EnumParam` or
/// `IntParam`), or an index of your own into a list of options.
pub enum Choice<'a> {
    Param(&'a dyn Param),
    Index {
        selected: &'a mut usize,
        options: &'a [&'a str],
    },
}

impl std::fmt::Debug for Choice<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Choice::Param(p) => f.debug_tuple("Param").field(&p.id()).finish(),
            Choice::Index { selected, options } => f
                .debug_struct("Index")
                .field("selected", selected)
                .field("options", options)
                .finish(),
        }
    }
}

impl<'a> From<&'a dyn Param> for Choice<'a> {
    fn from(p: &'a dyn Param) -> Self {
        Choice::Param(p)
    }
}

impl<'a, P: Param> From<&'a P> for Choice<'a> {
    fn from(p: &'a P) -> Self {
        Choice::Param(p)
    }
}

impl<'a> Choice<'a> {
    /// An index of your own into `options`.
    pub fn index(selected: &'a mut usize, options: &'a [&'a str]) -> Self {
        Choice::Index { selected, options }
    }

    pub fn param(&self) -> Option<&'a dyn Param> {
        match self {
            Choice::Param(p) => Some(*p),
            Choice::Index { .. } => None,
        }
    }

    /// How many options there are.
    pub fn len(&self) -> usize {
        match self {
            Choice::Param(p) => p.step_count().unwrap_or(1) as usize + 1,
            Choice::Index { options, .. } => options.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The option chosen.
    pub fn selected(&self) -> usize {
        match self {
            Choice::Param(p) => {
                let steps = p.step_count().unwrap_or(1).max(1) as f32;
                (p.normalized() * steps).round() as usize
            }
            Choice::Index { selected, .. } => **selected,
        }
    }

    /// Option `i`'s text.
    pub fn label(&self, i: usize) -> String {
        match self {
            Choice::Param(p) => p.format_normalized(self.position(i)),
            Choice::Index { options, .. } => options.get(i).copied().unwrap_or_default().to_owned(),
        }
    }

    fn position(&self, i: usize) -> f32 {
        let steps = (self.len().max(2) - 1) as f32;
        i as f32 / steps
    }

    /// Chooses option `i` as one complete edit; returns whether that
    /// changed it.
    pub(crate) fn select(&mut self, host: &dyn GuiHost, i: usize) -> bool {
        let i = i.min(self.len().saturating_sub(1));
        if i == self.selected() {
            return false;
        }
        let t = self.position(i);
        match self {
            Choice::Param(p) => Binding::Param(*p).set_once(host, t),
            Choice::Index { selected, .. } => {
                **selected = i;
                true
            }
        }
    }
}

/// Default number formatting: whole numbers when large, otherwise one or two
/// decimals.
pub fn format_value(v: f32) -> String {
    let a = v.abs();
    if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// A frequency as "40 Hz", "1.2 kHz" or "10 kHz".
pub fn format_hz(f: f32) -> String {
    if f >= 10_000.0 {
        format!("{:.0} kHz", f / 1000.0)
    } else if f >= 1000.0 {
        format!("{:.1} kHz", f / 1000.0)
    } else {
        format!("{f:.0} Hz")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_round_trip() {
        let r = -60.0..=12.0;
        for v in [-60.0, -24.0, 0.0, 12.0] {
            let n = Scale::Linear.to_norm(v, &r);
            assert!((Scale::Linear.from_norm(n, &r) - v).abs() < 1e-4);
        }
    }

    #[test]
    fn log_midpoint_is_geometric_mean() {
        let r = 20.0..=20_000.0;
        let mid = Scale::Log.from_norm(0.5, &r);
        assert!((mid - (20.0f32 * 20_000.0).sqrt()).abs() < 0.5);
    }

    #[test]
    fn formatting() {
        assert_eq!(format_hz(40.0), "40 Hz");
        assert_eq!(format_hz(10_000.0), "10 kHz");
        assert_eq!(format_hz(2500.0), "2.5 kHz");
        assert_eq!(format_value(150.4), "150");
        assert_eq!(format_value(1.234), "1.23");
    }

    #[test]
    fn a_value_binding_changes_its_number() {
        let host = crate::testing::Recorder::default();
        let mut v = 0.0;
        let mut b = Binding::value(&mut v, 0.0..=10.0);
        assert!(b.set_once(&host, 0.5));
        assert!(!b.set_once(&host, 0.5));
        assert_eq!(v, 5.0);
    }
}
