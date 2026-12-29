//! The module between a made-up camera and Windows' part, played here: choosing a format,
//! filming, changing the effect meanwhile, stopping, shutting down. Without Windows' JPEG
//! decoder, which only a real PC has.

#![cfg(windows)]
#![allow(unsafe_code, non_snake_case, clippy::undocumented_unsafe_blocks)]

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rigsapp_backdrop::settings::{self, Effect};
use rigsapp_backdrop::{Adjust, Adjustment, Picture};
use rigsapp_camera::{CLASS, DllGetClassObject};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Media::KernelStreaming::{
    IKsControl, IKsControl_Impl, KSIDENTIFIER, PINNAME_IMAGE, PINNAME_VIDEO_CAPTURE,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, IClassFactory};
use windows::core::{Error, GUID, IUnknown, Interface, OutRef, Ref, Result, implement};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

fn kind(subtype: GUID, width: u32, height: u32, rate: u32) -> IMFMediaType {
    unsafe {
        let kind = MFCreateMediaType().unwrap();
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
        kind.SetGUID(&MF_MT_SUBTYPE, &subtype).unwrap();
        kind.SetUINT64(&MF_MT_FRAME_SIZE, u64::from(width) << 32 | u64::from(height))
            .unwrap();
        kind.SetUINT64(&MF_MT_FRAME_RATE, u64::from(rate) << 32 | 1).unwrap();
        kind
    }
}

/// Stream 0 films; stream 3 takes photographs.
#[implement(IMFDeviceTransform, IKsControl)]
struct Camera {
    asked: Arc<Mutex<Vec<u32>>>,
}

fn stream(id: u32) -> Vec<IMFMediaType> {
    match id {
        0 => vec![
            kind(MFVideoFormat_YUY2, WIDTH, HEIGHT, 30),
            kind(MFVideoFormat_NV12, WIDTH, HEIGHT, 30),
            kind(MFVideoFormat_YUY2, WIDTH, HEIGHT, 15),
            kind(MFVideoFormat_H264, WIDTH, HEIGHT, 60),
        ],
        _ => vec![kind(MFVideoFormat_YUY2, 1920, 1080, 1)],
    }
}

macro_rules! absent {
    ($($name:ident($($kind:ty),*) $(-> $result:ty)?;)*) => {
        $(fn $name(&self, $(_: $kind),*) -> Result<absent!(@ $($result)?)> { Err(E_NOTIMPL.into()) })*
    };
    (@) => { () };
    (@ $result:ty) => { $result };
}

impl IMFDeviceTransform_Impl for Camera_Impl {
    fn GetOutputAvailableType(&self, id: u32, index: u32) -> Result<IMFMediaType> {
        stream(id)
            .into_iter()
            .nth(index as usize)
            .ok_or_else(|| MF_E_NO_MORE_TYPES.into())
    }

    fn GetOutputStreamAttributes(&self, id: u32) -> Result<IMFAttributes> {
        let mut store = None;
        unsafe {
            MFCreateAttributes(&mut store, 1)?;
            let store: IMFAttributes = store.unwrap();
            let name = if id == 0 { PINNAME_VIDEO_CAPTURE } else { PINNAME_IMAGE };
            store.SetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY, &name)?;
            store.SetUINT32(&MF_DEVICESTREAM_STREAM_ID, id)?;
            Ok(store)
        }
    }

    fn GetStreamCount(&self, inputs: *mut u32, outputs: *mut u32) -> Result<()> {
        unsafe {
            inputs.write(0);
            outputs.write(2);
        }
        Ok(())
    }

    fn GetStreamIDs(&self, _: u32, _: *mut u32, room: u32, ids: *mut u32) -> Result<()> {
        assert_eq!(room, 2);
        unsafe {
            ids.write(0);
            ids.add(1).write(3);
        }
        Ok(())
    }

    fn GetInputStreamPreferredState(&self, _: u32, _: *mut DeviceStreamState, _: OutRef<IMFMediaType>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    absent! {
        InitializeTransform(Ref<IMFAttributes>);
        GetInputAvailableType(u32, u32) -> IMFMediaType;
        GetInputCurrentType(u32) -> IMFMediaType;
        GetInputStreamAttributes(u32) -> IMFAttributes;
        GetOutputCurrentType(u32) -> IMFMediaType;
        ProcessEvent(u32, Ref<IMFMediaEvent>);
        ProcessInput(u32, Ref<IMFSample>, u32);
        ProcessMessage(MFT_MESSAGE_TYPE, usize);
        ProcessOutput(u32, u32, *mut MFT_OUTPUT_DATA_BUFFER, *mut u32);
        SetInputStreamState(u32, Ref<IMFMediaType>, DeviceStreamState, u32);
        GetInputStreamState(u32) -> DeviceStreamState;
        SetOutputStreamState(u32, Ref<IMFMediaType>, DeviceStreamState, u32);
        GetOutputStreamState(u32) -> DeviceStreamState;
        FlushInputStream(u32, u32);
        FlushOutputStream(u32, u32);
    }
}

impl IKsControl_Impl for Camera_Impl {
    fn KsProperty(&self, _: *const KSIDENTIFIER, size: u32, _: *mut c_void, _: u32, read: *mut u32) -> Result<()> {
        self.asked.lock().unwrap().push(size);
        unsafe { read.write(4) };
        Ok(())
    }

    absent! {
        KsMethod(*const KSIDENTIFIER, u32, *mut c_void, u32, *mut u32);
        KsEvent(*const KSIDENTIFIER, u32, *mut c_void, u32, *mut u32);
    }
}

struct Everywhere<T>(T);
unsafe impl<T> Send for Everywhere<T> {}

impl<T> Everywhere<T> {
    fn get(&self) -> &T {
        &self.0
    }
}

/// Windows' part: sets the camera when asked, and fetches the pictures, each announced once.
/// It is late as long as `late` is locked.
fn windows(module: &IMFDeviceTransform, late: &Arc<Mutex<()>>) -> Receiver<Everywhere<(u32, IMFSample)>> {
    let (send, receive) = channel();
    let module = Everywhere(module.clone());
    let late = Arc::clone(late);
    std::thread::spawn(move || unsafe {
        let module = module.get();
        let events: IMFMediaEventGenerator = module.cast().unwrap();
        while let Ok(event) = events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) {
            let id = event.GetUINT32(&MF_EVENT_MFT_INPUT_STREAM_ID).unwrap();
            if event.GetType().unwrap() == METransformInputStreamStateChanged.0 as u32 {
                let mut state = DeviceStreamState::default();
                let mut kind = None;
                module.GetInputStreamPreferredState(id, &mut state, &mut kind).unwrap();
                module.SetInputStreamState(id, kind.as_ref(), state, 0).unwrap();
                continue;
            }
            assert_eq!(event.GetType().unwrap(), METransformHaveOutput.0 as u32);
            drop(late.lock().unwrap());
            let mut out = [0, 3].map(|id| MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: id,
                ..Default::default()
            });
            let mut status = 0;
            module.ProcessOutput(0, 2, out.as_mut_ptr(), &mut status).unwrap();
            // Stopping empties what was announced; nothing else may.
            let empty = out.iter().all(|buffer| buffer.pSample.is_none());
            assert!(!empty || module.GetOutputStreamState(0).unwrap() == DeviceStreamState_Stop);
            for buffer in out {
                if let Some(sample) = ManuallyDrop::into_inner(buffer.pSample) {
                    let _ = send.send(Everywhere((buffer.dwStreamID, sample)));
                }
            }
        }
    });
    receive
}

/// Black and white squares, in the format given.
fn picture(subtype: GUID, time: i64) -> IMFSample {
    let (width, height) = (WIDTH as usize, HEIGHT as usize);
    let luma = |x: usize, y: usize| if (x / 8 + y / 8).is_multiple_of(2) { 40 } else { 200 };
    let mut bytes = Vec::new();
    for y in 0..height {
        for x in 0..width {
            bytes.push(luma(x, y));
            if subtype == MFVideoFormat_YUY2 {
                bytes.push(128);
            }
        }
    }
    if subtype == MFVideoFormat_NV12 {
        bytes.resize(width * height * 3 / 2, 128);
    }
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes.len() as u32).unwrap();
        let mut first = std::ptr::null_mut();
        buffer.Lock(&mut first, None, None).unwrap();
        first.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        buffer.Unlock().unwrap();
        buffer.SetCurrentLength(bytes.len() as u32).unwrap();
        let sample = MFCreateSample().unwrap();
        sample.AddBuffer(&buffer).unwrap();
        sample.SetSampleTime(time).unwrap();
        sample.SetUINT32(&MFSampleExtension_CleanPoint, 1).unwrap();
        sample
    }
}

/// Gives a picture as Windows does: the module gets the caller's reference, and must release it.
fn give(module: &IMFDeviceTransform, id: u32, sample: IMFSample) {
    unsafe { module.ProcessInput(id, &sample, 0) }.unwrap();
    std::mem::forget(sample);
}

/// How many references a picture has.
fn held(sample: &IMFSample) -> u32 {
    let sample: &IUnknown = sample.into();
    unsafe {
        (sample.vtable().AddRef)(sample.as_raw());
        (sample.vtable().Release)(sample.as_raw())
    }
}

/// The camera's own memory: so many pictures, and no more until one comes back. A real webcam
/// stopped filming after 40 pictures that the module had not released.
struct Pool(Vec<IMFSample>);

impl Pool {
    fn new(subtype: GUID) -> Self {
        Self((0..8).map(|_| picture(subtype, 0)).collect())
    }

    fn give(&self, module: &IMFDeviceTransform, id: u32, time: i64) {
        let free = self.0.iter().find(|sample| held(sample) == 1);
        let sample = free.unwrap_or_else(|| panic!("the camera has no memory left at picture {time}"));
        unsafe { sample.SetSampleTime(time) }.unwrap();
        give(module, id, sample.clone());
    }

    /// Everything came back, and nothing was released twice.
    fn whole(&self) {
        assert!(self.0.iter().all(|sample| held(sample) == 1));
    }
}

/// The brightness of the picture's middle lines.
fn middle(sample: &IMFSample) -> Vec<u8> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer().unwrap();
        let mut first = std::ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&mut first, None, Some(&mut length)).unwrap();
        assert_eq!(length, WIDTH * HEIGHT * 3 / 2);
        let bytes = std::slice::from_raw_parts(first, length as usize).to_vec();
        buffer.Unlock().unwrap();
        let width = WIDTH as usize;
        bytes[80 * width..100 * width].to_vec()
    }
}

fn contrast(bytes: &[u8]) -> u8 {
    bytes.iter().max().unwrap() - bytes.iter().min().unwrap()
}

#[test]
fn films_through_the_module() {
    let data = std::env::temp_dir().join(format!("rigsapp-camera-test-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    // SAFETY: before any other thread of this test.
    unsafe { std::env::set_var("ProgramData", &data) };
    let folder = settings::folder().unwrap();
    settings::set_effect(&folder, Effect::Off).unwrap();
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap();
        let mut factory = std::ptr::null_mut();
        DllGetClassObject(&CLASS, &IClassFactory::IID, &mut factory).unwrap();
        let factory = IClassFactory::from_raw(factory);
        let module: IMFDeviceTransform = factory.CreateInstance(None::<&IUnknown>).unwrap();

        let asked = Arc::new(Mutex::new(Vec::new()));
        let camera: IMFDeviceTransform = Camera {
            asked: Arc::clone(&asked),
        }
        .into();
        let mut store = None;
        MFCreateAttributes(&mut store, 1).unwrap();
        let store: IMFAttributes = store.unwrap();
        store
            .SetUnknown(&MF_DEVICEMFT_CONNECTED_FILTER_KSCONTROL, &camera)
            .unwrap();
        module.InitializeTransform(&store).unwrap();

        // The same streams, with the numbers of the camera's.
        let (mut inputs, mut outputs) = (0, 0);
        module.GetStreamCount(&mut inputs, &mut outputs).unwrap();
        assert_eq!((inputs, outputs), (2, 2));
        let mut ids = [9; 2];
        module
            .GetStreamIDs(0, std::ptr::null_mut(), 2, ids.as_mut_ptr())
            .unwrap();
        assert_eq!(ids, [0, 3]);
        // Each size and rate once, in NV12; the photographs as they are.
        let offered = |id: u32| -> Vec<IMFMediaType> {
            (0..)
                .map_while(|index| module.GetOutputAvailableType(id, index).ok())
                .collect()
        };
        let films = offered(0);
        assert_eq!(films.len(), 2);
        for kind in &films {
            assert_eq!(kind.GetGUID(&MF_MT_SUBTYPE).unwrap(), MFVideoFormat_NV12);
        }
        assert_eq!(offered(3)[0].GetGUID(&MF_MT_SUBTYPE).unwrap(), MFVideoFormat_YUY2);
        // The easiest coding is asked of the camera.
        let used = module.GetInputAvailableType(0, 0).unwrap();
        assert_eq!(used.GetGUID(&MF_MT_SUBTYPE).unwrap(), MFVideoFormat_NV12);
        assert!(module.GetOutputCurrentType(0).is_err());
        assert!(module.GetOutputAvailableType(1, 0).is_err());

        // The camera's settings still reach it, from the module and from a stream.
        let attributes = module.GetOutputStreamAttributes(0).unwrap();
        assert_eq!(attributes.GetUINT32(&MF_DEVICESTREAM_STREAM_ID).unwrap(), 0);
        assert_eq!(
            attributes.GetGUID(&MF_DEVICESTREAM_STREAM_CATEGORY).unwrap(),
            PINNAME_VIDEO_CAPTURE
        );
        for control in [module.cast::<IKsControl>(), attributes.cast::<IKsControl>()] {
            let id = KSIDENTIFIER::default();
            let mut read = 0;
            control
                .unwrap()
                .KsProperty(&id, 24, std::ptr::null_mut(), 0, &mut read)
                .unwrap();
            assert_eq!(read, 4);
        }
        assert_eq!(*asked.lock().unwrap(), [24, 24]);

        let late = Arc::new(Mutex::new(()));
        let pictures = windows(&module, &late);
        let next = || pictures.recv_timeout(Duration::from_secs(5)).unwrap().0;
        // Not filming yet: nothing comes out, and the picture still goes back.
        let early = Pool::new(MFVideoFormat_NV12);
        for time in 0..20 {
            early.give(&module, 0, time);
        }
        early.whole();
        module
            .SetOutputStreamState(0, &films[0], DeviceStreamState_Stop, 0)
            .unwrap();
        assert!(pictures.recv_timeout(Duration::from_millis(100)).is_err());

        for (offered, subtype) in [(&films[0], MFVideoFormat_NV12), (&films[1], MFVideoFormat_YUY2)] {
            settings::set_effect(&folder, Effect::Off).unwrap();
            module
                .SetOutputStreamState(0, offered, DeviceStreamState_Run, 0)
                .unwrap();
            assert_eq!(module.GetInputStreamState(0).unwrap(), DeviceStreamState_Run);
            let camera = module.GetInputCurrentType(0).unwrap();
            assert_eq!(camera.GetGUID(&MF_MT_SUBTYPE).unwrap(), subtype);
            give(&module, 0, picture(subtype, 77));
            let (id, sample) = next();
            assert_eq!((id, sample.GetSampleTime().unwrap()), (0, 77));
            assert_eq!(sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap(), 1);
            assert_eq!(contrast(&middle(&sample)), 160);

            // Changed while filming.
            settings::set_effect(&folder, Effect::Blur(100)).unwrap();
            std::thread::sleep(Duration::from_millis(500));
            give(&module, 0, picture(subtype, 78));
            assert!(contrast(&middle(&next().1)) < 40);
            settings::set_picture(&folder, &Picture::from_rgba(2, 2, &[255; 16]).unwrap()).unwrap();
            settings::set_effect(&folder, Effect::Picture).unwrap();
            std::thread::sleep(Duration::from_millis(500));
            give(&module, 0, picture(subtype, 79));
            let behind = middle(&next().1);
            assert!(behind.iter().filter(|value| **value > 230).count() * 10 > behind.len() * 9);

            // Rigsapp's own zoom and colours, without a background.
            settings::set_effect(&folder, Effect::Off).unwrap();
            let mut adjust = Adjust::default();
            for (adjustment, value) in [
                (Adjustment::Zoom, 200),
                (Adjustment::Mirror, 1),
                (Adjustment::Vibrance, 50),
                (Adjustment::Follow, 1),
            ] {
                adjust.set(adjustment, value);
            }
            settings::set_adjust(&folder, &adjust).unwrap();
            std::thread::sleep(Duration::from_millis(500));
            give(&module, 0, picture(subtype, 80));
            assert!(contrast(&middle(&next().1)) > 100);
            settings::set_adjust(&folder, &Adjust::default()).unwrap();
        }

        // Many pictures: the memory comes back.
        let pool = Pool::new(MFVideoFormat_YUY2);
        for time in 0..100 {
            let effect = [Effect::Off, Effect::Blur(60), Effect::Picture][time as usize / 34];
            settings::set_effect(&folder, effect).unwrap();
            pool.give(&module, 0, time);
            assert_eq!(next().1.GetSampleTime().unwrap(), time);
        }
        pool.whole();

        // Windows is late, as when a new background takes long: only the last pictures are
        // kept, each announced once.
        let waits = late.lock().unwrap();
        for time in 100..120 {
            pool.give(&module, 0, time);
        }
        pool.whole();
        drop(waits);
        let mut last = 0;
        while let Ok(Everywhere((_, sample))) = pictures.recv_timeout(Duration::from_millis(300)) {
            last = sample.GetSampleTime().unwrap();
        }
        assert_eq!(last, 119);

        // A program keeps every picture: the others still get theirs.
        let kept: Vec<IMFSample> = (0..25)
            .map(|time| {
                give(&module, 0, picture(MFVideoFormat_YUY2, time));
                next().1
            })
            .collect();
        assert_eq!(kept.len(), 25);
        drop(kept);

        // Started and stopped again and again while the camera gives pictures.
        let feeding = Arc::new(AtomicBool::new(true));
        let feeder = {
            let (module, feeding) = (Everywhere(module.clone()), Arc::clone(&feeding));
            std::thread::spawn(move || {
                let module = module.get();
                while feeding.load(Ordering::Relaxed) {
                    give(module, 0, picture(MFVideoFormat_YUY2, 5));
                }
            })
        };
        for round in 0..30 {
            let state = [DeviceStreamState_Pause, DeviceStreamState_Stop][round % 2];
            module.SetOutputStreamState(0, None::<&IMFMediaType>, state, 0).unwrap();
            let effect = [Effect::Picture, Effect::Blur(60), Effect::Off][round % 3];
            settings::set_effect(&folder, effect).unwrap();
            while pictures.try_recv().is_ok() {}
            module
                .SetOutputStreamState(0, &films[1], DeviceStreamState_Run, 0)
                .unwrap();
            next();
        }
        feeding.store(false, Ordering::Relaxed);
        feeder.join().unwrap();
        while pictures.recv_timeout(Duration::from_millis(300)).is_ok() {}

        // Another stream, passed on untouched.
        module
            .SetOutputStreamState(3, &offered(3)[0], DeviceStreamState_Run, 0)
            .unwrap();
        let photograph = picture(MFVideoFormat_YUY2, 5);
        give(&module, 3, photograph.clone());
        let (id, same) = next();
        assert_eq!((id, &same), (3, &photograph));
        drop(same);
        assert_eq!(held(&photograph), 1);

        module
            .SetOutputStreamState(0, None::<&IMFMediaType>, DeviceStreamState_Stop, 0)
            .unwrap();
        assert_eq!(module.GetOutputStreamState(0).unwrap(), DeviceStreamState_Stop);
        module.cast::<IMFShutdown>().unwrap().Shutdown().unwrap();
        let after = module.GetStreamCount(&mut inputs, &mut outputs);
        assert_eq!(after.map_err(|error: Error| error.code()), Err(MF_E_SHUTDOWN));
    }
    let journal = std::fs::read_to_string(folder.join("module.log")).unwrap();
    println!("{journal}");
    assert!(journal.contains("running") && !journal.contains("could not") && !journal.contains("effect was left out"));
    let _ = std::fs::remove_dir_all(&data);
}
