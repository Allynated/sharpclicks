#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use directories::ProjectDirs;
use enigo::{Button as EnigoButton, Direction, Enigo, Keyboard, Mouse, Settings};
use fltk::enums::Font;
use fltk::{
    app,
    button::{Button, CheckButton, RadioRoundButton},
    enums::{Align, CallbackTrigger, Color, FrameType},
    frame::Frame,
    group::{Group, Pack, PackType, Scroll, ScrollType},
    input::{FloatInput, Input},
    prelude::*,
    window::Window,
};
use rdev::{EventType, Key};
use serde::{Deserialize, Serialize};
use spin_sleep;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::sync::{
    Arc, Mutex, MutexGuard, Once, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

struct ActiveTrigger {
    key: Option<Key>,
    input: String,
    click_mode: usize,
    click_enabled: Arc<AtomicBool>,
    trigger_held: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

struct HookState {
    binding_tx: Option<mpsc::Sender<String>>,
    trigger: Option<ActiveTrigger>,
}

static HOOK: Mutex<HookState> = Mutex::new(HookState {
    binding_tx: None,
    trigger: None,
});

struct GeneratedState {
    click_mode: usize,
    cps: f32,
    cdc: f32,
    save_name: String,
    input: String,
    output: String,
    is_running: bool,
    click_active: Option<Arc<AtomicBool>>,
    binding_input: bool,
    binding_output: bool,
    binding_input_rx: Option<Receiver<String>>,
    binding_output_rx: Option<Receiver<String>>,
    strafe_assist_enabled: bool,
    strafe_left_key: String,
    strafe_right_key: String,
    strafe_front_key: String,
    strafe_back_key: String,
    precision_switch_enabled: bool,
    precision_press_key: String,
    precision_return_key: String,
    precision_delay_ms: f32,
    precision_wait_ms: f32,
    precision_mode: usize, // 0 = Hold, 1 = Toggle, 2 = Tap
    profiles_dirty: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
struct ProfileData {
    cps: f32,
    cdc: f32,
    input: String,
    output: String,
    click_mode: usize,
    strafe_assist_enabled: bool,
    strafe_front_key: String,
    strafe_back_key: String,
    strafe_left_key: String,
    strafe_right_key: String,
    precision_switch_enabled: bool,
    precision_press_key: String,
    precision_return_key: String,
    precision_delay_ms: f32,
    precision_wait_ms: f32,
    precision_mode: usize,
}

impl Default for ProfileData {
    fn default() -> Self {
        Self {
            cps: 12.000,
            cdc: 42.000,
            input: "F6".to_owned(),
            output: "LEFT_MOUSE".to_owned(),
            click_mode: 0,
            strafe_assist_enabled: false,
            strafe_front_key: "W".to_owned(),
            strafe_back_key: "S".to_owned(),
            strafe_left_key: "A".to_owned(),
            strafe_right_key: "D".to_owned(),
            precision_switch_enabled: false,
            precision_press_key: "4".to_owned(),
            precision_return_key: "1".to_owned(),
            precision_delay_ms: 150.0,
            precision_wait_ms: 150.0,
            precision_mode: 2,
        }
    }
}

#[derive(Clone, Copy)]
struct ClickTiming {
    hold_us: u64,
    release_us: u64,
}

#[derive(Clone)]
struct ClickConfig {
    cps: f32,
    cdc: f32,
    input: String,
    output: String,
    click_mode: usize,
}

impl Default for GeneratedState {
    fn default() -> Self {
        Self {
            click_mode: 0,
            cps: 12.000,
            cdc: 42.000,
            save_name: "Profile1".to_owned(),
            input: "F6".to_owned(),
            output: "LEFT_MOUSE".to_owned(),
            is_running: false,
            click_active: None,
            binding_input: false,
            binding_output: false,
            binding_input_rx: None,
            binding_output_rx: None,
            strafe_assist_enabled: false,
            strafe_left_key: "A".to_owned(),
            strafe_right_key: "D".to_owned(),
            strafe_front_key: "W".to_owned(),
            strafe_back_key: "S".to_owned(),
            precision_switch_enabled: false,
            precision_press_key: "4".to_owned(),
            precision_return_key: "1".to_owned(),
            precision_delay_ms: 150.0,
            precision_wait_ms: 150.0,
            precision_mode: 2, //tap is default... idk if this is what they want tho
            profiles_dirty: false,
        }
    }
}

#[derive(Clone)]
struct UiHandles {
    cps_input: FloatInput,
    cdc_input: FloatInput,
    hold_radio: RadioRoundButton,
    toggle_radio: RadioRoundButton,
    precision_hold_radio: RadioRoundButton,
    precision_toggle_radio: RadioRoundButton,
    precision_tap_radio: RadioRoundButton,
    output_btn: Button,
    input_btn: Button,
    save_name_input: Input,
    run_btn: Button,
    held_lbl: Frame,
    released_lbl: Frame,
    loop_lbl: Frame,
    strafe_check: CheckButton,
    strafe_front_input: Input,
    strafe_back_input: Input,
    strafe_left_input: Input,
    strafe_right_input: Input,
    precision_check: CheckButton,
    precision_press_input: Input,
    precision_return_input: Input,
    precision_delay_input: FloatInput,
    precision_wait_input: FloatInput,
}

impl UiHandles {
    fn update_timing_labels(&mut self, cps: f32, cdc: f32) {
        let timing = click_timing_from_cps_cdc(cps, cdc, 0);
        let hold_ms = timing.hold_us as f64 / 1000.0;
        let release_ms = timing.release_us as f64 / 1000.0;
        let total_ms = (timing.hold_us + timing.release_us) as f64 / 1000.0;

        self.held_lbl.set_label(&format!("Held: {:.3} ms", hold_ms));
        self.released_lbl
            .set_label(&format!("Released: {:.3} ms", release_ms));
        self.loop_lbl
            .set_label(&format!("Loop Time: {:.3} ms", total_ms));
    }

    fn sync_from_state(&mut self, state: &GeneratedState) {
        self.cps_input.set_value(&format!("{:.3}", state.cps));
        self.cdc_input.set_value(&format!("{:.3}", state.cdc));
        self.hold_radio.set_value(state.click_mode == 0);
        self.toggle_radio.set_value(state.click_mode == 1);
        self.output_btn.set_label(if state.binding_output {
            "Click/Press any button"
        } else {
            &state.output
        });
        self.input_btn.set_label(if state.binding_input {
            "Click/Press any button"
        } else {
            &state.input
        });
        self.save_name_input.set_value(&state.save_name);
        self.run_btn
            .set_label(if state.is_running { "Stop" } else { "Run" });
        self.strafe_check.set_checked(state.strafe_assist_enabled);
        self.strafe_front_input.set_value(&state.strafe_front_key);
        self.strafe_back_input.set_value(&state.strafe_back_key);
        self.strafe_left_input.set_value(&state.strafe_left_key);
        self.strafe_right_input.set_value(&state.strafe_right_key);
        self.precision_check
            .set_checked(state.precision_switch_enabled);
        self.precision_press_input
            .set_value(&state.precision_press_key);
        self.precision_return_input
            .set_value(&state.precision_return_key);
        self.precision_delay_input
            .set_value(&format!("{}", state.precision_delay_ms));
        self.precision_wait_input
            .set_value(&format!("{}", state.precision_wait_ms));
        self.update_timing_labels(state.cps, state.cdc);
        self.precision_hold_radio
            .set_value(state.precision_mode == 0);
        self.precision_toggle_radio
            .set_value(state.precision_mode == 1);
        self.precision_tap_radio
            .set_value(state.precision_mode == 2);
    }
}

fn style_button(btn: &mut Button) {
    btn.set_frame(FrameType::FlatBox);
    btn.set_down_frame(FrameType::FlatBox);
    btn.set_color(Color::from_rgb(68, 68, 68));
    btn.set_selection_color(Color::from_rgb(88, 88, 88));
    btn.set_label_color(Color::from_rgb(225, 225, 225));
    btn.set_label_size(12);
}

fn style_text_input(inp: &mut impl InputExt) {
    inp.set_frame(FrameType::FlatBox);
    inp.set_color(Color::from_rgb(12, 12, 12));
    inp.set_text_color(Color::from_rgb(220, 220, 220));
    inp.set_text_size(12);
    inp.set_cursor_color(Color::from_rgb(144, 209, 255));
}

fn style_number_input(inp: &mut FloatInput) {
    inp.set_frame(FrameType::FlatBox);
    inp.set_color(Color::from_rgb(68, 68, 68));
    inp.set_text_color(Color::from_rgb(225, 225, 225));
    inp.set_text_size(12);
    inp.set_cursor_color(Color::from_rgb(144, 209, 255));
}

fn style_checkbox(cb: &mut CheckButton) {
    cb.draw(|b| {
        // Erase FLTK's default checkbox & label first
        fltk::draw::draw_rect_fill(b.x(), b.y(), b.w(), b.h(), Color::from_rgb(27, 27, 27));

        let bx = b.x() + 2;
        let by = b.y() + (b.h() - 14) / 2;

        // Visible flat gray square (no border)
        fltk::draw::draw_rect_fill(bx, by, 14, 14, Color::from_rgb(58, 58, 58));

        // Checkmark when checked
        if b.is_checked() {
            fltk::draw::set_draw_color(Color::from_rgb(225, 225, 225));
            fltk::draw::set_line_style(fltk::draw::LineStyle::Solid, 2);
            fltk::draw::draw_line(bx + 3, by + 7, bx + 6, by + 10);
            fltk::draw::draw_line(bx + 6, by + 10, bx + 11, by + 4);
            fltk::draw::set_line_style(fltk::draw::LineStyle::Solid, 0);
        }

        // Label
        fltk::draw::set_draw_color(Color::from_rgb(155, 155, 155));
        fltk::draw::set_font(Font::Helvetica, 12);
        fltk::draw::draw_text2(
            &b.label(),
            bx + 20,
            b.y(),
            b.w() - 22,
            b.h(),
            Align::Left | Align::Inside,
        );
    });
}

fn style_radio_left(rb: &mut RadioRoundButton) {
    rb.draw(|b| {
        // Erase FLTK's default radio button
        fltk::draw::draw_rect_fill(b.x(), b.y(), b.w(), b.h(), Color::from_rgb(27, 27, 27));

        let cx = b.x() + 2;
        let cy = b.y() + (b.h() - 14) / 2;

        // Flat gray circle on the left
        fltk::draw::set_draw_color(Color::from_rgb(58, 58, 58));
        fltk::draw::draw_pie(cx, cy, 14, 14, 0.0, 360.0);

        // Center dot when selected
        if b.is_toggled() {
            fltk::draw::set_draw_color(Color::from_rgb(210, 210, 210));
            fltk::draw::draw_pie(cx + 4, cy + 4, 6, 6, 0.0, 360.0);
        }

        // Label on the right
        fltk::draw::set_draw_color(Color::from_rgb(155, 155, 155));
        fltk::draw::set_font(Font::Helvetica, 12);
        fltk::draw::draw_text2(
            &b.label(),
            cx + 20,
            b.y(),
            b.w() - 22,
            b.h(),
            Align::Left | Align::Inside,
        );
    });
}

fn style_radio_right(rb: &mut RadioRoundButton) {
    rb.draw(|b| {
        // Erase FLTK's default radio button
        fltk::draw::draw_rect_fill(b.x(), b.y(), b.w(), b.h(), Color::from_rgb(27, 27, 27));

        let cx = b.x() + b.w() - 16;
        let cy = b.y() + (b.h() - 14) / 2;

        // Label on the left, right-aligned next to the circle
        fltk::draw::set_draw_color(Color::from_rgb(155, 155, 155));
        fltk::draw::set_font(Font::Helvetica, 12);
        fltk::draw::draw_text2(
            &b.label(),
            b.x(),
            b.y(),
            b.w() - 22,
            b.h(),
            Align::Right | Align::Inside,
        );

        // Flat gray circle on the right
        fltk::draw::set_draw_color(Color::from_rgb(58, 58, 58));
        fltk::draw::draw_pie(cx, cy, 14, 14, 0.0, 360.0);

        // Center dot when selected
        if b.is_toggled() {
            fltk::draw::set_draw_color(Color::from_rgb(210, 210, 210));
            fltk::draw::draw_pie(cx + 4, cy + 4, 6, 6, 0.0, 360.0);
        }
    });
}

fn make_section_box(x: i32, y: i32, w: i32, h: i32, title: &str) -> Group {
    let mut group = Group::new(x, y, w, h, None);
    group.set_frame(FrameType::NoBox);

    let mut bg = Frame::new(x, y, w, h, None);
    bg.draw(|f| {
        fltk::draw::draw_rect_fill(f.x(), f.y(), f.w(), f.h(), Color::from_rgb(27, 27, 27));
        fltk::draw::set_draw_color(Color::from_rgb(60, 60, 60));
        fltk::draw::draw_rect(f.x(), f.y(), f.w(), f.h());
    });

    let mut header = Frame::new(x + 8, y + 4, w - 16, 22, title);
    header.set_align(Align::Left | Align::Inside);
    header.set_label_font(Font::Helvetica);
    header.set_label_color(Color::from_rgb(220, 220, 220));
    header.set_label_size(12);

    let mut sep = Frame::new(x + 8, y + 26, w - 16, 1, None);
    sep.set_frame(FrameType::FlatBox);
    sep.set_color(Color::from_rgb(55, 55, 55));

    group
}

fn rebuild_profiles_list(
    pack: &mut Pack,
    scroll: &mut Scroll,
    state: &Rc<RefCell<GeneratedState>>,
    handles: &UiHandles,
) {
    pack.clear();
    pack.begin();

    let profiles = load_profile_files();
    if profiles.is_empty() {
        let mut empty = Frame::new(0, 0, 250, 28, "No profiles found");
        empty.set_align(Align::Left | Align::Inside);
        empty.set_label_color(Color::from_rgb(180, 180, 185));
    } else {
        for profile in profiles {
            let label = profile.strip_suffix(".json").unwrap_or(&profile).to_owned();
            let row = Group::new(0, 0, 276, 20, None);

            let name_w = (label.len() as i32 * 7 + 10).clamp(32, 200);
            let mut load_btn = Button::new(0, 0, name_w, 18, label.as_str());
            let mut del_btn = Button::new(230, 0, 44, 18, "Delete");
            style_button(&mut load_btn);
            style_button(&mut del_btn);

            {
                let state = Rc::clone(state);
                let mut handles = handles.clone();
                let label = label.clone();
                load_btn.set_callback(move |_| {
                    let mut s = state.borrow_mut();
                    if let Err(err) = load_profile(&mut s, &label) {
                        eprintln!("{err}");
                    } else {
                        handles.sync_from_state(&s);
                    }
                });
            }

            {
                let state = Rc::clone(state);
                let label = label.clone();
                del_btn.set_callback(move |_| {
                    if let Err(err) = delete_profile(&label) {
                        eprintln!("{err}");
                    } else {
                        state.borrow_mut().profiles_dirty = true;
                    }
                });
            }

            row.end();
        }
    }

    pack.end();
    scroll.redraw();
}

fn main() {
    #[cfg(target_os = "linux")]
    unsafe {
        unsafe extern "C" {
            fn XInitThreads() -> i32;
        }
        XInitThreads();
    }

    let app = app::App::default().with_scheme(app::Scheme::Base);
    app::background(27, 27, 27);
    app::background2(55, 55, 55); // makes checkboxes & radio circles medium-gray
    app::foreground(155, 155, 155); // muted egui label color
    app::set_visible_focus(false);
    app::set_font(Font::Helvetica);
    app::set_font_size(12);

    let mut wind = Window::default()
        .with_size(890, 520)
        .with_label("SharpClicks");
    wind.make_resizable(false);

    let state = Rc::new(RefCell::new(GeneratedState::default()));

    let clicker_group = make_section_box(8, 8, 280, 295, "Clicker");
    let mut output_btn = Button::new(25, 50, 250, 112, "LEFT_MOUSE");

    let mode_group = Group::new(14, 178, 66, 56, None);
    let mut hold_radio = RadioRoundButton::new(16, 180, 62, 22, "Hold");
    hold_radio.set_value(true);
    let mut toggle_radio = RadioRoundButton::new(16, 206, 62, 22, "Toggle");
    mode_group.end();

    let mut cps_label = Frame::new(76, 180, 140, 20, "CPS (Clicks Per Second)");
    cps_label.set_align(Align::Right | Align::Inside);
    let mut cps_input = FloatInput::new(220, 180, 62, 20, None);
    cps_input.set_value("12.000");
    cps_input.set_trigger(CallbackTrigger::Changed);

    let mut cdc_label = Frame::new(76, 206, 140, 20, "CDC (Click Duty Cycle)");
    cdc_label.set_align(Align::Right | Align::Inside);
    let mut cdc_input = FloatInput::new(220, 206, 62, 20, None);
    cdc_input.set_value("42.000");
    cdc_input.set_trigger(CallbackTrigger::Changed);

    let mut held_lbl = Frame::new(18, 236, 260, 18, "");
    let mut released_lbl = Frame::new(18, 254, 260, 18, "");
    let mut loop_lbl = Frame::new(18, 272, 260, 18, "");
    for lbl in [&mut held_lbl, &mut released_lbl, &mut loop_lbl] {
        lbl.set_align(Align::Left | Align::Inside);
        // FlatBox with panel bg prevents old text from ghosting when updated
        lbl.set_frame(FrameType::FlatBox);
        lbl.set_color(Color::from_rgb(27, 27, 27));
    }
    clicker_group.end();

    let input_group = make_section_box(8, 302, 280, 210, "Input");
    let mut input_btn = Button::new(25, 365, 250, 112, "F6");
    input_group.end();

    let profiles_group = make_section_box(287, 8, 300, 350, "Profiles");
    let mut profiles_scroll = Scroll::new(295, 36, 284, 314, None);
    profiles_scroll.set_type(ScrollType::Vertical);
    profiles_scroll.set_frame(FrameType::FlatBox);
    profiles_scroll.set_color(Color::from_rgb(27, 27, 27));
    let mut profiles_pack = Pack::new(297, 38, 276, 310, None);
    profiles_pack.set_type(PackType::Vertical);
    profiles_pack.set_spacing(4);
    profiles_pack.end();
    profiles_scroll.end();
    profiles_group.end();

    let save_run_group = make_section_box(287, 357, 300, 155, "Save and Run");
    let mut save_name_input = Input::new(302, 400, 270, 34, None);
    save_name_input.set_value("Profile1");
    save_name_input.set_trigger(CallbackTrigger::Changed);

    let mut save_btn = Button::new(302, 448, 128, 34, "Save");
    let mut run_btn = Button::new(444, 448, 128, 34, "Run");
    save_run_group.end();

    let strafe_group = make_section_box(586, 8, 296, 250, "Strafing Assist");
    let mut strafe_check = CheckButton::new(596, 36, 120, 22, "Enable");

    let mut front_lbl = Frame::new(596, 66, 65, 20, "Front Key");
    front_lbl.set_align(Align::Left | Align::Inside);
    let mut strafe_front_input = Input::new(664, 66, 75, 20, None);
    strafe_front_input.set_value("W");
    strafe_front_input.set_trigger(CallbackTrigger::Changed);

    let mut back_lbl = Frame::new(596, 90, 65, 20, "Back Key");
    back_lbl.set_align(Align::Left | Align::Inside);
    let mut strafe_back_input = Input::new(664, 90, 75, 20, None);
    strafe_back_input.set_value("S");
    strafe_back_input.set_trigger(CallbackTrigger::Changed);

    let mut left_lbl = Frame::new(596, 114, 65, 20, "Left Key");
    left_lbl.set_align(Align::Left | Align::Inside);
    let mut strafe_left_input = Input::new(664, 114, 75, 20, None);
    strafe_left_input.set_value("A");
    strafe_left_input.set_trigger(CallbackTrigger::Changed);

    let mut right_lbl = Frame::new(596, 138, 65, 20, "Right Key");
    right_lbl.set_align(Align::Left | Align::Inside);
    let mut strafe_right_input = Input::new(664, 138, 75, 20, None);
    strafe_right_input.set_value("D");
    strafe_right_input.set_trigger(CallbackTrigger::Changed);
    strafe_group.end();

    let precision_group = make_section_box(586, 257, 296, 255, "Precision Switch");
    let mut precision_check = CheckButton::new(596, 285, 120, 22, "Enable");

    let mut press_lbl = Frame::new(596, 315, 65, 20, "Press Key");
    press_lbl.set_align(Align::Left | Align::Inside);
    let mut precision_press_input = Input::new(664, 315, 85, 20, None);
    precision_press_input.set_value("4");
    precision_press_input.set_trigger(CallbackTrigger::Changed);

    let mut return_lbl = Frame::new(596, 339, 100, 20, "Switch Back Key");
    return_lbl.set_align(Align::Left | Align::Inside);
    let mut precision_return_input = Input::new(700, 339, 85, 20, None);
    precision_return_input.set_value("1");
    precision_return_input.set_trigger(CallbackTrigger::Changed);

    let mut switch_delay_lbl = Frame::new(596, 363, 100, 20, "Switch Delay (ms)");
    switch_delay_lbl.set_align(Align::Left | Align::Inside);
    let mut precision_delay_input = FloatInput::new(700, 363, 48, 20, None);
    precision_delay_input.set_value("150");
    precision_delay_input.set_trigger(CallbackTrigger::Changed);

    let mut wait_lbl = Frame::new(596, 387, 100, 20, "Wait (ms)");
    wait_lbl.set_align(Align::Left | Align::Inside);
    let mut precision_wait_input = FloatInput::new(664, 387, 48, 20, None);
    precision_wait_input.set_value("150");
    precision_wait_input.set_trigger(CallbackTrigger::Changed);

    let precision_mode_group = Group::new(800, 283, 74, 72, None);
    let mut precision_hold_radio = RadioRoundButton::new(802, 285, 70, 20, "Hold");
    let mut precision_toggle_radio = RadioRoundButton::new(802, 307, 70, 20, "Toggle");
    let mut precision_tap_radio = RadioRoundButton::new(802, 329, 70, 20, "Tap");
    precision_tap_radio.set_value(true);
    precision_mode_group.end();

    precision_group.end();

    for btn in [&mut output_btn, &mut input_btn, &mut save_btn, &mut run_btn] {
        style_button(btn);
    }

    for inp in [
        &mut cps_input,
        &mut cdc_input,
        &mut precision_delay_input,
        &mut precision_wait_input,
    ] {
        style_number_input(inp);
    }

    for inp in [
        &mut save_name_input,
        &mut strafe_front_input,
        &mut strafe_back_input,
        &mut strafe_left_input,
        &mut strafe_right_input,
        &mut precision_press_input,
        &mut precision_return_input,
    ] {
        style_text_input(inp);
    }

    for cb in [&mut strafe_check, &mut precision_check] {
        style_checkbox(cb);
    }

    for rb in [&mut hold_radio, &mut toggle_radio] {
        style_radio_left(rb);
    }

    for rb in [
        &mut precision_hold_radio,
        &mut precision_toggle_radio,
        &mut precision_tap_radio,
    ] {
        style_radio_right(rb);
    }

    wind.end();

    let mut handles = UiHandles {
        cps_input: cps_input.clone(),
        cdc_input: cdc_input.clone(),
        hold_radio: hold_radio.clone(),
        toggle_radio: toggle_radio.clone(),
        output_btn: output_btn.clone(),
        input_btn: input_btn.clone(),
        save_name_input: save_name_input.clone(),
        run_btn: run_btn.clone(),
        held_lbl: held_lbl.clone(),
        released_lbl: released_lbl.clone(),
        loop_lbl: loop_lbl.clone(),
        strafe_check: strafe_check.clone(),
        strafe_front_input: strafe_front_input.clone(),
        strafe_back_input: strafe_back_input.clone(),
        strafe_left_input: strafe_left_input.clone(),
        strafe_right_input: strafe_right_input.clone(),
        precision_check: precision_check.clone(),
        precision_press_input: precision_press_input.clone(),
        precision_return_input: precision_return_input.clone(),
        precision_delay_input: precision_delay_input.clone(),
        precision_wait_input: precision_wait_input.clone(),
        precision_hold_radio: precision_hold_radio.clone(),
        precision_toggle_radio: precision_toggle_radio.clone(),
        precision_tap_radio: precision_tap_radio.clone(),
    };
    {
        let s = state.borrow();
        handles.update_timing_labels(s.cps, s.cdc);
    }

    //callbacks

    {
        let state = Rc::clone(&state);
        let mut handles = handles.clone();
        cps_input.set_callback(move |inp| {
            if let Ok(v) = inp.value().parse::<f32>() {
                let mut s = state.borrow_mut();
                s.cps = v.clamp(0.0, 1000.0);
                handles.update_timing_labels(s.cps, s.cdc);
            }
        });
    }

    {
        let state = Rc::clone(&state);
        let mut handles = handles.clone();
        cdc_input.set_callback(move |inp| {
            if let Ok(v) = inp.value().parse::<f32>() {
                let mut s = state.borrow_mut();
                s.cdc = v.clamp(0.0, 100.0);
                handles.update_timing_labels(s.cps, s.cdc);
            }
        });
    }

    {
        let state = Rc::clone(&state);
        let mut handles = handles.clone();
        hold_radio.set_callback(move |_| {
            let mut s = state.borrow_mut();
            s.click_mode = 0;
            if s.precision_mode != 2 {
                s.precision_mode = 0;
                handles.precision_hold_radio.set_value(true);
                handles.precision_toggle_radio.set_value(false);
                handles.precision_tap_radio.set_value(false);
                sync_precision_switch(&s);
            }
        });
    }

    {
        let state = Rc::clone(&state);
        let mut handles = handles.clone();
        toggle_radio.set_callback(move |_| {
            let mut s = state.borrow_mut();
            s.click_mode = 1;
            if s.precision_mode != 2 {
                s.precision_mode = 1;
                handles.precision_hold_radio.set_value(false);
                handles.precision_toggle_radio.set_value(true);
                handles.precision_tap_radio.set_value(false);
                sync_precision_switch(&s);
            }
        });
    }

    {
        let state = Rc::clone(&state);
        let mut run_btn = run_btn.clone();
        input_btn.set_callback(move |btn| {
            let mut s = state.borrow_mut();
            if !s.binding_input {
                if s.is_running {
                    if let Some(active) = &s.click_active {
                        active.store(false, Ordering::SeqCst);
                    }
                    s.is_running = false;
                    s.click_active = None;
                    run_btn.set_label("Run");
                }
                let (tx, rx) = mpsc::channel();
                s.binding_input = true;
                s.binding_input_rx = Some(rx);
                btn.set_label("Click/Press any button");
                start_key_binding_listener(tx);
            }
        });
    }

    {
        let state = Rc::clone(&state);
        let mut run_btn = run_btn.clone();
        output_btn.set_callback(move |btn| {
            let mut s = state.borrow_mut();
            if !s.binding_output {
                if s.is_running {
                    if let Some(active) = &s.click_active {
                        active.store(false, Ordering::SeqCst);
                    }
                    s.is_running = false;
                    s.click_active = None;
                    run_btn.set_label("Run");
                }
                let (tx, rx) = mpsc::channel();
                s.binding_output = true;
                s.binding_output_rx = Some(rx);
                btn.set_label("Click/Press any button");
                start_key_binding_listener(tx);
            }
        });
    }

    {
        let state = Rc::clone(&state);
        save_name_input.set_callback(move |inp| {
            state.borrow_mut().save_name = inp.value();
        });
    }

    {
        let state = Rc::clone(&state);
        save_btn.set_callback(move |_| {
            let mut s = state.borrow_mut();
            if let Err(err) = save_profile(&s) {
                eprintln!("{err}");
            } else {
                s.profiles_dirty = true;
            }
        });
    }

    {
        let state = Rc::clone(&state);
        let mut handles = handles.clone();
        run_btn.set_callback(move |_| {
            let mut s = state.borrow_mut();
            if s.is_running {
                if let Some(active) = &s.click_active {
                    active.store(false, Ordering::SeqCst);
                }
                s.is_running = false;
                s.click_active = None;
            } else {
                let config = ClickConfig {
                    cps: s.cps,
                    cdc: s.cdc,
                    input: s.input.clone(),
                    output: s.output.clone(),
                    click_mode: s.click_mode,
                };
                s.binding_input = false;
                s.binding_input_rx = None;
                s.binding_output = false;
                s.binding_output_rx = None;
                cancel_binding();
                if let Some(active) = start_click_thread(config) {
                    s.is_running = true;
                    s.click_active = Some(active);
                }
            }
            handles.sync_from_state(&s);
        });
    }

    // Strafing Assist callbacks
    {
        let state = Rc::clone(&state);
        strafe_check.set_callback(move |cb| {
            let mut s = state.borrow_mut();
            s.strafe_assist_enabled = cb.is_checked();
            sync_strafe_assist(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        strafe_front_input.set_callback(move |inp| {
            let mut s = state.borrow_mut();
            s.strafe_front_key = inp.value();
            sync_strafe_assist(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        strafe_back_input.set_callback(move |inp| {
            let mut s = state.borrow_mut();
            s.strafe_back_key = inp.value();
            sync_strafe_assist(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        strafe_left_input.set_callback(move |inp| {
            let mut s = state.borrow_mut();
            s.strafe_left_key = inp.value();
            sync_strafe_assist(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        strafe_right_input.set_callback(move |inp| {
            let mut s = state.borrow_mut();
            s.strafe_right_key = inp.value();
            sync_strafe_assist(&s);
        });
    }

    // Precision Switch callbacks
    {
        let state = Rc::clone(&state);
        precision_check.set_callback(move |cb| {
            let mut s = state.borrow_mut();
            s.precision_switch_enabled = cb.is_checked();
            sync_precision_switch(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        precision_press_input.set_callback(move |inp| {
            let mut s = state.borrow_mut();
            s.precision_press_key = inp.value();
            sync_precision_switch(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        precision_return_input.set_callback(move |inp| {
            let mut s = state.borrow_mut();
            s.precision_return_key = inp.value();
            sync_precision_switch(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        precision_delay_input.set_callback(move |inp| {
            let mut s = state.borrow_mut();
            if let Ok(v) = inp.value().parse::<f32>() {
                s.precision_delay_ms = v.clamp(10.0, 5000.0);
                sync_precision_switch(&s);
            }
        });
    }
    {
        let state = Rc::clone(&state);
        precision_wait_input.set_callback(move |inp| {
            let mut s = state.borrow_mut();
            if let Ok(v) = inp.value().parse::<f32>() {
                s.precision_wait_ms = v.clamp(10.0, 5000.0);
                sync_precision_switch(&s);
            }
        });
    }
    {
        let state = Rc::clone(&state);
        let mut handles = handles.clone();
        precision_hold_radio.set_callback(move |_| {
            let mut s = state.borrow_mut();
            s.precision_mode = 0;
            s.click_mode = 0;
            handles.hold_radio.set_value(true);
            handles.toggle_radio.set_value(false);
            sync_precision_switch(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        let mut handles = handles.clone();
        precision_toggle_radio.set_callback(move |_| {
            let mut s = state.borrow_mut();
            s.precision_mode = 1;
            s.click_mode = 1;
            handles.hold_radio.set_value(false);
            handles.toggle_radio.set_value(true);
            sync_precision_switch(&s);
        });
    }
    {
        let state = Rc::clone(&state);
        precision_tap_radio.set_callback(move |_| {
            let mut s = state.borrow_mut();
            s.precision_mode = 2;
            sync_precision_switch(&s);
        });
    }

    // Initial profile list population
    rebuild_profiles_list(&mut profiles_pack, &mut profiles_scroll, &state, &handles);

    // Background watcher + lightweight 50ms UI poll for key-binding channels and deferred profile refreshes
    ensure_precision_watcher_started();
    {
        let state = Rc::clone(&state);
        let mut handles = handles.clone();
        let mut profiles_pack = profiles_pack.clone();
        let mut profiles_scroll = profiles_scroll.clone();

        app::add_timeout3(0.05, move |handle| {
            let mut needs_profile_rebuild = false;
            {
                let mut s = state.borrow_mut();

                if let Some(rx) = &s.binding_input_rx {
                    if let Ok(key_name) = rx.try_recv() {
                        s.input = key_name;
                        sync_precision_switch(&s);
                        s.binding_input = false;
                        s.binding_input_rx = None;
                        handles.sync_from_state(&s);
                    }
                }

                if let Some(rx) = &s.binding_output_rx {
                    if let Ok(button_name) = rx.try_recv() {
                        s.output = button_name;
                        s.binding_output = false;
                        s.binding_output_rx = None;
                        handles.sync_from_state(&s);
                    }
                }

                if s.profiles_dirty {
                    s.profiles_dirty = false;
                    needs_profile_rebuild = true;
                }
            }

            if needs_profile_rebuild {
                rebuild_profiles_list(&mut profiles_pack, &mut profiles_scroll, &state, &handles);
            }

            app::repeat_timeout3(0.05, handle);
        });
    }

    wind.show();
    app.run().unwrap();
}

// =============================================================================
// Backend Logic (Unchanged)
// =============================================================================

fn start_key_binding_listener(tx: std::sync::mpsc::Sender<String>) {
    ensure_hook_started();
    hook_lock().binding_tx = Some(tx);
}

fn key_to_string(key: Key) -> Option<String> {
    match key {
        Key::F1 => Some("F1".to_string()),
        Key::F2 => Some("F2".to_string()),
        Key::F3 => Some("F3".to_string()),
        Key::F4 => Some("F4".to_string()),
        Key::F5 => Some("F5".to_string()),
        Key::F6 => Some("F6".to_string()),
        Key::F7 => Some("F7".to_string()),
        Key::F8 => Some("F8".to_string()),
        Key::F9 => Some("F9".to_string()),
        Key::F10 => Some("F10".to_string()),
        Key::F11 => Some("F11".to_string()),
        Key::F12 => Some("F12".to_string()),
        Key::Num0 => Some("0".to_string()),
        Key::Num1 => Some("1".to_string()),
        Key::Num2 => Some("2".to_string()),
        Key::Num3 => Some("3".to_string()),
        Key::Num4 => Some("4".to_string()),
        Key::Num5 => Some("5".to_string()),
        Key::Num6 => Some("6".to_string()),
        Key::Num7 => Some("7".to_string()),
        Key::Num8 => Some("8".to_string()),
        Key::Num9 => Some("9".to_string()),
        Key::KeyA => Some("A".to_string()),
        Key::KeyB => Some("B".to_string()),
        Key::KeyC => Some("C".to_string()),
        Key::KeyD => Some("D".to_string()),
        Key::KeyE => Some("E".to_string()),
        Key::KeyF => Some("F".to_string()),
        Key::KeyG => Some("G".to_string()),
        Key::KeyH => Some("H".to_string()),
        Key::KeyI => Some("I".to_string()),
        Key::KeyJ => Some("J".to_string()),
        Key::KeyK => Some("K".to_string()),
        Key::KeyL => Some("L".to_string()),
        Key::KeyM => Some("M".to_string()),
        Key::KeyN => Some("N".to_string()),
        Key::KeyO => Some("O".to_string()),
        Key::KeyP => Some("P".to_string()),
        Key::KeyQ => Some("Q".to_string()),
        Key::KeyR => Some("R".to_string()),
        Key::KeyS => Some("S".to_string()),
        Key::KeyT => Some("T".to_string()),
        Key::KeyU => Some("U".to_string()),
        Key::KeyV => Some("V".to_string()),
        Key::KeyW => Some("W".to_string()),
        Key::KeyX => Some("X".to_string()),
        Key::KeyY => Some("Y".to_string()),
        Key::KeyZ => Some("Z".to_string()),
        Key::Space => Some("SPACE".to_string()),
        Key::Tab => Some("TAB".to_string()),
        Key::Escape => Some("ESCAPE".to_string()),
        Key::Return => Some("RETURN".to_string()),
        Key::Backspace => Some("BACKSPACE".to_string()),
        Key::Delete => Some("DELETE".to_string()),
        Key::Insert => Some("INSERT".to_string()),
        Key::Home => Some("HOME".to_string()),
        Key::End => Some("END".to_string()),
        Key::PageUp => Some("PAGEUP".to_string()),
        Key::PageDown => Some("PAGEDOWN".to_string()),
        Key::UpArrow => Some("UP".to_string()),
        Key::DownArrow => Some("DOWN".to_string()),
        Key::LeftArrow => Some("LEFT".to_string()),
        Key::RightArrow => Some("RIGHT".to_string()),
        Key::ShiftLeft => Some("SHIFT".to_string()),
        Key::ShiftRight => Some("SHIFTRIGHT".to_string()),
        Key::ControlLeft => Some("CTRL".to_string()),
        Key::ControlRight => Some("CTRLRIGHT".to_string()),
        Key::Alt => Some("ALT".to_string()),
        Key::AltGr => Some("ALTGR".to_string()),
        Key::MetaLeft => Some("META".to_string()),
        Key::MetaRight => Some("METARIGHT".to_string()),
        _ => None,
    }
}

fn button_to_string(button: rdev::Button) -> Option<String> {
    match button {
        rdev::Button::Left => Some("LEFT_MOUSE".to_string()),
        rdev::Button::Right => Some("RIGHT_MOUSE".to_string()),
        rdev::Button::Middle => Some("MIDDLE_MOUSE".to_string()),
        rdev::Button::Unknown(1) => Some("Unknown1".to_string()),
        rdev::Button::Unknown(2) => Some("Unknown2".to_string()),
        rdev::Button::Unknown(3) => Some("Unknown3".to_string()),
        rdev::Button::Unknown(4) => Some("Unknown4".to_string()),
        rdev::Button::Unknown(5) => Some("Unknown5".to_string()),
        rdev::Button::Unknown(6) => Some("Unknown6".to_string()),
        rdev::Button::Unknown(7) => Some("Unknown7".to_string()),
        rdev::Button::Unknown(8) => Some("Unknown8".to_string()),
        rdev::Button::Unknown(9) => Some("Unknown9".to_string()),
        _ => None,
    }
}

fn profiles_dir() -> &'static std::path::Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        ProjectDirs::from("", "", "SharpClicks")
            .map(|d| d.data_dir().join("profiles"))
            .unwrap_or_else(|| PathBuf::from("profiles"))
    })
}

fn load_profile_files() -> Vec<String> {
    let dir = profiles_dir();
    let _ = std::fs::create_dir_all(&dir);

    let mut profiles = match std::fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
                    Some(path.file_name()?.to_string_lossy().to_string())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>(),
        Err(_) => Vec::new(),
    };

    profiles.sort();
    profiles
}

fn validate_profile_name(name: &str) -> Result<&str, String> {
    let name = name.trim();

    if name.is_empty() {
        return Err("Profile name cannot be empty".to_string());
    }
    if name == "." || name == ".." || name.ends_with('.') {
        return Err("Profile name is not valid".to_string());
    }
    if name.chars().any(|c| {
        c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    }) {
        return Err("Profile name contains characters that aren't allowed".to_string());
    }

    Ok(name)
}

fn load_profile(state: &mut GeneratedState, profile_name: &str) -> Result<(), String> {
    let clean_name = validate_profile_name(profile_name)?;

    let file_path = profiles_dir().join(format!("{clean_name}.json"));
    let json = std::fs::read_to_string(&file_path)
        .map_err(|err| format!("Failed to read profile '{}': {err}", file_path.display()))?;

    let profile_data: ProfileData = serde_json::from_str(&json)
        .map_err(|err| format!("Failed to parse profile '{}': {err}", file_path.display()))?;

    state.cps = profile_data.cps;
    state.cdc = profile_data.cdc;
    state.input = profile_data.input;
    state.output = profile_data.output;
    state.click_mode = profile_data.click_mode;
    state.strafe_assist_enabled = profile_data.strafe_assist_enabled;
    state.strafe_front_key = profile_data.strafe_front_key;
    state.strafe_back_key = profile_data.strafe_back_key;
    state.strafe_left_key = profile_data.strafe_left_key;
    state.strafe_right_key = profile_data.strafe_right_key;
    state.precision_switch_enabled = profile_data.precision_switch_enabled;
    state.precision_press_key = profile_data.precision_press_key;
    state.precision_return_key = profile_data.precision_return_key;
    state.precision_delay_ms = profile_data.precision_delay_ms.clamp(10.0, 5000.0);
    state.precision_wait_ms = profile_data.precision_wait_ms.clamp(10.0, 5000.0);
    state.precision_mode = profile_data.precision_mode;
    if state.precision_mode != 2 {
        state.precision_mode = state.click_mode;
    }
    sync_strafe_assist(state);
    sync_precision_switch(state);
    state.save_name = clean_name.to_string();

    Ok(())
}

fn save_profile(state: &GeneratedState) -> Result<(), String> {
    let profile_name = validate_profile_name(&state.save_name)?;

    let profile_dir = profiles_dir();
    std::fs::create_dir_all(profile_dir)
        .map_err(|err| format!("Failed to create profiles directory: {err}"))?;

    let profile_data = ProfileData {
        cps: state.cps,
        cdc: state.cdc,
        input: state.input.clone(),
        output: state.output.clone(),
        click_mode: state.click_mode,
        strafe_assist_enabled: state.strafe_assist_enabled,
        strafe_front_key: state.strafe_front_key.clone(),
        strafe_back_key: state.strafe_back_key.clone(),
        strafe_left_key: state.strafe_left_key.clone(),
        strafe_right_key: state.strafe_right_key.clone(),
        precision_switch_enabled: state.precision_switch_enabled,
        precision_press_key: state.precision_press_key.clone(),
        precision_return_key: state.precision_return_key.clone(),
        precision_delay_ms: state.precision_delay_ms,
        precision_wait_ms: state.precision_wait_ms,
        precision_mode: state.precision_mode,
    };

    let json = serde_json::to_string_pretty(&profile_data)
        .map_err(|err| format!("Failed to serialize profile: {err}"))?;

    let file_path = profile_dir.join(format!("{profile_name}.json"));
    let tmp_path = profile_dir.join(format!("{profile_name}.json.tmp"));

    std::fs::write(&tmp_path, json).map_err(|err| {
        format!(
            "Failed to write profile file '{}': {err}",
            tmp_path.display()
        )
    })?;
    std::fs::rename(&tmp_path, &file_path).map_err(|err| {
        format!(
            "Failed to save profile file '{}': {err}",
            file_path.display()
        )
    })?;

    Ok(())
}

fn delete_profile(profile_name: &str) -> Result<(), String> {
    let clean_name = validate_profile_name(profile_name)?;

    let file_path = profiles_dir().join(format!("{clean_name}.json"));

    if !file_path.exists() {
        return Err(format!("Profile '{}' does not exist", clean_name));
    }

    std::fs::remove_file(&file_path)
        .map_err(|err| format!("Failed to delete profile '{}': {err}", file_path.display()))?;

    Ok(())
}

fn click_timing_from_cps_cdc(cps: f32, cdc: f32, overhead_us: u64) -> ClickTiming {
    let cps = cps.max(0.001);
    let cdc = cdc.clamp(0.0, 100.0);

    let period_us = 1_000_000.0 / cps as f64;
    let hold_us = (period_us * (cdc as f64 / 100.0)) as u64;
    let release_us = period_us as u64 - hold_us;

    let hold_us = hold_us.saturating_sub(overhead_us).max(1000);
    let release_us = release_us.saturating_sub(overhead_us).max(1000);

    ClickTiming {
        hold_us,
        release_us,
    }
}

fn hook_lock() -> MutexGuard<'static, HookState> {
    HOOK.lock().unwrap_or_else(|p| p.into_inner())
}

fn ensure_hook_started() {
    static START: Once = Once::new();

    START.call_once(|| {
        let (tx, rx) = mpsc::channel();

        thread::spawn(move || {
            tx.send(()).ok();

            if let Err(err) = rdev::listen(|event| {
                if matches!(event.event_type, EventType::MouseMove { .. }) {
                    return;
                }
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handle_hook_event(event);
                }));
            }) {
                eprintln!("{err:?}");
            }
        });

        let _ = rx.recv();
    });
}

fn button_matches(input: &str, button: rdev::Button) -> bool {
    let input = input.trim().to_ascii_uppercase();
    match button {
        rdev::Button::Left => input == "LEFT_MOUSE",
        rdev::Button::Right => input == "RIGHT_MOUSE",
        rdev::Button::Middle => input == "MIDDLE_MOUSE",
        rdev::Button::Unknown(n @ 1..=9) => input == format!("UNKNOWN{n}"),
        _ => false,
    }
}

fn enigo_key_from_rdev(key: Key) -> Option<enigo::Key> {
    match key {
        Key::F1 => Some(enigo::Key::F1),
        Key::F2 => Some(enigo::Key::F2),
        Key::F3 => Some(enigo::Key::F3),
        Key::F4 => Some(enigo::Key::F4),
        Key::F5 => Some(enigo::Key::F5),
        Key::F6 => Some(enigo::Key::F6),
        Key::F7 => Some(enigo::Key::F7),
        Key::F8 => Some(enigo::Key::F8),
        Key::F9 => Some(enigo::Key::F9),
        Key::F10 => Some(enigo::Key::F10),
        Key::F11 => Some(enigo::Key::F11),
        Key::F12 => Some(enigo::Key::F12),
        Key::Num0 => Some(enigo::Key::Unicode('0')),
        Key::Num1 => Some(enigo::Key::Unicode('1')),
        Key::Num2 => Some(enigo::Key::Unicode('2')),
        Key::Num3 => Some(enigo::Key::Unicode('3')),
        Key::Num4 => Some(enigo::Key::Unicode('4')),
        Key::Num5 => Some(enigo::Key::Unicode('5')),
        Key::Num6 => Some(enigo::Key::Unicode('6')),
        Key::Num7 => Some(enigo::Key::Unicode('7')),
        Key::Num8 => Some(enigo::Key::Unicode('8')),
        Key::Num9 => Some(enigo::Key::Unicode('9')),
        Key::Kp0 => Some(enigo::Key::Numpad0),
        Key::Kp1 => Some(enigo::Key::Numpad1),
        Key::Kp2 => Some(enigo::Key::Numpad2),
        Key::Kp3 => Some(enigo::Key::Numpad3),
        Key::Kp4 => Some(enigo::Key::Numpad4),
        Key::Kp5 => Some(enigo::Key::Numpad5),
        Key::Kp6 => Some(enigo::Key::Numpad6),
        Key::Kp7 => Some(enigo::Key::Numpad7),
        Key::Kp8 => Some(enigo::Key::Numpad8),
        Key::Kp9 => Some(enigo::Key::Numpad9),
        Key::KeyA => Some(enigo::Key::Unicode('a')),
        Key::KeyB => Some(enigo::Key::Unicode('b')),
        Key::KeyC => Some(enigo::Key::Unicode('c')),
        Key::KeyD => Some(enigo::Key::Unicode('d')),
        Key::KeyE => Some(enigo::Key::Unicode('e')),
        Key::KeyF => Some(enigo::Key::Unicode('f')),
        Key::KeyG => Some(enigo::Key::Unicode('g')),
        Key::KeyH => Some(enigo::Key::Unicode('h')),
        Key::KeyI => Some(enigo::Key::Unicode('i')),
        Key::KeyJ => Some(enigo::Key::Unicode('j')),
        Key::KeyK => Some(enigo::Key::Unicode('k')),
        Key::KeyL => Some(enigo::Key::Unicode('l')),
        Key::KeyM => Some(enigo::Key::Unicode('m')),
        Key::KeyN => Some(enigo::Key::Unicode('n')),
        Key::KeyO => Some(enigo::Key::Unicode('o')),
        Key::KeyP => Some(enigo::Key::Unicode('p')),
        Key::KeyQ => Some(enigo::Key::Unicode('q')),
        Key::KeyR => Some(enigo::Key::Unicode('r')),
        Key::KeyS => Some(enigo::Key::Unicode('s')),
        Key::KeyT => Some(enigo::Key::Unicode('t')),
        Key::KeyU => Some(enigo::Key::Unicode('u')),
        Key::KeyV => Some(enigo::Key::Unicode('v')),
        Key::KeyW => Some(enigo::Key::Unicode('w')),
        Key::KeyX => Some(enigo::Key::Unicode('x')),
        Key::KeyY => Some(enigo::Key::Unicode('y')),
        Key::KeyZ => Some(enigo::Key::Unicode('z')),
        Key::Space => Some(enigo::Key::Space),
        Key::Tab => Some(enigo::Key::Tab),
        Key::Escape => Some(enigo::Key::Escape),
        Key::Return => Some(enigo::Key::Return),
        Key::Backspace => Some(enigo::Key::Backspace),
        Key::Delete => Some(enigo::Key::Delete),
        #[cfg(not(target_os = "macos"))]
        Key::Insert => Some(enigo::Key::Insert),
        Key::Home => Some(enigo::Key::Home),
        Key::End => Some(enigo::Key::End),
        Key::PageUp => Some(enigo::Key::PageUp),
        Key::PageDown => Some(enigo::Key::PageDown),
        Key::UpArrow => Some(enigo::Key::UpArrow),
        Key::DownArrow => Some(enigo::Key::DownArrow),
        Key::LeftArrow => Some(enigo::Key::LeftArrow),
        Key::RightArrow => Some(enigo::Key::RightArrow),
        Key::ShiftLeft => Some(enigo::Key::Shift),
        Key::ShiftRight => Some(enigo::Key::RShift),
        Key::ControlLeft => Some(enigo::Key::Control),
        Key::ControlRight => Some(enigo::Key::RControl),
        Key::Alt => Some(enigo::Key::Alt),
        Key::AltGr => Some(enigo::Key::Alt),
        Key::MetaLeft => Some(enigo::Key::Meta),
        Key::MetaRight => Some(enigo::Key::Meta),
        Key::CapsLock => Some(enigo::Key::CapsLock),
        Key::KpPlus => Some(enigo::Key::Add),
        Key::KpMinus => Some(enigo::Key::Subtract),
        Key::KpMultiply => Some(enigo::Key::Multiply),
        Key::KpDivide => Some(enigo::Key::Divide),
        #[cfg(not(target_os = "macos"))]
        Key::PrintScreen => Some(enigo::Key::Print),
        Key::BackQuote => Some(enigo::Key::Unicode('`')),
        Key::Minus => Some(enigo::Key::Unicode('-')),
        Key::Equal => Some(enigo::Key::Unicode('=')),
        Key::LeftBracket => Some(enigo::Key::Unicode('[')),
        Key::RightBracket => Some(enigo::Key::Unicode(']')),
        Key::SemiColon => Some(enigo::Key::Unicode(';')),
        Key::Quote => Some(enigo::Key::Unicode('\'')),
        Key::BackSlash => Some(enigo::Key::Unicode('\\')),
        Key::IntlBackslash => Some(enigo::Key::Unicode('\\')),
        Key::Comma => Some(enigo::Key::Unicode(',')),
        Key::Dot => Some(enigo::Key::Unicode('.')),
        Key::Slash => Some(enigo::Key::Unicode('/')),
        #[cfg(target_os = "macos")]
        Key::Insert | Key::PrintScreen => None,
        Key::NumLock | Key::ScrollLock | Key::Pause => None,
        _ => None,
    }
}

#[derive(Clone, Copy, Default)]
struct AxisSuppression {
    phys_held: bool,
    suppressed: bool,
}

struct StrafeAssistRuntime {
    enabled: bool,
    front: Option<Key>,
    back: Option<Key>,
    left: Option<Key>,
    right: Option<Key>,
    front_state: AxisSuppression,
    back_state: AxisSuppression,
    left_state: AxisSuppression,
    right_state: AxisSuppression,
}

static STRAFE_ASSIST: Mutex<StrafeAssistRuntime> = Mutex::new(StrafeAssistRuntime {
    enabled: false,
    front: Some(Key::KeyW),
    back: Some(Key::KeyS),
    left: Some(Key::KeyA),
    right: Some(Key::KeyD),
    front_state: AxisSuppression {
        phys_held: false,
        suppressed: false,
    },
    back_state: AxisSuppression {
        phys_held: false,
        suppressed: false,
    },
    left_state: AxisSuppression {
        phys_held: false,
        suppressed: false,
    },
    right_state: AxisSuppression {
        phys_held: false,
        suppressed: false,
    },
});

fn should_suppress_key_event(key: Key, is_down: bool) -> bool {
    let mut s = STRAFE_ASSIST.lock().unwrap_or_else(|p| p.into_inner());
    if !s.enabled {
        return false;
    }

    let front = s.front;
    let back = s.back;
    let left = s.left;
    let right = s.right;
    let s = &mut *s;

    if Some(key) == front {
        if is_down {
            let opp_held = s.back_state.phys_held;
            s.front_state.phys_held = true;
            s.front_state.suppressed = false;
            if opp_held {
                s.back_state.suppressed = true;
            }
            false
        } else {
            s.front_state.phys_held = false;
            s.front_state.suppressed = false;
            false
        }
    } else if Some(key) == back {
        if is_down {
            let opp_held = s.front_state.phys_held;
            s.back_state.phys_held = true;
            s.back_state.suppressed = false;
            if opp_held {
                s.front_state.suppressed = true;
            }
            false
        } else {
            s.back_state.phys_held = false;
            s.back_state.suppressed = false;
            false
        }
    } else if Some(key) == left {
        if is_down {
            let opp_held = s.right_state.phys_held;
            s.left_state.phys_held = true;
            s.left_state.suppressed = false;
            if opp_held {
                s.right_state.suppressed = true;
            }
            false
        } else {
            s.left_state.phys_held = false;
            s.left_state.suppressed = false;
            false
        }
    } else if Some(key) == right {
        if is_down {
            let opp_held = s.left_state.phys_held;
            s.right_state.phys_held = true;
            s.right_state.suppressed = false;
            if opp_held {
                s.left_state.suppressed = true;
            }
            false
        } else {
            s.right_state.phys_held = false;
            s.right_state.suppressed = false;
            false
        }
    } else {
        false
    }
}

#[cfg(target_os = "macos")]
fn ensure_macos_strafe_tap_started() {
    static TAP_ONCE: Once = Once::new();
    TAP_ONCE.call_once(|| {
        thread::spawn(|| unsafe {
            use std::ffi::c_void;

            type CFMachPortRef = *mut c_void;
            type CFRunLoopSourceRef = *mut c_void;
            type CFRunLoopRef = *mut c_void;
            type CFStringRef = *const c_void;
            type CGEventRef = *mut c_void;
            type CGEventTapProxy = *mut c_void;
            type CGEventMask = u64;
            type CGEventSourceRef = *mut c_void;

            const K_CG_HID_EVENT_TAP: u32 = 0;
            const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
            const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;
            const K_CG_EVENT_KEY_DOWN: u32 = 10;
            const K_CG_EVENT_KEY_UP: u32 = 11;
            const K_CG_KEYBOARD_EVENT_KEYCODE: i64 = 9;
            const K_CG_KEYBOARD_EVENT_AUTOREPEAT: i64 = 8;
            const K_CG_EVENT_SOURCE_USER_DATA: i64 = 42;
            const STRAFE_TAG: i64 = 0x5348_5250; // "SHRP"

            type CGEventTapCallBack = extern "C" fn(
                proxy: CGEventTapProxy,
                event_type: u32,
                event: CGEventRef,
                user_info: *mut c_void,
            ) -> CGEventRef;

            unsafe extern "C" {
                fn CGEventTapCreate(
                    tap: u32,
                    place: u32,
                    options: u32,
                    events_of_interest: CGEventMask,
                    callback: CGEventTapCallBack,
                    user_info: *mut c_void,
                ) -> CFMachPortRef;
                fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
                fn CGEventSourceCreate(state_id: i32) -> CGEventSourceRef;
                fn CGEventCreateKeyboardEvent(
                    source: CGEventSourceRef,
                    virtual_key: u16,
                    key_down: bool,
                ) -> CGEventRef;
                fn CGEventGetIntegerValueField(event: CGEventRef, field: i64) -> i64;
                fn CGEventSetIntegerValueField(event: CGEventRef, field: i64, value: i64);
                fn CGEventPost(tap: u32, event: CGEventRef);
                fn CFRelease(cf: *const c_void);
                fn CFMachPortCreateRunLoopSource(
                    allocator: *const c_void,
                    port: CFMachPortRef,
                    order: isize,
                ) -> CFRunLoopSourceRef;
                fn CFRunLoopGetCurrent() -> CFRunLoopRef;
                fn CFRunLoopAddSource(
                    rl: CFRunLoopRef,
                    source: CFRunLoopSourceRef,
                    mode: CFStringRef,
                );
                fn CFRunLoopRun();
                static kCFRunLoopCommonModes: CFStringRef;
            }

            unsafe fn post_synthetic_key_up(keycode: u16) {
                let source = CGEventSourceCreate(1); // kCGEventSourceStateHIDSystemState
                let ev = CGEventCreateKeyboardEvent(source, keycode, false);
                if !ev.is_null() {
                    CGEventSetIntegerValueField(ev, K_CG_EVENT_SOURCE_USER_DATA, STRAFE_TAG);
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev);
                }
                if !source.is_null() {
                    CFRelease(source);
                }
            }

            unsafe fn post_synthetic_key_down(keycode: u16) {
                let source = CGEventSourceCreate(1); // kCGEventSourceStateHIDSystemState
                let ev = CGEventCreateKeyboardEvent(source, keycode, true);
                if !ev.is_null() {
                    CGEventSetIntegerValueField(ev, K_CG_EVENT_SOURCE_USER_DATA, STRAFE_TAG);
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev);
                }
                if !source.is_null() {
                    CFRelease(source);
                }
            }

            fn key_from_macos_keycode(code: u16) -> Option<Key> {
                match code {
                    0 => Some(Key::KeyA),
                    11 => Some(Key::KeyB),
                    8 => Some(Key::KeyC),
                    2 => Some(Key::KeyD),
                    14 => Some(Key::KeyE),
                    3 => Some(Key::KeyF),
                    5 => Some(Key::KeyG),
                    4 => Some(Key::KeyH),
                    34 => Some(Key::KeyI),
                    38 => Some(Key::KeyJ),
                    40 => Some(Key::KeyK),
                    37 => Some(Key::KeyL),
                    46 => Some(Key::KeyM),
                    45 => Some(Key::KeyN),
                    31 => Some(Key::KeyO),
                    35 => Some(Key::KeyP),
                    12 => Some(Key::KeyQ),
                    15 => Some(Key::KeyR),
                    1 => Some(Key::KeyS),
                    17 => Some(Key::KeyT),
                    32 => Some(Key::KeyU),
                    9 => Some(Key::KeyV),
                    13 => Some(Key::KeyW),
                    7 => Some(Key::KeyX),
                    16 => Some(Key::KeyY),
                    6 => Some(Key::KeyZ),
                    29 => Some(Key::Num0),
                    18 => Some(Key::Num1),
                    19 => Some(Key::Num2),
                    20 => Some(Key::Num3),
                    21 => Some(Key::Num4),
                    23 => Some(Key::Num5),
                    22 => Some(Key::Num6),
                    26 => Some(Key::Num7),
                    28 => Some(Key::Num8),
                    25 => Some(Key::Num9),
                    _ => None,
                }
            }

            fn keycode_for_strafe_key(key: Key) -> Option<u16> {
                match key {
                    Key::KeyA => Some(0),
                    Key::KeyB => Some(11),
                    Key::KeyC => Some(8),
                    Key::KeyD => Some(2),
                    Key::KeyE => Some(14),
                    Key::KeyF => Some(3),
                    Key::KeyG => Some(5),
                    Key::KeyH => Some(4),
                    Key::KeyI => Some(34),
                    Key::KeyJ => Some(38),
                    Key::KeyK => Some(40),
                    Key::KeyL => Some(37),
                    Key::KeyM => Some(46),
                    Key::KeyN => Some(45),
                    Key::KeyO => Some(31),
                    Key::KeyP => Some(35),
                    Key::KeyQ => Some(12),
                    Key::KeyR => Some(15),
                    Key::KeyS => Some(1),
                    Key::KeyT => Some(17),
                    Key::KeyU => Some(32),
                    Key::KeyV => Some(9),
                    Key::KeyW => Some(13),
                    Key::KeyX => Some(7),
                    Key::KeyY => Some(16),
                    Key::KeyZ => Some(6),
                    Key::Num0 => Some(29),
                    Key::Num1 => Some(18),
                    Key::Num2 => Some(19),
                    Key::Num3 => Some(20),
                    Key::Num4 => Some(21),
                    Key::Num5 => Some(23),
                    Key::Num6 => Some(22),
                    Key::Num7 => Some(26),
                    Key::Num8 => Some(28),
                    Key::Num9 => Some(25),
                    _ => None,
                }
            }

            extern "C" fn tap_callback(
                _proxy: CGEventTapProxy,
                event_type: u32,
                event: CGEventRef,
                _user_info: *mut c_void,
            ) -> CGEventRef {
                if event.is_null() {
                    return event;
                }

                let tag =
                    unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA) };
                if tag == STRAFE_TAG {
                    return event;
                }

                let code = unsafe {
                    CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) as u16
                };
                let is_repeat = unsafe {
                    CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_AUTOREPEAT) != 0
                };

                let key = key_from_macos_keycode(code);

                if let Some(k) = key {
                    if event_type == K_CG_EVENT_KEY_DOWN {
                        if is_repeat {
                            let s = STRAFE_ASSIST.lock().unwrap_or_else(|p| p.into_inner());
                            let drop_repeat = s.enabled
                                && ((Some(k) == s.front
                                    && s.front_state.suppressed
                                    && s.back_state.phys_held)
                                    || (Some(k) == s.back
                                        && s.back_state.suppressed
                                        && s.front_state.phys_held)
                                    || (Some(k) == s.left
                                        && s.left_state.suppressed
                                        && s.right_state.phys_held)
                                    || (Some(k) == s.right
                                        && s.right_state.suppressed
                                        && s.left_state.phys_held));
                            if drop_repeat {
                                return std::ptr::null_mut();
                            }
                        } else {
                            if should_suppress_key_event(k, true) {
                                return std::ptr::null_mut();
                            }
                            {
                                let mut p =
                                    PRECISION_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
                                if p.enabled && p.mode == 2 && p.press_key == Some(k) {
                                    p.pending_return_at = Some(
                                        Instant::now()
                                            + Duration::from_millis(p.delay_ms.max(0.0) as u64),
                                    );
                                }
                            }
                            let opp_code = {
                                let s = STRAFE_ASSIST.lock().unwrap_or_else(|p| p.into_inner());
                                if !s.enabled {
                                    None
                                } else if Some(k) == s.front && s.back_state.suppressed {
                                    s.back.and_then(keycode_for_strafe_key)
                                } else if Some(k) == s.back && s.front_state.suppressed {
                                    s.front.and_then(keycode_for_strafe_key)
                                } else if Some(k) == s.left && s.right_state.suppressed {
                                    s.right.and_then(keycode_for_strafe_key)
                                } else if Some(k) == s.right && s.left_state.suppressed {
                                    s.left.and_then(keycode_for_strafe_key)
                                } else {
                                    None
                                }
                            };
                            if let Some(opp) = opp_code {
                                unsafe { post_synthetic_key_up(opp) };
                            }
                        }
                    } else if event_type == K_CG_EVENT_KEY_UP {
                        let reassert_code = {
                            let s = STRAFE_ASSIST.lock().unwrap_or_else(|p| p.into_inner());
                            if !s.enabled {
                                None
                            } else if Some(k) == s.front && s.back_state.phys_held {
                                s.back.and_then(keycode_for_strafe_key)
                            } else if Some(k) == s.back && s.front_state.phys_held {
                                s.front.and_then(keycode_for_strafe_key)
                            } else if Some(k) == s.left && s.right_state.phys_held {
                                s.right.and_then(keycode_for_strafe_key)
                            } else if Some(k) == s.right && s.left_state.phys_held {
                                s.left.and_then(keycode_for_strafe_key)
                            } else {
                                None
                            }
                        };
                        if should_suppress_key_event(k, false) {
                            return std::ptr::null_mut();
                        }
                        if let Some(code) = reassert_code {
                            unsafe { post_synthetic_key_down(code) };
                        }
                    }
                }

                event
            }

            let mask: CGEventMask = (1u64 << K_CG_EVENT_KEY_DOWN) | (1u64 << K_CG_EVENT_KEY_UP);
            let tap = CGEventTapCreate(
                K_CG_HID_EVENT_TAP,
                K_CG_HEAD_INSERT_EVENT_TAP,
                K_CG_EVENT_TAP_OPTION_DEFAULT,
                mask,
                tap_callback,
                std::ptr::null_mut(),
            );

            if tap.is_null() {
                eprintln!("Failed to create CGEventTap (check Input Monitoring / Accessibility)");
                return;
            }

            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
            let loop_ref = CFRunLoopGetCurrent();
            CFRunLoopAddSource(loop_ref, source, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            CFRunLoopRun();
        });
    });
}

#[cfg(target_os = "linux")]
fn rdev_to_evdev_key(key: Key) -> Option<evdev::KeyCode> {
    use evdev::KeyCode as K;
    match key {
        Key::KeyA => Some(K::KEY_A),
        Key::KeyB => Some(K::KEY_B),
        Key::KeyC => Some(K::KEY_C),
        Key::KeyD => Some(K::KEY_D),
        Key::KeyE => Some(K::KEY_E),
        Key::KeyF => Some(K::KEY_F),
        Key::KeyG => Some(K::KEY_G),
        Key::KeyH => Some(K::KEY_H),
        Key::KeyI => Some(K::KEY_I),
        Key::KeyJ => Some(K::KEY_J),
        Key::KeyK => Some(K::KEY_K),
        Key::KeyL => Some(K::KEY_L),
        Key::KeyM => Some(K::KEY_M),
        Key::KeyN => Some(K::KEY_N),
        Key::KeyO => Some(K::KEY_O),
        Key::KeyP => Some(K::KEY_P),
        Key::KeyQ => Some(K::KEY_Q),
        Key::KeyR => Some(K::KEY_R),
        Key::KeyS => Some(K::KEY_S),
        Key::KeyT => Some(K::KEY_T),
        Key::KeyU => Some(K::KEY_U),
        Key::KeyV => Some(K::KEY_V),
        Key::KeyW => Some(K::KEY_W),
        Key::KeyX => Some(K::KEY_X),
        Key::KeyY => Some(K::KEY_Y),
        Key::KeyZ => Some(K::KEY_Z),
        Key::Num0 => Some(K::KEY_0),
        Key::Num1 => Some(K::KEY_1),
        Key::Num2 => Some(K::KEY_2),
        Key::Num3 => Some(K::KEY_3),
        Key::Num4 => Some(K::KEY_4),
        Key::Num5 => Some(K::KEY_5),
        Key::Num6 => Some(K::KEY_6),
        Key::Num7 => Some(K::KEY_7),
        Key::Num8 => Some(K::KEY_8),
        Key::Num9 => Some(K::KEY_9),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn evdev_to_rdev_key(code: evdev::KeyCode) -> Option<Key> {
    use evdev::KeyCode as K;
    match code {
        K::KEY_A => Some(Key::KeyA),
        K::KEY_B => Some(Key::KeyB),
        K::KEY_C => Some(Key::KeyC),
        K::KEY_D => Some(Key::KeyD),
        K::KEY_E => Some(Key::KeyE),
        K::KEY_F => Some(Key::KeyF),
        K::KEY_G => Some(Key::KeyG),
        K::KEY_H => Some(Key::KeyH),
        K::KEY_I => Some(Key::KeyI),
        K::KEY_J => Some(Key::KeyJ),
        K::KEY_K => Some(Key::KeyK),
        K::KEY_L => Some(Key::KeyL),
        K::KEY_M => Some(Key::KeyM),
        K::KEY_N => Some(Key::KeyN),
        K::KEY_O => Some(Key::KeyO),
        K::KEY_P => Some(Key::KeyP),
        K::KEY_Q => Some(Key::KeyQ),
        K::KEY_R => Some(Key::KeyR),
        K::KEY_S => Some(Key::KeyS),
        K::KEY_T => Some(Key::KeyT),
        K::KEY_U => Some(Key::KeyU),
        K::KEY_V => Some(Key::KeyV),
        K::KEY_W => Some(Key::KeyW),
        K::KEY_X => Some(Key::KeyX),
        K::KEY_Y => Some(Key::KeyY),
        K::KEY_Z => Some(Key::KeyZ),
        K::KEY_0 => Some(Key::Num0),
        K::KEY_1 => Some(Key::Num1),
        K::KEY_2 => Some(Key::Num2),
        K::KEY_3 => Some(Key::Num3),
        K::KEY_4 => Some(Key::Num4),
        K::KEY_5 => Some(Key::Num5),
        K::KEY_6 => Some(Key::Num6),
        K::KEY_7 => Some(Key::Num7),
        K::KEY_8 => Some(Key::Num8),
        K::KEY_9 => Some(Key::Num9),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn find_physical_keyboard() -> Option<evdev::Device> {
    for (_path, dev) in evdev::enumerate() {
        let name = dev.name().unwrap_or("");
        if name == "SharpClicks-Virtual-Kbd" {
            continue;
        }
        let Some(keys) = dev.supported_keys() else {
            continue;
        };
        if keys.contains(evdev::KeyCode::KEY_W)
            && keys.contains(evdev::KeyCode::KEY_A)
            && keys.contains(evdev::KeyCode::KEY_S)
            && keys.contains(evdev::KeyCode::KEY_D)
        {
            return Some(dev);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn step_strafe_axis(
    value: i32,
    this_state: &mut AxisSuppression,
    opp_key: Option<Key>,
    opp_state: &mut AxisSuppression,
    forward: &mut bool,
    synth_opp: &mut Option<(evdev::KeyCode, i32)>,
) {
    match value {
        1 => {
            let opp_held = opp_state.phys_held;
            this_state.phys_held = true;
            this_state.suppressed = false;
            if opp_held {
                opp_state.suppressed = true;
                if let Some(ok) = opp_key.and_then(rdev_to_evdev_key) {
                    *synth_opp = Some((ok, 0));
                }
            }
        }
        2 => {
            if this_state.suppressed && opp_state.phys_held {
                *forward = false;
            }
        }
        0 => {
            this_state.phys_held = false;
            this_state.suppressed = false;
            if opp_state.phys_held {
                opp_state.suppressed = false;
                if let Some(ok) = opp_key.and_then(rdev_to_evdev_key) {
                    *synth_opp = Some((ok, 1));
                }
            }
        }
        _ => {}
    }
}

#[cfg(target_os = "linux")]
fn ensure_linux_strafe_grab_started() {
    static GRAB_ONCE: Once = Once::new();
    GRAB_ONCE.call_once(|| {
        thread::spawn(|| {
            use evdev::uinput::VirtualDeviceBuilder;
            use evdev::{EventSummary, InputEvent, KeyCode};

            let Some(mut dev) = find_physical_keyboard() else {
                eprintln!("Strafing Assist (Linux): no physical keyboard found in /dev/input");
                return;
            };

            let keys = match dev.supported_keys() {
                Some(k) => k.clone(),
                None => {
                    eprintln!("Strafing Assist (Linux): keyboard has no supported_keys");
                    return;
                }
            };

            let mut virt = match VirtualDeviceBuilder::new()
                .and_then(|b| Ok(b.name("SharpClicks-Virtual-Kbd").with_keys(&keys)?))
                .and_then(|b| b.build())
            {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("Strafing Assist (Linux): failed to create uinput device: {err}");
                    return;
                }
            };

            if let Err(err) = dev.grab() {
                eprintln!("Strafing Assist (Linux): failed to grab keyboard: {err}");
                return;
            }

            let emit_key = |virt: &mut evdev::uinput::VirtualDevice, code: KeyCode, value: i32| {
                let ev = InputEvent::new(evdev::EventType::KEY.0, code.code(), value);
                let _ = virt.emit(&[ev]);
            };

            loop {
                let events = match dev.fetch_events() {
                    Ok(evs) => evs.collect::<Vec<_>>(),
                    Err(err) => {
                        eprintln!("Strafing Assist (Linux): fetch_events error: {err}");
                        break;
                    }
                };

                for ev in events {
                    match ev.destructure() {
                        EventSummary::Key(_, code, value) => {
                            let Some(rdev_key) = evdev_to_rdev_key(code) else {
                                let _ = virt.emit(&[ev]);
                                continue;
                            };

                            // 0 = up, 1 = down, 2 = repeat
                            let mut forward = true;
                            let mut synth_opp: Option<(KeyCode, i32)> = None;

                            {
                                let mut s = STRAFE_ASSIST.lock().unwrap_or_else(|p| p.into_inner());
                                if s.enabled {
                                    let StrafeAssistRuntime {
                                        front,
                                        back,
                                        left,
                                        right,
                                        front_state,
                                        back_state,
                                        left_state,
                                        right_state,
                                        ..
                                    } = &mut *s;

                                    if Some(rdev_key) == *front {
                                        step_strafe_axis(
                                            value,
                                            front_state,
                                            *back,
                                            back_state,
                                            &mut forward,
                                            &mut synth_opp,
                                        );
                                    } else if Some(rdev_key) == *back {
                                        step_strafe_axis(
                                            value,
                                            back_state,
                                            *front,
                                            front_state,
                                            &mut forward,
                                            &mut synth_opp,
                                        );
                                    } else if Some(rdev_key) == *left {
                                        step_strafe_axis(
                                            value,
                                            left_state,
                                            *right,
                                            right_state,
                                            &mut forward,
                                            &mut synth_opp,
                                        );
                                    } else if Some(rdev_key) == *right {
                                        step_strafe_axis(
                                            value,
                                            right_state,
                                            *left,
                                            left_state,
                                            &mut forward,
                                            &mut synth_opp,
                                        );
                                    }
                                }
                            }

                            if let Some((opp_code, opp_val)) = synth_opp {
                                emit_key(&mut virt, opp_code, opp_val);
                            }
                            if forward {
                                let _ = virt.emit(&[ev]);
                            }
                        }
                        _ => {
                            let _ = virt.emit(&[ev]);
                        }
                    }
                }
            }

            let _ = dev.ungrab();
        });
    });
}

#[cfg(target_os = "windows")]
fn vk_to_rdev_key(vk: u32) -> Option<Key> {
    match vk {
        0x41 => Some(Key::KeyA),
        0x42 => Some(Key::KeyB),
        0x43 => Some(Key::KeyC),
        0x44 => Some(Key::KeyD),
        0x45 => Some(Key::KeyE),
        0x46 => Some(Key::KeyF),
        0x47 => Some(Key::KeyG),
        0x48 => Some(Key::KeyH),
        0x49 => Some(Key::KeyI),
        0x4A => Some(Key::KeyJ),
        0x4B => Some(Key::KeyK),
        0x4C => Some(Key::KeyL),
        0x4D => Some(Key::KeyM),
        0x4E => Some(Key::KeyN),
        0x4F => Some(Key::KeyO),
        0x50 => Some(Key::KeyP),
        0x51 => Some(Key::KeyQ),
        0x52 => Some(Key::KeyR),
        0x53 => Some(Key::KeyS),
        0x54 => Some(Key::KeyT),
        0x55 => Some(Key::KeyU),
        0x56 => Some(Key::KeyV),
        0x57 => Some(Key::KeyW),
        0x58 => Some(Key::KeyX),
        0x59 => Some(Key::KeyY),
        0x5A => Some(Key::KeyZ),
        0x30 => Some(Key::Num0),
        0x31 => Some(Key::Num1),
        0x32 => Some(Key::Num2),
        0x33 => Some(Key::Num3),
        0x34 => Some(Key::Num4),
        0x35 => Some(Key::Num5),
        0x36 => Some(Key::Num6),
        0x37 => Some(Key::Num7),
        0x38 => Some(Key::Num8),
        0x39 => Some(Key::Num9),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn rdev_to_vk(key: Key) -> Option<u16> {
    match key {
        Key::KeyA => Some(0x41),
        Key::KeyB => Some(0x42),
        Key::KeyC => Some(0x43),
        Key::KeyD => Some(0x44),
        Key::KeyE => Some(0x45),
        Key::KeyF => Some(0x46),
        Key::KeyG => Some(0x47),
        Key::KeyH => Some(0x48),
        Key::KeyI => Some(0x49),
        Key::KeyJ => Some(0x4A),
        Key::KeyK => Some(0x4B),
        Key::KeyL => Some(0x4C),
        Key::KeyM => Some(0x4D),
        Key::KeyN => Some(0x4E),
        Key::KeyO => Some(0x4F),
        Key::KeyP => Some(0x50),
        Key::KeyQ => Some(0x51),
        Key::KeyR => Some(0x52),
        Key::KeyS => Some(0x53),
        Key::KeyT => Some(0x54),
        Key::KeyU => Some(0x55),
        Key::KeyV => Some(0x56),
        Key::KeyW => Some(0x57),
        Key::KeyX => Some(0x58),
        Key::KeyY => Some(0x59),
        Key::KeyZ => Some(0x5A),
        Key::Num0 => Some(0x30),
        Key::Num1 => Some(0x31),
        Key::Num2 => Some(0x32),
        Key::Num3 => Some(0x33),
        Key::Num4 => Some(0x34),
        Key::Num5 => Some(0x35),
        Key::Num6 => Some(0x36),
        Key::Num7 => Some(0x37),
        Key::Num8 => Some(0x38),
        Key::Num9 => Some(0x39),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn step_windows_strafe_axis(
    is_down: bool,
    this_state: &mut AxisSuppression,
    opp_key: Option<Key>,
    opp_state: &mut AxisSuppression,
    suppress_event: &mut bool,
    synth_opp: &mut Option<(u16, bool)>,
) {
    if is_down {
        if this_state.phys_held {
            if this_state.suppressed && opp_state.phys_held {
                *suppress_event = true;
            }
            return;
        }
        let opp_held = opp_state.phys_held;
        this_state.phys_held = true;
        this_state.suppressed = false;
        if opp_held {
            opp_state.suppressed = true;
            if let Some(vk) = opp_key.and_then(rdev_to_vk) {
                *synth_opp = Some((vk, false));
            }
        }
    } else {
        this_state.phys_held = false;
        this_state.suppressed = false;
        if opp_state.phys_held {
            opp_state.suppressed = false;
            if let Some(vk) = opp_key.and_then(rdev_to_vk) {
                *synth_opp = Some((vk, true));
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn ensure_windows_strafe_hook_started() {
    static HOOK_ONCE: Once = Once::new();
    HOOK_ONCE.call_once(|| {
        thread::spawn(|| unsafe {
            use std::ffi::c_void;

            const WH_KEYBOARD_LL: i32 = 13;
            const WM_KEYDOWN: usize = 0x0100;
            const WM_KEYUP: usize = 0x0101;
            const WM_SYSKEYDOWN: usize = 0x0104;
            const WM_SYSKEYUP: usize = 0x0105;
            const INPUT_KEYBOARD: u32 = 1;
            const KEYEVENTF_KEYUP: u32 = 0x0002;
            const STRAFE_TAG: usize = 0x5348_5250; // "SHRP"

            #[repr(C)]
            struct KbdLlHookStruct {
                vk_code: u32,
                scan_code: u32,
                flags: u32,
                time: u32,
                dw_extra_info: usize,
            }

            #[repr(C)]
            #[derive(Clone, Copy)]
            struct MouseInput {
                dx: i32,
                dy: i32,
                mouse_data: u32,
                dw_flags: u32,
                time: u32,
                dw_extra_info: usize,
            }

            #[repr(C)]
            #[derive(Clone, Copy)]
            struct KeybdInput {
                w_vk: u16,
                w_scan: u16,
                dw_flags: u32,
                time: u32,
                dw_extra_info: usize,
            }

            #[repr(C)]
            union InputUnion {
                mi: MouseInput,
                ki: KeybdInput,
            }

            #[repr(C)]
            struct Input {
                r#type: u32,
                u: InputUnion,
            }

            #[repr(C)]
            struct Msg {
                hwnd: *mut c_void,
                message: u32,
                w_param: usize,
                l_param: isize,
                time: u32,
                pt_x: i32,
                pt_y: i32,
            }

            type HookProc =
                unsafe extern "system" fn(code: i32, w_param: usize, l_param: isize) -> isize;

            #[link(name = "user32")]
            unsafe extern "system" {
                fn SetWindowsHookExW(
                    id_hook: i32,
                    lpfn: HookProc,
                    hmod: *mut c_void,
                    dw_thread_id: u32,
                ) -> *mut c_void;
                fn CallNextHookEx(
                    hhk: *mut c_void,
                    n_code: i32,
                    w_param: usize,
                    l_param: isize,
                ) -> isize;
                fn GetMessageW(
                    lp_msg: *mut Msg,
                    h_wnd: *mut c_void,
                    w_msg_filter_min: u32,
                    w_msg_filter_max: u32,
                ) -> i32;
                fn TranslateMessage(lp_msg: *const Msg) -> i32;
                fn DispatchMessageW(lp_msg: *const Msg) -> isize;
                fn SendInput(c_inputs: u32, p_inputs: *const Input, cb_size: i32) -> u32;
                fn MapVirtualKeyW(u_code: u32, u_map_type: u32) -> u32;
            }

            unsafe fn send_win_key(vk: u16, key_down: bool) {
                let scan = MapVirtualKeyW(vk as u32, 0) as u16;
                let input = Input {
                    r#type: INPUT_KEYBOARD,
                    u: InputUnion {
                        ki: KeybdInput {
                            w_vk: vk,
                            w_scan: scan,
                            dw_flags: if key_down { 0 } else { KEYEVENTF_KEYUP },
                            time: 0,
                            dw_extra_info: STRAFE_TAG,
                        },
                    },
                };
                SendInput(1, &input, std::mem::size_of::<Input>() as i32);
            }

            unsafe extern "system" fn ll_keyboard_proc(
                code: i32,
                w_param: usize,
                l_param: isize,
            ) -> isize {
                if code >= 0 && l_param != 0 {
                    let kb = &*(l_param as *const KbdLlHookStruct);

                    if kb.dw_extra_info == STRAFE_TAG {
                        return CallNextHookEx(std::ptr::null_mut(), code, w_param, l_param);
                    }

                    let is_down = w_param == WM_KEYDOWN || w_param == WM_SYSKEYDOWN;
                    let is_up = w_param == WM_KEYUP || w_param == WM_SYSKEYUP;

                    if (is_down || is_up)
                        && let Some(rdev_key) = vk_to_rdev_key(kb.vk_code)
                    {
                        let mut suppress_event = false;
                        let mut synth_opp: Option<(u16, bool)> = None;

                        {
                            let mut s = STRAFE_ASSIST.lock().unwrap_or_else(|p| p.into_inner());
                            if s.enabled {
                                let StrafeAssistRuntime {
                                    front,
                                    back,
                                    left,
                                    right,
                                    front_state,
                                    back_state,
                                    left_state,
                                    right_state,
                                    ..
                                } = &mut *s;

                                if Some(rdev_key) == *front {
                                    step_windows_strafe_axis(
                                        is_down,
                                        front_state,
                                        *back,
                                        back_state,
                                        &mut suppress_event,
                                        &mut synth_opp,
                                    );
                                } else if Some(rdev_key) == *back {
                                    step_windows_strafe_axis(
                                        is_down,
                                        back_state,
                                        *front,
                                        front_state,
                                        &mut suppress_event,
                                        &mut synth_opp,
                                    );
                                } else if Some(rdev_key) == *left {
                                    step_windows_strafe_axis(
                                        is_down,
                                        left_state,
                                        *right,
                                        right_state,
                                        &mut suppress_event,
                                        &mut synth_opp,
                                    );
                                } else if Some(rdev_key) == *right {
                                    step_windows_strafe_axis(
                                        is_down,
                                        right_state,
                                        *left,
                                        left_state,
                                        &mut suppress_event,
                                        &mut synth_opp,
                                    );
                                }
                            }
                        }

                        if let Some((opp_vk, opp_down)) = synth_opp {
                            send_win_key(opp_vk, opp_down);
                        }
                        if suppress_event {
                            return 1;
                        }
                    }
                }

                CallNextHookEx(std::ptr::null_mut(), code, w_param, l_param)
            }

            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, ll_keyboard_proc, std::ptr::null_mut(), 0);
            if hook.is_null() {
                eprintln!("Strafing Assist (Windows): failed to install WH_KEYBOARD_LL hook");
                return;
            }

            let mut msg = std::mem::zeroed::<Msg>();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
    });
}

fn sync_strafe_assist(state: &GeneratedState) {
    ensure_hook_started();
    #[cfg(target_os = "macos")]
    ensure_macos_strafe_tap_started();
    #[cfg(target_os = "linux")]
    ensure_linux_strafe_grab_started();
    #[cfg(target_os = "windows")]
    ensure_windows_strafe_hook_started();

    let mut s = STRAFE_ASSIST.lock().unwrap_or_else(|p| p.into_inner());
    s.enabled = state.strafe_assist_enabled;
    s.front = parse_key(&state.strafe_front_key);
    s.back = parse_key(&state.strafe_back_key);
    s.left = parse_key(&state.strafe_left_key);
    s.right = parse_key(&state.strafe_right_key);
    if !s.enabled {
        s.front_state = AxisSuppression::default();
        s.back_state = AxisSuppression::default();
        s.left_state = AxisSuppression::default();
        s.right_state = AxisSuppression::default();
    }
}

struct PrecisionSwitchRuntime {
    enabled: bool,
    mode: usize, // 0 = Hold, 1 = Toggle, 2 = Tap
    press_key: Option<Key>,
    return_key: Option<Key>,
    delay_ms: f32,
    wait_ms: f32,
    trigger_key: Option<Key>,
    trigger_input: String,
    trigger_held: bool,
    loop_active: bool,
    pending_return_at: Option<Instant>,
}

static PRECISION_SWITCH: Mutex<PrecisionSwitchRuntime> = Mutex::new(PrecisionSwitchRuntime {
    enabled: false,
    mode: 2,
    press_key: Some(Key::Num4),
    return_key: Some(Key::Num1),
    delay_ms: 150.0,
    wait_ms: 150.0,
    trigger_key: Some(Key::F6),
    trigger_input: String::new(),
    trigger_held: false,
    loop_active: false,
    pending_return_at: None,
});

#[cfg(target_os = "macos")]
fn keycode_for_macos_key(key: Key) -> Option<u16> {
    match key {
        Key::KeyA => Some(0),
        Key::KeyB => Some(11),
        Key::KeyC => Some(8),
        Key::KeyD => Some(2),
        Key::KeyE => Some(14),
        Key::KeyF => Some(3),
        Key::KeyG => Some(5),
        Key::KeyH => Some(4),
        Key::KeyI => Some(34),
        Key::KeyJ => Some(38),
        Key::KeyK => Some(40),
        Key::KeyL => Some(37),
        Key::KeyM => Some(46),
        Key::KeyN => Some(45),
        Key::KeyO => Some(31),
        Key::KeyP => Some(35),
        Key::KeyQ => Some(12),
        Key::KeyR => Some(15),
        Key::KeyS => Some(1),
        Key::KeyT => Some(17),
        Key::KeyU => Some(32),
        Key::KeyV => Some(9),
        Key::KeyW => Some(13),
        Key::KeyX => Some(7),
        Key::KeyY => Some(16),
        Key::KeyZ => Some(6),
        Key::Num0 => Some(29),
        Key::Num1 => Some(18),
        Key::Num2 => Some(19),
        Key::Num3 => Some(20),
        Key::Num4 => Some(21),
        Key::Num5 => Some(23),
        Key::Num6 => Some(22),
        Key::Num7 => Some(26),
        Key::Num8 => Some(28),
        Key::Num9 => Some(25),
        Key::Space => Some(49),
        Key::ShiftLeft => Some(56),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
unsafe fn post_precision_cg_key(keycode: u16, key_down: bool) {
    use std::ffi::c_void;

    type CGEventRef = *mut c_void;
    type CGEventSourceRef = *mut c_void;

    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_SOURCE_USER_DATA: i64 = 42;
    const STRAFE_TAG: i64 = 0x5348_5250; // "SHRP"

    unsafe extern "C" {
        fn CGEventSourceCreate(state_id: i32) -> CGEventSourceRef;
        fn CGEventCreateKeyboardEvent(
            source: CGEventSourceRef,
            virtual_key: u16,
            key_down: bool,
        ) -> CGEventRef;
        fn CGEventSetIntegerValueField(event: CGEventRef, field: i64, value: i64);
        fn CGEventPost(tap: u32, event: CGEventRef);
        fn CFRelease(cf: *const c_void);
    }

    let source = CGEventSourceCreate(1); // kCGEventSourceStateHIDSystemState
    let ev = CGEventCreateKeyboardEvent(source, keycode, key_down);
    if !ev.is_null() {
        CGEventSetIntegerValueField(ev, K_CG_EVENT_SOURCE_USER_DATA, STRAFE_TAG);
        CGEventPost(K_CG_HID_EVENT_TAP, ev);
        CFRelease(ev);
    }
    if !source.is_null() {
        CFRelease(source);
    }
}

fn precision_return_tx() -> &'static mpsc::Sender<Key> {
    static TX: OnceLock<mpsc::Sender<Key>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Key>();
        thread::spawn(move || {
            let sleeper = spin_sleep::SpinSleeper::new(500_000)
                .with_spin_strategy(spin_sleep::SpinStrategy::SpinLoopHint);

            #[cfg(not(target_os = "macos"))]
            let mut enigo = Enigo::new(&Settings::default()).ok();

            while let Ok(key) = rx.recv() {
                #[cfg(target_os = "macos")]
                if let Some(code) = keycode_for_macos_key(key) {
                    unsafe {
                        post_precision_cg_key(code, true);
                        sleeper.sleep(Duration::from_millis(30));
                        post_precision_cg_key(code, false);
                    }
                }

                #[cfg(not(target_os = "macos"))]
                if let Some(enigo_key) = enigo_key_from_rdev(key) {
                    if enigo.is_none() {
                        enigo = Enigo::new(&Settings::default()).ok();
                    }
                    if let Some(e) = enigo.as_mut() {
                        let _ = e.key(enigo_key, Direction::Press);
                        sleeper.sleep(Duration::from_millis(30));
                        let _ = e.key(enigo_key, Direction::Release);
                    }
                }
            }
        });
        tx
    })
}

fn sleep_until_deadline(deadline: Instant, sleeper: &spin_sleep::SpinSleeper) {
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let rem = deadline - now;
        if rem > Duration::from_millis(20) {
            thread::sleep(Duration::from_millis(5));
        } else {
            sleeper.sleep_until(deadline);
            break;
        }
    }
}

fn ensure_precision_watcher_started() {
    static WATCHER_ONCE: Once = Once::new();
    WATCHER_ONCE.call_once(|| {
        thread::spawn(|| {
            // Only spin-wait for the last 0.5ms to keep CPU usage near zero
            let sleeper = spin_sleep::SpinSleeper::new(500_000)
                .with_spin_strategy(spin_sleep::SpinStrategy::SpinLoopHint);

            let mut next_cycle = Instant::now();
            let mut was_looping = false;

            loop {
                let snapshot = {
                    let mut p = PRECISION_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
                    if !p.enabled {
                        p.pending_return_at = None;
                        p.loop_active = false;
                        None
                    } else if p.mode == 2 {
                        // Tap mode
                        let ret = if let Some(deadline) = p.pending_return_at {
                            if Instant::now() >= deadline {
                                p.pending_return_at = None;
                                p.return_key
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        Some((2, ret, None, 0.0, 0.0, false))
                    } else {
                        // Hold (0) / Toggle (1)
                        Some((
                            p.mode,
                            p.return_key,
                            p.press_key,
                            p.delay_ms,
                            p.wait_ms,
                            p.loop_active,
                        ))
                    }
                };

                match snapshot {
                    Some((2, Some(ret_key), _, _, _, _)) => {
                        was_looping = false;
                        let _ = precision_return_tx().send(ret_key);
                    }
                    Some((0 | 1, return_key, press_key, delay_ms, wait_ms, true)) => {
                        if !was_looping {
                            next_cycle = Instant::now();
                            was_looping = true;
                        }

                        // 1. Press Key (30ms tap handled by precision_return_tx)
                        if let Some(pk) = press_key {
                            let _ = precision_return_tx().send(pk);
                        }

                        // 2. Wait for 30ms tap + Switch Delay (ms)
                        next_cycle +=
                            Duration::from_micros(30_000 + (delay_ms.max(0.0) * 1000.0) as u64);
                        sleep_until_deadline(next_cycle, &sleeper);

                        // 3. Switch Back Key (30ms tap)
                        if let Some(rk) = return_key {
                            let _ = precision_return_tx().send(rk);
                        }

                        // 4. Wait for 30ms tap + Wait (ms) before next cycle
                        next_cycle +=
                            Duration::from_micros(30_000 + (wait_ms.max(0.0) * 1000.0) as u64);
                        sleep_until_deadline(next_cycle, &sleeper);

                        // Catch up if the thread ever fell behind
                        let now = Instant::now();
                        if now > next_cycle + Duration::from_millis(50) {
                            next_cycle = now;
                        }
                    }
                    _ => {
                        was_looping = false;
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });
    });
}

fn sync_precision_switch(state: &GeneratedState) {
    ensure_hook_started();
    #[cfg(target_os = "macos")]
    ensure_macos_strafe_tap_started();
    let mut p = PRECISION_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
    p.enabled = state.precision_switch_enabled;
    p.mode = state.precision_mode;
    p.press_key = parse_key(&state.precision_press_key);
    p.return_key = parse_key(&state.precision_return_key);
    p.delay_ms = state.precision_delay_ms.max(10.0);
    p.wait_ms = state.precision_wait_ms.max(10.0);
    p.trigger_key = parse_key(&state.input);
    p.trigger_input = state.input.clone();
    if !p.enabled || p.mode == 2 {
        p.loop_active = false;
        p.trigger_held = false;
    }
    if !p.enabled || p.mode != 2 {
        p.pending_return_at = None;
    }
}

fn handle_hook_event(event: rdev::Event) {
    if matches!(event.event_type, EventType::MouseMove { .. }) {
        return;
    }

    {
        let mut p = PRECISION_SWITCH.lock().unwrap_or_else(|e| e.into_inner());
        if p.enabled {
            if p.mode == 2 {
                // Tap mode: listen for Press Key
                if let EventType::KeyPress(k) = event.event_type {
                    if p.press_key == Some(k) {
                        p.pending_return_at = Some(
                            Instant::now() + Duration::from_millis(p.delay_ms.max(0.0) as u64),
                        );
                    }
                }
            } else {
                // Hold (0) / Toggle (1): listen for Clicker's Input
                let (pressed, released) = match event.event_type {
                    EventType::KeyPress(k) => (p.trigger_key == Some(k), false),
                    EventType::KeyRelease(k) => (false, p.trigger_key == Some(k)),
                    EventType::ButtonPress(b) => (button_matches(&p.trigger_input, b), false),
                    EventType::ButtonRelease(b) => (false, button_matches(&p.trigger_input, b)),
                    _ => (false, false),
                };

                if pressed && !p.trigger_held {
                    p.trigger_held = true;
                    if p.mode == 1 {
                        p.loop_active = !p.loop_active;
                    } else {
                        p.loop_active = true;
                    }
                } else if released {
                    p.trigger_held = false;
                    if p.mode == 0 {
                        p.loop_active = false;
                    }
                }
            }
        }
    }

    let mut hook = hook_lock();

    if hook.binding_tx.is_some() {
        let captured = match event.event_type {
            EventType::KeyPress(key) => key_to_string(key),
            EventType::ButtonPress(rdev::Button::Left) => None,
            EventType::ButtonPress(button) => button_to_string(button),
            _ => None,
        };
        if let Some(name) = captured {
            if let Some(tx) = hook.binding_tx.take() {
                let _ = tx.send(name);
            }
        }
        return;
    }

    let Some(trigger) = hook.trigger.as_ref() else {
        return;
    };
    if !trigger.running.load(Ordering::SeqCst) {
        return;
    }

    let (pressed, released) = match event.event_type {
        EventType::KeyPress(k) => (trigger.key == Some(k), false),
        EventType::KeyRelease(k) => (false, trigger.key == Some(k)),
        EventType::ButtonPress(b) => (button_matches(&trigger.input, b), false),
        EventType::ButtonRelease(b) => (false, button_matches(&trigger.input, b)),
        _ => return,
    };

    if pressed {
        if !trigger.trigger_held.swap(true, Ordering::SeqCst) {
            if trigger.click_mode == 1 {
                let next = !trigger.click_enabled.load(Ordering::SeqCst);
                trigger.click_enabled.store(next, Ordering::SeqCst);
            } else {
                trigger.click_enabled.store(true, Ordering::SeqCst);
            }
        }
    } else if released {
        trigger.trigger_held.store(false, Ordering::SeqCst);
        if trigger.click_mode == 0 {
            trigger.click_enabled.store(false, Ordering::SeqCst);
        }
    }
}

fn cancel_binding() {
    hook_lock().binding_tx = None;
}

fn parse_key(value: &str) -> Option<Key> {
    match value.trim().to_ascii_uppercase().as_str() {
        "F1" => Some(Key::F1),
        "F2" => Some(Key::F2),
        "F3" => Some(Key::F3),
        "F4" => Some(Key::F4),
        "F5" => Some(Key::F5),
        "F6" => Some(Key::F6),
        "F7" => Some(Key::F7),
        "F8" => Some(Key::F8),
        "F9" => Some(Key::F9),
        "F10" => Some(Key::F10),
        "F11" => Some(Key::F11),
        "F12" => Some(Key::F12),
        "0" | "NUM0" => Some(Key::Num0),
        "1" | "NUM1" => Some(Key::Num1),
        "2" | "NUM2" => Some(Key::Num2),
        "3" | "NUM3" => Some(Key::Num3),
        "4" | "NUM4" => Some(Key::Num4),
        "5" | "NUM5" => Some(Key::Num5),
        "6" | "NUM6" => Some(Key::Num6),
        "7" | "NUM7" => Some(Key::Num7),
        "8" | "NUM8" => Some(Key::Num8),
        "9" | "NUM9" => Some(Key::Num9),
        "KP0" | "KP_0" => Some(Key::Kp0),
        "KP1" | "KP_1" => Some(Key::Kp1),
        "KP2" | "KP_2" => Some(Key::Kp2),
        "KP3" | "KP_3" => Some(Key::Kp3),
        "KP4" | "KP_4" => Some(Key::Kp4),
        "KP5" | "KP_5" => Some(Key::Kp5),
        "KP6" | "KP_6" => Some(Key::Kp6),
        "KP7" | "KP_7" => Some(Key::Kp7),
        "KP8" | "KP_8" => Some(Key::Kp8),
        "KP9" | "KP_9" => Some(Key::Kp9),
        "A" | "KEYA" => Some(Key::KeyA),
        "B" | "KEYB" => Some(Key::KeyB),
        "C" | "KEYC" => Some(Key::KeyC),
        "D" | "KEYD" => Some(Key::KeyD),
        "E" | "KEYE" => Some(Key::KeyE),
        "F" | "KEYF" => Some(Key::KeyF),
        "G" | "KEYG" => Some(Key::KeyG),
        "H" | "KEYH" => Some(Key::KeyH),
        "I" | "KEYI" => Some(Key::KeyI),
        "J" | "KEYJ" => Some(Key::KeyJ),
        "K" | "KEYK" => Some(Key::KeyK),
        "L" | "KEYL" => Some(Key::KeyL),
        "M" | "KEYM" => Some(Key::KeyM),
        "N" | "KEYN" => Some(Key::KeyN),
        "O" | "KEYO" => Some(Key::KeyO),
        "P" | "KEYP" => Some(Key::KeyP),
        "Q" | "KEYQ" => Some(Key::KeyQ),
        "R" | "KEYR" => Some(Key::KeyR),
        "S" | "KEYS" => Some(Key::KeyS),
        "T" | "KEYT" => Some(Key::KeyT),
        "U" | "KEYU" => Some(Key::KeyU),
        "V" | "KEYV" => Some(Key::KeyV),
        "W" | "KEYW" => Some(Key::KeyW),
        "X" | "KEYX" => Some(Key::KeyX),
        "Y" | "KEYY" => Some(Key::KeyY),
        "Z" | "KEYZ" => Some(Key::KeyZ),
        "SPACE" => Some(Key::Space),
        "TAB" => Some(Key::Tab),
        "ESC" | "ESCAPE" => Some(Key::Escape),
        "ENTER" | "RETURN" | "KPRETURN" => Some(Key::Return),
        "BACKSPACE" => Some(Key::Backspace),
        "DELETE" => Some(Key::Delete),
        "INSERT" => Some(Key::Insert),
        "HOME" => Some(Key::Home),
        "END" => Some(Key::End),
        "PAGEUP" | "PAGEDOWN_PREV" => Some(Key::PageUp),
        "PAGEDOWN" | "PAGEDOWN_NEXT" => Some(Key::PageDown),
        "UP" | "UPARROW" => Some(Key::UpArrow),
        "DOWN" | "DOWNARROW" => Some(Key::DownArrow),
        "LEFT" | "LEFTARROW" => Some(Key::LeftArrow),
        "RIGHT" | "RIGHTARROW" => Some(Key::RightArrow),
        "SHIFT" | "SHIFTLEFT" => Some(Key::ShiftLeft),
        "SHIFTRIGHT" => Some(Key::ShiftRight),
        "CTRL" | "CONTROL" | "CONTROLLEFT" => Some(Key::ControlLeft),
        "CTRLRIGHT" | "CONTROLRIGHT" => Some(Key::ControlRight),
        "ALT" => Some(Key::Alt),
        "ALTGR" => Some(Key::AltGr),
        "META" | "METALEFT" => Some(Key::MetaLeft),
        "METARIGHT" | "META_RIGHT" => Some(Key::MetaRight),
        "CAPSLOCK" | "CAPS" => Some(Key::CapsLock),
        "NUMLOCK" | "NUM_LOCK" => Some(Key::NumLock),
        "SCROLLLOCK" | "SCROLL_LOCK" => Some(Key::ScrollLock),
        "KP_PLUS" | "KPPLUS" => Some(Key::KpPlus),
        "KP_MINUS" | "KPMINUS" => Some(Key::KpMinus),
        "KP_MULTIPLY" | "KPMULTIPLY" => Some(Key::KpMultiply),
        "KP_DIVIDE" | "KPDIVIDE" => Some(Key::KpDivide),
        "KP_DELETE" | "KPDELETE" => Some(Key::Delete),
        "PRINTSCREEN" | "PRINT" => Some(Key::PrintScreen),
        "PAUSE" => Some(Key::Pause),
        "BACKQUOTE" | "BACKTICK" | "`" => Some(Key::BackQuote),
        "MINUS" | "-" => Some(Key::Minus),
        "EQUAL" | "=" => Some(Key::Equal),
        "LEFTBRACKET" | "[" => Some(Key::LeftBracket),
        "RIGHTBRACKET" | "]" => Some(Key::RightBracket),
        "SEMICOLON" | ";" => Some(Key::SemiColon),
        "QUOTE" | "\"" | "'" => Some(Key::Quote),
        "BACKSLASH" | "\\" => Some(Key::BackSlash),
        "INTLBACKSLASH" => Some(Key::IntlBackslash),
        "COMMA" | "," => Some(Key::Comma),
        "DOT" | "PERIOD" | "." => Some(Key::Dot),
        "SLASH" | "/" => Some(Key::Slash),
        _ => None,
    }
}

fn parse_button(value: &str) -> Option<EnigoButton> {
    match value.trim().to_ascii_uppercase().as_str() {
        "LEFT_MOUSE" | "LEFT" | "BUTTON1" => Some(EnigoButton::Left),
        "RIGHT_MOUSE" | "RIGHT" | "BUTTON2" => Some(EnigoButton::Right),
        "MIDDLE_MOUSE" | "MIDDLE" | "BUTTON3" => Some(EnigoButton::Middle),
        "UNKNOWN5" | "UNKNOWN7" | "UNKNOWN9" | "BACK" | "BACK_BUTTON" | "BUTTON4" => {
            Some(EnigoButton::Back)
        }
        "UNKNOWN4" | "UNKNOWN6" | "UNKNOWN8" | "FORWARD" | "FORWARD_BUTTON" | "BUTTON5" => {
            Some(EnigoButton::Forward)
        }
        "SCROLL_UP" | "SCROLLUP" | "WHEEL_UP" => Some(EnigoButton::ScrollUp),
        "SCROLL_DOWN" | "SCROLLDOWN" | "WHEEL_DOWN" => Some(EnigoButton::ScrollDown),
        "SCROLL_LEFT" | "SCROLLLEFT" | "WHEEL_LEFT" => Some(EnigoButton::ScrollLeft),
        "SCROLL_RIGHT" | "SCROLLRIGHT" | "WHEEL_RIGHT" => Some(EnigoButton::ScrollRight),
        _ => None,
    }
}

fn start_click_thread(config: ClickConfig) -> Option<Arc<AtomicBool>> {
    let trigger = parse_key(&config.input);

    let input_lower = config.input.to_lowercase();
    if trigger.is_none()
        && input_lower != "unknown4"
        && input_lower != "unknown5"
        && input_lower != "unknown6"
        && input_lower != "unknown7"
        && input_lower != "unknown8"
        && input_lower != "unknown9"
        && input_lower != "left_mouse"
        && input_lower != "right_mouse"
        && input_lower != "middle_mouse"
    {
        eprintln!(
            "Warning: Unsupported keyboard input key '{}'; defaulting listener fallback to F6",
            config.input
        );
    }

    let output_button = match parse_button(&config.output) {
        Some(button) => button,
        None => {
            eprintln!(
                "Unsupported output button '{}'; defaulting to Left",
                config.output
            );
            EnigoButton::Left
        }
    };
    let global_running = Arc::new(AtomicBool::new(true));
    let click_enabled = Arc::new(AtomicBool::new(false));
    let click_enabled_loop = Arc::clone(&click_enabled);
    let global_running_loop = Arc::clone(&global_running);

    thread::spawn(move || {
        let mut enigo = Enigo::new(&Settings::default()).expect("failed to create Enigo instance");

        #[cfg(target_os = "linux")]
        enigo.set_delay(0);

        let device_overhead_us = 0;

        let spin_sleeper = spin_sleep::SpinSleeper::default()
            .with_spin_strategy(spin_sleep::SpinStrategy::SpinLoopHint);

        let timing = click_timing_from_cps_cdc(config.cps, config.cdc, device_overhead_us);

        let mut next_press = Instant::now();

        while global_running_loop.load(Ordering::SeqCst) {
            if !click_enabled_loop.load(Ordering::SeqCst) {
                spin_sleeper.sleep(Duration::from_millis(10));
                next_press = Instant::now();
                continue;
            }

            enigo.button(output_button, Direction::Press).ok();
            spin_sleeper.sleep_until(next_press + Duration::from_micros(timing.hold_us));

            enigo.button(output_button, Direction::Release).ok();
            next_press += Duration::from_micros(timing.hold_us + timing.release_us);

            let now = Instant::now();
            if now > next_press + Duration::from_micros(timing.hold_us) {
                next_press = now;
            }

            spin_sleeper.sleep_until(next_press);
        }

        let _ = enigo.button(output_button, Direction::Release);
    });

    ensure_hook_started();
    hook_lock().trigger = Some(ActiveTrigger {
        key: trigger,
        input: config.input.clone(),
        click_mode: config.click_mode,
        click_enabled: Arc::clone(&click_enabled),
        trigger_held: Arc::new(AtomicBool::new(false)),
        running: Arc::clone(&global_running),
    });

    Some(global_running)
}
