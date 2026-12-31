//! Captures MusicKit's sound with a Core Audio process tap.
//!
//! MusicKit's application player renders in a system service, one for each app that uses it. All
//! of them have the same bundle id, and no public call tells which app one belongs to.

use std::any::Any;
use std::ffi::{CStr, c_void};
use std::num::NonZero;
use std::ptr::{self, NonNull};
use std::slice;
use std::sync::Mutex;

use anyhow::{Context, Result, bail, ensure};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use log::warn;
use objc2::AnyThread;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_core_audio::{
    AudioDeviceCreateIOProcIDWithBlock, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID,
    AudioDeviceStart, AudioDeviceStop, AudioHardwareCreateAggregateDevice,
    AudioHardwareCreateProcessTap, AudioHardwareDestroyAggregateDevice,
    AudioHardwareDestroyProcessTap, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize,
    AudioObjectID, AudioObjectPropertyAddress, AudioObjectPropertySelector, CATapDescription,
    CATapMuteBehavior, kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceTapAutoStartKey, kAudioAggregateDeviceTapListKey,
    kAudioAggregateDeviceUIDKey, kAudioHardwarePropertyProcessObjectList,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
    kAudioObjectUnknown, kAudioProcessPropertyBundleID, kAudioProcessPropertyIsRunningOutput,
    kAudioProcessPropertyPID, kAudioSubTapUIDKey, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{
    AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, kAudioFormatFlagIsFloat,
    kAudioFormatFlagIsNonInterleaved, kAudioFormatLinearPCM,
};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{
    NSArray, NSDictionary, NSNumber, NSOperatingSystemVersion, NSProcessInfo, NSString, NSUUID,
};

use super::{CapturePlatform, CaptureSink, PlayerProcess, lock};

/// The service that plays for an app's `ApplicationMusicPlayer`.
const PLAYER_SERVICE: &str = "com.apple.MediaPlayer.RemotePlayerService";

/// Core Audio's process taps, from macOS 14.4 on. The functions are there from 14.2 on, and are
/// not called on an older system: they do not exist there.
pub(super) fn platform() -> Option<Box<dyn CapturePlatform>> {
    let version = NSOperatingSystemVersion {
        majorVersion: 14,
        minorVersion: 4,
        patchVersion: 0,
    };
    NSProcessInfo::processInfo()
        .isOperatingSystemAtLeastVersion(version)
        .then(|| Box::new(ProcessTaps) as Box<dyn CapturePlatform>)
}

struct ProcessTaps;

impl CapturePlatform for ProcessTaps {
    // The capture's thread has no run loop that would empty a pool, and lives as long as the player.
    fn playing(&self) -> Result<Vec<PlayerProcess>> {
        autoreleasepool(|_| playing(|bundle_id| bundle_id == PLAYER_SERVICE))
    }

    fn capture(&self, process: PlayerProcess, sink: CaptureSink) -> Result<Box<dyn Any + Send>> {
        let tap = autoreleasepool(|_| ProcessTap::start(&[process], Some(sink)))?;
        Ok(Box::new(tap))
    }

    // No public call asks for the permission. Starting a tap does, also one of no process at all.
    fn ask_permission(&self) -> Result<()> {
        autoreleasepool(|_| ProcessTap::start(&[], None)).map(drop)
    }
}

fn check(status: i32, what: &str) -> Result<()> {
    ensure!(status == 0, "{what} failed with status {status}");
    Ok(())
}

fn address(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Reads a property whose value is a `T`.
///
/// # Safety
///
/// The value of `selector` must be a `T`, for which any bytes the system writes are valid.
unsafe fn read<T>(
    object: AudioObjectID,
    selector: AudioObjectPropertySelector,
    initial: T,
) -> Result<T> {
    let mut value = initial;
    let expected = u32::try_from(size_of::<T>())?;
    let mut size = expected;
    // SAFETY: the pointers are to locals that outlive the call, and `size` is the value's size.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address(selector)),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    check(status, "Reading an audio property")?;
    ensure!(size == expected, "An audio property has {size} bytes");
    Ok(value)
}

/// The processes that play sound right now and whose bundle id is `wanted`. One that ends while
/// this looks is left out.
fn playing(wanted: impl Fn(&str) -> bool) -> Result<Vec<PlayerProcess>> {
    let mut found = Vec::new();
    for object in process_objects()? {
        // SAFETY: the value is a `UInt32`.
        let running = unsafe { read(object, kAudioProcessPropertyIsRunningOutput, 0u32) };
        if !running.is_ok_and(|running| running != 0)
            || !bundle_id(object).is_some_and(|id| wanted(&id))
        {
            continue;
        }
        // SAFETY: the value is a `pid_t`.
        if let Ok(pid) = unsafe { read(object, kAudioProcessPropertyPID, 0i32) } {
            found.push(PlayerProcess { object, pid });
        }
    }
    Ok(found)
}

fn process_objects() -> Result<Vec<AudioObjectID>> {
    let system = AudioObjectID::try_from(kAudioObjectSystemObject)?;
    let address = address(kAudioHardwarePropertyProcessObjectList);
    let mut size = 0u32;
    // SAFETY: the pointers are to locals that outlive the call.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            system,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
        )
    };
    check(status, "Sizing the list of audio processes")?;
    let mut objects: Vec<AudioObjectID> =
        vec![kAudioObjectUnknown; size as usize / size_of::<AudioObjectID>()];
    let Some(first) = NonNull::new(objects.as_mut_ptr()) else {
        return Ok(objects);
    };
    size = u32::try_from(size_of_val(objects.as_slice()))?;
    // SAFETY: `objects` holds `size` bytes, and the others are locals that outlive the call.
    let status = unsafe {
        AudioObjectGetPropertyData(
            system,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            first.cast(),
        )
    };
    check(status, "Listing the audio processes")?;
    // The list may have become shorter since it was sized.
    objects.truncate(size as usize / size_of::<AudioObjectID>());
    Ok(objects)
}

fn bundle_id(object: AudioObjectID) -> Option<String> {
    // SAFETY: the value is a `CFStringRef`, which is null or one that the caller releases.
    // `NSString` is toll-free bridged with it.
    let id = unsafe {
        let id: *mut NSString =
            read(object, kAudioProcessPropertyBundleID, ptr::null_mut()).ok()?;
        Retained::from_raw(id)?
    };
    Some(id.to_string())
}

/// A running capture. Dropping it ends the capture.
struct ProcessTap {
    tap: AudioObjectID,
    device: AudioObjectID,
    callback: AudioDeviceIOProcID,
    queue: DispatchRetained<DispatchQueue>,
}

impl ProcessTap {
    /// Captures what `processes` play. Without a `sink` the samples are not looked at.
    fn start(processes: &[PlayerProcess], sink: Option<CaptureSink>) -> Result<Self> {
        let processes: Vec<_> = processes
            .iter()
            .map(|process| NSNumber::new_u32(process.object))
            .collect();
        let processes = NSArray::from_retained_slice(&processes);
        // SAFETY: the array holds audio object ids, as this initializer wants. The tap only
        // listens, and no other process sees it.
        let (description, tap_uid) = unsafe {
            let description = CATapDescription::initStereoMixdownOfProcesses(
                CATapDescription::alloc(),
                &processes,
            );
            description.setName(&NSString::from_str("Rune visuals"));
            description.setPrivate(true);
            description.setMuteBehavior(CATapMuteBehavior::Unmuted);
            let tap_uid = description.UUID().UUIDString();
            (description, tap_uid)
        };
        // From here on, dropping `this` undoes what succeeded.
        let mut this = Self {
            tap: kAudioObjectUnknown,
            device: kAudioObjectUnknown,
            callback: None,
            // The samples are only looked at, so they need no realtime thread.
            queue: DispatchQueue::new("ci.not.rune.hosted-capture", DispatchQueueAttr::SERIAL),
        };
        // SAFETY: both pointers are valid for the call.
        let status = unsafe { AudioHardwareCreateProcessTap(Some(&description), &mut this.tap) };
        check(status, "Creating the process tap")?;

        let listener = sink.map(|sink| this.listener(sink)).transpose()?;

        let device = aggregate_device(&tap_uid);
        // SAFETY: `NSDictionary` is toll-free bridged with `CFDictionary`, and the pointers are
        // valid for the call.
        let status = unsafe {
            AudioHardwareCreateAggregateDevice(
                &*Retained::as_ptr(&device).cast::<CFDictionary>(),
                NonNull::from(&mut this.device),
            )
        };
        check(status, "Creating the capture device")?;

        // The queue runs one block at a time, so the lock is always free.
        let listener = Mutex::new(listener);
        let block = RcBlock::new(
            move |_: NonNull<AudioTimeStamp>,
                  input: NonNull<AudioBufferList>,
                  _: NonNull<AudioTimeStamp>,
                  _: NonNull<AudioBufferList>,
                  _: NonNull<AudioTimeStamp>| {
                let mut listener = lock(&listener);
                let Some((sink, channels)) = &mut *listener else {
                    return;
                };
                // SAFETY: the system passes a valid list, which stays so during the call.
                if let Some(samples) = unsafe { samples(input.as_ref(), channels.get()) } {
                    sink.write(samples);
                }
            },
        );
        // SAFETY: the system copies the block, whose captures may move between threads.
        let status = unsafe {
            AudioDeviceCreateIOProcIDWithBlock(
                NonNull::from(&mut this.callback),
                this.device,
                Some(&this.queue),
                RcBlock::as_ptr(&block),
            )
        };
        check(status, "Creating the capture callback")?;
        // The first start asks the user for the permission, and may last until they answer.
        // SAFETY: the callback was made for this device.
        let status = unsafe { AudioDeviceStart(this.device, this.callback) };
        check(status, "Starting the capture")?;
        Ok(this)
    }

    /// `sink`, ready for the tap's samples, and how many channels they have.
    fn listener(&self, mut sink: CaptureSink) -> Result<(CaptureSink, rodio::ChannelCount)> {
        // SAFETY: the value is an `AudioStreamBasicDescription`, which is plain numbers.
        let format = unsafe {
            read(
                self.tap,
                kAudioTapPropertyFormat,
                AudioStreamBasicDescription {
                    mSampleRate: 0.0,
                    mFormatID: 0,
                    mFormatFlags: 0,
                    mBytesPerPacket: 0,
                    mFramesPerPacket: 0,
                    mBytesPerFrame: 0,
                    mChannelsPerFrame: 0,
                    mBitsPerChannel: 0,
                    mReserved: 0,
                },
            )
        }?;
        let (channels, sample_rate) = usable_format(&format)?;
        sink.set_format(channels, sample_rate);
        Ok((sink, channels))
    }
}

impl Drop for ProcessTap {
    fn drop(&mut self) {
        let report = |status: i32, what: &str| {
            if let Err(error) = check(status, what) {
                warn!("{error:#}");
            }
        };
        // SAFETY: each of these exists, and is not used after it is destroyed.
        unsafe {
            if self.callback.is_some() {
                report(
                    AudioDeviceStop(self.device, self.callback),
                    "Stopping the capture",
                );
                report(
                    AudioDeviceDestroyIOProcID(self.device, self.callback),
                    "Removing the capture callback",
                );
            }
            if self.device != kAudioObjectUnknown {
                report(
                    AudioHardwareDestroyAggregateDevice(self.device),
                    "Removing the capture device",
                );
            }
            if self.tap != kAudioObjectUnknown {
                report(
                    AudioHardwareDestroyProcessTap(self.tap),
                    "Removing the process tap",
                );
            }
        }
    }
}

/// The channels and sample rate of a tap whose samples are interleaved `f32`.
fn usable_format(
    format: &AudioStreamBasicDescription,
) -> Result<(rodio::ChannelCount, rodio::SampleRate)> {
    if format.mFormatID != kAudioFormatLinearPCM
        || format.mFormatFlags & kAudioFormatFlagIsFloat == 0
        || format.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0
        || format.mBitsPerChannel != 32
    {
        bail!("The tap has an unknown format: {format:?}");
    }
    let channels = u16::try_from(format.mChannelsPerFrame).ok();
    Ok((
        channels
            .and_then(NonZero::new)
            .with_context(|| format!("The tap has {} channels", format.mChannelsPerFrame))?,
        NonZero::new(format.mSampleRate as u32)
            .with_context(|| format!("The tap runs at {} Hz", format.mSampleRate))?,
    ))
}

/// Describes a device that has the tap as its only input, so that no microphone is read with it.
/// No other process sees the device.
fn aggregate_device(tap_uid: &NSString) -> Retained<NSDictionary<NSString, AnyObject>> {
    let key = |key: &CStr| NSString::from_str(&key.to_string_lossy());
    let sub_tap: Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_slices(&[&*key(kAudioSubTapUIDKey)], &[tap_uid.as_ref()]);
    let taps = NSArray::from_retained_slice(&[sub_tap]);
    let yes = NSNumber::new_bool(true);
    let no = NSNumber::new_bool(false);
    NSDictionary::from_slices(
        &[
            &*key(kAudioAggregateDeviceNameKey),
            &*key(kAudioAggregateDeviceUIDKey),
            &*key(kAudioAggregateDeviceIsPrivateKey),
            &*key(kAudioAggregateDeviceTapAutoStartKey),
            &*key(kAudioAggregateDeviceTapListKey),
        ],
        &[
            NSString::from_str("Rune visuals").as_ref(),
            NSUUID::new().UUIDString().as_ref(),
            yes.as_ref(),
            no.as_ref(),
            taps.as_ref(),
        ],
    )
}

/// The samples of the only buffer that a device with one interleaved tap gives.
///
/// # Safety
///
/// The buffer that `list` names must be readable for as long as the result is used.
unsafe fn samples(list: &AudioBufferList, channels: u16) -> Option<&[f32]> {
    if list.mNumberBuffers != 1 {
        return None;
    }
    let buffer = &list.mBuffers[0];
    let data: *const c_void = buffer.mData;
    if buffer.mNumberChannels != u32::from(channels)
        || data.is_null()
        || !data.cast::<f32>().is_aligned()
    {
        return None;
    }
    let len = buffer.mDataByteSize as usize / size_of::<f32>();
    // SAFETY: the buffer holds that many bytes of 32-bit floats, and the pointer was checked.
    Some(unsafe { slice::from_raw_parts(data.cast(), len) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::hosted_capture::Gate;
    use crate::pcm_tap::PcmTap;
    use crate::realtime_fft::RealTimeFFT;

    fn format() -> AudioStreamBasicDescription {
        AudioStreamBasicDescription {
            mSampleRate: 48_000.0,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        }
    }

    #[test]
    fn only_interleaved_floats_are_a_usable_format() {
        let (channels, sample_rate) = usable_format(&format()).unwrap();
        assert_eq!((channels.get(), sample_rate.get()), (2, 48_000));
        let unusable = [
            AudioStreamBasicDescription {
                mFormatFlags: 0,
                ..format()
            },
            AudioStreamBasicDescription {
                mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsNonInterleaved,
                ..format()
            },
            AudioStreamBasicDescription {
                mBitsPerChannel: 64,
                ..format()
            },
            AudioStreamBasicDescription {
                mChannelsPerFrame: 0,
                ..format()
            },
            AudioStreamBasicDescription {
                mSampleRate: 0.0,
                ..format()
            },
        ];
        for format in unusable {
            assert!(usable_format(&format).is_err(), "{format:?}");
        }
    }

    #[test]
    fn the_playing_processes_can_be_listed() {
        assert!(playing(|_| false).unwrap().is_empty());
        ProcessTaps.playing().unwrap();
    }

    /// Run by hand, from an app bundle whose Info.plist has `NSAudioCaptureUsageDescription`. It
    /// ends once the question is answered, or fails after some minutes without an answer.
    #[test]
    #[ignore = "asks for a permission; run by hand"]
    fn asking_for_the_permission_ends_once_it_is_answered() {
        ProcessTaps.ask_permission().unwrap();
    }

    /// Run by hand, from an app bundle whose Info.plist has `NSAudioCaptureUsageDescription`,
    /// while the process `RUNE_TAP_PID` plays a tone with a peak of `RUNE_TAP_PEAK`. The first
    /// run asks for the permission.
    #[test]
    #[ignore = "listens to a playing process and needs a permission; run by hand"]
    fn a_playing_process_is_heard_until_the_tap_is_dropped() {
        let pid: i32 = env::var("RUNE_TAP_PID").unwrap().parse().unwrap();
        let peak: f32 = env::var("RUNE_TAP_PEAK").unwrap().parse().unwrap();
        let process = playing(|_| true)
            .unwrap()
            .into_iter()
            .find(|process| process.pid == pid)
            .expect("the process plays nothing");

        let gate = Arc::new(Mutex::new(Gate {
            open: Some(1),
            ..Gate::default()
        }));
        let pcm_tap = PcmTap::new();
        pcm_tap.set_enabled(true);
        let mut consumer = pcm_tap.take_consumer().unwrap();
        let sink = CaptureSink {
            gate: Arc::clone(&gate),
            stretch: 1,
            pcm_tap: Arc::clone(&pcm_tap),
            fft: RealTimeFFT::new().feed(),
            channels: rodio::ChannelCount::MIN,
            sample_rate: rodio::SampleRate::MIN,
            writers: None,
            scaled: Vec::new(),
        };
        let session = ProcessTaps.capture(process, sink).unwrap();
        let mut heard = Vec::new();
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            while let Ok(sample) = consumer.pop() {
                heard.push(sample);
            }
            thread::sleep(Duration::from_millis(20));
        }
        let loudest = heard
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        println!("{} samples, peak {loudest}", heard.len());
        assert!(lock(&gate).sounded);
        assert!(heard.len() > 48_000, "{} samples came", heard.len());
        assert!((loudest - peak).abs() < 0.001, "the peak is {loudest}");

        drop(session);
        thread::sleep(Duration::from_millis(100));
        while consumer.pop().is_ok() {}
        thread::sleep(Duration::from_millis(300));
        assert_eq!(consumer.slots(), 0);
    }
}
