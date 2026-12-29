//! The module as Windows sees it: a COM object between the camera and the programs, with one
//! output for each of the camera's streams.
//!
//! When a program chooses a format, `SetOutputStreamState` asks Windows to change the camera's
//! own stream (`METransformInputStreamStateChanged`), which Windows does from another thread
//! through `GetInputStreamPreferredState` and `SetInputStreamState`; the first call waits for
//! them, without holding the lock. Pictures arrive through `ProcessInput`, are treated there,
//! and are fetched through `ProcessOutput`. No thread of its own, as Microsoft requires.
//!
//! Two rules keep the camera going whatever happens. A picture is treated without holding the
//! lock: Windows can always stop the stream, or ask its state. And each picture that waits to be
//! fetched is announced exactly once (`METransformHaveOutput`): one that takes the place of an
//! older one, when Windows is late, is not announced again.
//!
//! And one that keeps the camera filming at all: each picture given to `ProcessInput` is ours to
//! release.
//!
//! FFI module: one of the few places allowed to use `unsafe` (principle 3).

#![allow(unsafe_code)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, S_FALSE, S_OK};
use windows::Win32::Media::KernelStreaming::{
    IKsControl, IKsControl_Impl, KSIDENTIFIER, PINNAME_VIDEO_CAPTURE, PINNAME_VIDEO_PREVIEW,
};
use windows::Win32::Media::MediaFoundation::{
    DeviceStreamState, DeviceStreamState_Pause, DeviceStreamState_Run, DeviceStreamState_Stop, IMFAsyncCallback,
    IMFAsyncResult, IMFAttributes, IMFDeviceTransform, IMFDeviceTransform_Impl, IMFMediaEvent, IMFMediaEventGenerator,
    IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFMediaType, IMFRealTimeClientEx, IMFRealTimeClientEx_Impl,
    IMFSample, IMFSampleAllocatorControl, IMFSampleAllocatorControl_Impl, IMFShutdown, IMFShutdown_Impl, IMFTransform,
    IMFVideoSampleAllocator, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, METransformHaveOutput,
    METransformInputStreamStateChanged, MF_DEVICEMFT_CONNECTED_FILTER_KSCONTROL, MF_DEVICESTREAM_STREAM_CATEGORY,
    MF_E_INVALIDMEDIATYPE, MF_E_INVALIDREQUEST, MF_E_INVALIDSTREAMNUMBER, MF_E_NO_MORE_TYPES, MF_E_SHUTDOWN,
    MF_E_TRANSFORM_TYPE_NOT_SET, MF_EVENT_MFT_INPUT_STREAM_ID, MF_EVENT_TYPE, MFCreateEventQueue, MFCreateMediaEvent,
    MFMediaType_Video, MFSHUTDOWN_COMPLETED, MFSHUTDOWN_STATUS, MFSampleAllocatorUsage,
    MFSampleAllocatorUsage_DoesNotAllocate, MFSampleAllocatorUsage_UsesProvidedAllocator, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_TYPE, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::core::{BOOL, Error, GUID, HRESULT, IUnknown, Interface, OutRef, PCWSTR, Ref, Result, implement};

use crate::attributes::{ask, of_stream};
use crate::format::{Choice, Coding, Format, choices, copy};
use crate::journal;
use crate::pictures::Studio;

/// The module's name for Windows.
pub const CLASS: GUID = GUID::from_u128(rigsapp_backdrop::module::CLASS);

/// How long a program's choice waits for the camera to follow.
const CAMERA_WAIT: Duration = Duration::from_secs(5);
/// Pictures waiting to be fetched, per stream; the oldest goes first.
const WAITING: usize = 3;
/// How long a change waits for the picture being treated.
const TREATED: Duration = Duration::from_secs(2);
/// When the journal first says how many pictures went through, then how often.
const FIRST_COUNT: Duration = Duration::from_secs(5);
const COUNT: Duration = Duration::from_secs(300);

fn name(state: DeviceStreamState) -> &'static str {
    if state == DeviceStreamState_Run {
        "run"
    } else if state == DeviceStreamState_Pause {
        "pause"
    } else {
        "stop"
    }
}

/// What became of the pictures since the stream started: for the journal.
#[derive(Default)]
struct Counts {
    since: Option<Instant>,
    told: Option<Instant>,
    /// From the camera.
    came: u32,
    /// Arrived while the stream was not running, or while another one was being treated.
    ignored: u32,
    /// Nothing could be made of them.
    lost: u32,
    /// Took the place of one that Windows had not fetched.
    late: u32,
    /// Fetched by Windows, and the times it came for nothing.
    fetched: u32,
    nothing: u32,
    longest: Duration,
}

impl Counts {
    fn start() -> Self {
        let now = Some(Instant::now());
        Self {
            since: now,
            told: None,
            ..Self::default()
        }
    }

    /// Now and then, and at the first picture.
    fn due(&mut self) -> bool {
        let Some(since) = self.since else { return false };
        let due = self.fetched == 1 && self.told.is_none()
            || match self.told {
                Some(told) if told.duration_since(since) >= FIRST_COUNT => told.elapsed() >= COUNT,
                _ => since.elapsed() >= FIRST_COUNT,
            };
        if due {
            self.told = Some(Instant::now());
        }
        due
    }

    fn tell(&self, stream: u32, when: &str) {
        journal::line(format_args!(
            "stream {stream}: {when} {:.1} s: {} pictures from the camera, {} fetched, {} late, {} ignored, {} lost, \
             {} times nothing to fetch, longest {} ms",
            self.since.map_or(0.0, |since| since.elapsed().as_secs_f32()),
            self.came,
            self.fetched,
            self.late,
            self.ignored,
            self.lost,
            self.nothing,
            self.longest.as_millis(),
        ));
    }
}

/// What comes before the module: the camera, or another module.
enum Before {
    Device(IMFDeviceTransform),
    Transform(IMFTransform),
}

impl Before {
    fn streams(&self) -> Result<Vec<u32>> {
        let (mut inputs, mut outputs) = (0, 0);
        // SAFETY: a live object, valid out-pointers, and arrays of the sizes given.
        unsafe {
            match self {
                Self::Device(device) => device.GetStreamCount(&raw mut inputs, &raw mut outputs)?,
                Self::Transform(transform) => transform.GetStreamCount(&raw mut inputs, &raw mut outputs)?,
            }
            let mut ignored = vec![0; inputs as usize];
            let mut ids = vec![0; outputs as usize];
            let named = match self {
                Self::Device(device) => device.GetStreamIDs(inputs, ignored.as_mut_ptr(), outputs, ids.as_mut_ptr()),
                Self::Transform(transform) => transform.GetStreamIDs(&mut ignored, &mut ids),
            };
            // Without names, they are numbered.
            if named.is_err() {
                ids = (0..outputs).collect();
            }
            Ok(ids)
        }
    }

    fn formats(&self, stream: u32) -> Vec<IMFMediaType> {
        (0..)
            .map_while(|index| {
                // SAFETY: a live object; the list ends with an error.
                unsafe {
                    match self {
                        Self::Device(device) => device.GetOutputAvailableType(stream, index),
                        Self::Transform(transform) => transform.GetOutputAvailableType(stream, index),
                    }
                }
                .ok()
            })
            .collect()
    }

    fn attributes(&self, stream: u32) -> Result<IMFAttributes> {
        // SAFETY: a live object.
        unsafe {
            match self {
                Self::Device(device) => device.GetOutputStreamAttributes(stream),
                Self::Transform(transform) => transform.GetOutputStreamAttributes(stream),
            }
        }
    }
}

/// A stream of the camera, and the output that replaces it, which has the same number.
struct Stream {
    id: u32,
    camera: IMFAttributes,
    offered: IMFAttributes,
    choices: Vec<Choice>,
    /// The choice in use, on each side.
    input: Option<usize>,
    output: Option<usize>,
    input_state: DeviceStreamState,
    output_state: DeviceStreamState,
    /// What the camera is asked to do.
    wanted: (Option<usize>, DeviceStreamState),
    /// Counts the camera's answers; the last one.
    answers: u64,
    answer: HRESULT,
    allocator: Option<IMFVideoSampleAllocator>,
    /// Away while it treats a picture (`busy`).
    studio: Option<Studio>,
    busy: bool,
    /// Counts the starts and stops: a picture treated meanwhile is of no use any more.
    turn: u64,
    waiting: VecDeque<IMFSample>,
    counts: Counts,
}

impl Stream {
    fn treated(&self) -> bool {
        self.choices.iter().any(|choice| choice.coding != Coding::Other)
    }

    /// The choice that `kind` names, on the programs' side or the camera's.
    fn find(&self, kind: &IMFMediaType, side: impl Fn(&Choice) -> &IMFMediaType) -> Result<usize> {
        let wanted = Format::of(kind);
        self.choices
            .iter()
            .position(|choice| Format::of(side(choice)) == wanted)
            .ok_or_else(|| MF_E_INVALIDMEDIATYPE.into())
    }

    /// Leaves what is to be released, which must wait until the lock is not held: it may call
    /// back into Windows.
    fn rest(&mut self, id: u32) -> (VecDeque<IMFSample>, Option<Studio>) {
        if self.counts.since.is_some() {
            self.counts.tell(id, "stopped after");
        }
        self.counts = Counts::default();
        self.turn += 1;
        (std::mem::take(&mut self.waiting), self.studio.take())
    }

    /// Makes a picture ready to be fetched. The one it replaces, if Windows is late: it was
    /// announced, and that stands for the new one.
    fn offer(&mut self, sample: IMFSample) -> Option<IMFSample> {
        let old = if self.waiting.len() >= WAITING {
            self.counts.late += 1;
            self.waiting.pop_front()
        } else {
            None
        };
        self.waiting.push_back(sample);
        old
    }
}

struct State {
    down: bool,
    control: Option<IKsControl>,
    streams: Vec<Stream>,
}

impl State {
    fn stream(&mut self, id: u32) -> Result<&mut Stream> {
        self.streams
            .iter_mut()
            .find(|stream| stream.id == id)
            .ok_or_else(|| MF_E_INVALIDSTREAMNUMBER.into())
    }
}

#[implement(
    IMFDeviceTransform,
    IMFShutdown,
    IMFRealTimeClientEx,
    IMFSampleAllocatorControl,
    IMFMediaEventGenerator,
    IKsControl
)]
struct Module {
    state: Mutex<State>,
    answered: Condvar,
    events: IMFMediaEventQueue,
}

impl Module {
    fn new() -> Result<Self> {
        Ok(Self {
            state: Mutex::new(State {
                down: false,
                control: None,
                streams: Vec::new(),
            }),
            answered: Condvar::new(),
            // SAFETY: no argument.
            events: unsafe { MFCreateEventQueue() }?,
        })
    }

    /// The state, unless the module was shut down.
    fn state(&self) -> Result<MutexGuard<'_, State>> {
        let state = self.lock();
        if state.down {
            return Err(MF_E_SHUTDOWN.into());
        }
        Ok(state)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn tell(&self, event: MF_EVENT_TYPE, stream: u32) -> Result<()> {
        // SAFETY: static keys and live objects.
        unsafe {
            let event = MFCreateMediaEvent(event.0 as u32, &GUID::zeroed(), S_OK, None)?;
            event.SetUINT32(&MF_EVENT_MFT_INPUT_STREAM_ID, stream)?;
            self.events.QueueEvent(&event)
        }
    }

    fn control(&self) -> Result<Option<IKsControl>> {
        Ok(self.state()?.control.clone())
    }

    /// Waits until no picture of the stream (of any, without a number) is being treated.
    fn treated<'a>(&'a self, state: MutexGuard<'a, State>, id: Option<u32>) -> MutexGuard<'a, State> {
        let (state, outcome) = self
            .answered
            .wait_timeout_while(state, TREATED, |state| {
                state
                    .streams
                    .iter()
                    .any(|stream| stream.busy && id.is_none_or(|id| id == stream.id))
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if outcome.timed_out() {
            journal::line(format_args!("a picture takes very long: not waited for"));
        }
        state
    }

    /// A picture is ready: tells Windows, unless it takes the place of one already announced.
    fn announce(&self, id: u32, replaced: Option<IMFSample>) -> Result<()> {
        match replaced {
            Some(_) => Ok(()),
            None => self.tell(METransformHaveOutput, id),
        }
    }

    /// Has Windows set the camera's stream as `wanted`, and waits until it is done.
    fn follow(&self, id: u32, before: u64) -> Result<()> {
        self.tell(METransformInputStreamStateChanged, id)?;
        let until = Instant::now() + CAMERA_WAIT;
        let mut state = self.state()?;
        loop {
            let stream = state.stream(id)?;
            if stream.answers != before {
                return stream.answer.ok();
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                journal::line(format_args!("stream {id}: the camera did not follow in time"));
                return Err(MF_E_INVALIDREQUEST.into());
            }
            state = self
                .answered
                .wait_timeout(state, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
            if state.down {
                return Err(MF_E_SHUTDOWN.into());
            }
        }
    }
}

#[allow(non_snake_case)]
impl IMFDeviceTransform_Impl for Module_Impl {
    fn InitializeTransform(&self, attributes: Ref<IMFAttributes>) -> Result<()> {
        let attributes = attributes.ok()?;
        // SAFETY: a live store and a static key.
        let camera: IUnknown = unsafe { attributes.GetUnknown(&MF_DEVICEMFT_CONNECTED_FILTER_KSCONTROL) }?;
        let before = match camera.cast() {
            Ok(device) => Before::Device(device),
            Err(_) => Before::Transform(camera.cast()?),
        };
        let control: Option<IKsControl> = camera.cast().ok();
        let mut streams = Vec::new();
        for id in before.streams()? {
            let own = before.attributes(id)?;
            // SAFETY: a live store and a static key.
            let category = unsafe { own.GetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY) }.ok();
            let formats = before.formats(id);
            let films = formats.iter().all(|kind| {
                // SAFETY: a live object.
                unsafe { kind.GetMajorType() }.is_ok_and(|major| major == MFMediaType_Video)
            });
            let people = category.is_none_or(|name| [PINNAME_VIDEO_CAPTURE, PINNAME_VIDEO_PREVIEW].contains(&name));
            let count = formats.len();
            let choices = choices(formats, films && people)?;
            let stream = Stream {
                id,
                offered: of_stream(&own, control.as_ref())?,
                camera: own,
                choices,
                input: None,
                output: None,
                input_state: DeviceStreamState_Stop,
                output_state: DeviceStreamState_Stop,
                wanted: (None, DeviceStreamState_Stop),
                answers: 0,
                answer: S_OK,
                allocator: None,
                studio: None,
                busy: false,
                turn: 0,
                waiting: VecDeque::new(),
                counts: Counts::default(),
            };
            journal::line(format_args!(
                "stream {id}: {count} formats, {} offered, {}",
                stream.choices.len(),
                if stream.treated() { "treated" } else { "passed on" }
            ));
            streams.push(stream);
        }
        let mut state = self.state()?;
        state.control = control;
        state.streams = streams;
        Ok(())
    }

    fn GetInputAvailableType(&self, id: u32, index: u32) -> Result<IMFMediaType> {
        let mut state = self.state()?;
        let choice = state.stream(id)?.choices.get(index as usize);
        copy(&choice.ok_or_else(|| Error::from(MF_E_NO_MORE_TYPES))?.camera)
    }

    fn GetInputCurrentType(&self, id: u32) -> Result<IMFMediaType> {
        let mut state = self.state()?;
        let stream = state.stream(id)?;
        let place = stream.input.ok_or_else(|| Error::from(MF_E_TRANSFORM_TYPE_NOT_SET))?;
        copy(&stream.choices[place].camera)
    }

    fn GetInputStreamAttributes(&self, id: u32) -> Result<IMFAttributes> {
        Ok(self.state()?.stream(id)?.camera.clone())
    }

    fn GetOutputAvailableType(&self, id: u32, index: u32) -> Result<IMFMediaType> {
        let mut state = self.state()?;
        let choice = state.stream(id)?.choices.get(index as usize);
        copy(&choice.ok_or_else(|| Error::from(MF_E_NO_MORE_TYPES))?.offered)
    }

    fn GetOutputCurrentType(&self, id: u32) -> Result<IMFMediaType> {
        let mut state = self.state()?;
        let stream = state.stream(id)?;
        let place = stream.output.ok_or_else(|| Error::from(MF_E_TRANSFORM_TYPE_NOT_SET))?;
        copy(&stream.choices[place].offered)
    }

    fn GetOutputStreamAttributes(&self, id: u32) -> Result<IMFAttributes> {
        Ok(self.state()?.stream(id)?.offered.clone())
    }

    fn GetStreamCount(&self, inputs: *mut u32, outputs: *mut u32) -> Result<()> {
        let count = self.state()?.streams.len() as u32;
        for out in [inputs, outputs] {
            if out.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: the caller's out-pointer, not null.
            unsafe { out.write(count) };
        }
        Ok(())
    }

    fn GetStreamIDs(&self, input_room: u32, inputs: *mut u32, output_room: u32, outputs: *mut u32) -> Result<()> {
        let state = self.state()?;
        for (room, ids) in [(input_room, inputs), (output_room, outputs)] {
            if ids.is_null() {
                continue;
            }
            for (place, stream) in state.streams.iter().take(room as usize).enumerate() {
                // SAFETY: the caller's array of `room` numbers, and `place` is less.
                unsafe { ids.add(place).write(stream.id) };
            }
        }
        Ok(())
    }

    fn ProcessEvent(&self, _: u32, _: Ref<IMFMediaEvent>) -> Result<()> {
        self.state().map(drop)
    }

    fn ProcessInput(&self, id: u32, sample: Ref<IMFSample>, _: u32) -> Result<()> {
        // SAFETY: Windows gives its own reference away with each picture, against COM's rule, and
        // never releases it: Microsoft's own modules release it here, on every path ("the device
        // transform manager […] does not release the sample after passing it to Device MFT",
        // Windows-driver-samples, multipinmft.cpp). Kept, the camera soon has no memory left.
        let sample = unsafe { IMFSample::from_raw(sample.ok()?.as_raw()) };
        let (mut studio, turn) = {
            let mut state = self.state()?;
            let stream = state.stream(id)?;
            stream.counts.came += 1;
            let running = stream.output_state == DeviceStreamState_Run;
            let Some(place) = stream.input.filter(|_| running) else {
                stream.counts.ignored += 1;
                return Ok(());
            };
            if stream.choices[place].coding == Coding::Other {
                let replaced = stream.offer(sample);
                drop(state);
                return self.announce(id, replaced);
            }
            let Some(studio) = stream.studio.take() else {
                stream.counts.ignored += 1;
                return Ok(());
            };
            stream.busy = true;
            (studio, stream.turn)
        };
        let start = Instant::now();
        let result = studio.treat(&sample);
        let spent = start.elapsed();
        // Goes back to the camera before anything else is waited for.
        drop(sample);

        let mut state = self.lock();
        let replaced = match state.stream(id) {
            Ok(stream) if stream.turn == turn => {
                stream.studio = Some(studio);
                stream.busy = false;
                stream.counts.longest = stream.counts.longest.max(spent);
                if result.is_none() {
                    stream.counts.lost += 1;
                }
                result.map(|result| stream.offer(result))
            }
            // Stopped meanwhile: its memory is given back before the next start may use it.
            _ => {
                drop(state);
                drop((studio, result));
                state = self.lock();
                if let Ok(stream) = state.stream(id) {
                    stream.busy = false;
                }
                None
            }
        };
        drop(state);
        self.answered.notify_all();
        match replaced {
            Some(replaced) => self.announce(id, replaced),
            None => Ok(()),
        }
    }

    fn ProcessMessage(&self, message: MFT_MESSAGE_TYPE, _: usize) -> Result<()> {
        let mut state = self.state()?;
        let dropped: Vec<_> = match message {
            MFT_MESSAGE_COMMAND_FLUSH | MFT_MESSAGE_NOTIFY_END_STREAMING | MFT_MESSAGE_NOTIFY_END_OF_STREAM => state
                .streams
                .iter_mut()
                .map(|stream| std::mem::take(&mut stream.waiting))
                .collect(),
            _ => Vec::new(),
        };
        drop(state);
        drop(dropped);
        Ok(())
    }

    fn ProcessOutput(&self, _: u32, count: u32, buffers: *mut MFT_OUTPUT_DATA_BUFFER, status: *mut u32) -> Result<()> {
        let mut state = self.state()?;
        if buffers.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: the caller's array of `count` entries, only used during this call.
        let buffers = unsafe { std::slice::from_raw_parts_mut(buffers, count as usize) };
        for buffer in buffers {
            let sample = state.stream(buffer.dwStreamID).ok().and_then(|stream| {
                let sample = stream.waiting.pop_front();
                if stream.counts.since.is_some() {
                    match sample {
                        Some(_) => stream.counts.fetched += 1,
                        None => stream.counts.nothing += 1,
                    }
                    if stream.counts.due() {
                        stream.counts.tell(stream.id, "running for");
                    }
                }
                sample
            });
            buffer.dwStatus = if sample.is_some() {
                0
            } else {
                MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32
            };
            if sample.is_some() {
                // The entry owns the reference, which the caller releases; one that the caller
                // left there is released now.
                drop(ManuallyDrop::into_inner(std::mem::replace(
                    &mut buffer.pSample,
                    ManuallyDrop::new(sample),
                )));
            }
        }
        if !status.is_null() {
            // SAFETY: the caller's out-pointer, not null.
            unsafe { status.write(0) };
        }
        Ok(())
    }

    fn SetInputStreamState(
        &self,
        id: u32,
        kind: Ref<IMFMediaType>,
        value: DeviceStreamState,
        flags: u32,
    ) -> Result<()> {
        let mut state = self.state()?;
        let stream = state.stream(id)?;
        // An error of the camera, or none.
        let mut answer = HRESULT(flags as i32);
        if answer.is_ok() {
            let place = match kind.as_ref() {
                Some(kind) => stream.find(kind, |choice| &choice.camera).map(Some),
                None => Ok(stream.input),
            };
            match place {
                // The programs' choice names the camera's: two may differ only by details.
                Ok(place) => {
                    stream.input = stream.wanted.0.or(place);
                    stream.input_state = value;
                }
                Err(error) => answer = error.code(),
            }
        }
        stream.answer = answer;
        stream.answers += 1;
        self.answered.notify_all();
        answer.ok()
    }

    fn GetInputStreamState(&self, id: u32) -> Result<DeviceStreamState> {
        Ok(self.state()?.stream(id)?.input_state)
    }

    fn SetOutputStreamState(&self, id: u32, kind: Ref<IMFMediaType>, value: DeviceStreamState, _: u32) -> Result<()> {
        let (before, released) = {
            let mut state = self.state()?;
            let stream = state.stream(id)?;
            let place = match kind.as_ref() {
                Some(kind) => Some(stream.find(kind, |choice| &choice.offered)?),
                None => stream.output,
            };
            if place == stream.output && value == stream.output_state {
                return Ok(());
            }
            if value == DeviceStreamState_Run && place.is_none() {
                return Err(MF_E_TRANSFORM_TYPE_NOT_SET.into());
            }
            journal::line(format_args!("stream {id}: asked to {}", name(value)));
            let released = stream.rest(id);
            // Nothing is treated until the camera has changed.
            stream.output_state = DeviceStreamState_Stop;
            stream.wanted = (place, value);
            let before = (place != stream.input || value != stream.input_state).then_some(stream.answers);
            (before, released)
        };
        // The memory Windows lends goes back before it is asked for again.
        drop(released);
        if let Some(before) = before {
            self.follow(id, before)?;
        }
        let mut state = self.treated(self.state()?, Some(id));
        if state.down {
            return Err(MF_E_SHUTDOWN.into());
        }
        let stream = state.stream(id)?;
        stream.output = stream.wanted.0;
        if let Some(place) = stream.output {
            let choice = &stream.choices[place];
            if value == DeviceStreamState_Run && choice.coding != Coding::Other {
                let studio = Studio::new(
                    &choice.camera,
                    &choice.offered,
                    choice.coding,
                    stream.allocator.as_ref(),
                );
                let format = Format::of(&choice.offered);
                journal::line(format_args!(
                    "stream {id}: {} x {} from {:?}: {}",
                    format.width,
                    format.height,
                    choice.coding,
                    match &studio {
                        Ok(_) => "running".to_owned(),
                        Err(error) => format!("failed, {:#010x}", error.code().0),
                    }
                ));
                stream.studio = Some(studio?);
            }
        }
        if value == DeviceStreamState_Run {
            stream.counts = Counts::start();
        }
        stream.output_state = value;
        Ok(())
    }

    fn GetOutputStreamState(&self, id: u32) -> Result<DeviceStreamState> {
        Ok(self.state()?.stream(id)?.output_state)
    }

    fn GetInputStreamPreferredState(
        &self,
        id: u32,
        value: *mut DeviceStreamState,
        kind: OutRef<IMFMediaType>,
    ) -> Result<()> {
        let mut state = self.state()?;
        let stream = state.stream(id)?;
        let (place, wanted) = stream.wanted;
        if value.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: the caller's out-pointer, not null.
        unsafe { value.write(wanted) };
        kind.write(place.map(|place| stream.choices[place].camera.clone()))
    }

    fn FlushInputStream(&self, id: u32, _: u32) -> Result<()> {
        self.state()?.stream(id).map(drop)
    }

    fn FlushOutputStream(&self, id: u32, _: u32) -> Result<()> {
        let dropped = std::mem::take(&mut self.state()?.stream(id)?.waiting);
        drop(dropped);
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IMFShutdown_Impl for Module_Impl {
    fn Shutdown(&self) -> Result<()> {
        let streams = {
            let mut state = self.lock();
            state.down = true;
            // The picture being treated then finds its stream stopped.
            let released: Vec<_> = state.streams.iter_mut().map(|stream| stream.rest(stream.id)).collect();
            drop(state);
            drop(released);
            self.answered.notify_all();
            let mut state = self.treated(self.lock(), None);
            state.control = None;
            std::mem::take(&mut state.streams)
        };
        self.answered.notify_all();
        // Outside the lock: this may release the camera's last references.
        drop(streams);
        // SAFETY: a live object.
        unsafe { self.events.Shutdown() }
    }

    fn GetShutdownStatus(&self) -> Result<MFSHUTDOWN_STATUS> {
        if self.lock().down {
            Ok(MFSHUTDOWN_COMPLETED)
        } else {
            Err(MF_E_INVALIDREQUEST.into())
        }
    }
}

/// The module starts no thread and queues no work: nothing to do with what Windows gives here.
#[allow(non_snake_case)]
impl IMFRealTimeClientEx_Impl for Module_Impl {
    fn RegisterThreadsEx(&self, _: *mut u32, _: &PCWSTR, _: i32) -> Result<()> {
        Ok(())
    }

    fn UnregisterThreads(&self) -> Result<()> {
        Ok(())
    }

    fn SetWorkQueueEx(&self, _: u32, _: i32) -> Result<()> {
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IMFSampleAllocatorControl_Impl for Module_Impl {
    fn SetDefaultAllocator(&self, id: u32, allocator: Ref<IUnknown>) -> Result<()> {
        self.state()?.stream(id)?.allocator = allocator.as_ref().and_then(|allocator| allocator.cast().ok());
        Ok(())
    }

    fn GetAllocatorUsage(&self, id: u32, input: *mut u32, usage: *mut MFSampleAllocatorUsage) -> Result<()> {
        let treated = self.state()?.stream(id)?.treated();
        if input.is_null() || usage.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: the caller's out-pointers, not null.
        unsafe {
            input.write(id);
            usage.write(if treated {
                MFSampleAllocatorUsage_UsesProvidedAllocator
            } else {
                MFSampleAllocatorUsage_DoesNotAllocate
            });
        }
        Ok(())
    }
}

#[allow(non_snake_case)]
impl IMFMediaEventGenerator_Impl for Module_Impl {
    fn GetEvent(&self, flags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
        // SAFETY: a live object. May wait: the lock is not held.
        unsafe { self.events.GetEvent(flags.0) }
    }

    fn BeginGetEvent(&self, callback: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
        // SAFETY: the caller's live objects.
        unsafe { self.events.BeginGetEvent(callback.as_ref(), state.as_ref()) }
    }

    fn EndGetEvent(&self, result: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
        // SAFETY: the caller's live object.
        unsafe { self.events.EndGetEvent(result.as_ref()) }
    }

    fn QueueEvent(&self, event: u32, extended: *const GUID, status: HRESULT, value: *const PROPVARIANT) -> Result<()> {
        // SAFETY: the caller's arguments, as they came.
        unsafe { self.events.QueueEventParamVar(event, extended, status, value) }
    }
}

/// The camera's own settings (exposure, white balance…) go through to it.
#[allow(non_snake_case)]
impl IKsControl_Impl for Module_Impl {
    fn KsProperty(
        &self,
        id: *const KSIDENTIFIER,
        size: u32,
        data: *mut c_void,
        length: u32,
        read: *mut u32,
    ) -> Result<()> {
        ask!(self.control()?, KsProperty, id, size, data, length, read)
    }

    fn KsMethod(
        &self,
        id: *const KSIDENTIFIER,
        size: u32,
        data: *mut c_void,
        length: u32,
        read: *mut u32,
    ) -> Result<()> {
        ask!(self.control()?, KsMethod, id, size, data, length, read)
    }

    fn KsEvent(
        &self,
        id: *const KSIDENTIFIER,
        size: u32,
        data: *mut c_void,
        length: u32,
        read: *mut u32,
    ) -> Result<()> {
        ask!(self.control()?, KsEvent, id, size, data, length, read)
    }
}

#[implement(IClassFactory)]
struct Factory;

#[allow(non_snake_case)]
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, kind: *const GUID, object: *mut *mut c_void) -> Result<()> {
        if object.is_null() || kind.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: the caller's out-pointer, not null.
        unsafe { object.write(std::ptr::null_mut()) };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let module: IUnknown = Module::new()?.into();
        // SAFETY: a live object, and the caller's name and place for the interface.
        unsafe { module.query(kind, object).ok() }
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// How Windows gets the module.
///
/// # Safety
///
/// The three pointers are COM's: two names to read and a place to write.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    kind: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    if class.is_null() || kind.is_null() || object.is_null() {
        return E_POINTER;
    }
    // SAFETY: not null, and the caller's to read and write.
    unsafe {
        object.write(std::ptr::null_mut());
        if *class != CLASS {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IUnknown = Factory.into();
        factory.query(kind, object)
    }
}

/// Never: Windows ends the process that films soon after the last program stops.
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
