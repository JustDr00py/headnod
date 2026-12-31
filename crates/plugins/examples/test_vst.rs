//! VST3 plugins for the tests: a volume whose settings live in another object than its sound, and a tone.
#![allow(non_snake_case, non_upper_case_globals)]
use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void};
use std::ptr::null_mut;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use vst3::Steinberg::Linux::*;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComRef, ComWrapper, uid};

const VOLUME: TUID = uid(0x48454144, 0x4E4F4454, 0x45535431, 0x564F4C55);
const TONE: TUID = uid(0x48454144, 0x4E4F4454, 0x45535431, 0x544F4E45);
/// The same tone with a controller, which says what a keyboard's wheels move.
const WHEELED: TUID = uid(0x48454144, 0x4E4F4454, 0x45535431, 0x57484545);
const CONTROLLER: TUID = uid(0x48454144, 0x4E4F4454, 0x45535431, 0x434F4E54);

const LEVEL: u32 = 7;
/// Has four steps. The last delays the sound by 480 frames.
const MODE: u32 = 3;
/// What the component told the controller.
const TOLD: u32 = 5;
const METER: u32 = 9;
const WHEEL: u32 = 100;
/// Hidden from the host's list.
const BEND: u32 = 101;

fn narrow(from: &str, to: &mut [c_char]) {
    to.iter_mut().zip(from.bytes()).for_each(|(t, f)| *t = f as c_char);
}
fn wide(from: &str, to: &mut [TChar]) {
    to.iter_mut().zip(from.encode_utf16()).for_each(|(t, f)| *t = f as TChar);
}

struct Component {
    tone: bool,
    controlled: bool,
    level: AtomicU64,
    /// 0.5 in the middle.
    bend: AtomicU64,
    mode: AtomicU64,
    host: RefCell<Option<ComPtr<IHostApplication>>>,
    other: RefCell<Option<ComPtr<IConnectionPoint>>>,
    line: RefCell<Vec<[f32; 2]>>,
    at: Cell<usize>,
    key: Cell<Option<(i16, f32)>>,
    phase: Cell<f64>,
}

impl Class for Component {
    type Interfaces = (IComponent, IAudioProcessor, IConnectionPoint);
}

impl Component {
    fn new(tone: bool, controlled: bool) -> Self {
        Self {
            tone, controlled, level: AtomicU64::new(1f64.to_bits()), bend: AtomicU64::new(0.5f64.to_bits()), mode: AtomicU64::new(0), host: RefCell::default(), other: RefCell::default(),
            line: RefCell::new(vec![[0.0; 2]; 480]), at: Cell::new(0), key: Cell::new(None), phase: Cell::new(0.0),
        }
    }
    fn late(&self) -> bool {
        f64::from_bits(self.mode.load(Relaxed)) == 1.0
    }
}

// SAFETY, for all of this file: the host keeps to the rules of VST3.
impl IPluginBaseTrait for Component {
    unsafe fn initialize(&self, context: *mut FUnknown) -> tresult {
        self.host.replace(unsafe { ComRef::from_raw(context) }.and_then(|c| c.cast()));
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        self.host.replace(None);
        kResultOk
    }
}

impl IConnectionPointTrait for Component {
    unsafe fn connect(&self, other: *mut IConnectionPoint) -> tresult {
        self.other.replace(unsafe { ComRef::from_raw(other) }.map(|o| o.to_com_ptr()));
        kResultOk
    }
    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        self.other.replace(None);
        kResultOk
    }
    unsafe fn notify(&self, _: *mut IMessage) -> tresult {
        kResultFalse
    }
}

impl IComponentTrait for Component {
    unsafe fn getControllerClassId(&self, id: *mut TUID) -> tresult {
        if !self.controlled {
            return kNotImplemented;
        }
        unsafe { *id = CONTROLLER };
        kResultOk
    }
    unsafe fn setIoMode(&self, _: IoMode) -> tresult {
        kNotImplemented
    }
    unsafe fn getBusCount(&self, kind: MediaType, direction: BusDirection) -> i32 {
        let input = direction == BusDirections_::kInput as i32;
        // The volume has a second input, which nobody uses.
        if kind == MediaTypes_::kEvent as i32 { (self.tone && input) as i32 } else if !input { 1 } else if self.tone { 0 } else { 2 }
    }
    unsafe fn getBusInfo(&self, kind: MediaType, direction: BusDirection, index: i32, info: *mut BusInfo) -> tresult {
        let info = unsafe { &mut *info };
        (info.mediaType, info.direction, info.channelCount) = (kind, direction, 2);
        info.busType = if index == 0 { BusTypes_::kMain } else { BusTypes_::kAux } as i32;
        kResultOk
    }
    unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }
    unsafe fn activateBus(&self, _: MediaType, _: BusDirection, _: i32, _: TBool) -> tresult {
        kResultOk
    }
    unsafe fn setActive(&self, on: TBool) -> tresult {
        self.line.borrow_mut().fill([0.0; 2]);
        let (host, other) = (self.host.borrow(), self.other.borrow());
        if let (1, Some(host), Some(other)) = (on, &*host, &*other) {
            unsafe {
                let mut made = null_mut();
                let mut id = IMessage_iid;
                host.createInstance(&mut id, &mut { IMessage_iid }, &mut made);
                let message = ComPtr::from_raw(made.cast::<IMessage>()).unwrap();
                message.setMessageID(c"hello".as_ptr());
                let list = ComRef::from_raw(message.getAttributes()).unwrap();
                list.setFloat(c"told".as_ptr(), 0.5);
                list.setBinary(c"bytes".as_ptr(), [1u8, 2, 3].as_ptr().cast(), 3);
                other.notify(message.as_ptr());
            }
        }
        kResultOk
    }
    unsafe fn setState(&self, stream: *mut IBStream) -> tresult {
        let Some(values) = (unsafe { read(stream) }) else { return kResultFalse };
        self.level.store(values[0].to_bits(), Relaxed);
        self.mode.store(values[1].to_bits(), Relaxed);
        kResultOk
    }
    unsafe fn getState(&self, stream: *mut IBStream) -> tresult {
        unsafe { write(stream, [&self.level, &self.mode].map(|v| f64::from_bits(v.load(Relaxed)))) }
    }
}

unsafe fn read(stream: *mut IBStream) -> Option<[f64; 2]> {
    let (mut bytes, mut done) = ([[0u8; 8]; 2], 0);
    unsafe { ComRef::from_raw(stream)?.read(bytes.as_mut_ptr().cast(), 16, &mut done) };
    (done == 16).then(|| bytes.map(f64::from_le_bytes))
}
unsafe fn write(stream: *mut IBStream, values: [f64; 2]) -> tresult {
    let mut bytes = values.map(f64::to_le_bytes);
    unsafe { ComRef::from_raw(stream).unwrap().write(bytes.as_mut_ptr().cast(), 16, null_mut()) }
}

impl IAudioProcessorTrait for Component {
    unsafe fn setBusArrangements(&self, _: *mut SpeakerArrangement, inputs: i32, outputs: *mut SpeakerArrangement, _: i32) -> tresult {
        let right = inputs == if self.tone { 0 } else { 2 } && unsafe { *outputs } == SpeakerArr::kStereo;
        if right { kResultOk } else { kResultFalse }
    }
    unsafe fn getBusArrangement(&self, _: BusDirection, _: i32, to: *mut SpeakerArrangement) -> tresult {
        unsafe { *to = SpeakerArr::kStereo };
        kResultOk
    }
    unsafe fn canProcessSampleSize(&self, _: i32) -> tresult {
        kResultOk
    }
    unsafe fn getLatencySamples(&self) -> u32 {
        if self.late() { 480 } else { 0 }
    }
    unsafe fn setupProcessing(&self, _: *mut ProcessSetup) -> tresult {
        kResultOk
    }
    unsafe fn setProcessing(&self, _: TBool) -> tresult {
        kNotImplemented
    }
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        unsafe {
            let data = &*data;
            let mut changes = vec![];
            let lists = ComRef::from_raw(data.inputParameterChanges).unwrap();
            for i in 0..lists.getParameterCount() {
                let q = ComRef::from_raw(lists.getParameterData(i)).unwrap();
                for j in 0..q.getPointCount() {
                    let (mut at, mut value) = (0, 0.0);
                    q.getPoint(j, &mut at, &mut value);
                    changes.push((at, q.getParameterId(), value));
                }
            }
            changes.sort_by_key(|c| c.0);
            let events = ComRef::from_raw(data.inputEvents).unwrap();
            let out = std::slice::from_raw_parts((*data.outputs).__field0.channelBuffers32, 2);
            let mut loudest = 0.0f32;
            for i in 0..data.numSamples {
                for c in changes.iter().filter(|c| c.0 == i) {
                    match c.1 { LEVEL => &self.level, BEND => &self.bend, _ => &self.mode }.store(c.2.to_bits(), Relaxed);
                }
                for e in 0..events.getEventCount() {
                    let mut event: Event = std::mem::zeroed();
                    events.getEvent(e, &mut event);
                    if event.sampleOffset == i {
                        let on = event.r#type == Event_::EventTypes_::kNoteOnEvent as u16;
                        self.key.set(on.then_some((event.__field0.noteOn.pitch, event.__field0.noteOn.velocity)));
                        self.phase.set(0.0);
                    }
                }
                for (side, out) in out.iter().enumerate() {
                    let sound = if self.tone {
                        self.key.get().map_or(0.0, |(_, v)| (self.phase.get() * std::f64::consts::TAU).sin() as f32 * v)
                    } else {
                        let input = std::slice::from_raw_parts((*data.inputs).__field0.channelBuffers32, 2);
                        *input[side].add(i as usize) * f64::from_bits(self.level.load(Relaxed)) as f32
                    };
                    let mut sound = sound;
                    if self.late() {
                        std::mem::swap(&mut sound, &mut self.line.borrow_mut()[self.at.get()][side]);
                    }
                    loudest = loudest.max(sound.abs());
                    *out.add(i as usize) = sound;
                }
                self.at.set((self.at.get() + 1) % 480);
                if let Some((key, _)) = self.key.get() {
                    self.phase.set((self.phase.get() + 440.0 * 2f64.powf((key as f64 + f64::from_bits(self.bend.load(Relaxed)) * 4.0 - 2.0 - 69.0) / 12.0) / 48_000.0).fract());
                }
            }
            if let Some(results) = ComRef::from_raw(data.outputParameterChanges).filter(|_| !self.tone) {
                let queue = ComRef::from_raw(results.addParameterData(&METER, null_mut())).unwrap();
                queue.addPoint(0, loudest as f64, null_mut());
            }
        }
        kResultOk
    }
    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
}

#[derive(Default)]
struct Controller {
    values: Rc<RefCell<[f64; 5]>>,
    handler: RefCell<Option<ComPtr<IComponentHandler>>>,
}
impl Class for Controller {
    type Interfaces = (IEditController, IConnectionPoint, IUnitInfo, IMidiMapping);
}
const IDS: [u32; 5] = [MODE, LEVEL, TOLD, METER, WHEEL];
fn place(id: u32) -> usize {
    IDS.iter().position(|i| *i == id).unwrap()
}

impl IPluginBaseTrait for Controller {
    unsafe fn initialize(&self, _: *mut FUnknown) -> tresult {
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}
impl IConnectionPointTrait for Controller {
    unsafe fn connect(&self, _: *mut IConnectionPoint) -> tresult {
        kResultOk
    }
    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        kResultOk
    }
    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        unsafe {
            let list = ComRef::from_raw(ComRef::from_raw(message).unwrap().getAttributes()).unwrap();
            let (mut told, mut bytes, mut size) = (0.0, std::ptr::null(), 0);
            list.getFloat(c"told".as_ptr(), &mut told);
            list.getBinary(c"bytes".as_ptr(), &mut bytes, &mut size);
            assert_eq!(std::slice::from_raw_parts(bytes.cast::<u8>(), size as usize), [1, 2, 3]);
            self.values.borrow_mut()[place(TOLD)] = told;
        }
        kResultOk
    }
}
impl IMidiMappingTrait for Controller {
    unsafe fn getMidiControllerAssignment(&self, _: i32, channel: i16, number: CtrlNumber, id: *mut ParamID) -> tresult {
        unsafe {
            *id = match (channel, number) {
                (0, 1) => WHEEL,
                (0, 129) => BEND,
                _ => return kResultFalse,
            }
        };
        kResultOk
    }
}
impl IUnitInfoTrait for Controller {
    unsafe fn getUnitCount(&self) -> i32 {
        3
    }
    unsafe fn getUnitInfo(&self, i: i32, info: *mut UnitInfo) -> tresult {
        let info = unsafe { &mut *info };
        (info.id, info.parentUnitId) = (i, i - 1);
        wide(["Root", "Sound", "Extra"][i as usize], &mut info.name);
        kResultOk
    }
    unsafe fn getProgramListCount(&self) -> i32 {
        0
    }
    unsafe fn getProgramListInfo(&self, _: i32, _: *mut ProgramListInfo) -> tresult {
        kResultFalse
    }
    unsafe fn getProgramName(&self, _: ProgramListID, _: i32, _: *mut String128) -> tresult {
        kResultFalse
    }
    unsafe fn getProgramInfo(&self, _: ProgramListID, _: i32, _: *const c_char, _: *mut String128) -> tresult {
        kResultFalse
    }
    unsafe fn hasProgramPitchNames(&self, _: ProgramListID, _: i32) -> tresult {
        kResultFalse
    }
    unsafe fn getProgramPitchName(&self, _: ProgramListID, _: i32, _: i16, _: *mut String128) -> tresult {
        kResultFalse
    }
    unsafe fn getSelectedUnit(&self) -> UnitID {
        0
    }
    unsafe fn selectUnit(&self, _: UnitID) -> tresult {
        kResultFalse
    }
    unsafe fn getUnitByBus(&self, _: MediaType, _: BusDirection, _: i32, _: i32, _: *mut UnitID) -> tresult {
        kResultFalse
    }
    unsafe fn setUnitProgramData(&self, _: i32, _: i32, _: *mut IBStream) -> tresult {
        kResultFalse
    }
}

impl IEditControllerTrait for Controller {
    unsafe fn setComponentState(&self, stream: *mut IBStream) -> tresult {
        let Some([level, mode]) = (unsafe { read(stream) }) else { return kResultFalse };
        let mut values = self.values.borrow_mut();
        (values[place(LEVEL)], values[place(MODE)]) = (level, mode);
        kResultOk
    }
    unsafe fn setState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }
    unsafe fn getState(&self, _: *mut IBStream) -> tresult {
        kNotImplemented
    }
    unsafe fn getParameterCount(&self) -> i32 {
        IDS.len() as i32
    }
    unsafe fn getParameterInfo(&self, i: i32, info: *mut ParameterInfo) -> tresult {
        use ParameterInfo_::ParameterFlags_::*;
        let info = unsafe { &mut *info };
        info.id = IDS[i as usize];
        wide(["Mode", "Level", "Told", "Meter", "Wheel"][i as usize], &mut info.title);
        info.flags = [kCanAutomate | kIsList, kCanAutomate, kNoFlags, kIsReadOnly, kNoFlags][i as usize];
        match info.id {
            LEVEL => {
                info.defaultNormalizedValue = 1.0;
                wide("%", &mut info.units);
            }
            MODE => (info.stepCount, info.unitId) = (3, 2),
            _ => {}
        }
        kResultOk
    }
    unsafe fn getParamStringByValue(&self, id: ParamID, value: ParamValue, to: *mut String128) -> tresult {
        let text = if id == LEVEL { format!("{:.0}", value * 100.0) } else { format!("step {:.0}", value * 3.0) };
        wide(&text, unsafe { &mut *to });
        kResultOk
    }
    unsafe fn getParamValueByString(&self, _: ParamID, _: *mut TChar, _: *mut ParamValue) -> tresult {
        kNotImplemented
    }
    unsafe fn normalizedParamToPlain(&self, _: ParamID, value: ParamValue) -> ParamValue {
        value
    }
    unsafe fn plainParamToNormalized(&self, _: ParamID, value: ParamValue) -> ParamValue {
        value
    }
    unsafe fn getParamNormalized(&self, id: ParamID) -> ParamValue {
        self.values.borrow()[place(id)]
    }
    unsafe fn setParamNormalized(&self, id: ParamID, value: ParamValue) -> tresult {
        let before = std::mem::replace(&mut self.values.borrow_mut()[place(id)], value);
        if id == MODE && (before == 1.0) != (value == 1.0) && let Some(h) = &*self.handler.borrow() {
            unsafe { h.restartComponent(RestartFlags_::kLatencyChanged) };
        }
        kResultOk
    }
    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        self.handler.replace(unsafe { ComRef::from_raw(handler) }.map(|h| h.to_com_ptr()));
        kResultOk
    }
    unsafe fn createView(&self, _: FIDString) -> *mut IPlugView {
        let view = View { values: self.values.clone(), handler: self.handler.borrow().clone(), frame: RefCell::default(), granted: Cell::new(false), timer: RefCell::default() };
        let view = ComWrapper::new(view);
        // The timer needs the view, which only holds the timer while it is attached.
        view.timer.replace(Some(ComWrapper::new(Timer(view.clone()))));
        view.to_com_ptr::<IPlugView>().unwrap().into_raw()
    }
}

/// Stays empty. A while after it opens, and if it got the size it asked for, it turns the level to 25%,
/// as if someone had done that there.
struct View {
    values: Rc<RefCell<[f64; 5]>>,
    handler: Option<ComPtr<IComponentHandler>>,
    frame: RefCell<Option<ComPtr<IPlugFrame>>>,
    granted: Cell<bool>,
    timer: RefCell<Option<ComWrapper<Timer>>>,
}
impl Class for View {
    type Interfaces = (IPlugView,);
}
struct Timer(ComWrapper<View>);
impl Class for Timer {
    type Interfaces = (ITimerHandler,);
}
impl View {
    fn run_loop(&self) -> ComPtr<IRunLoop> {
        self.frame.borrow().as_ref().unwrap().cast().unwrap()
    }
}
impl ITimerHandlerTrait for Timer {
    unsafe fn onTimer(&self) {
        if self.0.granted.replace(false) && let Some(h) = &self.0.handler {
            unsafe {
                h.beginEdit(LEVEL);
                // The controller has to know by itself. The host only passes this on to the sound.
                self.0.values.borrow_mut()[place(LEVEL)] = 0.25;
                h.performEdit(LEVEL, 0.25);
                h.endEdit(LEVEL);
            }
        }
    }
}
impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, _: FIDString) -> tresult {
        kResultOk
    }
    unsafe fn attached(&self, parent: *mut c_void, _: FIDString) -> tresult {
        if parent.is_null() {
            return kResultFalse;
        }
        unsafe {
            self.run_loop().registerTimer(self.timer.borrow().as_ref().unwrap().as_com_ref::<ITimerHandler>().unwrap().as_ptr(), 1200);
            let frame = self.frame.borrow().clone().unwrap();
            frame.resizeView(null_mut(), &mut ViewRect { left: 0, top: 0, right: 400, bottom: 250 })
        }
    }
    unsafe fn removed(&self) -> tresult {
        if let Some(timer) = self.timer.take() {
            unsafe { self.run_loop().unregisterTimer(timer.as_com_ref::<ITimerHandler>().unwrap().as_ptr()) };
        }
        kResultOk
    }
    unsafe fn onWheel(&self, _: f32) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyDown(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }
    unsafe fn onKeyUp(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }
    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        unsafe { *size = ViewRect { left: 0, top: 0, right: 320, bottom: 200 } };
        kResultOk
    }
    unsafe fn onSize(&self, size: *mut ViewRect) -> tresult {
        let size = unsafe { &*size };
        self.granted.set((size.right, size.bottom) == (400, 250));
        kResultOk
    }
    unsafe fn onFocus(&self, _: TBool) -> tresult {
        kResultFalse
    }
    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        self.frame.replace(unsafe { ComRef::from_raw(frame) }.map(|f| f.to_com_ptr()));
        kResultOk
    }
    unsafe fn canResize(&self) -> tresult {
        kResultFalse
    }
    unsafe fn checkSizeConstraint(&self, _: *mut ViewRect) -> tresult {
        kResultFalse
    }
}

struct Factory;
impl Class for Factory {
    type Interfaces = (IPluginFactory2,);
}
impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        narrow("Headnod", unsafe { &mut (*info).vendor });
        kResultOk
    }
    unsafe fn countClasses(&self) -> i32 {
        4
    }
    unsafe fn getClassInfo(&self, _: i32, _: *mut PClassInfo) -> tresult {
        kNotImplemented
    }
    unsafe fn createInstance(&self, cid: FIDString, _: FIDString, to: *mut *mut c_void) -> tresult {
        let cid = unsafe { *cid.cast::<TUID>() };
        let made = match cid {
            VOLUME | TONE | WHEELED => ComWrapper::new(Component::new(cid != VOLUME, cid != TONE)).to_com_ptr::<IComponent>().unwrap().into_raw().cast(),
            CONTROLLER => ComWrapper::new(Controller::default()).to_com_ptr::<IEditController>().unwrap().into_raw().cast(),
            _ => return kInvalidArgument,
        };
        unsafe { *to = made };
        kResultOk
    }
}
impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, i: i32, info: *mut PClassInfo2) -> tresult {
        let info = unsafe { &mut *info };
        let (cid, category, name, sort) = [
            (CONTROLLER, "Component Controller Class", "Controller", ""), (VOLUME, "Audio Module Class", "Test volume", "Fx|Tools"), (TONE, "Audio Module Class", "Test tone", "Instrument|Synth"),
            (WHEELED, "Audio Module Class", "Test wheels", "Instrument|Synth"),
        ][i as usize];
        info.cid = cid;
        narrow(category, &mut info.category);
        narrow(name, &mut info.name);
        narrow(sort, &mut info.subCategories);
        narrow("1.0", &mut info.version);
        kResultOk
    }
}

#[unsafe(no_mangle)]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory).to_com_ptr::<IPluginFactory>().unwrap().into_raw()
}
#[unsafe(no_mangle)]
extern "C" fn ModuleEntry(handle: *mut c_void) -> bool {
    !handle.is_null()
}
#[unsafe(no_mangle)]
extern "C" fn ModuleExit() -> bool {
    true
}
