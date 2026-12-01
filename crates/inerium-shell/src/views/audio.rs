use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Orientation};
use inerium_i18n::tr;
use relm4::prelude::*;

use crate::hw::{self, AudioSink, AudioSource};

enum AudioWorkerCmd {
    Refresh { is_poll: bool },
    ToggleOutputMute,
    ToggleMicMute,
    SelectSink(u32),
    SelectSource(u32),
}

pub struct AudioViewModel {
    out_volume: u32,
    out_muted: bool,
    out_available: bool,
    mic_volume: u32,
    mic_muted: bool,
    mic_available: bool,
    devices_initialized: bool,
    last_sinks: Vec<(u32, String, bool)>,
    last_sources: Vec<(u32, String, bool)>,
    sink_rows: Vec<(u32, glib::WeakRef<Button>, glib::WeakRef<Label>)>,
    source_rows: Vec<(u32, glib::WeakRef<Button>, glib::WeakRef<Label>)>,
    out_scale: glib::WeakRef<gtk4::Scale>,
    mic_scale: glib::WeakRef<gtk4::Scale>,
    list_box: glib::WeakRef<gtk4::Box>,
    syncing_sliders: Rc<Cell<bool>>,
    poll_in_flight: Arc<AtomicBool>,
    worker_tx: Sender<AudioWorkerCmd>,
    nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    close_cb: std::boxed::Box<dyn Fn() + 'static>,
}

#[derive(Debug)]
pub enum AudioMsg {
    SetOutputVolume(u32),
    ToggleOutputMute,
    SetMicVolume(u32),
    ToggleMicMute,
    SelectSink(u32),
    SelectSource(u32),
    Poll,
    StateLoaded {
        sink_state: Option<(u32, bool)>,
        source_state: Option<(u32, bool)>,
        sinks: Vec<AudioSink>,
        sources: Vec<AudioSource>,
    },
    OpenMixer,
    Back,
}

pub struct AudioInit {
    pub nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    pub close_cb: std::boxed::Box<dyn Fn() + 'static>,
}

fn is_headphone_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["headphone", "headset", "buds", "pods", "bluez"]
        .iter()
        .any(|kw| lower.contains(kw))
}

#[allow(clippy::type_complexity)]
fn rebuild_device_list(
    list_box: &gtk4::Box,
    sinks: &[AudioSink],
    sources: &[AudioSource],
    audio_available: bool,
    sender: &ComponentSender<AudioViewModel>,
) -> (
    Vec<(u32, glib::WeakRef<Button>, glib::WeakRef<Label>)>,
    Vec<(u32, glib::WeakRef<Button>, glib::WeakRef<Label>)>,
) {
    while let Some(child) = list_box.first_child() {
        list_box.remove(&child);
    }

    let mut sink_rows = Vec::new();
    let mut source_rows = Vec::new();

    if !audio_available && sinks.is_empty() && sources.is_empty() {
        let empty = Label::new(Some(tr(
            "No audio devices found (PipeWire unavailable)",
            "Аудиоустройства не найдены (PipeWire недоступен)",
        )));
        empty.add_css_class("cc-label");
        empty.set_halign(Align::Center);
        empty.set_margin_top(24);
        empty.set_wrap(true);
        list_box.append(&empty);
        return (sink_rows, source_rows);
    }

    // Section: Output Devices
    let out_title = Label::new(Some(tr("OUTPUT DEVICES", "УСТРОЙСТВА ВЫВОДА")));
    out_title.add_css_class("cc-label");
    out_title.set_xalign(0.0);
    list_box.append(&out_title);

    if sinks.is_empty() {
        let none_lbl = Label::new(Some(tr("No output devices", "Нет устройств вывода")));
        none_lbl.add_css_class("cc-label");
        none_lbl.set_xalign(0.0);
        list_box.append(&none_lbl);
    } else {
        for sink in sinks {
            let row = Button::new();
            row.add_css_class("card-item");
            if sink.is_default {
                row.add_css_class("active");
            }

            let inner = gtk4::Box::new(Orientation::Horizontal, 8);
            let ico = Label::new(Some(if is_headphone_name(&sink.name) {
                "󰋋"
            } else {
                "󰕾"
            }));
            ico.add_css_class("card-icon");
            inner.append(&ico);

            let txt = gtk4::Box::new(Orientation::Vertical, 1);
            txt.set_hexpand(true);
            let name_lbl = Label::new(Some(&sink.name));
            name_lbl.add_css_class("card-title");
            name_lbl.set_xalign(0.0);
            name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            txt.append(&name_lbl);
            inner.append(&txt);

            let is_def = sink.is_default;
            let badge = Label::new(Some(if is_def {
                tr("󰄬  Active", "󰄬  Активен")
            } else {
                ""
            }));
            badge.add_css_class("card-badge");
            badge.set_visible(is_def);
            inner.append(&badge);

            row.set_child(Some(&inner));

            let s_id = sink.id;
            let s_sender = sender.clone();
            row.connect_clicked(move |_| {
                s_sender.input(AudioMsg::SelectSink(s_id));
            });

            list_box.append(&row);
            sink_rows.push((s_id, row.downgrade(), badge.downgrade()));
        }
    }

    // Section: Input Devices
    let in_title = Label::new(Some(tr("INPUT DEVICES", "УСТРОЙСТВА ВВОДА")));
    in_title.add_css_class("cc-label");
    in_title.set_xalign(0.0);
    in_title.set_margin_top(8);
    list_box.append(&in_title);

    if sources.is_empty() {
        let none_lbl = Label::new(Some(tr("No input devices", "Нет устройств ввода")));
        none_lbl.add_css_class("cc-label");
        none_lbl.set_xalign(0.0);
        list_box.append(&none_lbl);
    } else {
        for source in sources {
            let row = Button::new();
            row.add_css_class("card-item");
            if source.is_default {
                row.add_css_class("active");
            }

            let inner = gtk4::Box::new(Orientation::Horizontal, 8);
            let ico = Label::new(Some("󰍬"));
            ico.add_css_class("card-icon");
            inner.append(&ico);

            let txt = gtk4::Box::new(Orientation::Vertical, 1);
            txt.set_hexpand(true);
            let name_lbl = Label::new(Some(&source.name));
            name_lbl.add_css_class("card-title");
            name_lbl.set_xalign(0.0);
            name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            txt.append(&name_lbl);
            inner.append(&txt);

            let is_def = source.is_default;
            let badge = Label::new(Some(if is_def {
                tr("󰄬  Active", "󰄬  Активен")
            } else {
                ""
            }));
            badge.add_css_class("card-badge");
            badge.set_visible(is_def);
            inner.append(&badge);

            row.set_child(Some(&inner));

            let src_id = source.id;
            let src_sender = sender.clone();
            row.connect_clicked(move |_| {
                src_sender.input(AudioMsg::SelectSource(src_id));
            });

            list_box.append(&row);
            source_rows.push((src_id, row.downgrade(), badge.downgrade()));
        }
    }

    (sink_rows, source_rows)
}

#[relm4::component(pub)]
impl SimpleComponent for AudioViewModel {
    type Input = AudioMsg;
    type Output = ();
    type Init = AudioInit;

    view! {
        #[root]
        gtk4::Box {
            add_css_class: "popup-container",
            set_orientation: Orientation::Vertical,
            set_spacing: 10,
            set_size_request: (380, -1),

            // Header
            gtk4::Box {
                set_orientation: Orientation::Horizontal,
                set_spacing: 8,
                set_valign: Align::Center,

                gtk4::Button {
                    add_css_class: "back-btn",
                    set_label: &tr("‹ Back", "‹ Назад"),
                    set_valign: Align::Center,
                    connect_clicked => AudioMsg::Back,
                },

                gtk4::Label {
                    add_css_class: "cc-host",
                    set_label: &tr("Audio Devices", "Аудиоустройства"),
                    set_hexpand: true,
                    set_xalign: 0.0,
                    set_valign: Align::Center,
                },

                gtk4::Button {
                    add_css_class: "cc-chip",
                    set_label: &tr("󰕾  Mixer", "󰕾  Микшер"),
                    set_valign: Align::Center,
                    connect_clicked => AudioMsg::OpenMixer,
                },
            },

            // Volume Sliders Card
            gtk4::Box {
                add_css_class: "cc-card",
                set_orientation: Orientation::Vertical,
                set_spacing: 8,

                // Output Row
                gtk4::Box {
                    set_orientation: Orientation::Horizontal,
                    set_spacing: 8,

                    #[name = "out_mute_btn"]
                    gtk4::Button {
                        add_css_class: "cc-slider-ico",
                        #[watch]
                        set_css_classes: if model.out_muted { &["cc-slider-ico", "muted"] } else { &["cc-slider-ico"] },
                        #[watch]
                        set_label: if model.out_muted { "󰝟" } else { "󰕾" },
                        #[watch]
                        set_sensitive: model.out_available,
                        set_tooltip_text: Some(tr("Mute Output", "Заглушить вывод")),
                        connect_clicked => AudioMsg::ToggleOutputMute,
                    },

                    #[name = "out_scale"]
                    gtk4::Scale {
                        add_css_class: "cc-scale",
                        set_orientation: Orientation::Horizontal,
                        set_range: (0.0, 150.0),
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.out_available,
                        set_value: model.out_volume as f64,
                        connect_value_changed[sender, syncing = model.syncing_sliders.clone()] => move |sc| {
                            if syncing.get() {
                                return;
                            }
                            sender.input(AudioMsg::SetOutputVolume(sc.value().round() as u32));
                        },
                    },

                    #[name = "out_pct_lbl"]
                    gtk4::Label {
                        add_css_class: "cc-pct",
                        #[watch]
                        set_label: &if model.out_available {
                            format!("{}%", model.out_volume)
                        } else {
                            "--%".to_string()
                        },
                    },
                },

                // Input Row
                gtk4::Box {
                    set_orientation: Orientation::Horizontal,
                    set_spacing: 8,

                    #[name = "mic_mute_btn"]
                    gtk4::Button {
                        add_css_class: "cc-slider-ico",
                        #[watch]
                        set_css_classes: if model.mic_muted { &["cc-slider-ico", "muted"] } else { &["cc-slider-ico"] },
                        #[watch]
                        set_label: if model.mic_muted { "󰍭" } else { "󰍬" },
                        #[watch]
                        set_sensitive: model.mic_available,
                        set_tooltip_text: Some(tr("Mute Microphone", "Заглушить микрофон")),
                        connect_clicked => AudioMsg::ToggleMicMute,
                    },

                    #[name = "mic_scale"]
                    gtk4::Scale {
                        add_css_class: "cc-scale",
                        set_orientation: Orientation::Horizontal,
                        set_range: (0.0, 150.0),
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.mic_available,
                        set_value: model.mic_volume as f64,
                        connect_value_changed[sender, syncing = model.syncing_sliders.clone()] => move |sc| {
                            if syncing.get() {
                                return;
                            }
                            sender.input(AudioMsg::SetMicVolume(sc.value().round() as u32));
                        },
                    },

                    #[name = "mic_pct_lbl"]
                    gtk4::Label {
                        add_css_class: "cc-pct",
                        #[watch]
                        set_label: &if model.mic_available {
                            format!("{}%", model.mic_volume)
                        } else {
                            "--%".to_string()
                        },
                    },
                },
            },

            // Devices List
            gtk4::ScrolledWindow {
                add_css_class: "list-scroll",
                set_policy: (gtk4::PolicyType::Never, gtk4::PolicyType::External),
                set_overlay_scrolling: false,
                set_propagate_natural_height: true,
                set_min_content_height: 140,
                set_max_content_height: 260,
                set_vexpand: true,

                #[name = "list_box"]
                gtk4::Box {
                    set_orientation: Orientation::Vertical,
                    set_spacing: 4,
                },
            },
        }
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let (worker_tx, worker_rx) = channel::<AudioWorkerCmd>();
        let poll_in_flight = Arc::new(AtomicBool::new(false));
        let poll_guard = poll_in_flight.clone();
        let worker_sender = sender.clone();

        std::thread::spawn(move || {
            while let Ok(cmd) = worker_rx.recv() {
                let is_poll = matches!(cmd, AudioWorkerCmd::Refresh { is_poll: true });
                match cmd {
                    AudioWorkerCmd::Refresh { .. } => {}
                    AudioWorkerCmd::ToggleOutputMute => hw::toggle_volume_mute_sync(),
                    AudioWorkerCmd::ToggleMicMute => hw::toggle_mic_mute_sync(),
                    AudioWorkerCmd::SelectSink(id) => hw::set_default_sink_sync(id),
                    AudioWorkerCmd::SelectSource(id) => hw::set_default_source_sync(id),
                }

                let sink_state = hw::get_sink_volume_state();
                let source_state = hw::get_source_volume_state();
                let (sinks, sources) = hw::list_audio_devices();

                if is_poll {
                    poll_guard.store(false, Ordering::Release);
                }

                if worker_sender
                    .input_sender()
                    .send(AudioMsg::StateLoaded {
                        sink_state,
                        source_state,
                        sinks,
                        sources,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });

        let model = AudioViewModel {
            out_volume: 0,
            out_muted: false,
            out_available: false,
            mic_volume: 0,
            mic_muted: false,
            mic_available: false,
            devices_initialized: false,
            last_sinks: Vec::new(),
            last_sources: Vec::new(),
            sink_rows: Vec::new(),
            source_rows: Vec::new(),
            out_scale: glib::WeakRef::new(),
            mic_scale: glib::WeakRef::new(),
            list_box: glib::WeakRef::new(),
            syncing_sliders: Rc::new(Cell::new(false)),
            poll_in_flight,
            worker_tx,
            nav_cb: init.nav_cb,
            close_cb: init.close_cb,
        };

        let widgets = view_output!();

        let loading = Label::new(Some(tr("Loading audio devices…", "Загрузка аудиоустройств…")));
        loading.add_css_class("cc-label");
        loading.set_halign(Align::Center);
        loading.set_margin_top(24);
        widgets.list_box.append(&loading);

        let mut model = model;
        model.out_scale = widgets.out_scale.downgrade();
        model.mic_scale = widgets.mic_scale.downgrade();
        model.list_box = widgets.list_box.downgrade();

        // Trigger initial background load
        let _ = model.worker_tx.send(AudioWorkerCmd::Refresh { is_poll: false });

        // Periodic polling while popup is mapped
        let root_weak = root.downgrade();
        let poll_sender = sender.clone();
        glib::timeout_add_local(Duration::from_millis(1800), move || {
            let Some(r) = root_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if r.is_mapped()
                && poll_sender.input_sender().send(AudioMsg::Poll).is_err()
            {
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            AudioMsg::SetOutputVolume(val) => {
                if self.out_volume == val {
                    return;
                }
                self.out_volume = val;
                hw::set_volume(val);
            }
            AudioMsg::ToggleOutputMute => {
                self.out_muted = !self.out_muted;
                let _ = self.worker_tx.send(AudioWorkerCmd::ToggleOutputMute);
            }
            AudioMsg::SetMicVolume(val) => {
                if self.mic_volume == val {
                    return;
                }
                self.mic_volume = val;
                hw::set_mic_volume(val);
            }
            AudioMsg::ToggleMicMute => {
                self.mic_muted = !self.mic_muted;
                let _ = self.worker_tx.send(AudioWorkerCmd::ToggleMicMute);
            }
            AudioMsg::SelectSink(id) => {
                for (s_id, row, badge) in &self.sink_rows {
                    if let (Some(r), Some(b)) = (row.upgrade(), badge.upgrade()) {
                        if *s_id == id {
                            r.add_css_class("active");
                            b.set_label(tr("󰄬  Active", "󰄬  Активен"));
                            b.set_visible(true);
                        } else {
                            r.remove_css_class("active");
                            b.set_label("");
                            b.set_visible(false);
                        }
                    }
                }
                let _ = self.worker_tx.send(AudioWorkerCmd::SelectSink(id));
            }
            AudioMsg::SelectSource(id) => {
                for (s_id, row, badge) in &self.source_rows {
                    if let (Some(r), Some(b)) = (row.upgrade(), badge.upgrade()) {
                        if *s_id == id {
                            r.add_css_class("active");
                            b.set_label(tr("󰄬  Active", "󰄬  Активен"));
                            b.set_visible(true);
                        } else {
                            r.remove_css_class("active");
                            b.set_label("");
                            b.set_visible(false);
                        }
                    }
                }
                let _ = self.worker_tx.send(AudioWorkerCmd::SelectSource(id));
            }
            AudioMsg::Poll => {
                if self
                    .poll_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                    && self
                        .worker_tx
                        .send(AudioWorkerCmd::Refresh { is_poll: true })
                        .is_err()
                {
                    self.poll_in_flight.store(false, Ordering::Release);
                }
            }
            AudioMsg::StateLoaded {
                sink_state,
                source_state,
                sinks,
                sources,
            } => {
                self.syncing_sliders.set(true);
                if let Some((vol, muted)) = sink_state {
                    self.out_available = true;
                    self.out_volume = vol;
                    self.out_muted = muted;
                    if let Some(sc) = self.out_scale.upgrade()
                        && sc.value().round() as u32 != vol
                    {
                        sc.set_value(vol as f64);
                    }
                } else {
                    self.out_available = false;
                }

                if let Some((vol, muted)) = source_state {
                    self.mic_available = true;
                    self.mic_volume = vol;
                    self.mic_muted = muted;
                    if let Some(sc) = self.mic_scale.upgrade()
                        && sc.value().round() as u32 != vol
                    {
                        sc.set_value(vol as f64);
                    }
                } else {
                    self.mic_available = false;
                }
                self.syncing_sliders.set(false);

                let sink_sig: Vec<(u32, String, bool)> =
                    sinks.iter().map(|s| (s.id, s.name.clone(), s.is_default)).collect();
                let source_sig: Vec<(u32, String, bool)> =
                    sources.iter().map(|s| (s.id, s.name.clone(), s.is_default)).collect();

                if !self.devices_initialized || sink_sig != self.last_sinks || source_sig != self.last_sources {
                    self.devices_initialized = true;
                    self.last_sinks = sink_sig;
                    self.last_sources = source_sig;
                    if let Some(lb) = self.list_box.upgrade() {
                        let audio_available = self.out_available || self.mic_available;
                        let (sr, srcr) = rebuild_device_list(&lb, &sinks, &sources, audio_available, &sender);
                        self.sink_rows = sr;
                        self.source_rows = srcr;
                    }
                }
            }
            AudioMsg::OpenMixer => {
                (self.close_cb)();
                let mut uwsm = std::process::Command::new("uwsm");
                uwsm.args(["app", "--", "pavucontrol"]);
                if crate::hw::spawn_reaped(uwsm).is_err() {
                    let _ = crate::hw::spawn_reaped(std::process::Command::new("pavucontrol"));
                }
            }
            AudioMsg::Back => {
                (self.nav_cb)("control");
            }
        }
    }
}

pub fn build_audio_view<FNav, FClose>(
    nav_cb: FNav,
    close_cb: FClose,
) -> (gtk4::Box, i32, i32, Box<dyn std::any::Any>)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let init = AudioInit {
        nav_cb: std::boxed::Box::new(nav_cb),
        close_cb: std::boxed::Box::new(close_cb),
    };

    let controller = AudioViewModel::builder().launch(init).detach();
    let root = controller.widget().clone();
    (root, 380, 420, Box::new(controller))
}
