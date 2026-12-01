use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uint, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use libloading::Library;
use tracing::warn;

const CANDIDATES: &[&str] = &[
    "Master",
    "PCM",
    "Speaker",
    "Headphone",
    "Digital",
    "Line Out",
    "Front",
];

/// alsa-lib reports a control's mute position (TLV "min is mute") as this dB value (centi-dB).
const DB_GAIN_MUTE: i64 = -9_999_999;

/// PipeWire's (and mpv's) cubic volume curve in dB: `20·log10(level³)`. `0` is silence (`-inf`).
pub fn cubic_db(level: f64) -> f64 {
    if !level.is_finite() || level <= 0.0 {
        return f64::NEG_INFINITY;
    }
    60.0 * level.min(1.0).log10()
}

/// Inverse of [`cubic_db`]: the cubic slider position (`0.0..=1.0`) that gives `db`.
pub fn cubic_level(db: f64) -> f64 {
    if db.is_nan() || db == f64::NEG_INFINITY {
        return 0.0;
    }
    10f64.powf(db / 60.0).clamp(0.0, 1.0)
}

/// What a direct DAC's hardware volume should be set to.
///
/// `db` is the exact target for controls that expose a dB range (it may be `-inf` for silence and
/// is clamped to the control's range when written); `level` is the combined `0.0..=1.0` slider
/// position, used only on controls that expose nothing but a raw range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HwGain {
    pub level: f64,
    pub db: f64,
}

impl HwGain {
    pub fn new(level: f64, db: f64) -> Self {
        Self {
            level: sanitize_unit(level),
            db: if db.is_nan() { f64::NEG_INFINITY } else { db },
        }
    }
}

/// A hardware volume control's current value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HwVolume {
    /// Control with dB information: current, lowest audible and maximum dB. `cur` is `-inf`
    /// when the control sits on its mute position.
    Db { cur: f64, min: f64, max: f64 },
    /// Control without dB information: position in its raw range (`0.0..=1.0`).
    Raw(f64),
}

impl HwVolume {
    /// The value as a cubic slider position (dB controls) or the raw fraction.
    pub fn as_level(&self) -> f64 {
        match *self {
            Self::Db { cur, .. } => cubic_level(cur),
            Self::Raw(level) => level,
        }
    }
}

struct AlsaVtable {
    _lib: Library,
    mixer_open: unsafe extern "C" fn(*mut *mut c_void, c_int) -> c_int,
    mixer_close: unsafe extern "C" fn(*mut c_void) -> c_int,
    mixer_attach: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
    mixer_selem_register: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int,
    mixer_load: unsafe extern "C" fn(*mut c_void) -> c_int,
    selem_id_malloc: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
    selem_id_free: unsafe extern "C" fn(*mut c_void),
    selem_id_set_index: unsafe extern "C" fn(*mut c_void, c_uint),
    selem_id_set_name: unsafe extern "C" fn(*mut c_void, *const c_char),
    find_selem: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void,
    first_elem: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    elem_next: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    selem_get_name: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    has_playback_volume: unsafe extern "C" fn(*mut c_void) -> c_int,
    has_playback_switch: unsafe extern "C" fn(*mut c_void) -> c_int,
    get_playback_switch: unsafe extern "C" fn(*mut c_void, c_int, *mut c_int) -> c_int,
    set_playback_switch_all: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    get_playback_db_range: unsafe extern "C" fn(*mut c_void, *mut c_long, *mut c_long) -> c_int,
    get_playback_db: unsafe extern "C" fn(*mut c_void, c_int, *mut c_long) -> c_int,
    set_playback_db_all: unsafe extern "C" fn(*mut c_void, c_long, c_int) -> c_int,
    get_playback_vol_range: unsafe extern "C" fn(*mut c_void, *mut c_long, *mut c_long) -> c_int,
    ask_playback_vol_db: unsafe extern "C" fn(*mut c_void, c_long, *mut c_long) -> c_int,
    get_playback_vol: unsafe extern "C" fn(*mut c_void, c_int, *mut c_long) -> c_int,
    set_playback_vol_all: unsafe extern "C" fn(*mut c_void, c_long) -> c_int,
}

unsafe impl Send for AlsaVtable {}
unsafe impl Sync for AlsaVtable {}

static ALSA_VT: OnceLock<Option<AlsaVtable>> = OnceLock::new();

fn vtable() -> Option<&'static AlsaVtable> {
    ALSA_VT
        .get_or_init(|| unsafe {
            let lib = Library::new("libasound.so.2")
                .or_else(|_| Library::new("libasound.so"))
                .ok()?;
            macro_rules! sym {
                ($n:literal) => {
                    *lib.get($n).ok()?
                };
            }
            Some(AlsaVtable {
                mixer_open: sym!(b"snd_mixer_open\0"),
                mixer_close: sym!(b"snd_mixer_close\0"),
                mixer_attach: sym!(b"snd_mixer_attach\0"),
                mixer_selem_register: sym!(b"snd_mixer_selem_register\0"),
                mixer_load: sym!(b"snd_mixer_load\0"),
                selem_id_malloc: sym!(b"snd_mixer_selem_id_malloc\0"),
                selem_id_free: sym!(b"snd_mixer_selem_id_free\0"),
                selem_id_set_index: sym!(b"snd_mixer_selem_id_set_index\0"),
                selem_id_set_name: sym!(b"snd_mixer_selem_id_set_name\0"),
                find_selem: sym!(b"snd_mixer_find_selem\0"),
                first_elem: sym!(b"snd_mixer_first_elem\0"),
                elem_next: sym!(b"snd_mixer_elem_next\0"),
                selem_get_name: sym!(b"snd_mixer_selem_get_name\0"),
                has_playback_volume: sym!(b"snd_mixer_selem_has_playback_volume\0"),
                has_playback_switch: sym!(b"snd_mixer_selem_has_playback_switch\0"),
                get_playback_switch: sym!(b"snd_mixer_selem_get_playback_switch\0"),
                set_playback_switch_all: sym!(b"snd_mixer_selem_set_playback_switch_all\0"),
                get_playback_db_range: sym!(b"snd_mixer_selem_get_playback_dB_range\0"),
                get_playback_db: sym!(b"snd_mixer_selem_get_playback_dB\0"),
                set_playback_db_all: sym!(b"snd_mixer_selem_set_playback_dB_all\0"),
                get_playback_vol_range: sym!(b"snd_mixer_selem_get_playback_volume_range\0"),
                ask_playback_vol_db: sym!(b"snd_mixer_selem_ask_playback_vol_dB\0"),
                get_playback_vol: sym!(b"snd_mixer_selem_get_playback_volume\0"),
                set_playback_vol_all: sym!(b"snd_mixer_selem_set_playback_volume_all\0"),
                _lib: lib,
            })
        })
        .as_ref()
}

struct MixerSession<'a> {
    vt: &'a AlsaVtable,
    mixer: *mut c_void,
    id: *mut c_void,
}

impl<'a> Drop for MixerSession<'a> {
    fn drop(&mut self) {
        unsafe {
            if !self.id.is_null() {
                (self.vt.selem_id_free)(self.id);
            }
            if !self.mixer.is_null() {
                (self.vt.mixer_close)(self.mixer);
            }
        }
    }
}

impl<'a> MixerSession<'a> {
    fn open(card: i32, with_id: bool) -> Option<Self> {
        let vt = vtable()?;
        let hw_name = CString::new(format!("hw:{card}")).ok()?;
        unsafe {
            let mut session = Self {
                vt,
                mixer: ptr::null_mut(),
                id: ptr::null_mut(),
            };
            let mut mixer: *mut c_void = ptr::null_mut();
            if (vt.mixer_open)(&raw mut mixer, 0) < 0 || mixer.is_null() {
                return None;
            }
            session.mixer = mixer;
            if (vt.mixer_attach)(session.mixer, hw_name.as_ptr()) < 0
                || (vt.mixer_selem_register)(session.mixer, ptr::null_mut(), ptr::null_mut()) < 0
                || (vt.mixer_load)(session.mixer) < 0
            {
                return None;
            }
            if with_id {
                let mut id: *mut c_void = ptr::null_mut();
                if (vt.selem_id_malloc)(&raw mut id) < 0 || id.is_null() {
                    return None;
                }
                session.id = id;
            }
            Some(session)
        }
    }

    unsafe fn find_playback_vol_elem(&self, control: &str) -> Option<*mut c_void> {
        let ctrl_name = CString::new(control).ok()?;
        unsafe {
            (self.vt.selem_id_set_index)(self.id, 0);
            (self.vt.selem_id_set_name)(self.id, ctrl_name.as_ptr());
            let elem = (self.vt.find_selem)(self.mixer, self.id);
            if elem.is_null() || (self.vt.has_playback_volume)(elem) == 0 {
                None
            } else {
                Some(elem)
            }
        }
    }
}

/// The control's dB range as `(lowest audible, max, raw minimum)` in centi-dB. On controls whose
/// minimum is a mute position the lowest audible value is the dB of the next raw step, so finite
/// targets are never written onto the mute position by accident.
#[allow(clippy::unnecessary_cast)]
unsafe fn db_range(vt: &AlsaVtable, elem: *mut c_void) -> Option<(i64, i64, i64)> {
    unsafe {
        let (mut min, mut max): (c_long, c_long) = (0, 0);
        if (vt.get_playback_db_range)(elem, &raw mut min, &raw mut max) != 0 || max <= min {
            return None;
        }
        let (min, max) = (min as i64, max as i64);
        if min > DB_GAIN_MUTE {
            return Some((min, max, min));
        }
        let (mut rmin, mut rmax): (c_long, c_long) = (0, 0);
        let mut audible: c_long = 0;
        if (vt.get_playback_vol_range)(elem, &raw mut rmin, &raw mut rmax) == 0
            && rmax > rmin
            && (vt.ask_playback_vol_db)(elem, rmin + 1, &raw mut audible) == 0
            && (audible as i64) > DB_GAIN_MUTE
            && (audible as i64) <= max
        {
            return Some((audible as i64, max, min));
        }
        None
    }
}

#[allow(clippy::unnecessary_cast)]
unsafe fn write_elem_target(vt: &AlsaVtable, elem: *mut c_void, gain_or_min: Option<HwGain>) -> bool {
    unsafe {
        if let Some((audible, max, raw_min)) = db_range(vt, elem) {
            let db = match gain_or_min {
                Some(gain) if gain.db.is_finite() => {
                    gain_to_centi_db(audible, max, gain.db) as c_long
                }
                _ => raw_min as c_long,
            };
            // dir = -1 rounds to the step at or below the target: never louder than asked.
            return (vt.set_playback_db_all)(elem, db, -1) >= 0;
        }
        let (mut rmin, mut rmax): (c_long, c_long) = (0, 0);
        if (vt.get_playback_vol_range)(elem, &raw mut rmin, &raw mut rmax) == 0 && rmax > rmin {
            let raw = match gain_or_min {
                Some(gain) => level_to_raw(rmin as i64, rmax as i64, gain.level) as c_long,
                None => rmin,
            };
            return (vt.set_playback_vol_all)(elem, raw) >= 0;
        }
        false
    }
}

pub struct AlsaMixer;

impl AlsaMixer {
    pub fn find_control(card: i32) -> Option<String> {
        let session = MixerSession::open(card, true)?;
        unsafe {
            for &name in CANDIDATES {
                if session.find_playback_vol_elem(name).is_some() {
                    return Some(name.to_owned());
                }
            }
            let mut elem = (session.vt.first_elem)(session.mixer);
            while !elem.is_null() {
                if (session.vt.has_playback_volume)(elem) != 0 {
                    let name_ptr = (session.vt.selem_get_name)(elem);
                    if !name_ptr.is_null() {
                        let s = CStr::from_ptr(name_ptr).to_string_lossy().into_owned();
                        if !s.is_empty() {
                            return Some(s);
                        }
                    }
                }
                elem = (session.vt.elem_next)(elem);
            }
        }
        None
    }

    // c_long is i64 on x86_64/aarch64 but i32 on 32-bit Linux targets.
    #[allow(clippy::unnecessary_cast)]
    pub fn read_volume(card: i32, control: &str) -> Option<HwVolume> {
        let mut out = None;
        Self::with_elem(card, control, |vt, elem| unsafe {
            let mut db: c_long = 0;
            if let Some((audible, max, _)) = db_range(vt, elem)
                && (vt.get_playback_db)(elem, 0, &raw mut db) == 0
            {
                let db = db as i64;
                out = Some(HwVolume::Db {
                    cur: if db < audible {
                        f64::NEG_INFINITY
                    } else {
                        db as f64 / 100.0
                    },
                    min: audible as f64 / 100.0,
                    max: max as f64 / 100.0,
                });
                return true;
            }
            let (mut rmin, mut rmax, mut raw): (c_long, c_long, c_long) = (0, 0, 0);
            if (vt.get_playback_vol_range)(elem, &raw mut rmin, &raw mut rmax) == 0
                && rmax > rmin
                && (vt.get_playback_vol)(elem, 0, &raw mut raw) == 0
            {
                out = Some(HwVolume::Raw(raw_to_level(rmin as i64, rmax as i64, raw as i64)));
                return true;
            }
            false
        });
        out
    }

    pub fn read_muted(card: i32, control: &str) -> Option<bool> {
        let mut out = None;
        Self::with_elem(card, control, |vt, elem| unsafe {
            if (vt.has_playback_switch)(elem) != 0 {
                let mut val: c_int = 1;
                if (vt.get_playback_switch)(elem, 0, &raw mut val) == 0 {
                    out = Some(val == 0);
                    return true;
                }
            }
            false
        });
        out
    }

    pub fn write_gain(card: i32, control: &str, gain: HwGain) -> bool {
        Self::with_elem(card, control, |vt, elem| unsafe {
            write_elem_target(vt, elem, Some(gain))
        })
    }

    /// Mutes with the control's switch, or (no switch) by writing its minimum / `restore`.
    pub fn set_mute(card: i32, control: &str, muted: bool, restore: HwGain) -> bool {
        Self::with_elem(card, control, |vt, elem| unsafe {
            if (vt.has_playback_switch)(elem) != 0 {
                return (vt.set_playback_switch_all)(elem, i32::from(!muted)) >= 0;
            }
            write_elem_target(vt, elem, (!muted).then_some(restore))
        })
    }

    fn with_elem<F>(card: i32, control: &str, mut f: F) -> bool
    where
        F: FnMut(&AlsaVtable, *mut c_void) -> bool,
    {
        let Some(session) = MixerSession::open(card, true) else {
            return false;
        };
        unsafe {
            let Some(elem) = session.find_playback_vol_elem(control) else {
                return false;
            };
            f(session.vt, elem)
        }
    }
}

enum HwOp {
    Gain {
        card: i32,
        control: String,
        gain: HwGain,
    },
    Mute {
        card: i32,
        control: String,
        muted: bool,
        restore: HwGain,
    },
}

impl HwOp {
    fn matches_kind_and_target(&self, card: i32, control: &str, is_mute: bool) -> bool {
        match self {
            Self::Gain {
                card: c,
                control: ctrl,
                ..
            } => !is_mute && *c == card && ctrl == control,
            Self::Mute {
                card: c,
                control: ctrl,
                ..
            } => is_mute && *c == card && ctrl == control,
        }
    }
}

#[derive(Default)]
struct HwWritePending {
    ops: VecDeque<HwOp>,
    in_flight: bool,
    last_written_at: Option<Instant>,
    generation: u64,
    shutdown: bool,
}

/// Asynchronous hardware mixer writer that coalesces rapid volume/mute updates per mixer target
/// while preserving relative mute/level ordering across ops so UI/PipeWire dragging never stalls
/// on `snd_mixer_*`.
pub struct CoalescedHwWriter {
    state: Arc<(Mutex<HwWritePending>, Condvar)>,
    has_pending: Arc<AtomicBool>,
    sink: Arc<dyn HwMixerSink + Send + Sync>,
    worker: Option<JoinHandle<()>>,
}

impl CoalescedHwWriter {
    pub fn new() -> Self {
        Self::with_sink(Arc::new(AlsaHardwareSink))
    }

    fn with_sink(sink: Arc<dyn HwMixerSink + Send + Sync>) -> Self {
        let state = Arc::new((Mutex::new(HwWritePending::default()), Condvar::new()));
        let has_pending = Arc::new(AtomicBool::new(false));
        let worker_state = Arc::clone(&state);
        let worker_pending = Arc::clone(&has_pending);
        let worker_sink = Arc::clone(&sink);

        let worker = match thread::Builder::new()
            .name("rustygrade-alsa-hw-writer".to_owned())
            .spawn(move || {
                let (lock, cvar) = &*worker_state;
                loop {
                    let op = {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        while !guard.shutdown && guard.ops.is_empty() {
                            worker_pending.store(false, Ordering::Release);
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                        }
                        match guard.ops.pop_front() {
                            Some(op) => {
                                guard.in_flight = true;
                                op
                            }
                            None if guard.shutdown => {
                                guard.in_flight = false;
                                worker_pending.store(false, Ordering::Release);
                                cvar.notify_all();
                                break;
                            }
                            None => continue,
                        }
                    };

                    let wrote = match op {
                        HwOp::Gain {
                            card,
                            control,
                            gain,
                        } => worker_sink.write_gain(card, &control, gain),
                        HwOp::Mute {
                            card,
                            control,
                            muted,
                            restore,
                        } => worker_sink.set_mute(card, &control, muted, restore),
                    };
                    {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        guard.in_flight = false;
                        if wrote {
                            guard.last_written_at = Some(Instant::now());
                        }
                        guard.generation = guard.generation.wrapping_add(1);
                        if guard.ops.is_empty() {
                            worker_pending.store(false, Ordering::Release);
                            cvar.notify_all();
                        }
                    }
                }
            }) {
            Ok(h) => Some(h),
            Err(e) => {
                warn!("failed to spawn ALSA hw writer thread, using synchronous fallback: {e}");
                None
            }
        };

        Self {
            state,
            has_pending,
            sink,
            worker,
        }
    }

    fn push_op(&self, op: HwOp) {
        if self.worker.is_none() {
            let wrote = match op {
                HwOp::Gain {
                    card,
                    control,
                    gain,
                } => self.sink.write_gain(card, &control, gain),
                HwOp::Mute {
                    card,
                    control,
                    muted,
                    restore,
                } => self.sink.set_mute(card, &control, muted, restore),
            };
            if wrote {
                let (lock, _) = &*self.state;
                let mut guard = match lock.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard.last_written_at = Some(Instant::now());
            }
            guard_generation_bump(&self.state);
            return;
        }

        let (card, control, is_mute) = match &op {
            HwOp::Gain { card, control, .. } => (*card, control.as_str(), false),
            HwOp::Mute { card, control, .. } => (*card, control.as_str(), true),
        };
        let (lock, cvar) = &*self.state;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard
            .ops
            .retain(|existing| !existing.matches_kind_and_target(card, control, is_mute));
        guard.ops.push_back(op);
        self.has_pending.store(true, Ordering::Release);
        // `flush` waiters share this condvar; wake everyone so the worker is never skipped.
        cvar.notify_all();
    }

    pub fn push_gain(&self, card: i32, control: impl Into<String>, gain: HwGain) {
        self.push_op(HwOp::Gain {
            card,
            control: control.into(),
            gain,
        });
    }

    pub fn push_mute(&self, card: i32, control: impl Into<String>, muted: bool, restore: HwGain) {
        self.push_op(HwOp::Mute {
            card,
            control: control.into(),
            muted,
            restore,
        });
    }

    /// True if a write happened within `window` or a write is currently queued/in-flight.
    pub fn recently_wrote(&self, window: Duration) -> bool {
        if self.has_pending.load(Ordering::Acquire) {
            return true;
        }
        let (lock, _) = &*self.state;
        let guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.last_written_at.is_some_and(|t| t.elapsed() < window)
    }

    /// Counts finished write attempts. A poll that sees the same value twice in a row knows that
    /// any change on the control in between came from someone else.
    pub fn write_generation(&self) -> u64 {
        let (lock, _) = &*self.state;
        match lock.lock() {
            Ok(g) => g.generation,
            Err(poisoned) => poisoned.into_inner().generation,
        }
    }

    /// Waits until all queued and in-flight hardware mixer writes have completed.
    pub async fn flush(&self) {
        self.flush_timeout(Duration::from_secs(30)).await;
    }

    /// Waits up to `timeout` for queued and in-flight hardware mixer writes to complete.
    pub async fn flush_timeout(&self, timeout: Duration) {
        if self.worker.is_none() {
            return;
        }
        let state = Arc::clone(&self.state);
        let _ = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + timeout;
            let (lock, cvar) = &*state;
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            while !guard.shutdown && (!guard.ops.is_empty() || guard.in_flight) {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    warn!(
                        "ALSA hw mixer writer flush timed out after {:?}",
                        timeout
                    );
                    break;
                };
                let (next, res) = match cvar.wait_timeout(guard, rem) {
                    Ok(pair) => pair,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard = next;
                if res.timed_out() {
                    break;
                }
            }
        })
        .await;
    }
}

impl Default for CoalescedHwWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CoalescedHwWriter {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.state;
        {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.shutdown = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.worker.take() {
            let start = Instant::now();
            while !handle.is_finished() && start.elapsed() < Duration::from_secs(1) {
                thread::sleep(Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                warn!("ALSA hw writer thread did not finish within 1s on drop; detaching");
            }
        }
    }
}

trait HwMixerSink {
    fn write_gain(&self, card: i32, control: &str, gain: HwGain) -> bool;
    fn set_mute(&self, card: i32, control: &str, muted: bool, restore: HwGain) -> bool;
}

struct AlsaHardwareSink;

impl HwMixerSink for AlsaHardwareSink {
    fn write_gain(&self, card: i32, control: &str, gain: HwGain) -> bool {
        AlsaMixer::write_gain(card, control, gain)
    }

    fn set_mute(&self, card: i32, control: &str, muted: bool, restore: HwGain) -> bool {
        AlsaMixer::set_mute(card, control, muted, restore)
    }
}

fn guard_generation_bump(state: &Arc<(Mutex<HwWritePending>, Condvar)>) {
    let (lock, _) = &**state;
    let mut guard = match lock.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.generation = guard.generation.wrapping_add(1);
}

fn sanitize_unit(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Clamps a target dB (`-inf` = silence) to a control's centi-dB range.
pub(crate) fn gain_to_centi_db(min: i64, max: i64, db: f64) -> i64 {
    let (min, max) = (min.min(max), max.max(min));
    if db.is_nan() || db == f64::NEG_INFINITY {
        return min;
    }
    let centi = (db * 100.0).round();
    if centi >= max as f64 {
        max
    } else if centi <= min as f64 {
        min
    } else {
        centi as i64
    }
}

pub(crate) fn raw_to_level(min: i64, max: i64, raw: i64) -> f64 {
    let span = max as i128 - min as i128;
    if span <= 0 {
        return 1.0;
    }
    (((raw as i128 - min as i128) as f64) / (span as f64)).clamp(0.0, 1.0)
}

pub(crate) fn level_to_raw(min: i64, max: i64, level: f64) -> i64 {
    let level = sanitize_unit(level);
    let span = (max as i128 - min as i128).max(0);
    (min as i128 + ((span as f64) * level).round() as i128).clamp(min as i128, max.max(min) as i128)
        as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(level: f64) -> HwGain {
        HwGain::new(level, cubic_db(level))
    }

    #[test]
    fn cubic_curve_matches_pipewire_and_clamps_to_the_control_range() {
        // PipeWire writes 60·log10(v) dB onto the DAC: 40 % ≈ -23.9 dB, 25 % ≈ -36.1 dB.
        assert!((cubic_db(0.40) + 23.876).abs() < 0.01);
        assert!((cubic_db(0.25) + 36.124).abs() < 0.01);
        assert_eq!(cubic_db(1.0), 0.0);
        assert_eq!(cubic_db(0.0), f64::NEG_INFINITY);
        assert_eq!(cubic_db(f64::NAN), f64::NEG_INFINITY);
        assert!((cubic_level(cubic_db(0.47)) - 0.47).abs() < 1e-9);
        assert_eq!(cubic_level(f64::NEG_INFINITY), 0.0);
        assert_eq!(cubic_level(6.0), 1.0);

        // -60..0 dB TP35-style control.
        assert_eq!(gain_to_centi_db(-6000, 0, -27.66), -2766);
        assert_eq!(gain_to_centi_db(-6000, 0, f64::NEG_INFINITY), -6000);
        assert_eq!(gain_to_centi_db(-6000, 0, f64::NAN), -6000);
        assert_eq!(gain_to_centi_db(-6000, 0, -95.0), -6000);
        // Positive ReplayGain cannot boost past the control's maximum.
        assert_eq!(gain_to_centi_db(-6000, 0, 4.5), 0);
        // Narrow 30 dB DAC: the bottom of the cubic curve sits at the minimum on purpose.
        assert_eq!(gain_to_centi_db(-3000, 0, cubic_db(0.30)), -3000);
        assert_eq!(gain_to_centi_db(-3000, 0, cubic_db(0.70)), -929);
    }

    #[test]
    fn readings_convert_to_cubic_levels() {
        let hw = HwVolume::Db {
            cur: -24.0,
            min: -60.0,
            max: 0.0,
        };
        assert!((hw.as_level() - 0.398).abs() < 0.01);
        let muted = HwVolume::Db {
            cur: f64::NEG_INFINITY,
            min: -60.0,
            max: 0.0,
        };
        assert_eq!(muted.as_level(), 0.0);
        assert_eq!(HwVolume::Raw(0.5).as_level(), 0.5);
    }

    #[test]
    fn coalesced_hw_writer_delivers_latest_level_and_preserves_order() {
        use std::sync::Barrier;

        #[derive(Debug, PartialEq)]
        enum Recorded {
            Level(i32, String, f64),
            Mute(i32, String, bool, f64),
        }

        struct MockSink {
            started: Barrier,
            release: Barrier,
            writes: Mutex<Vec<Recorded>>,
        }
        impl HwMixerSink for MockSink {
            fn write_gain(&self, card: i32, control: &str, gain: HwGain) -> bool {
                let first = self.writes.lock().unwrap().is_empty();
                self.writes
                    .lock()
                    .unwrap()
                    .push(Recorded::Level(card, control.to_owned(), gain.level));
                if first {
                    self.started.wait();
                    self.release.wait();
                }
                true
            }
            fn set_mute(&self, card: i32, control: &str, muted: bool, restore: HwGain) -> bool {
                self.writes.lock().unwrap().push(Recorded::Mute(
                    card,
                    control.to_owned(),
                    muted,
                    restore.level,
                ));
                true
            }
        }

        let sink = Arc::new(MockSink {
            started: Barrier::new(2),
            release: Barrier::new(2),
            writes: Mutex::new(Vec::new()),
        });
        let writer =
            CoalescedHwWriter::with_sink(Arc::clone(&sink) as Arc<dyn HwMixerSink + Send + Sync>);

        writer.push_gain(0, "PCM", g(0.10));
        sink.started.wait();
        // Rapid burst while first write is in progress; intermediates collapse to 0.72,
        // and mute before final level keeps exact mute->level causal ordering.
        writer.push_gain(0, "PCM", g(0.25));
        writer.push_mute(0, "PCM", false, g(0.25));
        writer.push_gain(0, "PCM", g(0.45));
        writer.push_gain(0, "PCM", g(0.72));
        writer.push_gain(1, "Master", g(0.40));
        sink.release.wait();

        drop(writer);
        let writes = sink.writes.lock().unwrap();
        assert_eq!(writes.len(), 4);
        assert_eq!(writes[0], Recorded::Level(0, "PCM".into(), 0.10));
        assert_eq!(writes[1], Recorded::Mute(0, "PCM".into(), false, 0.25));
        assert_eq!(writes[2], Recorded::Level(0, "PCM".into(), 0.72));
        assert_eq!(writes[3], Recorded::Level(1, "Master".into(), 0.40));
    }

    #[test]
    fn coalesced_hw_writer_flush_waits_for_in_flight_write() {
        use std::sync::Barrier;
        use std::sync::atomic::AtomicBool;

        struct SlowSink {
            started: Barrier,
            release: Barrier,
            done: AtomicBool,
        }
        impl HwMixerSink for SlowSink {
            fn write_gain(&self, _card: i32, _control: &str, _gain: HwGain) -> bool {
                self.started.wait();
                self.release.wait();
                self.done.store(true, Ordering::Release);
                true
            }
            fn set_mute(
                &self,
                _card: i32,
                _control: &str,
                _muted: bool,
                _restore: HwGain,
            ) -> bool {
                true
            }
        }

        let sink = Arc::new(SlowSink {
            started: Barrier::new(2),
            release: Barrier::new(2),
            done: AtomicBool::new(false),
        });
        let writer = Arc::new(CoalescedHwWriter::with_sink(
            Arc::clone(&sink) as Arc<dyn HwMixerSink + Send + Sync>,
        ));

        writer.push_gain(0, "PCM", g(0.35));
        sink.started.wait();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let flushed = Arc::new(AtomicBool::new(false));
        let flushed_bg = Arc::clone(&flushed);
        let writer_bg = Arc::clone(&writer);
        let handle = std::thread::spawn(move || {
            rt.block_on(writer_bg.flush());
            flushed_bg.store(true, Ordering::Release);
        });

        std::thread::sleep(Duration::from_millis(25));
        assert!(!flushed.load(Ordering::Acquire));

        sink.release.wait();
        handle.join().unwrap();
        assert!(sink.done.load(Ordering::Acquire));
        assert!(flushed.load(Ordering::Acquire));
    }
}
