#[cfg(any(feature = "pipewire-bridge", test))]
use std::collections::VecDeque;
#[cfg(any(feature = "pipewire-bridge", test))]
use std::time::{Duration, Instant};

/// `node.name` of the virtual sink the bridge creates. mpv lists it as an output
/// (`pipewire/rustygrade-direct-bridge`); it is Rustygrade's own volume relay, never a place to play to.
pub const BRIDGE_NODE_NAME: &str = "rustygrade-direct-bridge";

/// Events emitted by [`PipeWireBridge`] back to the application/player coordinator.
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeEvent {
    /// Virtual bridge sink was bound in PipeWire with global object ID `node_id`.
    Ready { node_id: u32, description: String },
    /// External client (Noctalia slider, wpctl, pavucontrol, media keys) changed sink volume (`0.0..=1.0`).
    VolumeChanged(f64),
    /// External client toggled sink mute state.
    MuteChanged(bool),
    /// PipeWire bridge disconnected or stopped.
    Disconnected(String),
    /// The bridge sink was made the system default sink (`default.configured.audio.sink`).
    /// `previous` is the raw metadata JSON of the user's earlier default (e.g.
    /// `{ "name": "alsa_output.pci-..." }`), or `None` when the key was unset or already named
    /// the bridge (crash leftover). It is restored exactly on shutdown, unless the user picked
    /// another default in the meantime. Only emitted when `connect(.., pin_default = true)`.
    DefaultSinkPinned { previous: Option<String> },
}

/// Volume PipeWire currently applies on ALSA card `card`'s sink (what `wpctl get-volume` shows),
/// as a cubic slider position 0..=1 plus mute. Returned by [`sink_volume_for_card`], which gives
/// `None` if PipeWire is unavailable, no sink node for that card exists (yet), or nothing arrives
/// within its `timeout`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SinkVolume {
    pub volume: f64,
    pub muted: bool,
}

/// Legacy `node.name` of the bridge sink from earlier builds.
const LEGACY_BRIDGE_NODE_NAME: &str = "retrograde-direct-bridge";

/// True when a `default.configured.audio.sink` metadata JSON value (e.g.
/// `{ "name": "rustygrade-direct-bridge" }`) names the bridge sink (current or legacy name).
pub fn names_bridge_sink(json_value: &str) -> bool {
    let Some(pos) = json_value.find("\"name\"") else {
        return false;
    };
    let rest = json_value[pos + "\"name\"".len()..].trim_start();
    let Some(rest) = rest.strip_prefix(':') else {
        return false;
    };
    let Some(rest) = rest.trim_start().strip_prefix('"') else {
        return false;
    };
    let mut name = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return name == BRIDGE_NODE_NAME || name == LEGACY_BRIDGE_NODE_NAME,
            '\\' => match chars.next() {
                Some(e) => name.push(e),
                None => return false,
            },
            c => name.push(c),
        }
    }
    false
}

/// Converts a linear UI/mixer slider position (`0.0..=1.0`) to PipeWire's cubic volume scale (`level^3`).
pub fn linear_to_pw_cubic(level: f64) -> f32 {
    if !level.is_finite() {
        return 0.0;
    }
    let clamped = level.clamp(0.0, 1.0);
    (clamped * clamped * clamped) as f32
}

/// Converts a PipeWire cubic volume factor (`channelVolumes[i]`) back to a linear slider position (`cbrt(pw)`).
pub fn pw_cubic_to_linear(pw: f32) -> f64 {
    if !pw.is_finite() || pw <= 0.0 {
        return 0.0;
    }
    (pw as f64).cbrt().clamp(0.0, 1.0)
}

#[cfg(any(feature = "pipewire-bridge", test))]
const SELF_ECHO_WINDOW: Duration = Duration::from_millis(600);
#[cfg(any(feature = "pipewire-bridge", test))]
const SELF_ECHO_EPSILON: f64 = 0.005;
#[cfg(any(feature = "pipewire-bridge", test))]
const ECHO_HISTORY_CAP: usize = 16;

/// Tracks initial PipeWire sync and suppresses self-echoes so a newly bound virtual sink's
/// default 100% volume or our own `set_param` updates never bounce back as external changes.
#[cfg(any(feature = "pipewire-bridge", test))]
struct BridgeSyncFilter {
    known_volume: f64,
    known_muted: bool,
    recent_volumes: VecDeque<(f64, Instant)>,
    recent_mutes: VecDeque<(bool, Instant)>,
    startup_synced: bool,
    startup_observed_volume: Option<f64>,
    startup_observed_muted: Option<bool>,
}

#[cfg(any(feature = "pipewire-bridge", test))]
impl BridgeSyncFilter {
    fn new(initial_volume: f64, initial_muted: bool) -> Self {
        let now = Instant::now();
        let mut filter = Self {
            known_volume: initial_volume,
            known_muted: initial_muted,
            recent_volumes: VecDeque::with_capacity(ECHO_HISTORY_CAP),
            recent_mutes: VecDeque::with_capacity(ECHO_HISTORY_CAP),
            startup_synced: false,
            startup_observed_volume: None,
            startup_observed_muted: None,
        };
        filter.record_outgoing_volume(initial_volume, now);
        filter.record_outgoing_mute(initial_muted, now);
        filter
    }

    fn is_startup_synced(&self) -> bool {
        self.startup_synced
    }

    #[cfg(test)]
    fn known_volume(&self) -> f64 {
        self.known_volume
    }

    #[cfg(test)]
    fn known_muted(&self) -> bool {
        self.known_muted
    }

    fn record_outgoing_volume(&mut self, level: f64, now: Instant) {
        self.known_volume = level;
        if self.recent_volumes.len() >= ECHO_HISTORY_CAP {
            self.recent_volumes.pop_front();
        }
        self.recent_volumes.push_back((level, now));
    }

    fn record_outgoing_mute(&mut self, muted: bool, now: Instant) {
        self.known_muted = muted;
        if self.recent_mutes.len() >= ECHO_HISTORY_CAP {
            self.recent_mutes.pop_front();
        }
        self.recent_mutes.push_back((muted, now));
    }

    fn is_recent_volume_echo(&mut self, v: f64, now: Instant) -> bool {
        while self
            .recent_volumes
            .front()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= SELF_ECHO_WINDOW)
        {
            self.recent_volumes.pop_front();
        }
        self.recent_volumes
            .iter()
            .any(|&(sent, _)| (v - sent).abs() < SELF_ECHO_EPSILON)
    }

    fn is_recent_mute_echo(&mut self, m: bool, now: Instant) -> bool {
        while self
            .recent_mutes
            .front()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= SELF_ECHO_WINDOW)
        {
            self.recent_mutes.pop_front();
        }
        self.recent_mutes.iter().any(|&(sent, _)| sent == m)
    }

    fn on_param(
        &mut self,
        vol: Option<f64>,
        muted: Option<bool>,
        now: Instant,
    ) -> (Option<f64>, Option<bool>) {
        if !self.startup_synced {
            if let Some(v) = vol {
                self.startup_observed_volume = Some(v);
            }
            if let Some(m) = muted {
                self.startup_observed_muted = Some(m);
            }
            return (None, None);
        }

        let mut vol_evt = None;
        if let Some(v) = vol {
            let suppressed = self.is_recent_volume_echo(v, now);
            if !suppressed && (v - self.known_volume).abs() >= SELF_ECHO_EPSILON {
                self.known_volume = v;
                vol_evt = Some(v);
            }
        }

        let mut mute_evt = None;
        if let Some(m) = muted {
            let suppressed = self.is_recent_mute_echo(m, now);
            if !suppressed && m != self.known_muted {
                self.known_muted = m;
                mute_evt = Some(m);
            }
        }

        (vol_evt, mute_evt)
    }

    fn mark_startup_synced(&mut self, now: Instant) -> (Option<f64>, Option<bool>) {
        self.startup_synced = true;
        let reassert_vol = self
            .startup_observed_volume
            .take()
            .filter(|&v| (v - self.known_volume).abs() >= SELF_ECHO_EPSILON)
            .map(|_| {
                let v = self.known_volume;
                self.record_outgoing_volume(v, now);
                v
            });
        let reassert_mute = self
            .startup_observed_muted
            .take()
            .filter(|&m| m != self.known_muted)
            .map(|_| {
                let m = self.known_muted;
                self.record_outgoing_mute(m, now);
                m
            });
        (reassert_vol, reassert_mute)
    }
}

#[cfg(feature = "pipewire-bridge")]
mod imp {
    use std::cell::{Cell, RefCell};
    use std::io::Cursor;
    use std::rc::Rc;
    use std::sync::mpsc as std_mpsc;
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use libspa::param::ParamType;
    use libspa::pod::deserialize::PodDeserializer;
    use libspa::pod::serialize::PodSerializer;
    use libspa::pod::{Object, Pod, Property, Value, ValueArray};
    use libspa::utils::SpaTypes;
    use libspa::utils::result::AsyncSeq;
    use pipewire::channel;
    use pipewire::context::ContextRc;
    use pipewire::core::PW_ID_CORE;
    use pipewire::main_loop::MainLoopRc;
    use pipewire::metadata::{Metadata, MetadataListener};
    use pipewire::node::{Node, NodeListener};
    use pipewire::properties::properties;
    use pipewire::proxy::ProxyT;
    use pipewire::registry::{GlobalObject, RegistryRc};
    use pipewire::types::ObjectType;
    use tokio::sync::mpsc;
    use tracing::{debug, warn};

    use super::{
        BridgeEvent, BridgeSyncFilter, SinkVolume, linear_to_pw_cubic, names_bridge_sink,
        pw_cubic_to_linear,
    };

    const NODE_NAME: &str = super::BRIDGE_NODE_NAME;
    const DEFAULT_SINK_KEY: &str = "default.configured.audio.sink";
    const JSON_TYPE: &str = "Spa:String:JSON";
    /// Total time `connect` waits for the bridge to be ready and the default pin to settle.
    const CONNECT_SETTLE_TIMEOUT: Duration = Duration::from_millis(1500);
    /// Upper bound for flushing the default-sink restore + node destroy at shutdown.
    const SHUTDOWN_FLUSH_TIMEOUT: Duration = Duration::from_millis(500);
    /// Upper bound for joining the bridge thread on shutdown so a wedged PipeWire daemon cannot hang exit.
    const SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_millis(1500);
    const RESTORE_TIMEOUT: Duration = Duration::from_secs(2);

    type CurrentSink = Rc<RefCell<Option<String>>>;

    /// Binds `global` when it is the `default` metadata object and tracks the current value of
    /// `default.configured.audio.sink` (subject 0) into `current`.
    fn bind_default_metadata(
        registry: &RegistryRc,
        global: &GlobalObject<&libspa::utils::dict::DictRef>,
        current: &CurrentSink,
    ) -> Option<Result<(Metadata, MetadataListener), String>> {
        if global.type_ != ObjectType::Metadata {
            return None;
        }
        if global.props.and_then(|p| p.get("metadata.name")) != Some("default") {
            return None;
        }
        let metadata: Metadata = match registry.bind(global) {
            Ok(m) => m,
            Err(e) => return Some(Err(format!("binding default metadata failed: {e}"))),
        };
        let current = Rc::clone(current);
        let listener = metadata
            .add_listener_local()
            .property(move |subject, key, _type, value| {
                if subject == 0 {
                    match key {
                        None => *current.borrow_mut() = None,
                        Some(DEFAULT_SINK_KEY) => {
                            *current.borrow_mut() = value.map(str::to_owned);
                        }
                        Some(_) => {}
                    }
                }
                0
            })
            .register();
        Some(Ok((metadata, listener)))
    }

    fn bridge_sink_json() -> String {
        format!(r#"{{"name":"{NODE_NAME}"}}"#)
    }

    fn write_default_sink(metadata: &Metadata, value: Option<&str>) {
        match value {
            Some(json) => metadata.set_property(0, DEFAULT_SINK_KEY, Some(JSON_TYPE), Some(json)),
            None => metadata.set_property(0, DEFAULT_SINK_KEY, None, None),
        }
    }

    #[derive(Default)]
    struct PinInner {
        metadata: Option<Metadata>,
        listener: Option<MetadataListener>,
        sync_seq: Option<AsyncSeq>,
        captured: bool,
        previous: Option<String>,
        applied: bool,
        resolved: bool,
        node_ready: bool,
        gate_sent: bool,
    }

    /// Makes the bridge the system default sink and restores the user's default afterwards.
    /// Lives on the bridge thread only; the metadata proxy/listener are owned here and must be
    /// dropped (`clear`) before the core goes away.
    struct PinCtl {
        enabled: bool,
        current: CurrentSink,
        inner: RefCell<PinInner>,
        event_tx: mpsc::UnboundedSender<BridgeEvent>,
        gate_tx: std_mpsc::SyncSender<()>,
    }

    impl PinCtl {
        fn new(
            enabled: bool,
            event_tx: mpsc::UnboundedSender<BridgeEvent>,
            gate_tx: std_mpsc::SyncSender<()>,
        ) -> Self {
            Self {
                enabled,
                current: Rc::new(RefCell::new(None)),
                inner: RefCell::new(PinInner {
                    resolved: !enabled,
                    ..PinInner::default()
                }),
                event_tx,
                gate_tx,
            }
        }

        fn check_gate(&self) {
            let mut i = self.inner.borrow_mut();
            if i.node_ready && i.resolved && !i.gate_sent {
                i.gate_sent = true;
                let _ = self.gate_tx.try_send(());
            }
        }

        fn fail(&self, reason: &str) {
            warn!(
                reason,
                "could not pin rustygrade-direct-bridge as default sink"
            );
            self.inner.borrow_mut().resolved = true;
            self.check_gate();
        }

        fn on_global(
            &self,
            registry: &RegistryRc,
            core: &pipewire::core::CoreRc,
            global: &GlobalObject<&libspa::utils::dict::DictRef>,
        ) {
            if !self.enabled || self.inner.borrow().metadata.is_some() {
                return;
            }
            match bind_default_metadata(registry, global, &self.current) {
                None => {}
                Some(Err(e)) => self.fail(&e),
                Some(Ok((metadata, listener))) => {
                    // Initial properties arrive asynchronously: capture only after this sync.
                    let seq = core.sync(0);
                    let mut i = self.inner.borrow_mut();
                    i.metadata = Some(metadata);
                    i.listener = Some(listener);
                    match seq {
                        Ok(seq) => i.sync_seq = Some(seq),
                        Err(e) => {
                            drop(i);
                            self.fail(&format!("sync after binding metadata failed: {e}"));
                        }
                    }
                }
            }
        }

        /// Called when the startup sync completes: all existing globals have been delivered.
        fn on_startup_done(&self) {
            if self.enabled
                && !self.inner.borrow().resolved
                && self.inner.borrow().metadata.is_none()
            {
                self.fail("no `default` metadata object in the registry");
            }
        }

        /// Returns true when `seq` was the metadata capture sync.
        fn on_done(&self, seq: AsyncSeq) -> bool {
            {
                let mut i = self.inner.borrow_mut();
                if i.sync_seq != Some(seq) {
                    return false;
                }
                i.sync_seq = None;
                i.captured = true;
                let current = self.current.borrow().clone();
                i.previous = current.filter(|v| !names_bridge_sink(v));
            }
            self.progress();
            true
        }

        fn set_node_ready(&self) {
            self.inner.borrow_mut().node_ready = true;
            self.progress();
        }

        fn progress(&self) {
            let previous = {
                let mut i = self.inner.borrow_mut();
                if !self.enabled || i.resolved || !i.captured || !i.node_ready {
                    drop(i);
                    self.check_gate();
                    return;
                }
                let Some(metadata) = i.metadata.as_ref() else {
                    return;
                };
                let json = bridge_sink_json();
                write_default_sink(metadata, Some(&json));
                *self.current.borrow_mut() = Some(json);
                i.applied = true;
                i.resolved = true;
                i.previous.clone()
            };
            debug!(?previous, "pinned rustygrade-direct-bridge as default sink");
            let _ = self
                .event_tx
                .send(BridgeEvent::DefaultSinkPinned { previous });
            self.check_gate();
        }

        /// Restores the user's default unless they picked something else meanwhile.
        fn restore(&self) {
            let mut i = self.inner.borrow_mut();
            if !i.applied {
                return;
            }
            i.applied = false;
            let still_ours = self
                .current
                .borrow()
                .as_deref()
                .is_some_and(names_bridge_sink);
            if !still_ours {
                debug!("default sink changed by the user; leaving it alone");
                return;
            }
            if let Some(metadata) = i.metadata.as_ref() {
                write_default_sink(metadata, i.previous.as_deref());
            }
        }

        fn clear(&self) {
            let mut i = self.inner.borrow_mut();
            i.listener = None;
            i.metadata = None;
        }
    }

    enum BridgeCommand {
        SetVolume(f64),
        SetMute(bool),
        Shutdown,
    }

    struct BridgeState {
        node: Option<Node>,
        proxy_id: u32,
        bound_node_id: Option<u32>,
        channels: usize,
        filter: BridgeSyncFilter,
        ready_sent: bool,
    }

    impl BridgeState {
        fn maybe_emit_ready(
            &mut self,
            description: &str,
            event_tx: &mpsc::UnboundedSender<BridgeEvent>,
        ) {
            if self.ready_sent || !self.filter.is_startup_synced() {
                return;
            }
            if let Some(bound_id) = self.bound_node_id {
                self.ready_sent = true;
                debug!(
                    proxy_id = self.proxy_id,
                    global_id = bound_id,
                    description,
                    "PipeWire virtual bridge sink bound"
                );
                let _ = event_tx.send(BridgeEvent::Ready {
                    node_id: bound_id,
                    description: description.to_owned(),
                });
            }
        }
    }

    /// Crash-safe temporary PipeWire Virtual Null Sink (`rustygrade-direct-bridge`) that
    /// mirrors external OS/shell volume sliders (Noctalia, WirePlumber, media keys) 2-way
    /// with ALSA hardware mixers while audio itself bypasses PipeWire over direct `alsa/hw:`.
    ///
    /// Because `object.linger` is intentionally omitted, PipeWire automatically removes this
    /// node if the process exits unexpectedly or crashes.
    pub struct PipeWireBridge {
        cmd_tx: channel::Sender<BridgeCommand>,
        thread: Option<JoinHandle<()>>,
    }

    impl PipeWireBridge {
        pub fn connect(
            description: impl Into<String>,
            initial_volume: f64,
            initial_muted: bool,
            pin_default: bool,
        ) -> Result<(Self, mpsc::UnboundedReceiver<BridgeEvent>), String> {
            let description = description.into();
            let initial_volume = if initial_volume.is_finite() {
                initial_volume.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (event_tx, event_rx) = mpsc::unbounded_channel();
            let (cmd_tx, cmd_rx) = channel::channel::<BridgeCommand>();
            let (init_tx, init_rx) = std_mpsc::sync_channel::<Result<(), String>>(1);
            let (gate_tx, gate_rx) = std_mpsc::sync_channel::<()>(1);

            let thread = thread::Builder::new()
                .name("rustygrade-pw-bridge".to_owned())
                .spawn(move || {
                    pipewire::init();

                    let mainloop = match MainLoopRc::new(None) {
                        Ok(ml) => ml,
                        Err(e) => {
                            let _ = init_tx.send(Err(format!("PipeWire MainLoop failed: {e}")));
                            return;
                        }
                    };
                    let context = match ContextRc::new(&mainloop, None) {
                        Ok(ctx) => ctx,
                        Err(e) => {
                            let _ = init_tx.send(Err(format!("PipeWire Context failed: {e}")));
                            return;
                        }
                    };
                    let core = match context.connect_rc(None) {
                        Ok(core) => core,
                        Err(e) => {
                            let _ = init_tx
                                .send(Err(format!("PipeWire connect failed (not running?): {e}")));
                            return;
                        }
                    };

                    let props = properties! {
                        "factory.name" => "support.null-audio-sink",
                        "node.name" => NODE_NAME,
                        "node.description" => description.as_str(),
                        "node.nick" => description.as_str(),
                        "media.class" => "Audio/Sink",
                        "audio.channels" => "2",
                        "audio.position" => "[ FL FR ]",
                        "monitor.channel-volumes" => "true",
                        "monitor.passthrough" => "true",
                        "priority.session" => "2000",
                        "device.icon-name" => "audio-card",
                        "application.name" => "Rustygrade",
                        "state.restore-props" => "false",
                        "state.restore-target" => "false",
                    };

                    let node = match core.create_object::<Node>("adapter", &props) {
                        Ok(node) => node,
                        Err(e) => {
                            let _ = init_tx.send(Err(format!(
                                "PipeWire null-audio-sink creation failed: {e}"
                            )));
                            return;
                        }
                    };

                    let proxy_id = node.upcast_ref().id();
                    let state = Rc::new(RefCell::new(BridgeState {
                        node: None,
                        proxy_id,
                        bound_node_id: None,
                        channels: 2,
                        filter: BridgeSyncFilter::new(initial_volume, initial_muted),
                        ready_sent: false,
                    }));

                    let pin = Rc::new(PinCtl::new(pin_default, event_tx.clone(), gate_tx));

                    let _node_listener: NodeListener = register_node_listener(
                        &node,
                        Rc::clone(&state),
                        Rc::clone(&pin),
                        description.clone(),
                        event_tx.clone(),
                    );

                    let registry = if pin_default {
                        match core.get_registry_rc() {
                            Ok(r) => Some(r),
                            Err(e) => {
                                pin.fail(&format!("registry unavailable: {e}"));
                                None
                            }
                        }
                    } else {
                        None
                    };
                    let _registry_listener = registry.as_ref().map(|registry| {
                        let registry_cb = registry.clone();
                        let core_cb = core.clone();
                        let pin_cb = Rc::clone(&pin);
                        registry
                            .add_listener_local()
                            .global(move |global| pin_cb.on_global(&registry_cb, &core_cb, global))
                            .register()
                    });

                    let shutdown_seq: Rc<Cell<Option<AsyncSeq>>> = Rc::new(Cell::new(None));
                    let shutdown_done = Rc::new(Cell::new(false));
                    let shutdown_seq_done = Rc::clone(&shutdown_seq);
                    let shutdown_done_cb = Rc::clone(&shutdown_done);
                    let ml_quit_done = mainloop.clone();
                    let pin_done = Rc::clone(&pin);
                    let startup_sync_seq: Rc<Cell<Option<AsyncSeq>>> = Rc::new(Cell::new(None));
                    let startup_sync_seq_done = Rc::clone(&startup_sync_seq);
                    let state_done = Rc::clone(&state);
                    let description_done = description.clone();
                    let event_tx_done = event_tx.clone();

                    let ml_quit_err = mainloop.clone();
                    let event_tx_err = event_tx.clone();
                    let disconnect_sent = Rc::new(Cell::new(false));
                    let disconnect_sent_err = Rc::clone(&disconnect_sent);
                    let _core_listener = core
                        .add_listener_local()
                        .done(move |id, seq| {
                            if id == PW_ID_CORE && shutdown_seq_done.get() == Some(seq) {
                                shutdown_done_cb.set(true);
                                ml_quit_done.quit();
                                return;
                            }
                            if id == PW_ID_CORE && pin_done.on_done(seq) {
                                return;
                            }
                            if id == PW_ID_CORE && startup_sync_seq_done.get() == Some(seq) {
                                pin_done.on_startup_done();
                                let mut st = state_done.borrow_mut();
                                if !st.filter.is_startup_synced() {
                                    let (reassert_vol, reassert_mute) =
                                        st.filter.mark_startup_synced(Instant::now());
                                    if (reassert_vol.is_some() || reassert_mute.is_some())
                                        && let Some(node) = st.node.as_ref()
                                        && let Some(buf) = build_props_pod(
                                            reassert_vol,
                                            reassert_mute,
                                            st.channels,
                                        )
                                        && let Some(pod) = Pod::from_bytes(&buf)
                                    {
                                        node.set_param(ParamType::Props, 0, pod);
                                    }
                                    st.maybe_emit_ready(&description_done, &event_tx_done);
                                    if st.ready_sent {
                                        pin_done.set_node_ready();
                                    }
                                }
                            }
                        })
                        .error(move |id, _seq, res, message| {
                            warn!(
                                id,
                                res, message, "PipeWire core error on rustygrade-direct-bridge"
                            );
                            if id == 0 && !disconnect_sent_err.replace(true) {
                                let _ = event_tx_err.send(BridgeEvent::Disconnected(format!(
                                    "PipeWire error {res}: {message}"
                                )));
                                ml_quit_err.quit();
                            }
                        })
                        .register();

                    // Push the target volume/mute before subscribing/enumerating so the sink
                    // never reports default 100% back as an external change during startup.
                    if let Some(buf) = build_props_pod(Some(initial_volume), Some(initial_muted), 2)
                        && let Some(pod) = Pod::from_bytes(&buf)
                    {
                        node.set_param(ParamType::Props, 0, pod);
                    }
                    node.subscribe_params(&[ParamType::Props]);
                    node.enum_params(0, Some(ParamType::Props), 0, u32::MAX);
                    state.borrow_mut().node = Some(node);

                    match core.sync(0) {
                        Ok(seq) => startup_sync_seq.set(Some(seq)),
                        Err(_) => {
                            pin.fail("startup sync failed");
                            let mut st = state.borrow_mut();
                            let _ = st.filter.mark_startup_synced(Instant::now());
                            st.maybe_emit_ready(&description, &event_tx);
                            if st.ready_sent {
                                pin.set_node_ready();
                            }
                        }
                    }

                    let ml_cmd = mainloop.clone();
                    let core_cmd = core.clone();
                    let state_cmd = Rc::clone(&state);
                    let pin_cmd = Rc::clone(&pin);
                    let shutdown_seq_cmd = Rc::clone(&shutdown_seq);
                    let _attached_rx = cmd_rx.attach(mainloop.loop_(), move |cmd| match cmd {
                        BridgeCommand::SetVolume(level) => {
                            if !level.is_finite() {
                                return;
                            }
                            let level = level.clamp(0.0, 1.0);
                            let mut st = state_cmd.borrow_mut();
                            st.filter.record_outgoing_volume(level, Instant::now());
                            let channels = st.channels;
                            if let Some(node) = st.node.as_ref()
                                && let Some(buf) = build_props_pod(Some(level), None, channels)
                                && let Some(pod) = Pod::from_bytes(&buf)
                            {
                                node.set_param(ParamType::Props, 0, pod);
                            }
                        }
                        BridgeCommand::SetMute(muted) => {
                            let mut st = state_cmd.borrow_mut();
                            st.filter.record_outgoing_mute(muted, Instant::now());
                            let channels = st.channels;
                            if let Some(node) = st.node.as_ref()
                                && let Some(buf) = build_props_pod(None, Some(muted), channels)
                                && let Some(pod) = Pod::from_bytes(&buf)
                            {
                                node.set_param(ParamType::Props, 0, pod);
                            }
                        }
                        BridgeCommand::Shutdown => {
                            // Restore the user's default sink first, then destroy the node;
                            // the sync below flushes both before the loop is left.
                            pin_cmd.restore();
                            if let Some(node) = state_cmd.borrow_mut().node.take() {
                                let _ = core_cmd.destroy_object(node);
                            }
                            if let Ok(seq) = core_cmd.sync(0) {
                                shutdown_seq_cmd.set(Some(seq));
                            }
                            ml_cmd.quit();
                        }
                    });

                    let _ = init_tx.send(Ok(()));
                    mainloop.run();

                    // Shutdown flush: keep iterating until the server acknowledged our
                    // restore/destroy messages (`done`), bounded by a safety timer.
                    if shutdown_seq.get().is_some() && !shutdown_done.get() {
                        let ml_timer = mainloop.clone();
                        let timer = mainloop.loop_().add_timer(move |_| ml_timer.quit());
                        let _ = timer.update_timer(Some(SHUTDOWN_FLUSH_TIMEOUT), None);
                        mainloop.run();
                        drop(timer);
                    }

                    // Ensure remote object is gone if the loop exited unexpectedly.
                    if let Some(node) = state.borrow_mut().node.take() {
                        let _ = core.destroy_object(node);
                    }
                    pin.clear();
                    drop(_registry_listener);
                    drop(registry);
                    drop(_node_listener);
                    drop(_core_listener);
                    drop(_attached_rx);
                    drop(core);
                    drop(context);
                    drop(mainloop);
                    if !disconnect_sent.get() {
                        let _ = event_tx.send(BridgeEvent::Disconnected("Stopped".to_owned()));
                    }
                })
                .map_err(|e| format!("Failed to spawn PipeWire bridge thread: {e}"))?;

            match init_rx.recv() {
                Ok(Ok(())) => {
                    // Wait until the sink is bound and the default pin settled, so the caller
                    // can open mpv on it right away. Never fatal: the bridge is already running.
                    if let Err(std_mpsc::RecvTimeoutError::Timeout) =
                        gate_rx.recv_timeout(CONNECT_SETTLE_TIMEOUT)
                    {
                        warn!("PipeWire bridge not fully settled after 1.5 s; continuing");
                    }
                    Ok((
                        Self {
                            cmd_tx,
                            thread: Some(thread),
                        },
                        event_rx,
                    ))
                }
                Ok(Err(err)) => {
                    let _ = thread.join();
                    Err(err)
                }
                Err(_) => {
                    let _ = thread.join();
                    Err("PipeWire bridge thread exited during initialization".to_owned())
                }
            }
        }

        pub fn set_volume(&self, level: f64) {
            let _ = self.cmd_tx.send(BridgeCommand::SetVolume(level));
        }

        pub fn set_mute(&self, muted: bool) {
            let _ = self.cmd_tx.send(BridgeCommand::SetMute(muted));
        }

        /// Signals shutdown and waits up to [`SHUTDOWN_JOIN_TIMEOUT`] for the bridge thread
        /// to restore the default sink and exit. Returns `true` when the thread exited cleanly.
        pub fn shutdown(&mut self) -> bool {
            let _ = self.cmd_tx.send(BridgeCommand::Shutdown);
            if let Some(handle) = self.thread.take() {
                let start = Instant::now();
                while !handle.is_finished() && start.elapsed() < SHUTDOWN_JOIN_TIMEOUT {
                    thread::sleep(Duration::from_millis(10));
                }
                if handle.is_finished() {
                    let _ = handle.join();
                    return true;
                }
                warn!(
                    "PipeWire bridge thread did not exit within {:?}; detaching to avoid hanging shutdown",
                    SHUTDOWN_JOIN_TIMEOUT
                );
                return false;
            }
            true
        }
    }

    impl Drop for PipeWireBridge {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    fn register_node_listener(
        node: &Node,
        state: Rc<RefCell<BridgeState>>,
        pin: Rc<PinCtl>,
        description: String,
        event_tx: mpsc::UnboundedSender<BridgeEvent>,
    ) -> NodeListener {
        let state_info = Rc::clone(&state);
        let event_tx_info = event_tx.clone();

        node.add_listener_local()
            .info(move |info| {
                let bound_id = info.id();
                if bound_id != 0 && bound_id != u32::MAX {
                    let mut st = state_info.borrow_mut();
                    st.bound_node_id = Some(bound_id);
                    st.maybe_emit_ready(&description, &event_tx_info);
                    if st.ready_sent {
                        pin.set_node_ready();
                    }
                }
            })
            .param(move |_seq, param_type, _index, _next, pod| {
                if param_type != ParamType::Props {
                    return;
                }
                let Some(pod) = pod else {
                    return;
                };
                let (vol, muted, ch) = parse_props_pod(pod);
                let mut st = state.borrow_mut();
                if let Some(ch) = ch {
                    st.channels = ch.max(1);
                }
                let (vol_evt, mute_evt) = st.filter.on_param(vol, muted, Instant::now());
                if let Some(v) = vol_evt {
                    let _ = event_tx.send(BridgeEvent::VolumeChanged(v));
                }
                if let Some(m) = mute_evt {
                    let _ = event_tx.send(BridgeEvent::MuteChanged(m));
                }
            })
            .register()
    }

    /// Blocking crash recovery: if the system default sink still names the bridge (a previous
    /// run died while pinned), put `previous` back (or delete the key when `None`).
    /// Returns `Ok(true)` when something was restored.
    pub fn restore_default_sink(previous: Option<String>) -> Result<bool, String> {
        pipewire::init();
        let mainloop =
            MainLoopRc::new(None).map_err(|e| format!("PipeWire MainLoop failed: {e}"))?;
        let context =
            ContextRc::new(&mainloop, None).map_err(|e| format!("PipeWire Context failed: {e}"))?;
        let core = context
            .connect_rc(None)
            .map_err(|e| format!("PipeWire connect failed (not running?): {e}"))?;
        let registry = core
            .get_registry_rc()
            .map_err(|e| format!("PipeWire registry unavailable: {e}"))?;

        let current: CurrentSink = Rc::new(RefCell::new(None));
        let slot: Rc<RefCell<Option<(Metadata, MetadataListener)>>> = Rc::new(RefCell::new(None));
        let result: Rc<RefCell<Option<Result<bool, String>>>> = Rc::new(RefCell::new(None));
        let initial_seq: Rc<Cell<Option<AsyncSeq>>> = Rc::new(Cell::new(None));
        let capture_seq: Rc<Cell<Option<AsyncSeq>>> = Rc::new(Cell::new(None));
        let flush_seq: Rc<Cell<Option<AsyncSeq>>> = Rc::new(Cell::new(None));

        let registry_listener = {
            let registry_cb = registry.clone();
            let core_cb = core.clone();
            let current = Rc::clone(&current);
            let slot = Rc::clone(&slot);
            let result = Rc::clone(&result);
            let capture_seq = Rc::clone(&capture_seq);
            let ml_reg = mainloop.clone();
            registry
                .add_listener_local()
                .global(move |global| {
                    if slot.borrow().is_some() {
                        return;
                    }
                    match bind_default_metadata(&registry_cb, global, &current) {
                        None => {}
                        Some(Err(e)) => {
                            *result.borrow_mut() = Some(Err(e));
                            ml_reg.quit();
                        }
                        Some(Ok(bound)) => {
                            *slot.borrow_mut() = Some(bound);
                            match core_cb.sync(0) {
                                Ok(seq) => capture_seq.set(Some(seq)),
                                Err(e) => {
                                    *result.borrow_mut() = Some(Err(format!("sync failed: {e}")));
                                    ml_reg.quit();
                                }
                            }
                        }
                    }
                })
                .register()
        };

        let core_listener = {
            let ml = mainloop.clone();
            let core_cb = core.clone();
            let current = Rc::clone(&current);
            let slot = Rc::clone(&slot);
            let result = Rc::clone(&result);
            let initial_seq = Rc::clone(&initial_seq);
            let capture_seq = Rc::clone(&capture_seq);
            let flush_seq = Rc::clone(&flush_seq);
            let ml_err = mainloop.clone();
            let result_err = Rc::clone(&result);
            core.add_listener_local()
                .done(move |id, seq| {
                    if id != PW_ID_CORE {
                        return;
                    }
                    if flush_seq.get() == Some(seq) {
                        ml.quit();
                    } else if capture_seq.get() == Some(seq) {
                        capture_seq.set(None);
                        let ours = current.borrow().as_deref().is_some_and(names_bridge_sink);
                        if !ours {
                            *result.borrow_mut() = Some(Ok(false));
                            ml.quit();
                            return;
                        }
                        if let Some((metadata, _)) = slot.borrow().as_ref() {
                            write_default_sink(metadata, previous.as_deref());
                        }
                        *result.borrow_mut() = Some(Ok(true));
                        match core_cb.sync(0) {
                            Ok(seq) => flush_seq.set(Some(seq)),
                            Err(_) => ml.quit(),
                        }
                    } else if initial_seq.get() == Some(seq)
                        && slot.borrow().is_none()
                        && result.borrow().is_none()
                    {
                        *result.borrow_mut() = Some(Err(
                            "no `default` metadata object in the registry".to_owned(),
                        ));
                        ml.quit();
                    }
                })
                .error(move |id, _seq, res, message| {
                    if id == 0 {
                        *result_err.borrow_mut() =
                            Some(Err(format!("PipeWire error {res}: {message}")));
                        ml_err.quit();
                    }
                })
                .register()
        };

        match core.sync(0) {
            Ok(seq) => initial_seq.set(Some(seq)),
            Err(e) => return Err(format!("PipeWire sync failed: {e}")),
        }

        let ml_timer = mainloop.clone();
        let result_timer = Rc::clone(&result);
        let timer = mainloop.loop_().add_timer(move |_| {
            let mut r = result_timer.borrow_mut();
            if r.is_none() {
                *r = Some(Err("timed out restoring the default sink".to_owned()));
            }
            ml_timer.quit();
        });
        let _ = timer.update_timer(Some(RESTORE_TIMEOUT), None);

        mainloop.run();

        drop(timer);
        slot.borrow_mut().take();
        drop(core_listener);
        drop(registry_listener);
        drop(registry);
        drop(core);
        drop(context);
        drop(mainloop);
        result
            .borrow_mut()
            .take()
            .unwrap_or_else(|| Err("restore ended without a result".to_owned()))
    }

    /// One `Audio/Sink` node bound only to learn its ALSA card (registry globals do not carry
    /// `api.alsa.pcm.card`; the node info does).
    struct SinkProbe {
        priority: i64,
        card: Rc<Cell<Option<i32>>>,
        node: Node,
        _info_listener: NodeListener,
    }

    /// See [`super::sink_volume_for_card`].
    pub fn sink_volume_for_card(card: i32, timeout: Duration) -> Option<SinkVolume> {
        pipewire::init();
        let mainloop = MainLoopRc::new(None).ok()?;
        let context = ContextRc::new(&mainloop, None).ok()?;
        let core = context.connect_rc(None).ok()?;
        let registry = core.get_registry_rc().ok()?;

        let probes: Rc<RefCell<Vec<SinkProbe>>> = Rc::new(RefCell::new(Vec::new()));
        let result: Rc<Cell<Option<SinkVolume>>> = Rc::new(Cell::new(None));
        let chosen: Rc<RefCell<Option<(Node, NodeListener)>>> = Rc::new(RefCell::new(None));
        // 0 = waiting for the registry dump, 1 = waiting for the bound nodes' info.
        let stage: Rc<Cell<u8>> = Rc::new(Cell::new(0));
        let seq_slot: Rc<Cell<Option<AsyncSeq>>> = Rc::new(Cell::new(None));

        let registry_listener = {
            let probes = Rc::clone(&probes);
            let registry = registry.clone();
            registry
                .clone()
                .add_listener_local()
                .global(move |global| {
                    if global.type_ != ObjectType::Node {
                        return;
                    }
                    let Some(props) = global.props else {
                        return;
                    };
                    if props.get("media.class") != Some("Audio/Sink")
                        || props.get("node.name") == Some(NODE_NAME)
                    {
                        return;
                    }
                    let priority = props
                        .get("priority.session")
                        .and_then(|p| p.trim().parse::<i64>().ok())
                        .unwrap_or(i64::MIN);
                    let Ok(node) = registry.bind::<Node, _>(global) else {
                        return;
                    };
                    let card_cell: Rc<Cell<Option<i32>>> = Rc::new(Cell::new(None));
                    let card_info = Rc::clone(&card_cell);
                    let info_listener = node
                        .add_listener_local()
                        .info(move |info| {
                            let parsed = info.props().and_then(|p| {
                                p.get("api.alsa.pcm.card")
                                    .or_else(|| p.get("alsa.card"))
                                    .and_then(|v| v.trim().parse::<i32>().ok())
                            });
                            if parsed.is_some() {
                                card_info.set(parsed);
                            }
                        })
                        .register();
                    probes.borrow_mut().push(SinkProbe {
                        priority,
                        card: card_cell,
                        node,
                        _info_listener: info_listener,
                    });
                })
                .register()
        };

        let core_listener = {
            let ml = mainloop.clone();
            let core_cb = core.clone();
            let probes = Rc::clone(&probes);
            let result = Rc::clone(&result);
            let chosen = Rc::clone(&chosen);
            let stage = Rc::clone(&stage);
            let seq_slot = Rc::clone(&seq_slot);
            let ml_err = mainloop.clone();
            core.add_listener_local()
                .done(move |id, seq| {
                    if id != PW_ID_CORE || seq_slot.get() != Some(seq) {
                        return;
                    }
                    seq_slot.set(None);
                    if stage.get() == 0 {
                        // Registry dump delivered and the sinks are bound: one more round trip
                        // so every node's info (with its card number) has arrived.
                        if probes.borrow().is_empty() {
                            ml.quit();
                            return;
                        }
                        stage.set(1);
                        match core_cb.sync(0) {
                            Ok(seq) => seq_slot.set(Some(seq)),
                            Err(_) => ml.quit(),
                        }
                        return;
                    }
                    stage.set(2);
                    // `max_by_key` keeps the last maximum; reverse so the first-seen wins ties.
                    let best = {
                        let mut all = probes.borrow_mut();
                        let idx = all
                            .iter()
                            .enumerate()
                            .rev()
                            .filter(|(_, p)| p.card.get() == Some(card))
                            .max_by_key(|(_, p)| p.priority)
                            .map(|(i, _)| i);
                        idx.map(|i| all.swap_remove(i))
                    };
                    probes.borrow_mut().clear();
                    let Some(SinkProbe { node, .. }) = best else {
                        ml.quit();
                        return;
                    };
                    let result = Rc::clone(&result);
                    let ml_param = ml.clone();
                    let listener = node
                        .add_listener_local()
                        .param(move |_seq, param_type, _index, _next, pod| {
                            if param_type != ParamType::Props || result.get().is_some() {
                                return;
                            }
                            let Some(pod) = pod else {
                                return;
                            };
                            let (vol, muted, ch) = parse_props_pod(pod);
                            // Only a real `channelVolumes` array counts (no scalar fallback).
                            if let (Some(volume), Some(_)) = (vol, ch) {
                                result.set(Some(SinkVolume {
                                    volume,
                                    muted: muted.unwrap_or(false),
                                }));
                                ml_param.quit();
                            }
                        })
                        .register();
                    node.subscribe_params(&[ParamType::Props]);
                    node.enum_params(0, Some(ParamType::Props), 0, u32::MAX);
                    *chosen.borrow_mut() = Some((node, listener));
                })
                .error(move |id, _seq, _res, _message| {
                    if id == 0 {
                        ml_err.quit();
                    }
                })
                .register()
        };

        match core.sync(0) {
            Ok(seq) => seq_slot.set(Some(seq)),
            Err(_) => return None,
        }

        let ml_timer = mainloop.clone();
        let timer = mainloop.loop_().add_timer(move |_| ml_timer.quit());
        let _ = timer.update_timer(Some(timeout.max(Duration::from_millis(1))), None);

        mainloop.run();

        drop(timer);
        probes.borrow_mut().clear();
        chosen.borrow_mut().take();
        drop(core_listener);
        drop(registry_listener);
        drop(registry);
        drop(core);
        drop(context);
        drop(mainloop);
        result.get()
    }

    fn build_props_pod(
        volume: Option<f64>,
        mute: Option<bool>,
        channels: usize,
    ) -> Option<Vec<u8>> {
        let mut properties = Vec::new();
        if let Some(level) = volume {
            let pw = linear_to_pw_cubic(level);
            let ch = channels.clamp(1, 8);
            properties.push(Property::new(
                libspa_sys::SPA_PROP_channelVolumes,
                Value::ValueArray(ValueArray::Float(vec![pw; ch])),
            ));
        }
        if let Some(muted) = mute {
            properties.push(Property::new(libspa_sys::SPA_PROP_mute, Value::Bool(muted)));
        }
        if properties.is_empty() {
            return None;
        }
        let obj = Value::Object(Object {
            type_: SpaTypes::ObjectParamProps.as_raw(),
            id: ParamType::Props.as_raw(),
            properties,
        });
        let mut buf = Vec::with_capacity(128);
        PodSerializer::serialize(Cursor::new(&mut buf), &obj).ok()?;
        Some(buf)
    }

    fn parse_props_pod(pod: &Pod) -> (Option<f64>, Option<bool>, Option<usize>) {
        let Ok((_, Value::Object(obj))) = PodDeserializer::deserialize_any_from(pod.as_bytes())
        else {
            return (None, None, None);
        };
        let mut channel_vol: Option<(f64, usize)> = None;
        let mut scalar_vol: Option<f64> = None;
        let mut muted: Option<bool> = None;

        for prop in obj.properties {
            if prop.key == libspa_sys::SPA_PROP_channelVolumes {
                if let Value::ValueArray(ValueArray::Float(vols)) = prop.value
                    && !vols.is_empty()
                {
                    let sum: f64 = vols.iter().map(|&v| pw_cubic_to_linear(v)).sum();
                    channel_vol = Some((sum / vols.len() as f64, vols.len()));
                }
            } else if prop.key == libspa_sys::SPA_PROP_volume {
                if let Value::Float(v) = prop.value {
                    scalar_vol = Some(pw_cubic_to_linear(v));
                }
            } else if prop.key == libspa_sys::SPA_PROP_mute
                && let Value::Bool(m) = prop.value
            {
                muted = Some(m);
            }
        }

        let (vol, ch) = match channel_vol {
            Some((v, c)) => (Some(v), Some(c)),
            None => (scalar_vol, None),
        };
        (vol, muted, ch)
    }
}

#[cfg(not(feature = "pipewire-bridge"))]
mod imp {
    use tokio::sync::mpsc;

    use super::BridgeEvent;

    /// No-op stub compiled when `--no-default-features` disables `pipewire-bridge`
    /// (for minimal PulseAudio-only, pure-ALSA, or headless builds without `libpipewire-0.3`).
    pub struct PipeWireBridge;

    impl PipeWireBridge {
        pub fn connect(
            _description: impl Into<String>,
            _initial_volume: f64,
            _initial_muted: bool,
            _pin_default: bool,
        ) -> Result<(Self, mpsc::UnboundedReceiver<BridgeEvent>), String> {
            Err("PipeWire bridge support was disabled at compile time".to_owned())
        }

        pub fn set_volume(&self, _level: f64) {}

        pub fn set_mute(&self, _muted: bool) {}

        pub fn shutdown(&mut self) -> bool {
            true
        }
    }

    pub fn restore_default_sink(_previous: Option<String>) -> Result<bool, String> {
        Err("PipeWire bridge support was disabled at compile time".to_owned())
    }

    pub fn sink_volume_for_card(
        _card: i32,
        _timeout: std::time::Duration,
    ) -> Option<super::SinkVolume> {
        None
    }
}

pub use imp::{PipeWireBridge, restore_default_sink, sink_volume_for_card};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_volume_roundtrips_and_matches_pw_math() {
        let pw = linear_to_pw_cubic(0.35);
        assert!((pw - 0.042875).abs() < 1e-6);
        assert!((pw_cubic_to_linear(pw) - 0.35).abs() < 1e-6);

        let pw70 = linear_to_pw_cubic(0.70);
        assert!((pw70 - 0.343).abs() < 1e-6);
        assert!((pw_cubic_to_linear(pw70) - 0.70).abs() < 1e-6);

        assert_eq!(linear_to_pw_cubic(-0.5), 0.0);
        assert_eq!(linear_to_pw_cubic(1.5), 1.0);
        assert_eq!(linear_to_pw_cubic(f64::NAN), 0.0);
        assert_eq!(linear_to_pw_cubic(f64::INFINITY), 0.0);
        assert_eq!(pw_cubic_to_linear(f32::NAN), 0.0);
        assert_eq!(pw_cubic_to_linear(-0.1), 0.0);
    }

    #[test]
    fn startup_default_full_volume_is_suppressed_and_reasserted_on_sync() {
        let mut filter = BridgeSyncFilter::new(0.40, true);
        let t0 = Instant::now();

        assert_eq!(filter.on_param(Some(1.0), Some(false), t0), (None, None));
        assert!((filter.known_volume() - 0.40).abs() < 1e-9);
        assert!(filter.known_muted());

        let (reassert_vol, reassert_mute) = filter.mark_startup_synced(t0);
        assert_eq!(reassert_vol, Some(0.40));
        assert_eq!(reassert_mute, Some(true));
        assert!(filter.is_startup_synced());

        // Echo of the reasserted volume/mute right after sync is also suppressed.
        assert_eq!(
            filter.on_param(Some(0.40), Some(true), t0 + Duration::from_millis(20)),
            (None, None)
        );
    }

    #[test]
    fn startup_matching_echo_needs_no_reassert_and_later_external_changes_pass_through() {
        let mut filter = BridgeSyncFilter::new(0.40, false);
        let t0 = Instant::now();

        assert_eq!(filter.on_param(Some(1.0), Some(false), t0), (None, None));
        assert_eq!(filter.on_param(Some(0.40), Some(false), t0), (None, None));

        assert_eq!(filter.mark_startup_synced(t0), (None, None));

        // External desktop slider moves to 70%: forwarded.
        let (v, m) = filter.on_param(Some(0.70), Some(false), t0 + Duration::from_millis(50));
        assert_eq!(v, Some(0.70));
        assert_eq!(m, None);
        assert!((filter.known_volume() - 0.70).abs() < 1e-9);

        // Outgoing Rustygrade change to 35% suppresses its own echo.
        let t1 = t0 + Duration::from_millis(100);
        filter.record_outgoing_volume(0.35, t1);
        assert_eq!(
            filter.on_param(Some(0.35), None, t1 + Duration::from_millis(10)),
            (None, None)
        );
    }

    #[test]
    fn names_bridge_sink_parses_metadata_json() {
        assert!(names_bridge_sink(
            r#"{ "name": "rustygrade-direct-bridge" }"#
        ));
        assert!(names_bridge_sink(r#"{"name":"rustygrade-direct-bridge"}"#));
        assert!(names_bridge_sink(
            "{\n  \"name\" :\t\"retrograde-direct-bridge\"\n}"
        ));
        assert!(!names_bridge_sink(
            r#"{ "name": "alsa_output.pci-0000_00_1f.3.analog-stereo" }"#
        ));
        assert!(!names_bridge_sink(
            r#"{ "name": "rustygrade-direct-bridge-2" }"#
        ));
        assert!(!names_bridge_sink(""));
        assert!(!names_bridge_sink("rustygrade-direct-bridge"));
        assert!(!names_bridge_sink(r#"{ "name": "#));
    }
}
