//! COM objects the host provides to VST3 plugins.

#![allow(non_snake_case)]

use crate::ParamChange;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::{Arc, Mutex};
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper};

#[cfg(target_os = "linux")]
use vst3::Steinberg::Linux::*;

fn wide(dst: &mut [TChar], src: &str) {
    let max = dst.len().saturating_sub(1);
    let mut n = 0;
    for (d, u) in dst.iter_mut().zip(src.encode_utf16().take(max)) {
        *d = u as TChar;
        n += 1;
    }
    if let Some(end) = dst.get_mut(n) {
        *end = 0;
    }
}

// ---------- attribute lists and messages (for IConnectionPoint) ----------

#[derive(Clone)]
enum Attr {
    Int(i64),
    Float(f64),
    Text(Vec<TChar>),
    Bytes(Vec<u8>),
}

#[derive(Default)]
pub(crate) struct AttributeList(RefCell<HashMap<String, Attr>>);

impl Class for AttributeList {
    type Interfaces = (IAttributeList,);
}

fn key(id: IAttrID) -> Option<String> {
    (!id.is_null()).then(|| unsafe { CStr::from_ptr(id) }.to_string_lossy().into_owned())
}
type IAttrID = *const c_char;

impl IAttributeListTrait for AttributeList {
    unsafe fn setInt(&self, id: IAttrID, value: int64) -> tresult {
        let Some(k) = key(id) else {
            return kInvalidArgument;
        };
        self.0.borrow_mut().insert(k, Attr::Int(value));
        kResultOk
    }
    unsafe fn getInt(&self, id: IAttrID, value: *mut int64) -> tresult {
        match (
            key(id).and_then(|k| self.0.borrow().get(&k).cloned()),
            value.is_null(),
        ) {
            (Some(Attr::Int(v)), false) => {
                unsafe { *value = v };
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setFloat(&self, id: IAttrID, value: f64) -> tresult {
        let Some(k) = key(id) else {
            return kInvalidArgument;
        };
        self.0.borrow_mut().insert(k, Attr::Float(value));
        kResultOk
    }
    unsafe fn getFloat(&self, id: IAttrID, value: *mut f64) -> tresult {
        match (
            key(id).and_then(|k| self.0.borrow().get(&k).cloned()),
            value.is_null(),
        ) {
            (Some(Attr::Float(v)), false) => {
                unsafe { *value = v };
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setString(&self, id: IAttrID, string: *const TChar) -> tresult {
        let Some(k) = key(id) else {
            return kInvalidArgument;
        };
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut text = Vec::new();
        for i in 0..65_536 {
            let c = unsafe { *string.add(i) };
            text.push(c);
            if c == 0 {
                break;
            }
        }
        self.0.borrow_mut().insert(k, Attr::Text(text));
        kResultOk
    }
    unsafe fn getString(&self, id: IAttrID, string: *mut TChar, size_bytes: uint32) -> tresult {
        match (
            key(id).and_then(|k| self.0.borrow().get(&k).cloned()),
            string.is_null(),
        ) {
            (Some(Attr::Text(t)), false) => {
                let n = (size_bytes as usize / std::mem::size_of::<TChar>()).min(t.len());
                if n == 0 {
                    return kResultFalse;
                }
                unsafe {
                    std::ptr::copy_nonoverlapping(t.as_ptr(), string, n);
                    *string.add(n - 1) = 0;
                }
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setBinary(&self, id: IAttrID, data: *const c_void, size: uint32) -> tresult {
        let Some(k) = key(id) else {
            return kInvalidArgument;
        };
        let bytes = if data.is_null() {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) }.to_vec()
        };
        self.0.borrow_mut().insert(k, Attr::Bytes(bytes));
        kResultOk
    }
    unsafe fn getBinary(
        &self,
        id: IAttrID,
        data: *mut *const c_void,
        size: *mut uint32,
    ) -> tresult {
        let Some(k) = key(id) else {
            return kInvalidArgument;
        };
        let map = self.0.borrow();
        match (map.get(&k), data.is_null() || size.is_null()) {
            (Some(Attr::Bytes(b)), false) => {
                // The pointer stays valid while the list lives and the key isn't replaced.
                unsafe {
                    *data = b.as_ptr().cast();
                    *size = b.len() as u32;
                }
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

pub(crate) struct Message {
    id: RefCell<CString>,
    attributes: ComPtr<IAttributeList>,
}

impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.borrow().as_ptr()
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        if !id.is_null() {
            *self.id.borrow_mut() = unsafe { CStr::from_ptr(id) }.to_owned();
        }
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes.as_ptr()
    }
}

// ---------- the host application ----------

pub(crate) struct HostApplication;

impl Class for HostApplication {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApplication {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        wide(unsafe { &mut *name }, "Ichos");
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        if cid.is_null() || obj.is_null() {
            return kInvalidArgument;
        }
        let cid = unsafe { *cid };
        let unknown = if cid == IMessage_iid {
            let attributes =
                ComWrapper::new(AttributeList::default()).to_com_ptr::<IAttributeList>();
            attributes.and_then(|a| {
                ComWrapper::new(Message {
                    id: RefCell::new(CString::default()),
                    attributes: a,
                })
                .to_com_ptr::<FUnknown>()
            })
        } else if cid == IAttributeList_iid {
            ComWrapper::new(AttributeList::default()).to_com_ptr::<FUnknown>()
        } else {
            None
        };
        match unknown {
            Some(u) => unsafe { ((*(*u.as_ptr()).vtbl).queryInterface)(u.as_ptr(), iid, obj) },
            None => {
                unsafe { *obj = std::ptr::null_mut() };
                kResultFalse
            }
        }
    }
}

// ---------- component handler (edits coming from the plugin's controller) ----------

#[derive(Default)]
pub(crate) struct HandlerState {
    pub changes: Vec<ParamChange>,
    pub restart_flags: i32,
}

pub(crate) struct ComponentHandler(pub Arc<Mutex<HandlerState>>);

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, id: ParamID) -> tresult {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .changes
            .push(ParamChange::Begin(id));
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .changes
            .push(ParamChange::Set(id, value));
        kResultOk
    }
    unsafe fn endEdit(&self, id: ParamID) -> tresult {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .changes
            .push(ParamChange::End(id));
        kResultOk
    }
    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .restart_flags |= flags;
        kResultOk
    }
}

// ---------- streams ----------

pub(crate) struct Stream(pub RefCell<(Vec<u8>, usize)>);

impl Class for Stream {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for Stream {
    unsafe fn read(&self, buffer: *mut c_void, n: int32, read: *mut int32) -> tresult {
        let mut s = self.0.borrow_mut();
        let (data, pos) = &mut *s;
        let count = (n.max(0) as usize).min(data.len() - *pos);
        if count > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(data[*pos..].as_ptr(), buffer as *mut u8, count)
            };
        }
        *pos += count;
        if !read.is_null() {
            unsafe { *read = count as i32 };
        }
        kResultOk
    }
    unsafe fn write(&self, buffer: *mut c_void, n: int32, written: *mut int32) -> tresult {
        let bytes = unsafe { std::slice::from_raw_parts(buffer as *const u8, n.max(0) as usize) };
        let mut s = self.0.borrow_mut();
        let (data, pos) = &mut *s;
        let end = *pos + bytes.len();
        if data.len() < end {
            data.resize(end, 0);
        }
        data[*pos..end].copy_from_slice(bytes);
        *pos = end;
        if !written.is_null() {
            unsafe { *written = n };
        }
        kResultOk
    }
    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let mut s = self.0.borrow_mut();
        let (data, cur) = &mut *s;
        let base = match mode {
            0 => 0,                 // kIBSeekSet
            1 => *cur as i64,       // kIBSeekCur
            2 => data.len() as i64, // kIBSeekEnd
            _ => return kInvalidArgument,
        };
        let new = (base + pos).clamp(0, data.len() as i64);
        *cur = new as usize;
        if !result.is_null() {
            unsafe { *result = new };
        }
        kResultOk
    }
    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if !pos.is_null() {
            unsafe { *pos = self.0.borrow().1 as i64 };
        }
        kResultOk
    }
}

// ---------- events and parameter changes, preallocated for the audio thread ----------

pub(crate) struct EventList(pub RefCell<Vec<Event>>);

impl Class for EventList {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for EventList {
    unsafe fn getEventCount(&self) -> int32 {
        self.0.borrow().len() as i32
    }
    unsafe fn getEvent(&self, index: int32, e: *mut Event) -> tresult {
        match (self.0.borrow().get(index as usize), e.is_null()) {
            (Some(ev), false) => {
                unsafe { *e = *ev };
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }
    unsafe fn addEvent(&self, e: *mut Event) -> tresult {
        let mut list = self.0.borrow_mut();
        if e.is_null() || list.len() == list.capacity() {
            return kResultFalse;
        }
        list.push(unsafe { *e });
        kResultOk
    }
}

pub(crate) const MAX_POINTS: usize = 64;

pub(crate) struct ParamQueue(pub RefCell<(ParamID, Vec<(i32, f64)>)>);

impl Class for ParamQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ParamQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.0.borrow().0
    }
    unsafe fn getPointCount(&self) -> int32 {
        self.0.borrow().1.len() as i32
    }
    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        match (
            self.0.borrow().1.get(index as usize),
            offset.is_null() || value.is_null(),
        ) {
            (Some(&(o, v)), false) => {
                unsafe {
                    *offset = o;
                    *value = v;
                }
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }
    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        let mut q = self.0.borrow_mut();
        if q.1.len() == MAX_POINTS {
            return kResultFalse;
        }
        q.1.push((offset, value));
        if !index.is_null() {
            unsafe { *index = q.1.len() as i32 - 1 };
        }
        kResultOk
    }
}

/// A fixed pool of queues; `used` of them are live this block.
pub(crate) struct ParamChanges {
    pub queues: Vec<(ComPtr<IParamValueQueue>, ComWrapper<ParamQueue>)>,
    pub used: RefCell<usize>,
}

impl Class for ParamChanges {
    type Interfaces = (IParameterChanges,);
}

impl ParamChanges {
    pub fn new(capacity: usize) -> Self {
        let queues = (0..capacity)
            .map(|_| {
                let q = ComWrapper::new(ParamQueue(RefCell::new((
                    0,
                    Vec::with_capacity(MAX_POINTS),
                ))));
                (q.to_com_ptr::<IParamValueQueue>().expect("queue"), q)
            })
            .collect();
        Self {
            queues,
            used: RefCell::new(0),
        }
    }

    pub fn clear(&self) {
        *self.used.borrow_mut() = 0;
    }

    /// Adds a point for `id`, reusing its queue if it has one this block.
    pub fn add(&self, id: ParamID, offset: i32, value: f64) {
        let used = *self.used.borrow();
        if let Some((_, q)) = self.queues[..used]
            .iter()
            .find(|(_, q)| q.0.borrow().0 == id)
        {
            let mut q = q.0.borrow_mut();
            if q.1.len() < MAX_POINTS {
                q.1.push((offset, value));
            }
            return;
        }
        if let Some((_, q)) = self.queues.get(used) {
            let mut q = q.0.borrow_mut();
            q.0 = id;
            q.1.clear();
            q.1.push((offset, value));
            *self.used.borrow_mut() = used + 1;
        }
    }

    /// The last value of every queue used this block.
    pub fn last_values(&self, mut f: impl FnMut(ParamID, f64)) {
        for (_, q) in &self.queues[..*self.used.borrow()] {
            let q = q.0.borrow();
            if let Some(&(_, v)) = q.1.last() {
                f(q.0, v);
            }
        }
    }
}

impl IParameterChangesTrait for ParamChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        *self.used.borrow() as i32
    }
    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        let used = *self.used.borrow();
        if index < 0 || index as usize >= used {
            return std::ptr::null_mut();
        }
        self.queues[index as usize].0.as_ptr()
    }
    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        if id.is_null() {
            return std::ptr::null_mut();
        }
        let id = unsafe { *id };
        let used = *self.used.borrow();
        let existing = self.queues[..used]
            .iter()
            .position(|(_, q)| q.0.borrow().0 == id);
        let slot = match existing {
            Some(i) => i,
            None if used < self.queues.len() => {
                let mut q = self.queues[used].1.0.borrow_mut();
                q.0 = id;
                q.1.clear();
                *self.used.borrow_mut() = used + 1;
                used
            }
            None => return std::ptr::null_mut(),
        };
        if !index.is_null() {
            unsafe { *index = slot as i32 };
        }
        self.queues[slot].0.as_ptr()
    }
}

// ---------- the editor's frame (and, on Linux, the run loop) ----------

#[cfg(target_os = "linux")]
#[derive(Default)]
pub(crate) struct RunLoopState {
    pub timers: Vec<(ComPtr<ITimerHandler>, u64, std::time::Instant)>,
    pub fds: Vec<(ComPtr<IEventHandler>, i32)>,
}

pub(crate) struct PlugFrame {
    #[cfg(target_os = "linux")]
    pub run_loop: Arc<Mutex<RunLoopState>>,
}

#[cfg(target_os = "linux")]
impl Class for PlugFrame {
    type Interfaces = (IPlugFrame, IRunLoop);
}

#[cfg(not(target_os = "linux"))]
impl Class for PlugFrame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, view: *mut IPlugView, size: *mut ViewRect) -> tresult {
        // We don't own a resizable window here; accept the size so the plugin lays out.
        if let (Some(view), false) = (unsafe { ComRef::from_raw(view) }, size.is_null()) {
            unsafe { view.onSize(size) };
            kResultOk
        } else {
            kInvalidArgument
        }
    }
}

#[cfg(target_os = "linux")]
impl IRunLoopTrait for PlugFrame {
    unsafe fn registerEventHandler(
        &self,
        handler: *mut IEventHandler,
        fd: FileDescriptor,
    ) -> tresult {
        let Some(h) = (unsafe { ComRef::from_raw(handler) }) else {
            return kInvalidArgument;
        };
        self.run_loop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fds
            .push((h.to_com_ptr(), fd));
        kResultOk
    }
    unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
        self.run_loop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .fds
            .retain(|(h, _)| h.as_ptr() != handler);
        kResultOk
    }
    unsafe fn registerTimer(&self, handler: *mut ITimerHandler, ms: TimerInterval) -> tresult {
        let Some(h) = (unsafe { ComRef::from_raw(handler) }) else {
            return kInvalidArgument;
        };
        self.run_loop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .timers
            .push((h.to_com_ptr(), ms.max(1), std::time::Instant::now()));
        kResultOk
    }
    unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
        self.run_loop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .timers
            .retain(|(h, _, _)| h.as_ptr() != handler);
        kResultOk
    }
}

/// Runs due timers and ready file descriptors. Main thread.
#[cfg(target_os = "linux")]
pub(crate) fn pump(state: &Arc<Mutex<RunLoopState>>) {
    // Collect first: handlers may (un)register while being called.
    let (due, ready) = {
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        let mut due = Vec::new();
        for (h, ms, last) in &mut s.timers {
            if now.duration_since(*last).as_millis() as u64 >= *ms {
                *last = now;
                due.push(h.clone());
            }
        }
        let mut polls: Vec<libc::pollfd> = s
            .fds
            .iter()
            .map(|(_, fd)| libc::pollfd {
                fd: *fd,
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        let mut ready = Vec::new();
        if !polls.is_empty() && unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as _, 0) } > 0 {
            for (p, (h, fd)) in polls.iter().zip(&s.fds) {
                if p.revents & libc::POLLIN != 0 {
                    ready.push((h.clone(), *fd));
                }
            }
        }
        (due, ready)
    };
    for h in due {
        unsafe { h.onTimer() };
    }
    for (h, fd) in ready {
        unsafe { h.onFDIsSet(fd) };
    }
}
