#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Orientation};
use inerium_i18n::tr;

use crate::hw::{self, AudioAppStream, AudioSink, AudioSource};

enum AudioWorkerCmd {
    Refresh { is_poll: bool },
    ToggleOutputMute,
    ToggleMicMute,
    ToggleAppMute(u32),
    SelectSink(u32),
    SelectSource(u32),
}

#[derive(Debug)]
pub enum AudioMsg {
    SetOutputVolume(u32),
    ToggleOutputMute,
    SetMicVolume(u32),
    ToggleMicMute,
    SetAppVolume(u32, u32),
    ToggleAppMute(u32),
    SelectSink(u32),
    SelectSource(u32),
    Poll,
    StateLoaded {
        sink_state: Option<(u32, bool)>,
        source_state: Option<(u32, bool)>,
        sinks: Vec<AudioSink>,
        sources: Vec<AudioSource>,
        app_streams: Vec<AudioAppStream>,
    },
    OpenMixer,
    Back,
}

type AppRowRefs = (
    u32,
    glib::WeakRef<Button>,
    glib::WeakRef<gtk4::Scale>,
    glib::WeakRef<Label>,
);

struct AudioState {
    out_volume: u32,
    out_muted: bool,
    out_available: bool,
    mic_volume: u32,
    mic_muted: bool,
    mic_available: bool,
    devices_initialized: bool,
    last_sinks: Vec<(u32, String, bool)>,
    last_sources: Vec<(u32, String, bool)>,
    last_app_struct: Vec<(u32, String, Option<String>)>,
    sink_rows: Vec<(u32, glib::WeakRef<Button>, glib::WeakRef<Label>)>,
    source_rows: Vec<(u32, glib::WeakRef<Button>, glib::WeakRef<Label>)>,
    app_rows: Vec<AppRowRefs>,
    app_values: HashMap<u32, (u32, bool)>,
    syncing_sliders: Rc<Cell<bool>>,
    poll_in_flight: Arc<AtomicBool>,
    worker_tx: Sender<AudioWorkerCmd>,
    nav_cb: Box<dyn Fn(&str) + 'static>,
    close_cb: Box<dyn Fn() + 'static>,
}

struct ViewWidgets {
    out_mute_btn: Button,
    out_scale: gtk4::Scale,
    out_pct_lbl: Label,
    mic_mute_btn: Button,
    mic_scale: gtk4::Scale,
    mic_pct_lbl: Label,
    list_box: gtk4::Box,
}

fn is_headphone_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["headphone", "headset", "buds", "pods", "bluez"]
        .iter()
        .any(|kw| lower.contains(kw))
}

fn sync_output_ui(widgets: &ViewWidgets, state: &AudioState) {
    widgets
        .out_mute_btn
        .set_css_classes(if state.out_muted {
            &["cc-slider-ico", "muted"]
        } else {
            &["cc-slider-ico"]
        });
    widgets
        .out_mute_btn
        .set_label(if state.out_muted { "󰝟" } else { "󰕾" });
    widgets.out_mute_btn.set_sensitive(state.out_available);
    widgets.out_scale.set_sensitive(state.out_available);
    widgets.out_pct_lbl.set_label(&if state.out_available {
        format!("{}%", state.out_volume)
    } else {
        "--%".to_string()
    });
}

fn sync_mic_ui(widgets: &ViewWidgets, state: &AudioState) {
    widgets
        .mic_mute_btn
        .set_css_classes(if state.mic_muted {
            &["cc-slider-ico", "muted"]
        } else {
            &["cc-slider-ico"]
        });
    widgets
        .mic_mute_btn
        .set_label(if state.mic_muted { "󰍭" } else { "󰍬" });
    widgets.mic_mute_btn.set_sensitive(state.mic_available);
    widgets.mic_scale.set_sensitive(state.mic_available);
    widgets.mic_pct_lbl.set_label(&if state.mic_available {
        format!("{}%", state.mic_volume)
    } else {
        "--%".to_string()
    });
}

fn apply_app_mute_btn_style(btn: &Button, muted: bool) {
    btn.set_css_classes(if muted {
        &["cc-slider-ico", "muted"]
    } else {
        &["cc-slider-ico"]
    });
    btn.set_label(if muted { "󰝟" } else { "󰕾" });
}

struct RebuiltListRows {
    app_rows: Vec<AppRowRefs>,
    sink_rows: Vec<(u32, glib::WeakRef<Button>, glib::WeakRef<Label>)>,
    source_rows: Vec<(u32, glib::WeakRef<Button>, glib::WeakRef<Label>)>,
}

fn rebuild_device_list(
    list_box: &gtk4::Box,
    app_streams: &[AudioAppStream],
    sinks: &[AudioSink],
    sources: &[AudioSource],
    audio_available: bool,
    syncing_sliders: &Rc<Cell<bool>>,
    tx: &async_channel::Sender<AudioMsg>,
) -> RebuiltListRows {
    while let Some(child) = list_box.first_child() {
        list_box.remove(&child);
    }

    let mut app_rows = Vec::new();
    let mut sink_rows = Vec::new();
    let mut source_rows = Vec::new();

    if !audio_available && sinks.is_empty() && sources.is_empty() && app_streams.is_empty() {
        let empty = Label::new(Some(tr(
            "No audio devices found (PipeWire unavailable)",
            "Аудиоустройства не найдены (PipeWire недоступен)",
        )));
        empty.add_css_class("cc-label");
        empty.set_halign(Align::Center);
        empty.set_margin_top(24);
        empty.set_wrap(true);
        list_box.append(&empty);
        return RebuiltListRows {
            app_rows,
            sink_rows,
            source_rows,
        };
    }

    // Section: Applications
    if !app_streams.is_empty() {
        let apps_title = Label::new(Some(tr("APPLICATIONS", "ПРИЛОЖЕНИЯ")));
        apps_title.add_css_class("cc-label");
        apps_title.set_xalign(0.0);
        list_box.append(&apps_title);

        for stream in app_streams {
            let card = gtk4::Box::new(Orientation::Vertical, 4);
            card.add_css_class("card-item");

            let name_lbl = Label::new(Some(&stream.name));
            name_lbl.add_css_class("card-title");
            name_lbl.set_xalign(0.0);
            name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            card.append(&name_lbl);

            if let Some(ref media) = stream.media_name {
                let media_lbl = Label::new(Some(media));
                media_lbl.add_css_class("card-sub");
                media_lbl.set_xalign(0.0);
                media_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                card.append(&media_lbl);
            }

            let ctrl_row = gtk4::Box::new(Orientation::Horizontal, 6);

            let mute_btn = Button::new();
            apply_app_mute_btn_style(&mute_btn, stream.muted);
            let app_id = stream.id;
            {
                let m_tx = tx.clone();
                mute_btn.connect_clicked(move |_| {
                    let _ = m_tx.try_send(AudioMsg::ToggleAppMute(app_id));
                });
            }

            let scale = gtk4::Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 1.0);
            scale.add_css_class("cc-scale");
            scale.set_hexpand(true);
            scale.set_value(f64::from(stream.volume));
            {
                let s_tx = tx.clone();
                let syncing = Rc::clone(syncing_sliders);
                scale.connect_value_changed(move |sc| {
                    if syncing.get() {
                        return;
                    }
                    let val = sc.value().round().clamp(0.0, 150.0) as u32;
                    let _ = s_tx.try_send(AudioMsg::SetAppVolume(app_id, val));
                });
            }

            let pct_lbl = Label::new(Some(&format!("{}%", stream.volume)));
            pct_lbl.add_css_class("cc-pct");
            pct_lbl.set_xalign(1.0);

            ctrl_row.append(&mute_btn);
            ctrl_row.append(&scale);
            ctrl_row.append(&pct_lbl);
            card.append(&ctrl_row);

            list_box.append(&card);
            app_rows.push((
                app_id,
                mute_btn.downgrade(),
                scale.downgrade(),
                pct_lbl.downgrade(),
            ));
        }
    }

    // Section: Output Devices
    let out_title = Label::new(Some(tr("OUTPUT DEVICES", "УСТРОЙСТВА ВЫВОДА")));
    out_title.add_css_class("cc-label");
    out_title.set_xalign(0.0);
    if !app_streams.is_empty() {
        out_title.set_margin_top(8);
    }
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
            let s_tx = tx.clone();
            row.connect_clicked(move |_| {
                let _ = s_tx.try_send(AudioMsg::SelectSink(s_id));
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
            let src_tx = tx.clone();
            row.connect_clicked(move |_| {
                let _ = src_tx.try_send(AudioMsg::SelectSource(src_id));
            });

            list_box.append(&row);
            source_rows.push((src_id, row.downgrade(), badge.downgrade()));
        }
    }

    RebuiltListRows {
        app_rows,
        sink_rows,
        source_rows,
    }
}

fn build_widgets(
    tx: &async_channel::Sender<AudioMsg>,
    syncing_sliders: &Rc<Cell<bool>>,
) -> (gtk4::Box, ViewWidgets) {
    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.add_css_class("popup-container");
    root.set_size_request(380, -1);

    // Header
    let header = gtk4::Box::new(Orientation::Horizontal, 8);
    header.set_valign(Align::Center);

    let back_btn = Button::with_label(tr("‹ Back", "‹ Назад"));
    back_btn.add_css_class("back-btn");
    back_btn.set_valign(Align::Center);
    {
        let tx = tx.clone();
        back_btn.connect_clicked(move |_| {
            let _ = tx.try_send(AudioMsg::Back);
        });
    }

    let title_lbl = Label::new(Some(tr("Audio Devices", "Аудиоустройства")));
    title_lbl.add_css_class("cc-host");
    title_lbl.set_hexpand(true);
    title_lbl.set_xalign(0.0);
    title_lbl.set_valign(Align::Center);

    let mixer_btn = Button::with_label(tr("󰕾  Mixer", "󰕾  Микшер"));
    mixer_btn.add_css_class("cc-chip");
    mixer_btn.set_valign(Align::Center);
    {
        let tx = tx.clone();
        mixer_btn.connect_clicked(move |_| {
            let _ = tx.try_send(AudioMsg::OpenMixer);
        });
    }

    header.append(&back_btn);
    header.append(&title_lbl);
    header.append(&mixer_btn);
    root.append(&header);

    // Volume Sliders Card
    let sliders_card = gtk4::Box::new(Orientation::Vertical, 8);
    sliders_card.add_css_class("cc-card");

    // Output Row
    let out_row = gtk4::Box::new(Orientation::Horizontal, 8);

    let out_mute_btn = Button::with_label("󰕾");
    out_mute_btn.add_css_class("cc-slider-ico");
    out_mute_btn.set_sensitive(false);
    out_mute_btn.set_tooltip_text(Some(tr("Mute Output", "Заглушить вывод")));
    {
        let tx = tx.clone();
        out_mute_btn.connect_clicked(move |_| {
            let _ = tx.try_send(AudioMsg::ToggleOutputMute);
        });
    }

    let out_scale = gtk4::Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 1.0);
    out_scale.add_css_class("cc-scale");
    out_scale.set_hexpand(true);
    out_scale.set_sensitive(false);
    out_scale.set_value(0.0);
    {
        let tx = tx.clone();
        let syncing = Rc::clone(syncing_sliders);
        out_scale.connect_value_changed(move |sc| {
            if syncing.get() {
                return;
            }
            let _ = tx.try_send(AudioMsg::SetOutputVolume(sc.value().round() as u32));
        });
    }

    let out_pct_lbl = Label::new(Some("--%"));
    out_pct_lbl.add_css_class("cc-pct");

    out_row.append(&out_mute_btn);
    out_row.append(&out_scale);
    out_row.append(&out_pct_lbl);
    sliders_card.append(&out_row);

    // Input Row
    let mic_row = gtk4::Box::new(Orientation::Horizontal, 8);

    let mic_mute_btn = Button::with_label("󰍬");
    mic_mute_btn.add_css_class("cc-slider-ico");
    mic_mute_btn.set_sensitive(false);
    mic_mute_btn.set_tooltip_text(Some(tr("Mute Microphone", "Заглушить микрофон")));
    {
        let tx = tx.clone();
        mic_mute_btn.connect_clicked(move |_| {
            let _ = tx.try_send(AudioMsg::ToggleMicMute);
        });
    }

    let mic_scale = gtk4::Scale::with_range(Orientation::Horizontal, 0.0, 150.0, 1.0);
    mic_scale.add_css_class("cc-scale");
    mic_scale.set_hexpand(true);
    mic_scale.set_sensitive(false);
    mic_scale.set_value(0.0);
    {
        let tx = tx.clone();
        let syncing = Rc::clone(syncing_sliders);
        mic_scale.connect_value_changed(move |sc| {
            if syncing.get() {
                return;
            }
            let _ = tx.try_send(AudioMsg::SetMicVolume(sc.value().round() as u32));
        });
    }

    let mic_pct_lbl = Label::new(Some("--%"));
    mic_pct_lbl.add_css_class("cc-pct");

    mic_row.append(&mic_mute_btn);
    mic_row.append(&mic_scale);
    mic_row.append(&mic_pct_lbl);
    sliders_card.append(&mic_row);

    root.append(&sliders_card);

    // Devices List
    let scroll = gtk4::ScrolledWindow::new();
    scroll.add_css_class("list-scroll");
    scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::External);
    scroll.set_overlay_scrolling(false);
    scroll.set_propagate_natural_height(true);
    scroll.set_min_content_height(140);
    scroll.set_max_content_height(300);
    scroll.set_vexpand(true);

    let list_box = gtk4::Box::new(Orientation::Vertical, 4);
    let loading = Label::new(Some(tr(
        "Loading audio devices…",
        "Загрузка аудиоустройств…",
    )));
    loading.add_css_class("cc-label");
    loading.set_halign(Align::Center);
    loading.set_margin_top(24);
    list_box.append(&loading);

    scroll.set_child(Some(&list_box));
    root.append(&scroll);

    let widgets = ViewWidgets {
        out_mute_btn,
        out_scale,
        out_pct_lbl,
        mic_mute_btn,
        mic_scale,
        mic_pct_lbl,
        list_box,
    };

    (root, widgets)
}

pub fn build_audio_view<FNav, FClose>(
    nav_cb: FNav,
    close_cb: FClose,
) -> (gtk4::Box, i32, i32)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let (tx, rx) = async_channel::unbounded::<AudioMsg>();
    let syncing_sliders = Rc::new(Cell::new(false));
    let (root, widgets) = build_widgets(&tx, &syncing_sliders);

    let (worker_tx, worker_rx) = channel::<AudioWorkerCmd>();
    let poll_in_flight = Arc::new(AtomicBool::new(false));
    let poll_guard = Arc::clone(&poll_in_flight);
    let worker_out_tx = tx.clone();

    std::thread::spawn(move || {
        while let Ok(cmd) = worker_rx.recv() {
            let is_poll = matches!(cmd, AudioWorkerCmd::Refresh { is_poll: true });
            match cmd {
                AudioWorkerCmd::Refresh { .. } => {}
                AudioWorkerCmd::ToggleOutputMute => hw::toggle_volume_mute_sync(),
                AudioWorkerCmd::ToggleMicMute => hw::toggle_mic_mute_sync(),
                AudioWorkerCmd::ToggleAppMute(id) => hw::toggle_sink_input_mute_sync(id),
                AudioWorkerCmd::SelectSink(id) => hw::set_default_sink_sync(id),
                AudioWorkerCmd::SelectSource(id) => hw::set_default_source_sync(id),
            }

            let sink_state = hw::get_sink_volume_state();
            let source_state = hw::get_source_volume_state();
            let (sinks, sources) = hw::list_audio_devices();
            let app_streams = hw::list_sink_inputs();

            if is_poll {
                poll_guard.store(false, Ordering::Release);
            }

            if worker_out_tx
                .send_blocking(AudioMsg::StateLoaded {
                    sink_state,
                    source_state,
                    sinks,
                    sources,
                    app_streams,
                })
                .is_err()
            {
                break;
            }
        }
    });

    let mut state = AudioState {
        out_volume: 0,
        out_muted: false,
        out_available: false,
        mic_volume: 0,
        mic_muted: false,
        mic_available: false,
        devices_initialized: false,
        last_sinks: Vec::new(),
        last_sources: Vec::new(),
        last_app_struct: Vec::new(),
        sink_rows: Vec::new(),
        source_rows: Vec::new(),
        app_rows: Vec::new(),
        app_values: HashMap::new(),
        syncing_sliders,
        poll_in_flight,
        worker_tx,
        nav_cb: Box::new(nav_cb),
        close_cb: Box::new(close_cb),
    };

    // Trigger initial background load
    let _ = state.worker_tx.send(AudioWorkerCmd::Refresh { is_poll: false });

    // Message loop on GTK main thread
    {
        let tx = tx.clone();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    AudioMsg::SetOutputVolume(val) => {
                        if state.out_volume == val {
                            continue;
                        }
                        state.out_volume = val;
                        sync_output_ui(&widgets, &state);
                        hw::set_volume(val);
                    }
                    AudioMsg::ToggleOutputMute => {
                        state.out_muted = !state.out_muted;
                        sync_output_ui(&widgets, &state);
                        let _ = state.worker_tx.send(AudioWorkerCmd::ToggleOutputMute);
                    }
                    AudioMsg::SetMicVolume(val) => {
                        if state.mic_volume == val {
                            continue;
                        }
                        state.mic_volume = val;
                        sync_mic_ui(&widgets, &state);
                        hw::set_mic_volume(val);
                    }
                    AudioMsg::ToggleMicMute => {
                        state.mic_muted = !state.mic_muted;
                        sync_mic_ui(&widgets, &state);
                        let _ = state.worker_tx.send(AudioWorkerCmd::ToggleMicMute);
                    }
                    AudioMsg::SetAppVolume(id, val) => {
                        if state.app_values.get(&id).is_some_and(|(v, _)| *v == val) {
                            continue;
                        }
                        state
                            .app_values
                            .entry(id)
                            .and_modify(|(v, _)| *v = val)
                            .or_insert((val, false));
                        if let Some((_, _, _, pct_w)) =
                            state.app_rows.iter().find(|(r_id, ..)| *r_id == id)
                            && let Some(lbl) = pct_w.upgrade()
                        {
                            lbl.set_label(&format!("{val}%"));
                        }
                        hw::set_sink_input_volume(id, val);
                    }
                    AudioMsg::ToggleAppMute(id) => {
                        let new_muted = if let Some((_, muted)) = state.app_values.get_mut(&id) {
                            *muted = !*muted;
                            *muted
                        } else {
                            true
                        };
                        if let Some((_, btn_w, ..)) =
                            state.app_rows.iter().find(|(r_id, ..)| *r_id == id)
                            && let Some(btn) = btn_w.upgrade()
                        {
                            apply_app_mute_btn_style(&btn, new_muted);
                        }
                        let _ = state.worker_tx.send(AudioWorkerCmd::ToggleAppMute(id));
                    }
                    AudioMsg::SelectSink(id) => {
                        for (s_id, row, badge) in &state.sink_rows {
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
                        let _ = state.worker_tx.send(AudioWorkerCmd::SelectSink(id));
                    }
                    AudioMsg::SelectSource(id) => {
                        for (s_id, row, badge) in &state.source_rows {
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
                        let _ = state.worker_tx.send(AudioWorkerCmd::SelectSource(id));
                    }
                    AudioMsg::Poll => {
                        if state
                            .poll_in_flight
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                            && state
                                .worker_tx
                                .send(AudioWorkerCmd::Refresh { is_poll: true })
                                .is_err()
                        {
                            state.poll_in_flight.store(false, Ordering::Release);
                        }
                    }
                    AudioMsg::StateLoaded {
                        sink_state,
                        source_state,
                        sinks,
                        sources,
                        app_streams,
                    } => {
                        state.syncing_sliders.set(true);
                        if let Some((vol, muted)) = sink_state {
                            state.out_available = true;
                            state.out_volume = vol;
                            state.out_muted = muted;
                            if !widgets
                                .out_scale
                                .state_flags()
                                .contains(gtk4::StateFlags::ACTIVE)
                                && widgets.out_scale.value().round() as u32 != vol
                            {
                                widgets.out_scale.set_value(f64::from(vol));
                            }
                        } else {
                            state.out_available = false;
                        }

                        if let Some((vol, muted)) = source_state {
                            state.mic_available = true;
                            state.mic_volume = vol;
                            state.mic_muted = muted;
                            if !widgets
                                .mic_scale
                                .state_flags()
                                .contains(gtk4::StateFlags::ACTIVE)
                                && widgets.mic_scale.value().round() as u32 != vol
                            {
                                widgets.mic_scale.set_value(f64::from(vol));
                            }
                        } else {
                            state.mic_available = false;
                        }
                        state.syncing_sliders.set(false);

                        sync_output_ui(&widgets, &state);
                        sync_mic_ui(&widgets, &state);

                        let sink_sig: Vec<(u32, String, bool)> = sinks
                            .iter()
                            .map(|s| (s.id, s.name.clone(), s.is_default))
                            .collect();
                        let source_sig: Vec<(u32, String, bool)> = sources
                            .iter()
                            .map(|s| (s.id, s.name.clone(), s.is_default))
                            .collect();
                        let app_struct: Vec<(u32, String, Option<String>)> = app_streams
                            .iter()
                            .map(|s| (s.id, s.name.clone(), s.media_name.clone()))
                            .collect();

                        state.app_values = app_streams
                            .iter()
                            .map(|s| (s.id, (s.volume, s.muted)))
                            .collect();

                        if !state.devices_initialized
                            || sink_sig != state.last_sinks
                            || source_sig != state.last_sources
                            || app_struct != state.last_app_struct
                        {
                            state.devices_initialized = true;
                            state.last_sinks = sink_sig;
                            state.last_sources = source_sig;
                            state.last_app_struct = app_struct;
                            let audio_available = state.out_available || state.mic_available;
                            let rebuilt = rebuild_device_list(
                                &widgets.list_box,
                                &app_streams,
                                &sinks,
                                &sources,
                                audio_available,
                                &state.syncing_sliders,
                                &tx,
                            );
                            state.app_rows = rebuilt.app_rows;
                            state.sink_rows = rebuilt.sink_rows;
                            state.source_rows = rebuilt.source_rows;
                        } else {
                            state.syncing_sliders.set(true);
                            for (id, btn_w, scale_w, pct_w) in &state.app_rows {
                                let Some(stream) = app_streams.iter().find(|s| s.id == *id) else {
                                    continue;
                                };
                                if let Some(btn) = btn_w.upgrade() {
                                    apply_app_mute_btn_style(&btn, stream.muted);
                                }
                                if let Some(scale) = scale_w.upgrade()
                                    && !scale.state_flags().contains(gtk4::StateFlags::ACTIVE)
                                {
                                    if scale.value().round() as u32 != stream.volume {
                                        scale.set_value(f64::from(stream.volume));
                                    }
                                    if let Some(lbl) = pct_w.upgrade() {
                                        lbl.set_label(&format!("{}%", stream.volume));
                                    }
                                }
                            }
                            state.syncing_sliders.set(false);
                        }
                    }
                    AudioMsg::OpenMixer => {
                        (state.close_cb)();
                        let mut uwsm = std::process::Command::new("uwsm");
                        uwsm.args(["app", "--", "pavucontrol"]);
                        if crate::hw::spawn_reaped(uwsm).is_err() {
                            let _ = crate::hw::spawn_reaped(std::process::Command::new("pavucontrol"));
                        }
                    }
                    AudioMsg::Back => {
                        (state.nav_cb)("control");
                    }
                }
            }
        });
    }

    // Periodic polling while popup is mapped
    let root_weak = root.downgrade();
    let tx_timer = tx.clone();
    let timer_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let timer_id_cb = Rc::clone(&timer_id);
    let source_id = glib::timeout_add_local(Duration::from_millis(1800), move || {
        let Some(r) = root_weak.upgrade() else {
            timer_id_cb.borrow_mut().take();
            return glib::ControlFlow::Break;
        };
        if r.is_mapped()
            && let Err(async_channel::TrySendError::Closed(_)) = tx_timer.try_send(AudioMsg::Poll)
        {
            timer_id_cb.borrow_mut().take();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
    *timer_id.borrow_mut() = Some(source_id);

    // Clean up timer and close channel on widget destroy
    root.connect_destroy(move |_| {
        if let Some(id) = timer_id.borrow_mut().take() {
            id.remove();
        }
        tx.close();
    });

    (root, 380, 460)
}
