//! VST3 note expressions: the type list advertised to hosts and conversion
//! between VST3's normalized values and Ichos's plain ones.

use crate::component::Component;
use crate::util::{copy_wstr, read_wstr};
use ichos_core::{NoteExpression, Plugin};
use vst3::Steinberg::Vst::NoteExpressionTypeIDs_::*;
use vst3::Steinberg::Vst::NoteExpressionTypeInfo_::NoteExpressionTypeFlags_::*;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;

/// The expressions offered over VST3. Pressure arrives as poly-pressure events.
const TYPES: [NoteExpression; 6] = [
    NoteExpression::Volume,
    NoteExpression::Pan,
    NoteExpression::Tuning,
    NoteExpression::Vibrato,
    NoteExpression::Expression,
    NoteExpression::Brightness,
];

pub(crate) fn from_type_id(id: NoteExpressionTypeID) -> Option<NoteExpression> {
    TYPES.into_iter().find(|e| to_type_id(*e) == Some(id))
}

pub(crate) fn to_type_id(e: NoteExpression) -> Option<NoteExpressionTypeID> {
    let id = match e {
        NoteExpression::Volume => kVolumeTypeID,
        NoteExpression::Pan => kPanTypeID,
        NoteExpression::Tuning => kTuningTypeID,
        NoteExpression::Vibrato => kVibratoTypeID,
        NoteExpression::Expression => kExpressionTypeID,
        NoteExpression::Brightness => kBrightnessTypeID,
        NoteExpression::Pressure => return None,
    };
    Some(id as NoteExpressionTypeID)
}

/// VST3 normalized (`0..=1`) to the plain value of [`NoteExpression::range`].
/// Volume is `4 × n` (0.25 is unity); tuning is ±120 semitones around 0.5.
pub(crate) fn to_plain(e: NoteExpression, n: f64) -> f32 {
    let n = n.clamp(0.0, 1.0) as f32;
    let r = e.range();
    match e {
        NoteExpression::Tuning => (n - 0.5) * 240.0,
        _ => r.start() + n * (r.end() - r.start()),
    }
}

pub(crate) fn to_normalized(e: NoteExpression, plain: f32) -> f64 {
    let r = e.range();
    let plain = plain.clamp(*r.start(), *r.end());
    match e {
        NoteExpression::Tuning => (plain / 240.0 + 0.5) as f64,
        _ => ((plain - r.start()) / (r.end() - r.start())) as f64,
    }
}

fn names(e: NoteExpression) -> (&'static str, &'static str, &'static str) {
    match e {
        NoteExpression::Volume => ("Volume", "Vol", "dB"),
        NoteExpression::Pan => ("Pan", "Pan", ""),
        NoteExpression::Tuning => ("Tuning", "Tun", "st"),
        NoteExpression::Vibrato => ("Vibrato", "Vib", ""),
        NoteExpression::Expression => ("Expression", "Expr", ""),
        NoteExpression::Brightness => ("Brightness", "Brt", ""),
        NoteExpression::Pressure => ("Pressure", "Prs", ""),
    }
}

fn format(e: NoteExpression, plain: f32) -> String {
    match e {
        NoteExpression::Volume if plain <= 0.0 => "-inf".into(),
        NoteExpression::Volume => format!("{:.1}", 20.0 * plain.log10()),
        NoteExpression::Tuning => format!("{plain:+.2}"),
        _ => format!("{plain:.2}"),
    }
}

fn parse(e: NoteExpression, text: &str) -> Option<f32> {
    let text = text.trim();
    let v: f32 = match e {
        NoteExpression::Volume if text.eq_ignore_ascii_case("-inf") => 0.0,
        NoteExpression::Volume => {
            let db: f32 = text.trim_end_matches("dB").trim().parse().ok()?;
            10f32.powf(db / 20.0)
        }
        _ => text.trim_end_matches("st").trim().parse().ok()?,
    };
    let r = e.range();
    (v.is_finite() && r.contains(&v)).then_some(v)
}

impl<P: Plugin> Component<P> {
    fn expression_at(index: i32) -> Option<NoteExpression> {
        if !P::INFO.note_expressions {
            return None;
        }
        usize::try_from(index)
            .ok()
            .and_then(|i| TYPES.get(i).copied())
    }

    fn expression_of(bus: int32, id: NoteExpressionTypeID) -> Option<NoteExpression> {
        (P::INFO.note_expressions && bus == 0)
            .then(|| from_type_id(id))
            .flatten()
    }
}

impl<P: Plugin> INoteExpressionControllerTrait for Component<P> {
    unsafe fn getNoteExpressionCount(&self, bus: int32, _channel: int16) -> int32 {
        if P::INFO.note_expressions && bus == 0 {
            TYPES.len() as int32
        } else {
            0
        }
    }

    unsafe fn getNoteExpressionInfo(
        &self,
        bus: int32,
        _channel: int16,
        index: int32,
        info: *mut NoteExpressionTypeInfo,
    ) -> tresult {
        let (Some(e), false, 0) = (Self::expression_at(index), info.is_null(), bus) else {
            return kInvalidArgument;
        };
        let info = unsafe { &mut *info };
        let (title, short, units) = names(e);
        info.typeId = to_type_id(e).unwrap_or(kInvalidTypeID as NoteExpressionTypeID);
        copy_wstr(title, &mut info.title);
        copy_wstr(short, &mut info.shortTitle);
        copy_wstr(units, &mut info.units);
        info.unitId = -1;
        info.valueDesc = NoteExpressionValueDescription {
            defaultValue: to_normalized(e, e.default_value()),
            minimum: 0.0,
            maximum: 1.0,
            stepCount: 0,
        };
        info.associatedParameterId = u32::MAX;
        info.flags = if matches!(e, NoteExpression::Tuning | NoteExpression::Pan) {
            kIsBipolar as int32
        } else {
            0
        };
        kResultOk
    }

    unsafe fn getNoteExpressionStringByValue(
        &self,
        bus: int32,
        _channel: int16,
        id: NoteExpressionTypeID,
        value: NoteExpressionValue,
        string: *mut String128,
    ) -> tresult {
        let (Some(e), false) = (Self::expression_of(bus, id), string.is_null()) else {
            return kInvalidArgument;
        };
        copy_wstr(&format(e, to_plain(e, value)), unsafe { &mut *string });
        kResultOk
    }

    unsafe fn getNoteExpressionValueByString(
        &self,
        bus: int32,
        _channel: int16,
        id: NoteExpressionTypeID,
        string: *const TChar,
        value: *mut NoteExpressionValue,
    ) -> tresult {
        let (Some(e), false) = (Self::expression_of(bus, id), value.is_null()) else {
            return kInvalidArgument;
        };
        match unsafe { read_wstr(string) }.and_then(|s| parse(e, &s)) {
            Some(v) => {
                unsafe { *value = to_normalized(e, v) };
                kResultOk
            }
            None => kResultFalse,
        }
    }
}

/// Which expression each of an MPE controller's movements is. Hosts that read
/// MPE themselves ask; pressure arrives as poly pressure events.
impl<P: Plugin> INoteExpressionPhysicalUIMappingTrait for Component<P> {
    unsafe fn getPhysicalUIMapping(
        &self,
        bus: int32,
        _channel: int16,
        list: *mut PhysicalUIMapList,
    ) -> tresult {
        if !P::INFO.note_expressions || bus != 0 || list.is_null() {
            return kResultFalse;
        }
        let list = unsafe { &*list };
        if list.map.is_null() {
            return kInvalidArgument;
        }
        let maps = unsafe { std::slice::from_raw_parts_mut(list.map, list.count as usize) };
        for map in maps {
            let e = match map.physicalUITypeID as PhysicalUITypeIDs {
                PhysicalUITypeIDs_::kPUIXMovement => Some(NoteExpression::Tuning),
                PhysicalUITypeIDs_::kPUIYMovement => Some(NoteExpression::Brightness),
                _ => None,
            };
            let id = e.and_then(to_type_id);
            map.noteExpressionTypeID = id.unwrap_or(kInvalidTypeID as NoteExpressionTypeID);
        }
        kResultOk
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_round_trip() {
        for e in TYPES {
            for n in [0.0, 0.25, 0.5, 0.8, 1.0] {
                let back = to_normalized(e, to_plain(e, n));
                assert!((back - n).abs() < 1e-6, "{e:?} {n}");
            }
            assert_eq!(from_type_id(to_type_id(e).unwrap()), Some(e));
        }
        assert_eq!(to_plain(NoteExpression::Tuning, 0.5), 0.0);
        assert_eq!(to_plain(NoteExpression::Volume, 0.25), 1.0);
        assert_eq!(parse(NoteExpression::Volume, "0.0 dB"), Some(1.0));
        assert_eq!(format(NoteExpression::Tuning, 2.0), "+2.00");
    }
}
