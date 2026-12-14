//! PulseAudio integration. Port of `src/pulse.c` using `libpulse-binding` and
//! `libpulse-glib-binding`; the C code's raw pointers become a shared
//! `Rc<RefCell<PulseCore>>` on the GTK thread.
//!
//! All libpulse calls are made with the context temporarily moved out of the
//! `RefCell`. libpulse may invoke callbacks (state changes, subscription
//! events) synchronously from inside those calls, and keeping a borrow guard
//! alive across the FFI boundary would make the callbacks panic.

use crate::model::UpdateMsg;
use crate::state::{Gui, Shared};
use glib::ControlFlow;
use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::subscribe::{Facility, InterestMaskSet, Operation};
use libpulse_binding::context::{Context, FlagSet, State};
use libpulse_binding::volume::{ChannelVolumes, Volume};
use libpulse_glib_binding::Mainloop;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const PA_EVENT_DEBOUNCE_MS: u64 = 30;

pub struct PulseCore {
    pub mainloop: Option<Mainloop>,
    pub context: Option<Context>,
    pub default_sink_index: u32,
    pub default_sink_name: String,
    pub channels: u8,
    pub query_seq: u64,
    pub debounce_id: Option<glib::SourceId>,
}

pub struct Pulse {
    pub core: Rc<RefCell<PulseCore>>,
}

/// Run `f` with the `Context` temporarily removed from the shared cell.
fn with_context<R>(core: &Rc<RefCell<PulseCore>>, f: impl FnOnce(&mut Context) -> R) -> Option<R> {
    let mut context = {
        let mut c = core.borrow_mut();
        c.context.take()?
    };
    let result = f(&mut context);
    core.borrow_mut().context = Some(context);
    Some(result)
}

fn issue_query(core: &Rc<RefCell<PulseCore>>, shared: &Arc<Shared>) {
    let seq = {
        let mut c = core.borrow_mut();
        c.query_seq = c.query_seq.wrapping_add(1);
        c.query_seq
    };

    let core_for_server = Rc::clone(core);
    let shared_for_server = Arc::clone(shared);
    with_context(core, move |ctx| {
        if ctx.get_state() != State::Ready {
            return;
        }
        ctx.introspect().get_server_info(move |info| {
            let Some(name) = info.default_sink_name.as_ref().map(|s| s.to_string()) else {
                return;
            };
            {
                let mut c = core_for_server.borrow_mut();
                c.default_sink_name = name.clone();
            }
            let core_for_sink = Rc::clone(&core_for_server);
            let shared_for_sink = Arc::clone(&shared_for_server);
            with_context(&core_for_server, move |ctx| {
                ctx.introspect().get_sink_info_by_name(&name, move |result| {
                    let sink = match result {
                        ListResult::Item(sink) => sink,
                        ListResult::End | ListResult::Error => return,
                    };

                    {
                        let c = core_for_sink.borrow();
                        if c.query_seq != seq {
                            return;
                        }
                    }

                    let new_vol = sink.volume.avg().0 as f32 * 100.0 / Volume::NORMAL.0 as f32;
                    let new_muted = sink.mute;

                    let (changed, was_init) = {
                        let mut sys = shared_for_sink.sys();
                        let was_init = sys.vol_initialized;
                        let changed = !was_init || sys.vol != new_vol || sys.vol_muted != new_muted;
                        sys.vol = new_vol;
                        sys.vol_muted = new_muted;
                        sys.vol_initialized = true;
                        (changed, was_init)
                    };
                    {
                        let mut c = core_for_sink.borrow_mut();
                        c.default_sink_index = sink.index;
                        c.channels = sink.volume.len();
                    }

                    shared_for_sink.request(UpdateMsg::Widgets);
                    if changed && was_init {
                        shared_for_sink.request(UpdateMsg::VolumePopup);
                    }
                });
            });
        });
    });
}

fn schedule_query(core: &Rc<RefCell<PulseCore>>, shared: &Arc<Shared>) {
    {
        let c = core.borrow();
        if c.debounce_id.is_some() {
            return;
        }
    }
    let core_for_cb = Rc::clone(core);
    let shared_for_cb = Arc::clone(shared);
    let id = glib::timeout_add_local(Duration::from_millis(PA_EVENT_DEBOUNCE_MS), move || {
        core_for_cb.borrow_mut().debounce_id = None;
        issue_query(&core_for_cb, &shared_for_cb);
        ControlFlow::Break
    });
    core.borrow_mut().debounce_id = Some(id);
}

fn context_state_callback(core: &Rc<RefCell<PulseCore>>, shared: &Arc<Shared>) {
    let state = with_context(core, |ctx| ctx.get_state()).unwrap_or(State::Unconnected);
    match state {
        State::Ready => {
            let core_for_sub = Rc::clone(core);
            let shared_for_sub = Arc::clone(shared);
            with_context(core, move |ctx| {
                ctx.set_subscribe_callback(Some(Box::new(
                    move |facility: Option<Facility>, operation: Option<Operation>, _index: u32| match facility {
                        Some(Facility::Sink) => {
                            if operation != Some(Operation::Removed) {
                                schedule_query(&core_for_sub, &shared_for_sub);
                            }
                        }
                        Some(Facility::Server) => schedule_query(&core_for_sub, &shared_for_sub),
                        _ => {}
                    },
                )));
                ctx.subscribe(InterestMaskSet::SINK | InterestMaskSet::SERVER, |_ok| {});
            });
            issue_query(core, shared);
        }
        State::Failed | State::Terminated => {
            eprintln!("PulseAudio: connection failed/terminated");
        }
        _ => {}
    }
}

pub fn pulse_init(gui: &Rc<Gui>) {
    let Some(mainloop) = Mainloop::new(None) else {
        eprintln!("PulseAudio: failed to create glib mainloop");
        return;
    };
    let Some(context) = Context::new(&mainloop, "ebar") else {
        eprintln!("PulseAudio: failed to create context");
        return;
    };

    let core = Rc::new(RefCell::new(PulseCore {
        mainloop: Some(mainloop),
        context: Some(context),
        default_sink_index: 0,
        default_sink_name: String::new(),
        channels: 0,
        query_seq: 0,
        debounce_id: None,
    }));

    let weak_core = Rc::downgrade(&core);
    let shared = Arc::clone(&gui.shared);
    with_context(&core, move |ctx| {
        ctx.set_state_callback(Some(Box::new(move || {
            if let Some(core) = weak_core.upgrade() {
                context_state_callback(&core, &shared);
            }
        })));
    });

    let connect_result = with_context(&core, |ctx| ctx.connect(None, FlagSet::NOFLAGS, None));
    match connect_result {
        Some(Ok(())) => {}
        Some(Err(e)) => {
            eprintln!("PulseAudio: failed to connect: {e:?}");
            let mut c = core.borrow_mut();
            c.context = None;
            c.mainloop = None;
            return;
        }
        None => return,
    }

    *gui.pulse.borrow_mut() = Some(Pulse { core });
}

pub fn pulse_set_volume(gui: &Gui, vol: f32) {
    let pulse = gui.pulse.borrow();
    let Some(pulse) = pulse.as_ref() else { return };
    let (channels, name, ready) = {
        let mut c = pulse.core.borrow_mut();
        let ready = c.context.as_ref().is_some_and(|ctx| ctx.get_state() == State::Ready);
        let channels = c.channels;
        let name = c.default_sink_name.clone();
        if ready && channels > 0 {
            c.query_seq = c.query_seq.wrapping_add(1);
        }
        (channels, name, ready)
    };
    if !ready || channels == 0 {
        return;
    }
    let mut cvol = ChannelVolumes::default();
    cvol.set(channels, Volume((vol / 100.0 * Volume::NORMAL.0 as f32) as u32));
    with_context(&pulse.core, move |ctx| {
        ctx.introspect().set_sink_volume_by_name(&name, &cvol, None);
    });
}

pub fn pulse_set_mute(gui: &Gui, mute: bool) {
    let pulse = gui.pulse.borrow();
    let Some(pulse) = pulse.as_ref() else { return };
    let (name, ready) = {
        let mut c = pulse.core.borrow_mut();
        let ready = c.context.as_ref().is_some_and(|ctx| ctx.get_state() == State::Ready);
        let name = c.default_sink_name.clone();
        if ready && !name.is_empty() {
            c.query_seq = c.query_seq.wrapping_add(1);
        }
        (name, ready)
    };
    if !ready || name.is_empty() {
        return;
    }
    with_context(&pulse.core, move |ctx| {
        ctx.introspect().set_sink_mute_by_name(&name, mute, None);
    });
}

pub fn pulse_cleanup(gui: &Gui) {
    let Some(pulse) = gui.pulse.borrow_mut().take() else {
        return;
    };
    let (debounce, context) = {
        let mut c = pulse.core.borrow_mut();
        (c.debounce_id.take(), c.context.take())
    };
    if let Some(id) = debounce {
        id.remove();
    }
    if let Some(mut ctx) = context {
        ctx.disconnect();
    }
}
